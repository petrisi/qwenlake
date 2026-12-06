//! Terminal event probe: enters the same modes as the qwenlake UI (raw, alternate screen, mouse,
//! bracketed paste, keyboard enhancement when supported) and logs every event crossterm delivers,
//! plus the detected graphics protocol. Use it to check keys, mouse and paste in a new terminal:
//!
//!   cargo run -p ql-tui --example events [-- <log file>]      (F10 quits)
//!
//! The log (default `qwenlake-events.log` in the temp folder) gets one line per event. It records
//! everything typed or pasted in full, so don't paste secrets while it runs, and delete the log after.
use crossterm::event::{
    DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture, Event, KeyCode, KeyEventKind,
    KeyboardEnhancementFlags, MouseEventKind, PopKeyboardEnhancementFlags, PushKeyboardEnhancementFlags,
};
use crossterm::execute;
use crossterm::terminal::{EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode};
use std::io::{Write, stdout};

fn main() -> std::io::Result<()> {
    let log_path = std::env::args().nth(1).map(Into::into).unwrap_or_else(|| std::env::temp_dir().join("qwenlake-events.log"));
    let mut log = std::fs::File::create(&log_path)?;
    let mut out = stdout();

    enable_raw_mode()?;
    execute!(out, EnterAlternateScreen, EnableMouseCapture, EnableBracketedPaste)?;
    let kbd = crossterm::terminal::supports_keyboard_enhancement();
    if matches!(kbd, Ok(true)) {
        execute!(out, PushKeyboardEnhancementFlags(KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES))?;
    }
    let picker = ratatui_image::picker::Picker::from_query_stdio();
    let graphics = match &picker {
        Ok(p) => format!("{:?}, font size {:?}", p.protocol_type(), p.font_size()),
        Err(e) => format!("query failed ({e}); qwenlake falls back to half-blocks"),
    };
    let env: Vec<String> = ["WT_SESSION", "WT_PROFILE_ID", "TERM_PROGRAM", "TERM", "COLORTERM"]
        .iter()
        .map(|k| format!("{k}={}", std::env::var(k).map(|v| if *k == "WT_SESSION" { "set".into() } else { v }).unwrap_or_else(|_| "-".into())))
        .collect();
    let header = [
        format!("os: {} {}", std::env::consts::OS, std::env::consts::ARCH),
        format!("env: {}", env.join(" ")),
        format!("size: {:?}", crossterm::terminal::size()),
        format!("keyboard enhancement: {kbd:?}"),
        format!("graphics: {graphics}"),
    ];
    for h in &header {
        writeln!(log, "# {h}")?;
    }
    let draw_header = |out: &mut std::io::Stdout| -> std::io::Result<()> {
        execute!(out, crossterm::terminal::Clear(crossterm::terminal::ClearType::All), crossterm::cursor::MoveTo(0, 0))?;
        for h in &header {
            write!(out, "{h}\r\n")?;
        }
        write!(out, "log: {}\r\nPress keys, click, scroll, paste. F10 quits.\r\n\r\n", log_path.display())?;
        out.flush()
    };
    draw_header(&mut out)?;

    let mut shown = 0u16;
    loop {
        let ev = crossterm::event::read()?;
        let line = match &ev {
            // Mouse moves are noisy; log them but keep the screen for the rest.
            Event::Mouse(m) if m.kind == MouseEventKind::Moved => {
                writeln!(log, "{ev:?}")?;
                continue;
            }
            Event::Paste(s) => format!("Paste({} chars, {} lines): {s:?}", s.chars().count(), s.lines().count()),
            _ => format!("{ev:?}"),
        };
        writeln!(log, "{line}")?;
        log.flush()?;
        if shown > crossterm::terminal::size().map(|s| s.1).unwrap_or(24).saturating_sub(10) {
            draw_header(&mut out)?;
            shown = 0;
        }
        write!(out, "{}\r\n", line.chars().take(200).collect::<String>())?;
        out.flush()?;
        shown += 1;
        if let Event::Key(k) = ev
            && k.code == KeyCode::F(10)
            && k.kind == KeyEventKind::Press
        {
            break;
        }
    }

    if matches!(kbd, Ok(true)) {
        let _ = execute!(out, PopKeyboardEnhancementFlags);
    }
    let _ = execute!(out, DisableBracketedPaste, DisableMouseCapture, LeaveAlternateScreen);
    let _ = disable_raw_mode();
    println!("event log: {}", log_path.display());
    Ok(())
}
