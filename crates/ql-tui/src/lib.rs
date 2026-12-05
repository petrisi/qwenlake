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
    let mut app = app::App::new(core.commands.clone(), model, provider);
    if !kbd {
        app.notice(
            "This terminal does not report Shift+Enter separately from Enter. For a newline use Alt+Enter, Ctrl+J, \
             or end the line with \\ and press Enter.",
        );
    }
    let mut term_events = EventStream::new();
    let mut tick = tokio::time::interval(Duration::from_millis(90));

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
        if app.quit {
            break;
        }
    }
    let _ = core.commands.send(Command::Shutdown);
    let _ = tokio::time::timeout(Duration::from_secs(2), &mut core.task).await;
    drop(guard);
    Ok(())
}
