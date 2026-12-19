//! qwenlake terminal UI.

mod app;
mod editor;
mod markdown;
mod paste;
pub mod picker;
pub mod quota;
pub mod voice;
mod wrap;

use crossterm::event::{
    DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture, EventStream,
    KeyboardEnhancementFlags, PopKeyboardEnhancementFlags, PushKeyboardEnhancementFlags,
};
use crossterm::execute;
use crossterm::terminal::{EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode};
use futures::StreamExt;
use ql_core::{Command, CoreHandle};
use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;
use std::io::stdout;
use std::time::Duration;

struct TermGuard {
    kbd: bool,
}

impl TermGuard {
    fn enter() -> std::io::Result<Self> {
        enable_raw_mode()?;
        execute!(stdout(), EnterAlternateScreen, EnableMouseCapture, EnableBracketedPaste)?;
        let kbd = crossterm::terminal::supports_keyboard_enhancement().unwrap_or(false);
        if kbd {
            execute!(stdout(), PushKeyboardEnhancementFlags(KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES))?;
        }
        Ok(Self { kbd })
    }
}

fn restore(kbd: bool) {
    if kbd {
        let _ = execute!(stdout(), PopKeyboardEnhancementFlags);
    }
    let _ = execute!(stdout(), DisableBracketedPaste, DisableMouseCapture, LeaveAlternateScreen);
    let _ = disable_raw_mode();
}

impl Drop for TermGuard {
    fn drop(&mut self) {
        restore(self.kbd);
    }
}

/// Run the interactive UI until the user quits.
/// Where sessions and the knowledge folder live, for `/sessions` and `/learnings`.
#[derive(Debug, Clone)]
pub struct MemPaths {
    pub sessions: std::path::PathBuf,
    pub knowledge: std::path::PathBuf,
    /// Commit and push knowledge changes (the `knowledge_sync` setting).
    pub sync: bool,
}

pub async fn run(
    mut core: CoreHandle,
    model: String,
    provider: String,
    voice_setup: Option<voice::VoiceSetup>,
    mut approvals: Option<tokio::sync::mpsc::UnboundedReceiver<ql_core::safety::ApprovalRequest>>,
    paths: Option<MemPaths>,
) -> anyhow::Result<Option<std::path::PathBuf>> {
    let guard = TermGuard::enter()?;
    let kbd = guard.kbd;
    let prev = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        restore(kbd);
        prev(info);
    }));

    let mut terminal = Terminal::new(CrosstermBackend::new(stdout()))?;
    terminal.clear()?;
    // Detect terminal graphics support (kitty, sixel, iTerm2); fall back to coloured half-blocks.
    let picker = if std::env::var("QWENLAKE_GRAPHICS").is_ok_and(|v| v == "off" || v == "halfblocks") {
        ratatui_image::picker::Picker::halfblocks()
    } else {
        ratatui_image::picker::Picker::from_query_stdio().unwrap_or_else(|_| ratatui_image::picker::Picker::halfblocks())
    };
    let mut app = app::App::new(core.commands.clone(), model, provider);
    app.picker = Some(picker);
    app.paths = paths;
    // crossterm reports no keyboard enhancement on Windows, but there the console API delivers
    // Shift+Enter with its modifier anyway.
    if !kbd && !cfg!(windows) {
        app.notice(
            "This terminal does not report Shift+Enter separately from Enter. For a newline use Alt+Enter, Ctrl+J, \
             or end the line with \\ and press Enter.",
        );
    }
    let mut term_events = EventStream::new();
    let mut tick = tokio::time::interval(Duration::from_millis(90));
    let mut exiting_since: Option<std::time::Instant> = None;
    let (vui_tx, mut vui_rx) = tokio::sync::mpsc::unbounded_channel::<voice::Ui>();
    // Token Plan quota via the QwenCloud CLI (if installed): every 10 minutes, or on demand.
    let (quota_tx, mut quota_rx) = tokio::sync::mpsc::unbounded_channel::<Option<quota::Quota>>();
    let quota_kick = std::sync::Arc::new(tokio::sync::Notify::new());
    {
        let (tx, kick) = (quota_tx.clone(), quota_kick.clone());
        tokio::spawn(async move {
            loop {
                if tx.send(quota::fetch().await).is_err() {
                    break;
                }
                tokio::select! {
                    _ = tokio::time::sleep(Duration::from_secs(600)) => {}
                    _ = kick.notified() => {}
                }
            }
        });
    }
    let mut voice = voice_setup.map(|s| voice::Voice::new(s, vui_tx.clone()));

    loop {
        terminal.draw(|f| app.draw(f))?;
        tokio::select! {
            ev = term_events.next() => match ev {
                // No bracketed paste on Windows: pastes arrive as a burst of keys (see paste.rs).
                #[cfg(windows)]
                Some(Ok(ev)) => {
                    for ev in paste::read_burst(ev, &mut term_events).await? {
                        app.on_term(ev);
                    }
                }
                #[cfg(not(windows))]
                Some(Ok(ev)) => app.on_term(ev),
                Some(Err(e)) => return Err(e.into()),
                None => break,
            },
            ev = core.events.recv() => match ev {
                Some(ev) => {
                    app.on_core(ev);
                    while let Ok(ev) = core.events.try_recv() { app.on_core(ev); }
                }
                None => break,
            },
            _ = tick.tick() => app.on_tick(),
            Some(q) = quota_rx.recv() => app.quota = q.map(|q| q.label()).unwrap_or_default(),
            Some(req) = async { match approvals.as_mut() { Some(rx) => rx.recv().await, None => std::future::pending().await } } => {
                app.push_approval(req);
            }
            Some(v) = vui_rx.recv() => match v {
                voice::Ui::Notice(n) => app.notice(n),
                voice::Ui::Error(e) => app.error(e),
                voice::Ui::Dictated(t) => app.insert_dictation(&t),
                voice::Ui::Heard(t) => app.notice(format!("🎙 you: {t}")),
                voice::Ui::Spoke(t) => app.notice(format!("🔊 {t}")),
                voice::Ui::Delegate(task) => {
                    app.notice(format!("🎙 → agent: {task}"));
                    let _ = core.commands.send(Command::Submit(task));
                    if let Some(v) = voice.as_mut() { v.delegated(); }
                }
                voice::Ui::RealtimeReady => {}
                voice::Ui::RealtimeClosed => if let Some(v) = voice.as_mut() { v.closed(); },
            },
        }
        if let Some(a) = app.voice_action.take() {
            match voice.as_mut() {
                Some(v) => v.act(a),
                None if a != voice::Action::StopAudio => app.notice("voice is not available (no API key or audio disabled)"),
                None => {}
            }
        }
        if let Some(t) = app.turn_done.take() {
            if let Some(v) = voice.as_mut() {
                v.turn_finished(&t, &core.commands);
            }
        }
        app.voice_status = voice.as_ref().map(|v| v.status()).unwrap_or_default();
        if std::mem::take(&mut app.quota_refresh) {
            quota_kick.notify_one();
        }
        if app.exited || app.force_exit {
            break;
        }
        if app.quit && exiting_since.is_none() {
            // Let the core write the session digest; Ctrl+C while exiting skips it.
            let _ = core.commands.send(Command::Shutdown);
            exiting_since = Some(std::time::Instant::now());
            app.exiting = true;
        }
        if exiting_since.is_some_and(|t| t.elapsed() > Duration::from_secs(180)) {
            break;
        }
    }
    let _ = tokio::time::timeout(Duration::from_secs(3), &mut core.task).await;
    drop(guard);
    if let Some(m) = app.exit_message.take() {
        println!("{m}");
    }
    Ok(app.resume_request.take())
}
