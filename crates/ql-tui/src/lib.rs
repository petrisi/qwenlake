//! qwenlake terminal UI.

mod app;
mod editor;
mod markdown;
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
pub async fn run(mut core: CoreHandle, model: String, provider: String) -> anyhow::Result<()> {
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
    if !kbd {
        app.notice(
            "This terminal does not report Shift+Enter separately from Enter. For a newline use Alt+Enter, Ctrl+J, \
             or end the line with \\ and press Enter.",
        );
    }
    let mut term_events = EventStream::new();
    let mut tick = tokio::time::interval(Duration::from_millis(90));
    let mut exiting_since: Option<std::time::Instant> = None;

    loop {
        terminal.draw(|f| app.draw(f))?;
        tokio::select! {
            ev = term_events.next() => match ev {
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
        }
        if app.exited {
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
    Ok(())
}
