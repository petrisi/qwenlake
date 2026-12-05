//! Application state, input handling and rendering.

use crate::editor::Editor;
use crate::wrap::wrap;
use crossterm::event::{Event as TermEvent, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEventKind};
use ql_core::log::UserSource;
use ql_core::{AgentState, Command, Event};
use ql_provider::{Usage, models};
use ratatui::Frame;
use ratatui::layout::{Constraint, Direction, Layout, Position, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Clear, Paragraph};
use std::collections::HashMap;
use std::time::Instant;
use tokio::sync::mpsc::UnboundedSender;

const SPINNER: &[&str] = &["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];
const ACCENT: Color = Color::Rgb(97, 175, 239);
const DIM: Color = Color::Rgb(120, 124, 134);
const REASON: Color = Color::Rgb(150, 140, 180);
const CODE: Color = Color::Rgb(229, 192, 123);
const OK: Color = Color::Rgb(152, 195, 121);
const ERR: Color = Color::Rgb(224, 108, 117);
const WARN: Color = Color::Rgb(209, 154, 102);

enum Item {
    User { text: String, queued: bool },
    Reasoning(String),
    Assistant(String),
    Tool(String),
    Notice(String),
    Error(String),
}

struct ToolView {
    name: String,
    arguments: String,
    output: String,
    diff: Option<String>,
    status: ToolStatus,
}

#[derive(PartialEq)]
enum ToolStatus {
    Running,
    Ok,
    Failed,
}

#[derive(Default, Clone, Copy)]
struct Rects {
    conv: Rect,
    side: Option<Rect>,
    side_close: Option<Rect>,
    input: Rect,
}

pub struct App {
    cmd: UnboundedSender<Command>,
    items: Vec<Item>,
    tools: HashMap<String, ToolView>,
    tool_order: Vec<String>,
    editor: Editor,
    queue: Vec<String>,
    queue_paused: bool,
    state: AgentState,
    model: String,
    provider: String,
    session: String,
    usage_last: Usage,
    usage_total: Usage,
    show_reasoning: bool,
    side_visible: bool,
    /// The user closed the side pane; don't auto-open it again until they reopen it.
    side_user_closed: bool,
    side_tool: Option<String>,
    side_scroll: usize,
    conv_scroll: usize,
    line_owner: Vec<Option<String>>,
    conv_top: usize,
    rects: Rects,
    tick: usize,
    quit_armed: Option<Instant>,
    pub quit: bool,
}

impl App {
    pub fn new(cmd: UnboundedSender<Command>, model: String, provider: String) -> Self {
        Self {
            cmd,
            items: vec![Item::Notice(
                "Welcome to qwenlake (prototype P2). Enter sends · Alt+Enter, Ctrl+J or \\+Enter newline · Esc cancels · \
                 type while the agent works to queue messages · F2 side pane · Ctrl+R reasoning · /help"
                    .into(),
            )],
            tools: HashMap::new(),
            tool_order: vec![],
            editor: Editor::new(),
            queue: vec![],
            queue_paused: false,
            state: AgentState::Idle,
            model,
            provider,
            session: String::new(),
            usage_last: Usage::default(),
            usage_total: Usage::default(),
            show_reasoning: true,
            side_visible: false,
            side_user_closed: false,
            side_tool: None,
            side_scroll: 0,
            conv_scroll: 0,
            line_owner: vec![],
            conv_top: 0,
            rects: Rects::default(),
            tick: 0,
            quit_armed: None,
            quit: false,
        }
    }

    pub fn notice(&mut self, text: impl Into<String>) {
        self.items.push(Item::Notice(text.into()));
    }

    pub fn on_tick(&mut self) {
        self.tick = self.tick.wrapping_add(1);
        if let Some(t) = self.quit_armed {
            if t.elapsed().as_secs() >= 2 {
                self.quit_armed = None;
            }
        }
    }

    fn busy(&self) -> bool {
        self.state != AgentState::Idle
    }

    fn send(&self, c: Command) {
        let _ = self.cmd.send(c);
    }

    // ---------------------------------------------------------------- core events

    pub fn on_core(&mut self, ev: Event) {
        match ev {
            Event::History(entries) => self.load_history(entries),
            Event::SessionStarted { id, path, model } => {
                self.session = id;
                self.model = model;
                if let Some(p) = path {
                    self.items.push(Item::Notice(format!("session log: {}", p.display())));
                }
            }
            Event::State(s) => self.state = s,
            Event::UserMessage { text, source } => {
                self.items.push(Item::User { text, queued: source == UserSource::Queued });
                self.conv_scroll = 0;
            }
            Event::ReasoningDelta(d) => match self.items.last_mut() {
                Some(Item::Reasoning(r)) => r.push_str(&d),
                _ => self.items.push(Item::Reasoning(d)),
            },
            Event::TextDelta(d) => match self.items.last_mut() {
                Some(Item::Assistant(t)) => t.push_str(&d),
                _ => self.items.push(Item::Assistant(d)),
            },
            Event::AssistantDone { interrupted } => {
                if interrupted {
                    self.items.push(Item::Notice("⏹ interrupted".into()));
                }
            }
            Event::ToolStarted { call_id, name, arguments } => {
                self.tools.insert(call_id.clone(), ToolView { name, arguments, output: String::new(), diff: None, status: ToolStatus::Running });
                self.tool_order.push(call_id.clone());
                self.items.push(Item::Tool(call_id.clone()));
                if self.side_visible {
                    self.side_tool = Some(call_id);
                    self.side_scroll = 0;
                }
            }
            Event::ToolOutput { call_id, chunk } => {
                if let Some(t) = self.tools.get_mut(&call_id) {
                    t.output.push_str(&chunk);
                }
            }
            Event::ToolFinished { call_id, is_error, output, diff } => {
                let has_diff = diff.is_some();
                if let Some(t) = self.tools.get_mut(&call_id) {
                    t.status = if is_error { ToolStatus::Failed } else { ToolStatus::Ok };
                    t.output = output;
                    t.diff = diff;
                }
                if has_diff && !self.side_user_closed {
                    self.side_visible = true;
                    self.side_tool = Some(call_id);
                    self.side_scroll = usize::MAX; // start at the top of the diff
                }
            }
            Event::QueueChanged { items, paused } => {
                self.queue = items;
                self.queue_paused = paused;
            }
            Event::QueuePopped(t) => {
                if self.editor.is_empty() {
                    self.editor.set_text(&t);
                } else {
                    let cur = self.editor.text();
                    self.editor.set_text(&format!("{t}\n{cur}"));
                }
            }
            Event::Usage { last, total } => {
                self.usage_last = last;
                self.usage_total = total;
            }
            Event::ModelChanged(m) => {
                self.items.push(Item::Notice(format!("model → {m}")));
                self.model = m;
            }
            Event::Notice(n) => {
                if n != "interrupted" {
                    self.items.push(Item::Notice(n))
                }
            }
            Event::Error(e) => self.items.push(Item::Error(e)),
        }
    }

    fn load_history(&mut self, entries: Vec<ql_core::log::Entry>) {
        use ql_core::log::Entry;
        let mut n = 0;
        for e in entries {
            match e {
                Entry::User { text, source, .. } => {
                    n += 1;
                    self.items.push(Item::User { text, queued: source == UserSource::Queued });
                }
                Entry::Assistant { reasoning, text, tool_calls, interrupted, .. } => {
                    if let Some(r) = reasoning {
                        self.items.push(Item::Reasoning(r));
                    }
                    if !text.is_empty() {
                        self.items.push(Item::Assistant(text));
                    }
                    for c in tool_calls {
                        self.tools.insert(
                            c.id.clone(),
                            ToolView { name: c.name, arguments: c.arguments, output: String::new(), diff: None, status: ToolStatus::Failed },
                        );
                        self.tool_order.push(c.id.clone());
                        self.items.push(Item::Tool(c.id));
                    }
                    if interrupted {
                        self.items.push(Item::Notice("⏹ interrupted".into()));
                    }
                }
                Entry::ToolResult { call_id, output, is_error, diff, .. } => {
                    if let Some(t) = self.tools.get_mut(&call_id) {
                        t.output = output;
                        t.diff = diff;
                        t.status = if is_error { ToolStatus::Failed } else { ToolStatus::Ok };
                    }
                }
                Entry::Note { text } => self.items.push(Item::Notice(text)),
                _ => {}
            }
        }
        self.items.push(Item::Notice(format!("── resumed session ({n} earlier messages) ──")));
    }

    // ---------------------------------------------------------------- terminal events

    pub fn on_term(&mut self, ev: TermEvent) {
        match ev {
            TermEvent::Key(k) if k.kind != KeyEventKind::Release => self.on_key(k),
            TermEvent::Paste(s) => self.editor.insert_str(&s),
            TermEvent::Mouse(m) => {
                let p = Position::new(m.column, m.row);
                let in_side = self.rects.side.is_some_and(|r| r.contains(p));
                match m.kind {
                    MouseEventKind::ScrollUp => {
                        if in_side {
                            self.side_scroll += 3
                        } else {
                            self.conv_scroll += 3
                        }
                    }
                    MouseEventKind::ScrollDown => {
                        if in_side {
                            self.side_scroll = self.side_scroll.saturating_sub(3)
                        } else {
                            self.conv_scroll = self.conv_scroll.saturating_sub(3)
                        }
                    }
                    MouseEventKind::Down(MouseButton::Left) => {
                        if self.rects.side_close.is_some_and(|r| r.contains(p)) {
                            self.side_visible = false;
                            self.side_user_closed = true;
                        } else if self.rects.conv.contains(p) {
                            let line = self.conv_top + (m.row.saturating_sub(self.rects.conv.y)) as usize;
                            if let Some(Some(id)) = self.line_owner.get(line) {
                                self.side_tool = Some(id.clone());
                                self.side_visible = true;
                                self.side_scroll = 0;
                            }
                        }
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }

    fn on_key(&mut self, k: KeyEvent) {
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        let alt = k.modifiers.contains(KeyModifiers::ALT);
        let shift = k.modifiers.contains(KeyModifiers::SHIFT);
        if !matches!(k.code, KeyCode::Char('c') if ctrl) {
            self.quit_armed = None;
        }
        match k.code {
            KeyCode::Char('c') if ctrl => {
                if !self.editor.is_empty() {
                    self.editor.clear();
                } else if self.busy() {
                    self.send(Command::Cancel);
                } else if self.quit_armed.is_some() {
                    self.quit = true;
                } else {
                    self.quit_armed = Some(Instant::now());
                }
            }
            KeyCode::Char('d') if ctrl && self.editor.is_empty() => self.quit = true,
            KeyCode::Char('r') if ctrl => self.show_reasoning = !self.show_reasoning,
            KeyCode::Char('j') if ctrl => self.editor.newline(),
            KeyCode::Char('u') if ctrl => self.editor.kill_to_start(),
            KeyCode::Char('w') if ctrl => self.editor.delete_word_back(),
            KeyCode::Char('a') if ctrl => self.editor.home(),
            KeyCode::Char('e') if ctrl => self.editor.end(),
            KeyCode::Char('l') if ctrl => self.conv_scroll = 0,
            KeyCode::F(2) => {
                self.side_visible = !self.side_visible;
                self.side_user_closed = !self.side_visible;
                if self.side_visible && self.side_tool.is_none() {
                    self.side_tool = self.tool_order.last().cloned();
                }
            }
            KeyCode::Esc => {
                if self.busy() {
                    self.send(Command::Cancel);
                }
            }
            KeyCode::Enter if shift || alt => self.editor.newline(),
            KeyCode::Enter if self.editor.char_before_cursor() == Some('\\') => {
                self.editor.backspace();
                self.editor.newline();
            }
            KeyCode::Enter => self.submit(),
            KeyCode::Backspace if ctrl || alt => self.editor.delete_word_back(),
            KeyCode::Backspace => self.editor.backspace(),
            KeyCode::Delete => self.editor.delete(),
            KeyCode::Left if ctrl || alt => self.editor.word_left(),
            KeyCode::Right if ctrl || alt => self.editor.word_right(),
            KeyCode::Left if self.side_visible && shift => self.cycle_side(-1),
            KeyCode::Right if self.side_visible && shift => self.cycle_side(1),
            KeyCode::Left => self.editor.left(),
            KeyCode::Right => self.editor.right(),
            KeyCode::Home => self.editor.home(),
            KeyCode::End => self.editor.end(),
            KeyCode::Up => {
                if self.editor.is_empty() && !self.queue.is_empty() {
                    self.send(Command::PopQueued);
                } else if self.editor.on_first_row() {
                    self.editor.history_prev();
                } else {
                    self.editor.up();
                }
            }
            KeyCode::Down => {
                if self.editor.on_last_row() {
                    self.editor.history_next();
                } else {
                    self.editor.down();
                }
            }
            KeyCode::PageUp => self.conv_scroll += (self.rects.conv.height as usize).max(2) - 1,
            KeyCode::PageDown => self.conv_scroll = self.conv_scroll.saturating_sub((self.rects.conv.height as usize).max(2) - 1),
            KeyCode::Char(c) if !ctrl => self.editor.insert_char(c),
            _ => {}
        }
    }

    fn cycle_side(&mut self, d: isize) {
        if self.tool_order.is_empty() {
            return;
        }
        let cur = self.side_tool.as_ref().and_then(|t| self.tool_order.iter().position(|x| x == t)).unwrap_or(0) as isize;
        let n = self.tool_order.len() as isize;
        self.side_tool = Some(self.tool_order[((cur + d).rem_euclid(n)) as usize].clone());
        self.side_scroll = 0;
    }

    fn submit(&mut self) {
        let text = self.editor.text();
        let trimmed = text.trim();
        if trimmed.is_empty() {
            if self.queue_paused {
                self.send(Command::ResumeQueue);
            }
            return;
        }
        if let Some(cmd) = trimmed.strip_prefix('/') {
            self.editor.take();
            self.slash(cmd);
            return;
        }
        let t = self.editor.take();
        self.send(Command::Submit(t));
        self.conv_scroll = 0;
    }

    fn slash(&mut self, cmd: &str) {
        let mut parts = cmd.split_whitespace();
        match parts.next().unwrap_or("") {
            "quit" | "exit" | "q" => self.quit = true,
            "model" => match parts.next() {
                Some(m) => self.send(Command::SetModel(m.to_string())),
                None => {
                    let list = models::registry().models.iter().map(|m| m.id.as_str()).collect::<Vec<_>>().join(", ");
                    self.items.push(Item::Notice(format!("current model: {} · available: {list}", self.model)));
                }
            },
            "clear" => self.items.clear(),
            "help" => self.items.push(Item::Notice(
                "Keys: Enter send · Shift/Alt+Enter, Ctrl+J newline · Esc cancel · ↑ on empty input pulls the last queued \
                 message back · Enter on empty input resumes a paused queue · PgUp/PgDn or wheel scroll · F2 side pane · \
                 Shift+←/→ switch tool in side pane · click a tool line to inspect it · Ctrl+R toggle reasoning · \
                 Ctrl+C clear/cancel/quit (twice). Commands: /model [id] · /clear · /quit"
                    .into(),
            )),
            other => self.items.push(Item::Error(format!("unknown command /{other} (try /help)"))),
        }
    }

    // ---------------------------------------------------------------- rendering

    pub fn draw(&mut self, f: &mut Frame) {
        let area = f.area();
        let input_w = area.width.saturating_sub(4) as usize;
        let (ed_lines, cursor) = self.editor.layout(input_w.max(1));
        let queue_h = if self.queue.is_empty() { 0 } else { 1 };
        let input_h = (ed_lines.len().clamp(1, 8) + 2) as u16;

        let rows = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Min(3), Constraint::Length(queue_h), Constraint::Length(input_h), Constraint::Length(1)])
            .split(area);

        let (conv_area, side_area) = if self.side_visible && rows[0].width >= 60 {
            let cols = Layout::default()
                .direction(Direction::Horizontal)
                .constraints([Constraint::Percentage(58), Constraint::Percentage(42)])
                .split(rows[0]);
            (cols[0], Some(cols[1]))
        } else {
            (rows[0], None)
        };

        self.draw_conversation(f, conv_area);
        self.rects.side = side_area;
        self.rects.side_close = None;
        if let Some(s) = side_area {
            self.draw_side(f, s);
        }
        if queue_h > 0 {
            self.draw_queue(f, rows[1]);
        }
        self.draw_input(f, rows[2], &ed_lines, cursor);
        self.draw_status(f, rows[3]);
    }

    fn draw_conversation(&mut self, f: &mut Frame, area: Rect) {
        let inner = Rect { x: area.x + 1, width: area.width.saturating_sub(2), ..area };
        self.rects.conv = inner;
        let w = inner.width as usize;
        let mut lines: Vec<Line> = vec![];
        let mut owner: Vec<Option<String>> = vec![];
        let push = |lines: &mut Vec<Line<'static>>, owner: &mut Vec<Option<String>>, l: Line<'static>, o: Option<String>| {
            lines.push(l);
            owner.push(o);
        };

        for item in &self.items {
            match item {
                Item::User { text, queued } => {
                    push(&mut lines, &mut owner, Line::raw(""), None);
                    let (mark, st) = if *queued {
                        ("⏵ ", Style::default().fg(WARN).add_modifier(Modifier::BOLD))
                    } else {
                        ("❯ ", Style::default().fg(ACCENT).add_modifier(Modifier::BOLD))
                    };
                    for (i, l) in wrap(text, w.saturating_sub(2)).into_iter().enumerate() {
                        let prefix = if i == 0 { mark } else { "  " };
                        push(&mut lines, &mut owner, Line::from(vec![Span::styled(prefix, st), Span::styled(l, Style::default().add_modifier(Modifier::BOLD))]), None);
                    }
                }
                Item::Reasoning(r) => {
                    if self.show_reasoning {
                        let st = Style::default().fg(REASON).add_modifier(Modifier::ITALIC);
                        push(&mut lines, &mut owner, Line::styled("∴ thinking", st.add_modifier(Modifier::DIM)), None);
                        for l in wrap(r.trim(), w.saturating_sub(2)) {
                            push(&mut lines, &mut owner, Line::from(vec![Span::styled("│ ", Style::default().fg(DIM)), Span::styled(l, st)]), None);
                        }
                    } else {
                        let n = r.split_whitespace().count();
                        push(&mut lines, &mut owner, Line::styled(format!("∴ thought ({n} words, Ctrl+R to show)"), Style::default().fg(DIM)), None);
                    }
                }
                Item::Assistant(t) => {
                    push(&mut lines, &mut owner, Line::raw(""), None);
                    let th = crate::markdown::Theme { accent: ACCENT, code: CODE, dim: DIM };
                    for l in crate::markdown::render(t, w, &th) {
                        push(&mut lines, &mut owner, l, None);
                    }
                }
                Item::Tool(id) => {
                    let Some(t) = self.tools.get(id) else { continue };
                    let (icon, st) = match t.status {
                        ToolStatus::Running => (SPINNER[self.tick % SPINNER.len()], Style::default().fg(ACCENT)),
                        ToolStatus::Ok => ("✓", Style::default().fg(OK)),
                        ToolStatus::Failed => ("✗", Style::default().fg(ERR)),
                    };
                    let summary = summarize_args(&t.arguments);
                    let head = format!(" {} ", t.name);
                    let room = w.saturating_sub(head.chars().count() + 3);
                    let summary: String = summary.chars().take(room).collect();
                    push(
                        &mut lines,
                        &mut owner,
                        Line::from(vec![
                            Span::styled(format!("{icon}"), st),
                            Span::styled(head, Style::default().fg(Color::Black).bg(DIM)),
                            Span::styled(format!(" {summary}"), Style::default().fg(CODE)),
                        ]),
                        Some(id.clone()),
                    );
                    if t.diff.is_some() || matches!(t.name.as_str(), "edit" | "write" | "read") {
                        if t.status != ToolStatus::Running {
                            let first = if t.name == "read" && t.status == ToolStatus::Ok {
                                format!("{} lines", t.output.lines().filter(|l| !l.starts_with("[…")).count())
                            } else {
                                t.output.lines().next().unwrap_or("").to_string()
                            };
                            let s: String = first.chars().take(w.saturating_sub(2)).collect();
                            let st = if t.status == ToolStatus::Failed { ERR } else { DIM };
                            push(&mut lines, &mut owner, Line::from(vec![Span::raw("  "), Span::styled(s, Style::default().fg(st))]), Some(id.clone()));
                        }
                        continue;
                    }
                    let out_lines: Vec<&str> = t.output.trim_end().lines().collect();
                    let tail = &out_lines[out_lines.len().saturating_sub(3)..];
                    for l in tail {
                        let s: String = l.chars().take(w.saturating_sub(2)).collect();
                        push(&mut lines, &mut owner, Line::from(vec![Span::styled("  ", Style::default()), Span::styled(s, Style::default().fg(DIM))]), Some(id.clone()));
                    }
                    if out_lines.len() > 3 {
                        push(
                            &mut lines,
                            &mut owner,
                            Line::styled(format!("  … {} lines (click or F2 to view)", out_lines.len()), Style::default().fg(DIM).add_modifier(Modifier::ITALIC)),
                            Some(id.clone()),
                        );
                    }
                }
                Item::Notice(n) => {
                    for l in wrap(n, w) {
                        push(&mut lines, &mut owner, Line::styled(l, Style::default().fg(DIM)), None);
                    }
                }
                Item::Error(e) => {
                    for l in wrap(&format!("error: {e}"), w) {
                        push(&mut lines, &mut owner, Line::styled(l, Style::default().fg(ERR)), None);
                    }
                }
            }
        }

        let h = inner.height as usize;
        let max_scroll = lines.len().saturating_sub(h);
        self.conv_scroll = self.conv_scroll.min(max_scroll);
        let top = max_scroll - self.conv_scroll;
        self.conv_top = top;
        self.line_owner = owner;
        let visible: Vec<Line> = lines.into_iter().skip(top).take(h).collect();
        f.render_widget(Paragraph::new(visible), inner);
        if self.conv_scroll > 0 {
            let tag = format!(" ↓ {} more ", self.conv_scroll);
            let r = Rect { x: inner.right().saturating_sub(tag.len() as u16 + 1), y: inner.bottom().saturating_sub(1), width: tag.len() as u16, height: 1 };
            f.render_widget(Paragraph::new(Span::styled(tag, Style::default().fg(Color::Black).bg(WARN))), r);
        }
    }

    fn draw_side(&mut self, f: &mut Frame, area: Rect) {
        f.render_widget(Clear, area);
        let tool = self.side_tool.as_ref().and_then(|id| self.tools.get(id).map(|t| (id, t)));
        let title = match &tool {
            Some((_, t)) => format!(" {} ", t.name),
            None => " side pane ".into(),
        };
        let idx = self
            .side_tool
            .as_ref()
            .and_then(|t| self.tool_order.iter().position(|x| x == t))
            .map(|i| format!(" {}/{} ", i + 1, self.tool_order.len()))
            .unwrap_or_default();
        let block = Block::default()
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(DIM))
            .title(Line::styled(title, Style::default().fg(ACCENT).add_modifier(Modifier::BOLD)))
            .title(Line::styled(idx, Style::default().fg(DIM)).centered())
            .title(Line::styled("[x]", Style::default().fg(ERR)).right_aligned());
        let inner = block.inner(area);
        f.render_widget(block, area);
        self.rects.side_close = Some(Rect { x: area.right().saturating_sub(4), y: area.y, width: 3, height: 1 });

        let w = inner.width as usize;
        let mut lines: Vec<Line> = vec![];
        match tool {
            None => lines.push(Line::styled("No tool output yet. Tool calls will show here.", Style::default().fg(DIM))),
            Some((_, t)) if t.diff.is_some() => {
                for l in wrap(&t.output, w) {
                    lines.push(Line::styled(l, Style::default().fg(if t.status == ToolStatus::Failed { ERR } else { OK })));
                }
                lines.push(Line::raw(""));
                for raw in t.diff.as_deref().unwrap_or("").lines() {
                    let st = if raw.starts_with("+++") || raw.starts_with("---") {
                        Style::default().fg(DIM).add_modifier(Modifier::BOLD)
                    } else if raw.starts_with('+') {
                        Style::default().fg(OK).bg(Color::Rgb(30, 50, 30))
                    } else if raw.starts_with('-') {
                        Style::default().fg(ERR).bg(Color::Rgb(60, 30, 30))
                    } else if raw.starts_with("@@") {
                        Style::default().fg(ACCENT)
                    } else {
                        Style::default().fg(DIM)
                    };
                    for l in wrap(raw, w) {
                        let pad = w.saturating_sub(unicode_width::UnicodeWidthStr::width(l.as_str()));
                        lines.push(Line::styled(format!("{l}{}", " ".repeat(pad)), st));
                    }
                }
            }
            Some((_, t)) => {
                let cmd = summarize_args(&t.arguments);
                for l in wrap(&format!("$ {cmd}"), w) {
                    lines.push(Line::styled(l, Style::default().fg(CODE).add_modifier(Modifier::BOLD)));
                }
                lines.push(Line::raw(""));
                for l in wrap(&t.output, w) {
                    let st = if l.starts_with("[exit code") || l.starts_with("[cancelled") { Style::default().fg(DIM) } else { Style::default() };
                    lines.push(Line::styled(l, st));
                }
            }
        }
        let h = inner.height as usize;
        let max = lines.len().saturating_sub(h);
        self.side_scroll = self.side_scroll.min(max);
        let top = max - self.side_scroll;
        f.render_widget(Paragraph::new(lines.into_iter().skip(top).take(h).collect::<Vec<_>>()), inner);
    }

    fn draw_queue(&self, f: &mut Frame, area: Rect) {
        let mut spans = vec![Span::styled(
            if self.queue_paused { " ⏸ queued (paused — Enter to send): " } else { " ⏳ queued: " },
            Style::default().fg(WARN).add_modifier(Modifier::BOLD),
        )];
        for (i, q) in self.queue.iter().enumerate() {
            let short: String = q.replace('\n', " ").chars().take(30).collect();
            let ell = if q.chars().count() > 30 { "…" } else { "" };
            spans.push(Span::styled(format!(" {}·{short}{ell} ", i + 1), Style::default().fg(Color::Black).bg(WARN)));
            spans.push(Span::raw(" "));
        }
        spans.push(Span::styled(" ↑ edit last", Style::default().fg(DIM)));
        f.render_widget(Paragraph::new(Line::from(spans)), area);
    }

    fn draw_input(&mut self, f: &mut Frame, area: Rect, ed_lines: &[String], cursor: (usize, usize)) {
        self.rects.input = area;
        let busy = self.busy();
        let border = if busy { WARN } else { ACCENT };
        let block = Block::default().borders(Borders::ALL).border_type(BorderType::Rounded).border_style(Style::default().fg(border));
        let inner = block.inner(area);
        f.render_widget(block, area);
        let inner = Rect { x: inner.x + 1, width: inner.width.saturating_sub(1), ..inner };
        let h = inner.height as usize;
        let top = cursor.0.saturating_sub(h.saturating_sub(1));
        let text: Vec<Line> = if self.editor.is_empty() {
            vec![Line::styled(
                if busy { "message — type to queue it for the agent's next step…" } else { "message — ask anything, or /help" },
                Style::default().fg(DIM),
            )]
        } else {
            ed_lines.iter().skip(top).take(h).map(|l| Line::raw(l.clone())).collect()
        };
        f.render_widget(Paragraph::new(text), inner);
        f.set_cursor_position(Position::new(inner.x + cursor.1 as u16, inner.y + (cursor.0 - top) as u16));
    }

    fn draw_status(&self, f: &mut Frame, area: Rect) {
        let spin = SPINNER[self.tick % SPINNER.len()];
        let (state, color) = match &self.state {
            AgentState::Idle => ("ready".to_string(), OK),
            AgentState::Waiting => (format!("{spin} waiting"), ACCENT),
            AgentState::Thinking => (format!("{spin} thinking"), REASON),
            AgentState::Responding => (format!("{spin} responding"), ACCENT),
            AgentState::RunningTool(n) => (format!("{spin} running {n}"), WARN),
        };
        let hour = chrono::Utc::now().format("%H").to_string().parse::<u32>().unwrap_or(0);
        let night = models::is_night_utc(hour);
        let disc = models::lookup(&self.model).map(|m| m.night_discount).filter(|d| *d > 0);
        let night_tag = match (night, disc) {
            (true, Some(d)) => format!(" ☾ −{d}% "),
            (true, None) => " ☾ ".into(),
            _ => String::new(),
        };
        let u = &self.usage_total;
        let ctx = self.usage_last.prompt_tokens;
        let left = vec![
            Span::styled(" qwenlake ", Style::default().fg(Color::Black).bg(ACCENT).add_modifier(Modifier::BOLD)),
            Span::styled(format!(" {} ", self.model), Style::default().fg(ACCENT)),
            Span::styled(format!("· {} ", self.provider), Style::default().fg(DIM)),
            Span::styled(format!(" {state} "), Style::default().fg(color).add_modifier(Modifier::BOLD)),
            Span::styled(night_tag, Style::default().fg(REASON)),
        ];
        let quit_hint = if self.quit_armed.is_some() { " press Ctrl+C again to quit " } else { "" };
        let right = format!(
            "{quit_hint} ctx {} · in {} (cached {}) · out {} · {} ",
            fmt_k(ctx),
            fmt_k(u.prompt_tokens),
            fmt_k(u.cached_tokens),
            fmt_k(u.completion_tokens),
            &self.session
        );
        let cols = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Min(10), Constraint::Length(right.chars().count() as u16)])
            .split(area);
        f.render_widget(Paragraph::new(Line::from(left)).style(Style::default().bg(Color::Rgb(40, 44, 52))), cols[0]);
        f.render_widget(
            Paragraph::new(Span::styled(right, Style::default().fg(if self.quit_armed.is_some() { WARN } else { DIM })))
                .style(Style::default().bg(Color::Rgb(40, 44, 52))),
            cols[1],
        );
    }
}

fn summarize_args(args: &str) -> String {
    match serde_json::from_str::<serde_json::Value>(args) {
        Ok(v) => v
            .get("command")
            .or_else(|| v.get("path"))
            .and_then(|x| x.as_str())
            .map(|s| s.replace('\n', " ⏎ "))
            .unwrap_or_else(|| args.to_string()),
        Err(_) => args.to_string(),
    }
}

fn fmt_k(n: u64) -> String {
    if n >= 1000 { format!("{:.1}k", n as f64 / 1000.0) } else { n.to_string() }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::{KeyEvent, KeyEventState};
    use ql_core::{CoreConfig, tools::ShellKind};
    use ql_provider::mock::MockProvider;
    use ratatui::{Terminal, backend::TestBackend};
    use std::sync::Arc;
    use std::time::Duration;

    fn key(code: KeyCode) -> TermEvent {
        TermEvent::Key(KeyEvent { code, modifiers: KeyModifiers::NONE, kind: KeyEventKind::Press, state: KeyEventState::NONE })
    }

    fn type_str(app: &mut App, s: &str) {
        for c in s.chars() {
            app.on_term(key(KeyCode::Char(c)));
        }
    }

    fn screen(term: &Terminal<TestBackend>) -> String {
        let buf = term.backend().buffer();
        let mut s = String::new();
        for y in 0..buf.area.height {
            for x in 0..buf.area.width {
                s.push_str(buf[(x, y)].symbol());
            }
            s.push('\n');
        }
        s
    }

    /// Drives core + mock provider through a tool call while queueing a message, then renders.
    #[tokio::test]
    async fn end_to_end_render_with_queue_and_side_pane() {
        let cfg = CoreConfig {
            model: "qwen4-max".into(),
            shell: ShellKind::platform_default(),
            cwd: std::env::temp_dir(),
            sessions_dir: None,
            resume: None,
            effort: None,
            metadata: Default::default(),
        };
        let mut core = ql_core::spawn(Arc::new(MockProvider { delay: Duration::from_millis(2) }), cfg);
        let mut app = App::new(core.commands.clone(), "qwen4-max".into(), "mock".into());
        let mut term = Terminal::new(TestBackend::new(110, 34)).unwrap();

        type_str(&mut app, "please run the date command");
        app.on_term(key(KeyCode::Enter));
        let mut queued = false;
        let mut idles = 0;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
        while tokio::time::Instant::now() < deadline {
            let Ok(Some(ev)) = tokio::time::timeout(Duration::from_secs(5), core.events.recv()).await else { break };
            let started = matches!(ev, Event::ToolStarted { .. });
            let idle = matches!(ev, Event::State(AgentState::Idle));
            app.on_core(ev);
            if started && !queued {
                queued = true;
                type_str(&mut app, "also check uptime");
                app.on_term(key(KeyCode::Enter));
                while let Ok(Some(ev)) = tokio::time::timeout(Duration::from_secs(5), core.events.recv()).await {
                    let done = matches!(&ev, Event::QueueChanged { items, .. } if !items.is_empty());
                    app.on_core(ev);
                    if done { break; }
                }
                term.draw(|f| app.draw(f)).unwrap();
                let mid = screen(&term);
                assert!(mid.contains("queued"), "queue chip should be visible:\n{mid}");
            }
            if idle {
                idles += 1;
                if idles >= 2 { break; }
            }
        }
        app.on_term(key(KeyCode::F(2)));
        term.draw(|f| app.draw(f)).unwrap();
        let s = screen(&term);
        if let Ok(p) = std::env::var("QL_DUMP_SCREEN") { std::fs::write(p, &s).unwrap(); }
        assert!(s.contains("please run the date command"));
        assert!(s.contains("also check uptime"));
        assert!(s.contains("shell"));
        assert!(s.contains("[x]"));
        assert!(s.contains("Mock reply"));
    }

    #[test]
    fn renders_diff_pane_and_markdown() {
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = App::new(tx, "qwen4-max".into(), "mock".into());
        let mut term = Terminal::new(TestBackend::new(110, 30)).unwrap();
        app.on_core(Event::UserMessage { text: "rename the greeting".into(), source: UserSource::Typed });
        app.on_core(Event::ToolStarted { call_id: "c1".into(), name: "edit".into(), arguments: r#"{"path":"src/hello.rs"}"#.into() });
        let (diff, _) = ql_core::fileops::unified_diff("src/hello.rs", "fn main() {\n    println!(\"hello world\");\n}\n", "fn main() {\n    println!(\"hello qwenlake\");\n}\n");
        app.on_core(Event::ToolFinished { call_id: "c1".into(), is_error: false, output: "Edited src/hello.rs: 1 replacement (+1 −1)".into(), diff: Some(diff) });
        app.on_core(Event::TextDelta("## Done\n\nChanged **one** line in `src/hello.rs`:\n\n- greeting now says *qwenlake*\n- nothing else touched\n\n| file | change |\n|---|---|\n| src/hello.rs | +1 −1 |\n".into()));
        term.draw(|f| app.draw(f)).unwrap();
        let s = screen(&term);
        if let Ok(p) = std::env::var("QL_DUMP_SCREEN2") { std::fs::write(p, &s).unwrap(); }
        assert!(s.contains("+    println!(\"hello qwenlake\");"));
        assert!(s.contains("• greeting now says qwenlake"));
        assert!(s.contains("Edited src/hello.rs"));
    }
}
