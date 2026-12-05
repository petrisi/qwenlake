//! Markdown → styled, wrapped terminal lines (pulldown-cmark).

use pulldown_cmark::{CodeBlockKind, Event, HeadingLevel, Options, Parser, Tag, TagEnd};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

pub struct Theme {
    pub accent: Color,
    pub code: Color,
    pub dim: Color,
}

struct ListState {
    next: Option<u64>,
}

pub fn render(md: &str, width: usize, th: &Theme) -> Vec<Line<'static>> {
    let width = width.max(8);
    let mut out: Vec<Line<'static>> = vec![];
    let mut spans: Vec<(String, Style)> = vec![];
    let mut styles: Vec<Style> = vec![Style::default()];
    let mut lists: Vec<ListState> = vec![];
    let mut item_prefix: Option<String> = None;
    let mut quote = 0usize;
    let mut code: Option<String> = None; // Some(lang) while inside a fenced block
    let mut code_buf = String::new();
    let mut link_url: Option<String> = None;
    let mut table: Option<Vec<Vec<String>>> = None;
    let mut cell = String::new();

    let cur = |styles: &Vec<Style>| *styles.last().unwrap();
    let indent = |lists: &Vec<ListState>, quote: usize| -> String { "▎ ".repeat(quote) + &"  ".repeat(lists.len().saturating_sub(1)) };

    let flush = |out: &mut Vec<Line<'static>>, spans: &mut Vec<(String, Style)>, first: String, cont: String, quote: usize| {
        if spans.is_empty() {
            return;
        }
        let qs = Style::default().fg(Color::DarkGray);
        let lines = wrap_spans(std::mem::take(spans), width, &first, &cont);
        for (i, mut l) in lines.into_iter().enumerate() {
            let p = if i == 0 { first.clone() } else { cont.clone() };
            l.insert(0, Span::styled(p, if quote > 0 { qs } else { Style::default() }));
            out.push(Line::from(l));
        }
    };

    let opts = Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS;
    for ev in Parser::new_ext(md, opts) {
        if let Some(t) = table.as_mut() {
            match ev {
                Event::Start(Tag::TableRow) | Event::Start(Tag::TableHead) => t.push(vec![]),
                Event::End(TagEnd::TableCell) => {
                    if let Some(r) = t.last_mut() {
                        r.push(std::mem::take(&mut cell));
                    }
                }
                Event::Text(s) | Event::Code(s) => cell.push_str(&s),
                Event::End(TagEnd::Table) => {
                    let rows = table.take().unwrap();
                    out.extend(render_table(&rows, width, th));
                    out.push(Line::raw(""));
                }
                _ => {}
            }
            continue;
        }
        match ev {
            Event::Start(Tag::Heading { level, .. }) => {
                let mut st = Style::default().fg(th.accent).add_modifier(Modifier::BOLD);
                if level == HeadingLevel::H1 {
                    st = st.add_modifier(Modifier::UNDERLINED);
                }
                styles.push(st);
            }
            Event::End(TagEnd::Heading(_)) => {
                styles.pop();
                flush(&mut out, &mut spans, String::new(), String::new(), 0);
                out.push(Line::raw(""));
            }
            Event::Start(Tag::Paragraph) => {}
            Event::End(TagEnd::Paragraph) => {
                let base = indent(&lists, quote);
                let (first, cont) = match item_prefix.take() {
                    Some(p) => {
                        let w = UnicodeWidthStr::width(p.as_str());
                        (format!("{base}{p}"), format!("{base}{}", " ".repeat(w)))
                    }
                    None if !lists.is_empty() => (format!("{base}  "), format!("{base}  ")),
                    None => (base.clone(), base),
                };
                flush(&mut out, &mut spans, first, cont, quote);
                if lists.is_empty() {
                    out.push(Line::raw(""));
                }
            }
            Event::Start(Tag::BlockQuote(_)) => {
                quote += 1;
                styles.push(cur(&styles).fg(th.dim).add_modifier(Modifier::ITALIC));
            }
            Event::End(TagEnd::BlockQuote(_)) => {
                quote -= 1;
                styles.pop();
            }
            Event::Start(Tag::List(start)) => {
                if !spans.is_empty() {
                    // tight list item text before a nested list
                    let base = indent(&lists, quote);
                    let p = item_prefix.take().unwrap_or_default();
                    let w = UnicodeWidthStr::width(p.as_str());
                    flush(&mut out, &mut spans, format!("{base}{p}"), format!("{base}{}", " ".repeat(w)), quote);
                }
                lists.push(ListState { next: start });
            }
            Event::End(TagEnd::List(_)) => {
                lists.pop();
                if lists.is_empty() {
                    out.push(Line::raw(""));
                }
            }
            Event::Start(Tag::Item) => {
                let l = lists.last_mut();
                item_prefix = Some(match l {
                    Some(ListState { next: Some(n) }) => {
                        let p = format!("{n}. ");
                        *n += 1;
                        p
                    }
                    _ => "• ".into(),
                });
            }
            Event::End(TagEnd::Item) => {
                if !spans.is_empty() {
                    let base = indent(&lists, quote);
                    let p = item_prefix.take().unwrap_or_else(|| "  ".into());
                    let w = UnicodeWidthStr::width(p.as_str());
                    flush(&mut out, &mut spans, format!("{base}{p}"), format!("{base}{}", " ".repeat(w)), quote);
                }
                item_prefix = None;
            }
            Event::TaskListMarker(done) => spans.push((if done { "☑ " } else { "☐ " }.into(), cur(&styles))),
            Event::Start(Tag::CodeBlock(kind)) => {
                code = Some(match kind {
                    CodeBlockKind::Fenced(l) => l.to_string(),
                    CodeBlockKind::Indented => String::new(),
                });
                code_buf.clear();
            }
            Event::End(TagEnd::CodeBlock) => {
                let lang = code.take().unwrap_or_default();
                let base = indent(&lists, quote);
                let dim = Style::default().fg(th.dim);
                out.push(Line::from(vec![Span::raw(base.clone()), Span::styled(format!("╭─ {lang}"), dim)]));
                for l in code_buf.trim_end_matches('\n').split('\n') {
                    for chunk in hard_wrap(&l.replace('\t', "    "), width.saturating_sub(2 + base.len()).max(4)) {
                        out.push(Line::from(vec![Span::raw(base.clone()), Span::styled("│ ", dim), Span::styled(chunk, Style::default().fg(th.code))]));
                    }
                }
                out.push(Line::from(vec![Span::raw(base), Span::styled("╰─", dim)]));
                if lists.is_empty() {
                    out.push(Line::raw(""));
                }
            }
            Event::Start(Tag::Emphasis) => styles.push(cur(&styles).add_modifier(Modifier::ITALIC)),
            Event::Start(Tag::Strong) => styles.push(cur(&styles).add_modifier(Modifier::BOLD)),
            Event::Start(Tag::Strikethrough) => styles.push(cur(&styles).add_modifier(Modifier::CROSSED_OUT)),
            Event::Start(Tag::Link { dest_url, .. }) => {
                link_url = Some(dest_url.to_string());
                styles.push(cur(&styles).fg(th.accent).add_modifier(Modifier::UNDERLINED));
            }
            Event::End(TagEnd::Link) => {
                styles.pop();
                if let Some(u) = link_url.take() {
                    let shown = spans.last().map(|s| s.0.trim() == u).unwrap_or(false);
                    if !shown && !u.is_empty() {
                        spans.push((format!(" ({u})"), Style::default().fg(th.dim)));
                    }
                }
            }
            Event::End(TagEnd::Emphasis) | Event::End(TagEnd::Strong) | Event::End(TagEnd::Strikethrough) => {
                styles.pop();
            }
            Event::Start(Tag::Table(_)) => table = Some(vec![]),
            Event::Text(t) => {
                if code.is_some() {
                    code_buf.push_str(&t);
                } else {
                    spans.push((t.to_string(), cur(&styles)));
                }
            }
            Event::Code(t) => spans.push((t.to_string(), Style::default().fg(th.code))),
            Event::SoftBreak => spans.push((" ".into(), cur(&styles))),
            Event::HardBreak => {
                let base = indent(&lists, quote);
                flush(&mut out, &mut spans, base.clone(), base, quote);
            }
            Event::Rule => {
                out.push(Line::styled("─".repeat(width.min(60)), Style::default().fg(th.dim)));
                out.push(Line::raw(""));
            }
            Event::Html(h) | Event::InlineHtml(h) => spans.push((h.to_string(), Style::default().fg(th.dim))),
            _ => {}
        }
    }
    // Streaming: unterminated content (e.g. partial paragraph) still gets shown.
    if let Some(lang) = code.take() {
        let dim = Style::default().fg(th.dim);
        out.push(Line::styled(format!("╭─ {lang}"), dim));
        for l in code_buf.split('\n') {
            out.push(Line::from(vec![Span::styled("│ ", dim), Span::styled(l.to_string(), Style::default().fg(th.code))]));
        }
    }
    let base = indent(&lists, quote);
    flush(&mut out, &mut spans, base.clone(), base, quote);
    while out.last().is_some_and(|l| l.width() == 0) {
        out.pop();
    }
    out
}

fn render_table(rows: &[Vec<String>], width: usize, th: &Theme) -> Vec<Line<'static>> {
    let cols = rows.iter().map(|r| r.len()).max().unwrap_or(0);
    if cols == 0 {
        return vec![];
    }
    let mut w: Vec<usize> = vec![0; cols];
    for r in rows {
        for (i, c) in r.iter().enumerate() {
            w[i] = w[i].max(UnicodeWidthStr::width(c.as_str()));
        }
    }
    // Shrink widest columns until the table fits.
    let budget = width.saturating_sub(3 * cols + 1);
    while w.iter().sum::<usize>() > budget {
        let (i, m) = w.iter().enumerate().max_by_key(|(_, v)| **v).map(|(i, v)| (i, *v)).unwrap();
        if m <= 4 {
            break;
        }
        w[i] = m - 1;
    }
    let dim = Style::default().fg(th.dim);
    let mut out = vec![];
    for (ri, r) in rows.iter().enumerate() {
        let mut spans = vec![Span::styled("│ ", dim)];
        for (i, cw) in w.iter().enumerate() {
            let text = r.get(i).map(String::as_str).unwrap_or("");
            let mut t: String = String::new();
            let mut tw = 0;
            for ch in text.chars() {
                let c = ch.width().unwrap_or(0);
                if tw + c > *cw {
                    break;
                }
                t.push(ch);
                tw += c;
            }
            let st = if ri == 0 { Style::default().add_modifier(Modifier::BOLD) } else { Style::default() };
            spans.push(Span::styled(format!("{t}{}", " ".repeat(cw - tw)), st));
            spans.push(Span::styled(" │ ", dim));
        }
        out.push(Line::from(spans));
        if ri == 0 {
            let sep: String = w.iter().map(|cw| "─".repeat(cw + 2)).collect::<Vec<_>>().join("┼");
            out.push(Line::styled(format!("├{sep}┤"), dim));
        }
    }
    out
}

fn hard_wrap(s: &str, width: usize) -> Vec<String> {
    let mut out = vec![];
    let mut cur = String::new();
    let mut w = 0;
    for ch in s.chars() {
        let c = ch.width().unwrap_or(0);
        if w + c > width {
            out.push(std::mem::take(&mut cur));
            w = 0;
        }
        cur.push(ch);
        w += c;
    }
    out.push(cur);
    out
}

/// Greedy word wrap over styled spans. Prefix widths are reserved on every line.
fn wrap_spans(spans: Vec<(String, Style)>, width: usize, first: &str, cont: &str) -> Vec<Vec<Span<'static>>> {
    let mut lines: Vec<Vec<Span<'static>>> = vec![vec![]];
    let mut w = 0usize;
    let avail = |n: usize| width.saturating_sub(UnicodeWidthStr::width(if n == 0 { first } else { cont })).max(4);
    for (text, st) in spans {
        for piece in text.split_inclusive(' ') {
            let pw = UnicodeWidthStr::width(piece.trim_end());
            let full = UnicodeWidthStr::width(piece);
            let max = avail(lines.len() - 1);
            if w > 0 && w + pw > max {
                if let Some(last) = lines.last_mut().and_then(|l| l.last_mut()) {
                    let t = last.content.trim_end().to_string();
                    last.content = t.into();
                }
                lines.push(vec![]);
                w = 0;
            }
            if w == 0 && piece.trim().is_empty() {
                continue;
            }
            if pw > avail(lines.len() - 1) {
                for chunk in hard_wrap(piece, avail(lines.len() - 1)) {
                    if w > 0 {
                        lines.push(vec![]);
                    }
                    w = UnicodeWidthStr::width(chunk.as_str());
                    lines.last_mut().unwrap().push(Span::styled(chunk, st));
                }
                continue;
            }
            lines.last_mut().unwrap().push(Span::styled(piece.to_string(), st));
            w += full;
        }
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plain(lines: &[Line]) -> Vec<String> {
        lines.iter().map(|l| l.spans.iter().map(|s| s.content.as_ref()).collect::<String>()).collect()
    }

    fn th() -> Theme {
        Theme { accent: Color::Blue, code: Color::Yellow, dim: Color::Gray }
    }

    #[test]
    fn renders_common_blocks() {
        let md = "# Title\n\nSome **bold** and `code` text.\n\n- one\n- two\n  1. nested\n\n```rust\nfn main() {}\n```\n\n| a | b |\n|---|---|\n| 1 | 2 |\n";
        let s = plain(&render(md, 40, &th()));
        assert_eq!(s[0], "Title");
        assert!(s.contains(&"Some bold and code text.".to_string()));
        assert!(s.contains(&"• one".to_string()));
        assert!(s.iter().any(|l| l.contains("1. nested")));
        assert!(s.iter().any(|l| l.contains("╭─ rust")));
        assert!(s.iter().any(|l| l.contains("│ fn main() {}")));
        assert!(s.iter().any(|l| l.starts_with("│ a")));
    }

    #[test]
    fn wraps_with_list_indent() {
        let s = plain(&render("- alpha beta gamma delta", 14, &th()));
        assert_eq!(s, vec!["• alpha beta", "  gamma delta"]);
    }

    #[test]
    fn streaming_partial_code_block() {
        let s = plain(&render("text\n\n```sh\nls -la", 40, &th()));
        assert!(s.iter().any(|l| l.contains("ls -la")));
    }
}
