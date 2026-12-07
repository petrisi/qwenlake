//! Paste detection where the terminal cannot report pastes.
//!
//! crossterm has no bracketed paste on Windows (console API input). Windows Terminal then sends
//! pasted (and dragged-in) text as key presses, all queued at once: a newline in it is an Enter
//! press that would send the message. A burst of text keys that arrive together is folded back
//! into one `Event::Paste`, so it gets the normal paste handling (newlines stay newlines; a
//! dragged image path becomes an attachment).

use crossterm::event::{Event, KeyCode, KeyEventKind, KeyModifiers};

/// The text a key press types inside a paste, or `None` if it is not a text key.
#[cfg_attr(not(windows), allow(dead_code))] // used by read_burst (Windows only) and the tests
fn paste_text(code: KeyCode, m: KeyModifiers) -> Option<char> {
    match code {
        KeyCode::Char(c) if crate::app::is_text_key(c, m) => Some(c),
        KeyCode::Enter if !m.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) => Some('\n'),
        KeyCode::Tab if m.is_empty() => Some('\t'),
        _ => None,
    }
}

/// Folds events that arrived together into one paste when they are two or more text key presses
/// (key releases ignored). A non-key event can only come last; it is kept after the paste.
/// Anything else is returned unchanged.
#[cfg_attr(not(windows), allow(dead_code))] // used by read_burst (Windows only) and the tests
pub fn fold(events: Vec<Event>) -> Vec<Event> {
    let mut text = String::new();
    let mut presses = 0;
    let mut tail = None;
    for (i, ev) in events.iter().enumerate() {
        match ev {
            Event::Key(k) if k.kind == KeyEventKind::Release => {}
            Event::Key(k) => match paste_text(k.code, k.modifiers) {
                Some(c) => {
                    text.push(c);
                    presses += 1;
                }
                None => return events,
            },
            _ if i + 1 == events.len() => tail = Some(ev.clone()),
            _ => return events,
        }
    }
    if presses < 2 {
        return events;
    }
    let mut out = vec![Event::Paste(text)];
    out.extend(tail);
    out
}

/// After a key press, collects the key events already queued behind it (a paste arrives as one
/// burst; typing is never this fast), then folds them. Stops at the first non-key event.
#[cfg(windows)]
pub async fn read_burst(first: Event, stream: &mut crossterm::event::EventStream) -> std::io::Result<Vec<Event>> {
    use futures::StreamExt;
    if !matches!(&first, Event::Key(k) if k.kind != KeyEventKind::Release) {
        return Ok(vec![first]);
    }
    let mut events = vec![first];
    // Not a zero timeout: crossterm's poll(0) can miss queued input (crossterm-rs/crossterm#1183).
    while let Ok(next) = tokio::time::timeout(std::time::Duration::from_millis(3), stream.next()).await {
        match next {
            Some(Ok(ev)) => {
                let key = matches!(ev, Event::Key(_));
                events.push(ev);
                if !key {
                    break;
                }
            }
            Some(Err(e)) => return Err(e),
            None => break,
        }
    }
    Ok(fold(events))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::{KeyEvent, MouseEvent, MouseEventKind};

    fn press(code: KeyCode, m: KeyModifiers) -> Event {
        Event::Key(KeyEvent::new_with_kind(code, m, KeyEventKind::Press))
    }
    fn release(code: KeyCode) -> Event {
        Event::Key(KeyEvent::new_with_kind(code, KeyModifiers::NONE, KeyEventKind::Release))
    }
    fn ch(c: char) -> Event {
        press(KeyCode::Char(c), if c.is_ascii_uppercase() { KeyModifiers::SHIFT } else { KeyModifiers::NONE })
    }

    #[test]
    fn pasted_lines_become_one_paste() {
        let altgr = KeyModifiers::CONTROL | KeyModifiers::ALT;
        let evs = vec![
            ch('a'),
            release(KeyCode::Char('a')),
            press(KeyCode::Enter, KeyModifiers::NONE),
            release(KeyCode::Enter),
            press(KeyCode::Char('\\'), altgr),
            ch('B'),
            press(KeyCode::Tab, KeyModifiers::NONE),
            press(KeyCode::Char('@'), altgr),
        ];
        assert_eq!(fold(evs), vec![Event::Paste("a\n\\B\t@".into())]);
    }

    #[test]
    fn single_keys_and_shortcuts_are_left_alone() {
        let one = vec![press(KeyCode::Enter, KeyModifiers::NONE), release(KeyCode::Enter)];
        assert_eq!(fold(one.clone()), one);
        let with_shortcut = vec![ch('a'), press(KeyCode::Char('c'), KeyModifiers::CONTROL)];
        assert_eq!(fold(with_shortcut.clone()), with_shortcut);
        let with_arrow = vec![ch('a'), press(KeyCode::Up, KeyModifiers::NONE)];
        assert_eq!(fold(with_arrow.clone()), with_arrow);
    }

    #[test]
    fn trailing_mouse_event_is_kept() {
        let click = Event::Mouse(MouseEvent { kind: MouseEventKind::ScrollUp, column: 1, row: 1, modifiers: KeyModifiers::NONE });
        assert_eq!(fold(vec![ch('x'), ch('y'), click.clone()]), vec![Event::Paste("xy".into()), click]);
    }
}
