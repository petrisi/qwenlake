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
use std::time::{Duration, Instant};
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
    User { text: String, queued: bool, images: Vec<String> },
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
    /// Image files produced or viewed by this call (shown inline).
    images: Vec<String>,
    status: ToolStatus,
}

type RenderedItem = (Option<u64>, Vec<Line<'static>>, Vec<Option<String>>, Vec<(usize, String)>);

/// Rows reserved for an inline image in the conversation.
const IMG_ROWS: usize = 14;

/// Images a tool call produced (`[artifact] <path>` lines) or viewed (`read` of an image).
fn extract_images(name: &str, arguments: &str, output: &str) -> Vec<String> {
    let is_img = |p: &str| {
        let l = p.to_ascii_lowercase();
        [".png", ".jpg", ".jpeg", ".webp", ".gif", ".bmp"].iter().any(|e| l.ends_with(e)) && std::path::Path::new(p).is_file()
    };
    let mut v: Vec<String> = output.lines().filter_map(|l| l.trim().strip_prefix("[artifact] ")).map(|p| p.trim().to_string()).filter(|p| is_img(p)).collect();
    if name == "read" && output.starts_with("Image ") {
        if let Some(p) = serde_json::from_str::<serde_json::Value>(arguments).ok().and_then(|a| a["path"].as_str().map(String::from)) {
            if is_img(&p) {
                v.push(p);
            }
        }
    }
    v.dedup();
    v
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
    /// Keyboard browsing of tool calls (Alt+↑/↓) is active; the selected call is `side_tool`.
    browsing: bool,
    scroll_to_selected: bool,
    expanded: std::collections::HashSet<String>,
    ctx_used: u64,
    ctx_limit: u64,
    skills_loaded: Vec<(String, usize)>,
    /// Terminal graphics (kitty / sixel / iTerm2 / halfblocks); None disables inline images.
    pub picker: Option<ratatui_image::picker::Picker>,
    img_cache: HashMap<String, Option<ratatui_image::protocol::StatefulProtocol>>,
    img_slots: Vec<(usize, String)>,
    side_tool: Option<String>,
    side_scroll: usize,
    conv_scroll: usize,
    line_owner: Vec<Option<String>>,
    conv_top: usize,
    rects: Rects,
    tick: usize,
    quit_armed: Option<Instant>,
    pub quit: bool,
    /// Shutdown requested; waiting for the core (exit digest).
    pub exiting: bool,
    pub exited: bool,
    /// Exit digest result, printed after the terminal is restored.
    pub exit_message: Option<String>,
    /// Voice action requested by a key or command (handled by the UI loop).
    pub voice_action: Option<crate::voice::Action>,
    pub voice_status: String,
    /// Token Plan quota label (from the QwenCloud CLI), empty when unavailable.
    pub quota: String,
    /// Ask the UI loop to re-read the quota (e.g. after a quota error).
    pub quota_refresh: bool,
    jobs: std::collections::BTreeMap<u32, ql_core::jobs::JobInfo>,
    /// Images to send with the next message.
    attachments: Vec<String>,
    /// Exiting: the digest skip was requested; another key press exits at once.
    exit_skip_sent: bool,
    /// Leave now without waiting for the core (escape hatch when it does not respond).
    pub force_exit: bool,
    /// Rendered lines per conversation item: (cache key, lines, line owners, image slots).
    render_cache: Vec<Option<RenderedItem>>,
    /// Session picker overlay (`/sessions`).
    sessions_ui: Option<crate::picker::Picker>,
    /// Sessions and knowledge folders (for /sessions and /learnings).
    pub paths: Option<crate::MemPaths>,
    /// `/learnings` review overlay: proposals, checked flags, selected row.
    learn_ui: Option<(Vec<ql_memory::proposals::Proposal>, Vec<bool>, usize)>,
    /// Set when the user picked a session to switch to; the UI exits and resumes it.
    pub resume_request: Option<std::path::PathBuf>,
    /// Side pane shows background jobs instead of a tool call.
    side_jobs: bool,
    /// Text of the current assistant message and the last finished answer of this turn.
    cur_msg: String,
    last_answer: String,
    /// Set when an agent turn ends: its final answer (for spoken replies / voice mode).
    pub turn_done: Option<String>,
    /// Commands waiting for the user's approval (safeguard); the front one is shown.
    approvals: std::collections::VecDeque<ql_core::safety::ApprovalRequest>,
    /// When the front prompt appeared: keys in the first moment are ignored (typing-ahead guard).
    approval_shown: Option<Instant>,
}

/// Keys that insert a newline, as advertised. Windows reports Shift with Enter through the console
/// API (no keyboard protocol needed), and Windows Terminal binds Alt+Enter to fullscreen.
pub const NEWLINE_KEYS: &str = if cfg!(windows) { "Shift+Enter, Ctrl+J or \\+Enter" } else { "Alt+Enter, Ctrl+J or \\+Enter" };

impl App {
    pub fn new(cmd: UnboundedSender<Command>, model: String, provider: String) -> Self {
        Self {
            cmd,
            items: vec![Item::Notice(format!(
                "Welcome to qwenlake. Enter sends · {NEWLINE_KEYS} newline · Esc cancels · \
                 !cmd runs a shell command · Alt+↑/↓ browse tool calls · \
                 F2 side pane · /compact · /help"
            ))],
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
            browsing: false,
            scroll_to_selected: false,
            expanded: Default::default(),
            ctx_used: 0,
            ctx_limit: 0,
            skills_loaded: vec![],
            picker: None,
            img_cache: HashMap::new(),
            img_slots: vec![],
            side_tool: None,
            side_scroll: 0,
            conv_scroll: 0,
            line_owner: vec![],
            conv_top: 0,
            rects: Rects::default(),
            tick: 0,
            quit_armed: None,
            quit: false,
            exiting: false,
            exited: false,
            exit_message: None,
            voice_action: None,
            voice_status: String::new(),
            quota: String::new(),
            quota_refresh: false,
            jobs: Default::default(),
            attachments: vec![],
            exit_skip_sent: false,
            force_exit: false,
            render_cache: vec![],
            sessions_ui: None,
            learn_ui: None,
            paths: None,
            resume_request: None,
            side_jobs: false,
            cur_msg: String::new(),
            last_answer: String::new(),
            turn_done: None,
            approvals: Default::default(),
            approval_shown: None,
        }
    }

    pub fn notice(&mut self, text: impl Into<String>) {
        self.items.push(Item::Notice(text.into()));
    }

    pub fn push_approval(&mut self, req: ql_core::safety::ApprovalRequest) {
        if self.approvals.is_empty() {
            self.approval_shown = Some(Instant::now());
        }
        self.approvals.push_back(req);
    }

    fn answer_approval(&mut self, d: ql_core::safety::Decision) {
        if let Some(req) = self.approvals.pop_front() {
            let what = match d {
                ql_core::safety::Decision::Once => "✔ allowed once",
                ql_core::safety::Decision::Session => "✔ allowed for this session",
                ql_core::safety::Decision::Deny => "✖ denied",
            };
            self.items.push(Item::Notice(format!("{what}: {}", req.command)));
            let _ = req.respond.send(d);
            self.approval_shown = (!self.approvals.is_empty()).then(Instant::now);
        }
    }

    pub fn error(&mut self, text: impl Into<String>) {
        self.items.push(Item::Error(text.into()));
    }

    /// Append dictated text to the input box (the user reviews and sends it).
    pub fn insert_dictation(&mut self, text: &str) {
        if !self.editor.is_empty() && !self.editor.text().ends_with(' ') {
            self.editor.insert_char(' ');
        }
        self.editor.insert_str(text);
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
            Event::State(s) => {
                if s == AgentState::Idle && self.state != AgentState::Idle && !self.last_answer.is_empty() {
                    self.turn_done = Some(std::mem::take(&mut self.last_answer));
                }
                self.state = s;
            }
            Event::UserMessage { text, source: UserSource::Job, .. } => {
                self.items.push(Item::Notice(format!("⚙ {}", text.lines().next().unwrap_or(""))));
            }
            Event::UserMessage { text, source, images } => {
                self.items.push(Item::User { text, queued: source == UserSource::Queued, images });
                self.conv_scroll = 0;
            }
            Event::ReasoningDelta(d) => match self.items.last_mut() {
                Some(Item::Reasoning(r)) => r.push_str(&d),
                _ => self.items.push(Item::Reasoning(d)),
            },
            Event::TextDelta(d) => match {
                self.cur_msg.push_str(&d);
                self.items.last_mut()
            } {
                Some(Item::Assistant(t)) => t.push_str(&d),
                _ => self.items.push(Item::Assistant(d)),
            },
            Event::AssistantDone { interrupted } => {
                let m = std::mem::take(&mut self.cur_msg);
                if !m.trim().is_empty() && !interrupted {
                    self.last_answer = m;
                }
                if interrupted {
                    self.items.push(Item::Notice("⏹ interrupted".into()));
                }
            }
            Event::ToolStarted { call_id, name, arguments } => {
                self.tools.insert(call_id.clone(), ToolView { name, arguments, output: String::new(), diff: None, images: vec![], status: ToolStatus::Running });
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
                    t.output = if t.name == "agent" { format!("{}\n── report ──\n{output}", t.output.trim_end()) } else { output };
                    t.diff = diff;
                    t.images = extract_images(&t.name, &t.arguments, &t.output);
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
            Event::Context { used, limit } => {
                self.ctx_used = used;
                self.ctx_limit = limit;
            }
            Event::SkillsChanged(l) => self.skills_loaded = l,
            Event::SkillHint(names) => self.items.push(Item::Notice(format!("💡 suggested to the agent: {}", names.join(", ")))),
            Event::Compacted { call_id, summary, before, after } => {
                self.add_compaction(call_id, summary, before, after);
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
            Event::Error(e) => {
                if e.contains("quota") {
                    self.quota_refresh = true;
                }
                self.items.push(Item::Error(e))
            }
            Event::ExitDigest(m) => {
                self.exit_message = Some(match self.exit_message.take() {
                    Some(before) => format!("{before}\n{m}"),
                    None => m,
                })
            }
            Event::Exited => self.exited = true,
            Event::JobUpdate(j) => {
                if j.status == ql_core::jobs::JobStatus::Running && !self.jobs.contains_key(&j.id) {
                    self.items.push(Item::Notice(format!("⚙ job #{} started: {} (F3 to watch)", j.id, j.command)));
                }
                self.jobs.insert(j.id, j);
            }
            Event::HistoryHint { sessions, learnings } => {
                let mut parts = vec![];
                if learnings > 0 {
                    parts.push(format!("{learnings} learning(s)"));
                }
                if sessions > 0 {
                    parts.push(format!("{sessions} past session(s)"));
                }
                self.items.push(Item::Notice(format!("🧠 memory: {} suggested to the agent", parts.join(" and "))));
            }
        }
    }

    fn add_compaction(&mut self, call_id: String, summary: String, before: u64, after: u64) {
        let label = if before > 0 { format!("context ~{} → ~{} tokens", fmt_k(before), fmt_k(after)) } else { "context compacted".into() };
        self.tools.insert(
            call_id.clone(),
            ToolView { name: "compact".into(), arguments: serde_json::json!({ "command": label }).to_string(), output: summary, diff: None, images: vec![], status: ToolStatus::Ok },
        );
        self.tool_order.push(call_id.clone());
        self.items.push(Item::Tool(call_id));
    }

    fn add_user_shell_from_log(&mut self, text: &str) {
        let mut lines = text.lines();
        lines.next(); // "[The user ran …]"
        let cmd = lines.next().unwrap_or("").trim_start_matches("$ ").to_string();
        let output: String = lines.collect::<Vec<_>>().join("\n");
        let failed = !output.contains("[exit code: 0]");
        let id = format!("user-{}", self.tool_order.len());
        self.tools.insert(
            id.clone(),
            ToolView {
                name: "!".into(),
                arguments: serde_json::json!({ "command": cmd }).to_string(),
                output,
                diff: None,
                images: vec![],
                status: if failed { ToolStatus::Failed } else { ToolStatus::Ok },
            },
        );
        self.tool_order.push(id.clone());
        self.items.push(Item::Tool(id));
    }

    fn load_history(&mut self, entries: Vec<ql_core::log::Entry>) {
        use ql_core::log::Entry;
        let mut n = 0;
        for e in entries {
            match e {
                Entry::User { text, source, .. } if source == UserSource::Shell => self.add_user_shell_from_log(&text),
                Entry::User { source: UserSource::Hint, .. } => {}
                Entry::User { text, source: UserSource::Job, .. } => self.items.push(Item::Notice(format!("⚙ {}", text.lines().next().unwrap_or("")))),
                Entry::User { text, source, images, .. } => {
                    n += 1;
                    self.items.push(Item::User { text, queued: source == UserSource::Queued, images });
                }
                Entry::ContextEdit { id, kind: ql_core::log::EditKind::Compact, replacement, .. } => {
                    self.add_compaction(format!("compact-{id}"), replacement, 0, 0);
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
                            ToolView { name: c.name, arguments: c.arguments, output: String::new(), diff: None, images: vec![], status: ToolStatus::Failed },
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
                        t.images = extract_images(&t.name, &t.arguments, &output);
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
            TermEvent::Paste(s) => {
                // A dragged-in or pasted image path becomes an attachment instead of text.
                let found = image_paths(&s);
                if !found.is_empty() && found.len() == s.split_whitespace().count() {
                    for p in found {
                        self.attach(p);
                    }
                } else {
                    self.editor.insert_str(&s)
                }
            }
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
                            let line = (m.row.saturating_sub(self.rects.conv.y)) as usize;
                            if let Some(Some(id)) = self.line_owner.get(line) {
                                self.side_jobs = false;
                                self.side_tool = Some(id.clone());
                                self.side_visible = true;
                                self.side_scroll = 0;
                            }
                        }
                    }
                    // With mouse capture on, the terminal sends right-clicks here instead of pasting
                    // (Windows Terminal's right-click paste), so paste the clipboard text ourselves.
                    MouseEventKind::Down(MouseButton::Right) => {
                        if let Ok(text) = arboard::Clipboard::new().and_then(|mut c| c.get_text())
                            && !text.is_empty()
                        {
                            self.on_term(TermEvent::Paste(text.replace("\r\n", "\n")));
                        }
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }

    fn on_key(&mut self, k: KeyEvent) {
        if self.sessions_ui.is_some() {
            self.picker_key(k);
            return;
        }
        if self.learn_ui.is_some() {
            self.learn_key(k);
            return;
        }
        // A pending safeguard prompt is modal: only y / a / n / Esc do anything.
        if !self.approvals.is_empty() {
            use ql_core::safety::Decision;
            if self.approval_shown.is_some_and(|t| t.elapsed() < std::time::Duration::from_millis(600)) {
                return; // keys typed just before the prompt appeared must not answer it
            }
            match k.code {
                KeyCode::Char('y') | KeyCode::Char('Y') => self.answer_approval(Decision::Once),
                KeyCode::Char('a') | KeyCode::Char('A') => self.answer_approval(Decision::Session),
                KeyCode::Char('n') | KeyCode::Char('N') | KeyCode::Esc => self.answer_approval(Decision::Deny),
                _ => {}
            }
            return;
        }
        if self.exiting {
            // Ctrl+C / Esc / q while exiting skips the digest; pressing again exits at once.
            if matches!(k.code, KeyCode::Esc | KeyCode::Char('c') | KeyCode::Char('q')) {
                if self.exit_skip_sent {
                    self.force_exit = true;
                } else {
                    self.exit_skip_sent = true;
                    self.send(Command::Cancel);
                }
            }
            return;
        }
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
                    // First press cancels; a second press within 3 s quits even if the agent hangs.
                    if self.quit_armed.is_some_and(|t| t.elapsed() < Duration::from_secs(3)) {
                        self.quit = true;
                    } else {
                        self.send(Command::Cancel);
                        self.quit_armed = Some(Instant::now());
                    }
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
            KeyCode::F(3) => {
                self.side_jobs = !(self.side_jobs && self.side_visible);
                self.side_visible = self.side_jobs || self.side_visible;
                if self.side_jobs {
                    self.side_user_closed = false;
                }
            }
            KeyCode::Char('v') if alt => self.paste_clipboard_image(),
            KeyCode::F(4) => self.voice_action = Some(crate::voice::Action::ToggleDictation),
            KeyCode::F(6) => self.voice_action = Some(crate::voice::Action::ToggleRealtime),
            KeyCode::Esc => {
                self.voice_action = Some(crate::voice::Action::StopAudio);
                if self.busy() {
                    self.send(Command::Cancel);
                } else if self.browsing {
                    self.browsing = false;
                } else {
                    // Idle: also stops any running `!` command.
                    self.send(Command::Cancel);
                }
            }
            KeyCode::Up if alt => self.browse(-1),
            KeyCode::Down if alt => self.browse(1),
            KeyCode::Char('o') if ctrl => {
                if let Some(id) = self.side_tool.clone().or_else(|| self.tool_order.last().cloned()) {
                    if !self.expanded.remove(&id) {
                        self.expanded.insert(id.clone());
                    }
                    self.side_tool = Some(id);
                    self.scroll_to_selected = true;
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
            // qterminal's default keytab sends ^H (0x08) for Backspace, not DEL.
            KeyCode::Char('h') if ctrl => self.editor.backspace(),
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
            KeyCode::Char(c) if is_text_key(c, k.modifiers) => self.editor.insert_char(c),
            _ => {}
        }
    }

    /// Alt+↑/↓: select the previous/next tool call, scroll it into view, show it in the side pane.
    fn browse(&mut self, d: isize) {
        if self.tool_order.is_empty() {
            return;
        }
        let n = self.tool_order.len() as isize;
        let cur = if self.browsing {
            self.side_tool.as_ref().and_then(|t| self.tool_order.iter().position(|x| x == t)).map(|i| i as isize)
        } else {
            None
        };
        let next = match cur {
            Some(c) => (c + d).clamp(0, n - 1),
            None => n - 1, // start from the most recent call
        };
        self.browsing = true;
        self.side_jobs = false;
        self.side_tool = Some(self.tool_order[next as usize].clone());
        self.side_visible = true;
        self.side_user_closed = false;
        self.side_scroll = if self.tools.get(&self.tool_order[next as usize]).is_some_and(|t| t.diff.is_some() || t.name == "compact") { usize::MAX } else { 0 };
        self.scroll_to_selected = true;
    }

    fn learn_key(&mut self, k: KeyEvent) {
        let Some((props, checked, sel)) = self.learn_ui.as_mut() else { return };
        match k.code {
            KeyCode::Esc => self.learn_ui = None,
            KeyCode::Up => *sel = sel.saturating_sub(1),
            KeyCode::Down => *sel = (*sel + 1).min(props.len().saturating_sub(1)),
            KeyCode::Char(' ') => checked[*sel] = !checked[*sel],
            KeyCode::Char('a') => {
                let all = checked.iter().all(|c| *c);
                checked.iter_mut().for_each(|c| *c = !all);
            }
            KeyCode::Enter => {
                let (Some((props, checked, _)), Some(mp)) = (self.learn_ui.take(), self.paths.clone()) else { return };
                let (acc, dis): (Vec<String>, Vec<String>) = {
                    let (a, d): (Vec<_>, Vec<_>) = props.iter().zip(&checked).partition(|(_, c)| **c);
                    (a.into_iter().map(|(p, _)| p.key.clone()).collect(), d.into_iter().map(|(p, _)| p.key.clone()).collect())
                };
                match ql_memory::proposals::apply(&mp.knowledge, &props, &acc, &dis) {
                    Ok(written) => {
                        if mp.sync {
                            let (k, n) = (mp.knowledge.clone(), props.len());
                            std::thread::spawn(move || {
                                let refs: Vec<&std::path::Path> = written.iter().map(|p| p.as_path()).collect();
                                let _ = ql_memory::sync::commit_push(&k, &refs, &format!("Review {n} proposed learning(s)"), false);
                            });
                        }
                        self.items.push(Item::Notice(format!("recorded {} learning(s), dismissed {}", acc.len(), dis.len())));
                        if !acc.is_empty() {
                            self.send(Command::MemoryChanged);
                        }
                    }
                    Err(e) => self.items.push(Item::Error(format!("saving learnings: {e}"))),
                }
            }
            _ => {}
        }
    }

    fn draw_learn(&self, f: &mut Frame, area: Rect) {
        let Some((props, checked, sel)) = self.learn_ui.as_ref() else { return };
        f.render_widget(Clear, area);
        let block = Block::default()
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(ACCENT))
            .title(Line::styled(format!(" proposed learnings ({}) ", props.len()), Style::default().fg(ACCENT).add_modifier(Modifier::BOLD)))
            .title(Line::styled(" Space toggle · a all · Enter save checked, dismiss rest · Esc later ", Style::default().fg(DIM)).right_aligned());
        let inner = block.inner(area);
        f.render_widget(block, area);
        let w = inner.width as usize;
        // Build all rows, remembering where the selected one starts, then scroll it into view.
        let mut lines: Vec<Line> = vec![];
        let mut sel_line = 0;
        let mut last = "";
        for (i, p) in props.iter().enumerate() {
            if p.session != last {
                last = &p.session;
                lines.push(Line::styled(format!("from “{}”", p.digest_title), Style::default().fg(DIM).add_modifier(Modifier::ITALIC)));
            }
            if i == *sel {
                sel_line = lines.len();
            }
            let mark = if checked[i] { "[x]" } else { "[ ]" };
            let st = if i == *sel { Style::default().fg(Color::Black).bg(ACCENT) } else { Style::default() };
            let text = format!("{mark} [{}] {}", p.subjects.join(", "), p.fact);
            for (j, l) in wrap(&text, w.saturating_sub(2)).into_iter().enumerate() {
                let l = if j == 0 { l } else { format!("    {l}") };
                lines.push(Line::styled(format!("{l:<width$}", width = w), st));
            }
            if let Some(s) = &p.similar {
                lines.push(Line::styled(format!("    ≈ similar to existing learning {s}"), Style::default().fg(WARN)));
            }
        }
        let h = inner.height as usize;
        let top = sel_line.saturating_sub(h.saturating_sub(3));
        f.render_widget(Paragraph::new(lines.into_iter().skip(top).take(h).collect::<Vec<_>>()), inner);
    }

    fn picker_key(&mut self, k: KeyEvent) {
        let Some(p) = self.sessions_ui.as_mut() else { return };
        match k.code {
            KeyCode::Esc => self.sessions_ui = None,
            KeyCode::Up => p.move_by(-1),
            KeyCode::Down => p.move_by(1),
            KeyCode::PageUp => p.move_by(-10),
            KeyCode::PageDown => p.move_by(10),
            KeyCode::Backspace => {
                p.filter.pop();
                p.selected = 0;
            }
            // qterminal's default keytab sends ^H (0x08) for Backspace, not DEL.
            KeyCode::Char('h') if k.modifiers.contains(KeyModifiers::CONTROL) => {
                p.filter.pop();
                p.selected = 0;
            }
            KeyCode::Enter => {
                if let Some(s) = p.current_row() {
                    self.items.push(Item::Notice(format!("switching to session {}…", s.id)));
                    self.resume_request = Some(s.path);
                    self.sessions_ui = None;
                    self.quit = true;
                }
            }
            KeyCode::Tab => {
                match p.context_snippet() {
                    Some(t) => {
                        self.editor.insert_str(&t);
                        self.sessions_ui = None;
                    }
                    None => self.items.push(Item::Notice("that session has no digest yet".into())),
                }
            }
            KeyCode::Char(c) => {
                p.filter.push(c);
                p.selected = 0;
            }
            _ => {}
        }
    }

    fn draw_picker(&mut self, f: &mut Frame, area: Rect) {
        let Some(p) = self.sessions_ui.as_ref() else { return };
        f.render_widget(Clear, area);
        let block = Block::default()
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(ACCENT))
            .title(Line::styled(format!(" sessions — filter: {}▏ ", p.filter), Style::default().fg(ACCENT).add_modifier(Modifier::BOLD)))
            .title(Line::styled(" Enter switch · Tab use as context · Esc close ", Style::default().fg(DIM)).right_aligned());
        let inner = block.inner(area);
        f.render_widget(block, area);
        let cols = Layout::default().direction(Direction::Horizontal).constraints([Constraint::Percentage(45), Constraint::Percentage(55)]).split(inner);
        let rows = p.rows();
        let h = cols[0].height as usize;
        let top = p.selected.saturating_sub(h.saturating_sub(1));
        let w = cols[0].width as usize;
        let lines: Vec<Line> = rows
            .iter()
            .enumerate()
            .skip(top)
            .take(h)
            .map(|(i, r)| {
                let proj = r.s.project.trim_end_matches('/').rsplit('/').next().unwrap_or("").to_string();
                let mark = if r.has_digest { "●" } else { "○" };
                let text: String = format!("{mark} {} {proj:<12.12} {}", r.s.created.get(5..16).unwrap_or(""), r.title.replace('\n', " ")).chars().take(w).collect();
                let st = if i == p.selected { Style::default().fg(Color::Black).bg(ACCENT) } else { Style::default() };
                Line::styled(format!("{text:<w$}"), st)
            })
            .collect();
        f.render_widget(Paragraph::new(if lines.is_empty() { vec![Line::styled("no matching sessions", Style::default().fg(DIM))] } else { lines }), cols[0]);
        let th = crate::markdown::Theme { accent: ACCENT, code: CODE, dim: DIM };
        let prev = crate::markdown::render(&p.preview(), cols[1].width.saturating_sub(2) as usize, &th);
        let area = Rect { x: cols[1].x + 2, width: cols[1].width.saturating_sub(2), ..cols[1] };
        f.render_widget(Paragraph::new(prev.into_iter().take(area.height as usize).collect::<Vec<_>>()), area);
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
        if let Some(cmd) = trimmed.strip_prefix('!') {
            let cmd = cmd.trim().to_string();
            self.editor.take();
            if !cmd.is_empty() {
                self.send(Command::UserShell(cmd));
                self.conv_scroll = 0;
            }
            return;
        }
        let t = self.editor.take();
        // `@path` (or a bare path) to an existing image in the message attaches it.
        for p in image_paths(&t) {
            if !self.attachments.contains(&p) {
                self.attachments.push(p);
            }
        }
        if self.attachments.is_empty() {
            self.send(Command::Submit(t));
        } else {
            let images = std::mem::take(&mut self.attachments);
            self.send(Command::SubmitWithImages(t, images));
        }
        self.conv_scroll = 0;
    }

    pub fn attach(&mut self, path: String) {
        if !self.attachments.contains(&path) {
            self.items.push(Item::Notice(format!("📎 attached {path}")));
            self.attachments.push(path);
        }
    }

    /// Alt+V / `/paste`: save an image from the clipboard into the session folder and attach it.
    fn paste_clipboard_image(&mut self) {
        let img = arboard::Clipboard::new().and_then(|mut c| c.get_image());
        match img {
            Ok(img) => {
                let dir = dirs::data_local_dir().unwrap_or_else(|| ".".into()).join("qwenlake").join("artifacts").join(if self.session.is_empty() { "cli" } else { &self.session });
                let path = dir.join(format!("paste-{}.png", chrono::Local::now().format("%Y%m%d-%H%M%S")));
                let saved = std::fs::create_dir_all(&dir).map_err(|e| e.to_string()).and_then(|_| {
                    image::RgbaImage::from_raw(img.width as u32, img.height as u32, img.bytes.into_owned()).ok_or("bad clipboard image".to_string())?.save(&path).map_err(|e| e.to_string())
                });
                match saved {
                    Ok(()) => self.attach(path.display().to_string()),
                    Err(e) => self.items.push(Item::Error(format!("clipboard image: {e}"))),
                }
            }
            Err(_) => self.items.push(Item::Notice("no image on the clipboard (copy a screenshot first, or attach a file with @path)".into())),
        }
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
            "jobs" => match (parts.next(), parts.next().and_then(|n| n.trim_start_matches('#').parse::<u32>().ok())) {
                (Some("cancel"), Some(id)) => self.send(Command::CancelJob(id)),
                _ => {
                    if self.jobs.is_empty() {
                        self.items.push(Item::Notice("no background jobs".into()));
                    }
                    for j in self.jobs.values() {
                        self.items.push(Item::Notice(format!("#{} {} — {}", j.id, ql_core::jobs::status_label(j), j.command)));
                    }
                }
            },
            "learnings" => match &self.paths {
                Some(mp) => {
                    let props = ql_memory::proposals::pending(&mp.knowledge);
                    if props.is_empty() {
                        self.items.push(Item::Notice("no proposed learnings (they come from the Learned section of session digests)".into()));
                    } else {
                        let checked = props.iter().map(|p| p.similar.is_none()).collect();
                        self.learn_ui = Some((props, checked, 0));
                    }
                }
                None => self.items.push(Item::Notice("memory is not enabled in this mode".into())),
            },
            "sessions" => match &self.paths {
                Some(mp) => {
                    let p = crate::picker::Picker::open(&mp.sessions, &mp.knowledge, &self.session);
                    if p.all.is_empty() {
                        self.items.push(Item::Notice("no earlier sessions".into()));
                    } else {
                        self.sessions_ui = Some(p);
                    }
                }
                None => self.items.push(Item::Notice("sessions are not saved in this mode".into())),
            },
            "paste" => self.paste_clipboard_image(),
            "detach" => {
                self.attachments.clear();
                self.items.push(Item::Notice("attachments removed".into()));
            }
            "voice" => self.voice_action = Some(crate::voice::Action::ToggleRealtime),
            "speak" => self.voice_action = Some(crate::voice::Action::ToggleSpeak),
            "dictate" => self.voice_action = Some(crate::voice::Action::ToggleDictation),
            "compact" => {
                let focus: Vec<&str> = parts.collect();
                self.send(Command::Compact((!focus.is_empty()).then(|| focus.join(" "))));
            }
            "help" => self.items.push(Item::Notice(
                "Keys: Enter send · Shift/Alt+Enter, Ctrl+J newline · Esc cancel · ↑ on empty input pulls the last queued \
                 message back · Enter on empty input resumes a paused queue · PgUp/PgDn or wheel scroll · F2 side pane · \
                 Shift+←/→ switch tool in side pane · click a tool line to inspect it · Ctrl+R toggle reasoning · \
                 Alt+↑/↓ browse tool calls (Esc stops browsing) · Ctrl+O expand/collapse the selected call · \
                 Ctrl+C clear/cancel/quit (twice). Input: !cmd runs a shell command in the project directory; its output \
                 is added to the agent's context. Learnings: /learnings to review facts proposed from session digests. Sessions: /sessions to browse, switch or reuse earlier work. Images: @path in a message, drag a file in, or Alt+V / /paste from the clipboard (/detach clears). \
                 Jobs: F3 view · /jobs · /jobs cancel N. Voice: F4 dictate (press again to stop) · /speak read replies aloud · \
                 /voice or F6 talk with the agent (realtime). Commands: /model [id] · /compact [focus] · /clear · /quit"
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
        let queue_h = if self.queue.is_empty() && self.attachments.is_empty() { 0 } else { 1 };
        // A multi-line reason (an MCP tool-definition diff) gets up to 15 lines.
        let approval_h: u16 = match self.approvals.front() {
            None => 0,
            Some(r) => 5 + r.reason.lines().count().clamp(1, 15) as u16,
        };
        let input_h = (ed_lines.len().clamp(1, 8) + 2) as u16;

        let rows = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Min(3), Constraint::Length(approval_h), Constraint::Length(queue_h), Constraint::Length(input_h), Constraint::Length(1)])
            .split(area);
        let rows = [rows[0], rows[2], rows[3], rows[4], rows[1]];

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
        if self.learn_ui.is_some() {
            self.draw_learn(f, rows[0]);
        }
        if self.sessions_ui.is_some() {
            self.draw_picker(f, rows[0]);
        }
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
        if approval_h > 0 {
            self.draw_approval(f, rows[4]);
        }
    }

    fn draw_conversation(&mut self, f: &mut Frame, area: Rect) {
        let inner = Rect { x: area.x + 1, width: area.width.saturating_sub(2), ..area };
        self.rects.conv = inner;
        let w = inner.width as usize;
        let push = |lines: &mut Vec<Line<'static>>, owner: &mut Vec<Option<String>>, l: Line<'static>, o: Option<String>| {
            lines.push(l);
            owner.push(o);
        };

        // Pass 1: (re)render items whose cache key changed; finished items are reused as-is.
        let mut cache = std::mem::take(&mut self.render_cache);
        cache.resize_with(self.items.len(), || None);
        for (idx, item) in self.items.iter().enumerate() {
            let key = self.item_key(item, w);
            if key.is_some() && cache[idx].as_ref().is_some_and(|c| c.0 == key) {
                continue;
            }
            let mut lines: Vec<Line<'static>> = vec![];
            let mut owner: Vec<Option<String>> = vec![];
            let mut slots: Vec<(usize, String)> = vec![];
            'item: {
            match item {
                Item::User { text, queued, images } => {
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
                    for img in images.iter().take(3) {
                        push(&mut lines, &mut owner, Line::styled(format!("  📎 {img}"), Style::default().fg(DIM)), None);
                        if self.picker.is_some() {
                            slots.push((lines.len(), img.clone()));
                            for _ in 0..IMG_ROWS {
                                push(&mut lines, &mut owner, Line::raw(""), None);
                            }
                        }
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
                    let Some(t) = self.tools.get(id) else { break 'item };
                    let (icon, st) = match t.status {
                        ToolStatus::Running => (SPINNER[self.tick % SPINNER.len()], Style::default().fg(ACCENT)),
                        ToolStatus::Ok => ("✓", Style::default().fg(OK)),
                        ToolStatus::Failed => ("✗", Style::default().fg(ERR)),
                    };
                    let selected = self.browsing && self.side_tool.as_deref() == Some(id.as_str());
                    let expanded = self.expanded.contains(id);
                    let summary = summarize_args(&t.arguments);
                    let (label, label_bg) = match t.name.as_str() {
                        "!" => (" $ you ".to_string(), WARN),
                        "compact" => (" ⟲ compact ".to_string(), REASON),
                        "agent" => (" ⧉ agent ".to_string(), ACCENT),
                        n => (format!(" {n} "), DIM),
                    };
                    let room = w.saturating_sub(label.chars().count() + 3);
                    let summary: String = summary.chars().take(room).collect();
                    let mut header = Line::from(vec![
                        Span::styled(format!("{icon}"), st),
                        Span::styled(label, Style::default().fg(Color::Black).bg(label_bg)),
                        Span::styled(format!(" {summary}"), Style::default().fg(CODE)),
                    ]);
                    if selected {
                        header = header.style(Style::default().bg(Color::Rgb(55, 60, 75)).add_modifier(Modifier::BOLD));
                        header.spans.insert(0, Span::styled("▶", Style::default().fg(ACCENT)));
                    }
                    push(&mut lines, &mut owner, header, Some(id.clone()));
                    if self.picker.is_some() {
                        for img in t.images.iter().take(2) {
                            push(&mut lines, &mut owner, Line::styled(format!("  🖼 {img}"), Style::default().fg(DIM)), Some(id.clone()));
                            slots.push((lines.len(), img.clone()));
                            for _ in 0..IMG_ROWS {
                                push(&mut lines, &mut owner, Line::raw(""), Some(id.clone()));
                            }
                        }
                    }
                    if expanded {
                        let body = if t.name == "compact" { t.output.clone() } else { t.diff.clone().unwrap_or_else(|| t.output.clone()) };
                        let all: Vec<&str> = body.trim_end().lines().collect();
                        for l in all.iter().take(400) {
                            for chunk in wrap(l, w.saturating_sub(4)) {
                                push(&mut lines, &mut owner, Line::from(vec![Span::styled("  │ ", Style::default().fg(DIM)), Span::raw(chunk)]), Some(id.clone()));
                            }
                        }
                        if all.len() > 400 {
                            push(&mut lines, &mut owner, Line::styled(format!("  … {} more lines in the side pane", all.len() - 400), Style::default().fg(DIM)), Some(id.clone()));
                        }
                        break 'item;
                    }
                    if t.name == "agent" && t.status != ToolStatus::Running {
                        let report = t.output.split("── report ──").nth(1).unwrap_or("").trim();
                        for l in report.lines().filter(|l| !l.trim().is_empty()).take(2) {
                            let s: String = l.chars().take(w.saturating_sub(2)).collect();
                            push(&mut lines, &mut owner, Line::from(vec![Span::raw("  "), Span::styled(s, Style::default().fg(DIM))]), Some(id.clone()));
                        }
                        break 'item;
                    }
                    if t.name == "compact" {
                        let words = t.output.split_whitespace().count();
                        push(
                            &mut lines,
                            &mut owner,
                            Line::styled(format!("  summary: {words} words (Ctrl+O or click to read)"), Style::default().fg(DIM).add_modifier(Modifier::ITALIC)),
                            Some(id.clone()),
                        );
                        break 'item;
                    }
                    if t.diff.is_some() || matches!(t.name.as_str(), "edit" | "write" | "read" | "skill") {
                        if t.status != ToolStatus::Running {
                            let first = if t.name == "read" && t.status == ToolStatus::Ok {
                                format!("{} lines", t.output.lines().filter(|l| !l.starts_with("[…")).count())
                            } else if t.name == "skill" && t.status == ToolStatus::Ok {
                                skill_result_summary(&t.output)
                            } else {
                                t.output.lines().next().unwrap_or("").to_string()
                            };
                            let s: String = first.chars().take(w.saturating_sub(2)).collect();
                            let st = if t.status == ToolStatus::Failed { ERR } else { DIM };
                            push(&mut lines, &mut owner, Line::from(vec![Span::raw("  "), Span::styled(s, Style::default().fg(st))]), Some(id.clone()));
                        }
                        break 'item;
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
                            Line::styled(format!("  … {} lines (Ctrl+O expand · click or Alt+↑ to inspect)", out_lines.len()), Style::default().fg(DIM).add_modifier(Modifier::ITALIC)),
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
            cache[idx] = Some((key, lines, owner, slots));
        }
        let counts: Vec<usize> = cache.iter().map(|c| c.as_ref().map_or(0, |c| c.1.len())).collect();
        let total: usize = counts.iter().sum();
        let h = inner.height as usize;
        let max_scroll = total.saturating_sub(h);
        if self.scroll_to_selected {
            self.scroll_to_selected = false;
            if let Some(sel) = self.side_tool.clone() {
                let mut base = 0;
                for (i, c) in cache.iter().enumerate() {
                    if let Some(pos) = c.as_ref().and_then(|c| c.2.iter().position(|o| o.as_deref() == Some(sel.as_str()))) {
                        let idx = base + pos;
                        if idx < self.conv_top || idx >= self.conv_top + h {
                            let want_top = idx.saturating_sub(h / 3).min(max_scroll);
                            self.conv_scroll = max_scroll - want_top;
                        }
                        break;
                    }
                    base += counts[i];
                }
            }
        }
        self.conv_scroll = self.conv_scroll.min(max_scroll);
        let top = max_scroll - self.conv_scroll;
        self.conv_top = top;
        // Pass 2: materialize only the visible lines.
        let mut visible: Vec<Line<'static>> = Vec::with_capacity(h);
        let mut vis_owner: Vec<Option<String>> = Vec::with_capacity(h);
        let mut slots: Vec<(usize, String)> = vec![];
        let mut base = 0;
        for (i, c) in cache.iter().enumerate() {
            let n = counts[i];
            if let Some(c) = c {
                if base + n > top && base < top + h {
                    let (from, to) = (top.saturating_sub(base), (top + h - base).min(n));
                    visible.extend(c.1[from..to].iter().cloned());
                    vis_owner.extend(c.2[from..to].iter().cloned());
                }
                for (r, path) in &c.3 {
                    let at = base + r;
                    if at >= top && at < top + h {
                        slots.push((at, path.clone()));
                    }
                }
            }
            base += n;
        }
        self.render_cache = cache;
        self.line_owner = vis_owner; // indexed from the first visible row
        f.render_widget(Paragraph::new(visible), inner);
        // Inline images: draw those whose reserved rows are fully on screen.
        for (start, path) in &slots {
            if *start >= top && start + IMG_ROWS <= top + h {
                let r = Rect { x: inner.x + 2, y: inner.y + (start - top) as u16, width: inner.width.saturating_sub(2).min(72), height: IMG_ROWS as u16 };
                self.draw_image(f, r, path);
            }
        }
        self.img_slots = slots;
        if self.conv_scroll > 0 {
            let tag = format!(" ↓ {} more ", self.conv_scroll);
            let r = Rect { x: inner.right().saturating_sub(tag.len() as u16 + 1), y: inner.bottom().saturating_sub(1), width: tag.len() as u16, height: 1 };
            f.render_widget(Paragraph::new(Span::styled(tag, Style::default().fg(Color::Black).bg(WARN))), r);
        }
    }

    /// Cache key of an item's rendering; None = always re-render (running tools: spinner).
    fn item_key(&self, item: &Item, w: usize) -> Option<u64> {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        (w, self.picker.is_some()).hash(&mut h);
        match item {
            Item::User { text, queued, images } => (0u8, text, queued, images).hash(&mut h),
            Item::Reasoning(r) => (1u8, r, self.show_reasoning).hash(&mut h),
            Item::Assistant(t) => (2u8, t).hash(&mut h),
            Item::Notice(n) => (3u8, n).hash(&mut h),
            Item::Error(e) => (4u8, e).hash(&mut h),
            Item::Tool(id) => {
                let t = self.tools.get(id)?;
                if t.status == ToolStatus::Running {
                    return None;
                }
                let selected = self.browsing && self.side_tool.as_deref() == Some(id.as_str());
                let status = match t.status {
                    ToolStatus::Ok => 0u8,
                    ToolStatus::Failed => 1,
                    ToolStatus::Running => 2,
                };
                (5u8, id, status, &t.output, t.diff.is_some(), &t.images, selected, self.expanded.contains(id)).hash(&mut h);
            }
        }
        Some(h.finish())
    }

    fn draw_image(&mut self, f: &mut Frame, r: Rect, path: &str) {
        let Some(picker) = &self.picker else { return };
        let entry = self.img_cache.entry(path.to_string()).or_insert_with(|| ql_core::vision::open(path).ok().map(|img| picker.new_resize_protocol(img)));
        match entry {
            Some(proto) => f.render_stateful_widget(ratatui_image::StatefulImage::default(), r, proto),
            None => f.render_widget(Paragraph::new(Span::styled("(cannot display image)", Style::default().fg(ERR))), r),
        }
    }

    fn draw_jobs(&self, f: &mut Frame, area: Rect) {
        f.render_widget(Clear, area);
        let block = Block::default()
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(DIM))
            .title(Line::styled(" background jobs ", Style::default().fg(ACCENT).add_modifier(Modifier::BOLD)))
            .title(Line::styled(" /jobs cancel N · F3 ", Style::default().fg(DIM)).right_aligned());
        let inner = block.inner(area);
        f.render_widget(block, area);
        let w = inner.width as usize;
        let mut lines: Vec<Line> = vec![];
        if self.jobs.is_empty() {
            lines.push(Line::styled("No background jobs. The agent starts them with shell background: true.", Style::default().fg(DIM)));
        }
        for j in self.jobs.values().rev() {
            let running = j.status == ql_core::jobs::JobStatus::Running;
            let color = match j.status {
                ql_core::jobs::JobStatus::Running => ACCENT,
                ql_core::jobs::JobStatus::Done(0) => OK,
                _ => ERR,
            };
            let icon = if running { SPINNER[self.tick % SPINNER.len()] } else if j.status == ql_core::jobs::JobStatus::Done(0) { "✓" } else { "✗" };
            lines.push(Line::from(vec![
                Span::styled(format!("{icon} #{} ", j.id), Style::default().fg(color).add_modifier(Modifier::BOLD)),
                Span::styled(ql_core::jobs::status_label(j), Style::default().fg(color)),
            ]));
            for l in wrap(&format!("$ {}", j.command), w).into_iter().take(2) {
                lines.push(Line::styled(l, Style::default().fg(CODE)));
            }
            // Live tail from the log file (last few lines).
            let tail: Vec<String> = std::fs::read(&j.log)
                .ok()
                .map(|b| {
                    let s = String::from_utf8_lossy(&b[b.len().saturating_sub(2048)..]).to_string();
                    s.lines().rev().take(if running { 6 } else { 2 }).map(String::from).collect::<Vec<_>>().into_iter().rev().collect()
                })
                .unwrap_or_default();
            for l in tail {
                let s: String = l.chars().take(w.saturating_sub(2)).collect();
                lines.push(Line::styled(format!("  {s}"), Style::default().fg(DIM)));
            }
            lines.push(Line::raw(""));
        }
        f.render_widget(Paragraph::new(lines.into_iter().take(inner.height as usize).collect::<Vec<_>>()), inner);
    }

    fn draw_side(&mut self, f: &mut Frame, area: Rect) {
        if self.side_jobs {
            self.rects.side_close = Some(Rect { x: area.right().saturating_sub(4), y: area.y, width: 3, height: 1 });
            return self.draw_jobs(f, area);
        }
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
        let mut inner = block.inner(area);
        f.render_widget(block, area);
        self.rects.side_close = Some(Rect { x: area.right().saturating_sub(4), y: area.y, width: 3, height: 1 });
        // Image preview at the top of the side pane.
        let preview = tool.and_then(|(_, t)| t.images.first().cloned()).filter(|_| self.picker.is_some());
        if let Some(img) = preview {
            let ih = (inner.height / 2).clamp(6, 24);
            let r = Rect { height: ih, ..inner };
            self.draw_image(f, r, &img);
            inner = Rect { y: inner.y + ih + 1, height: inner.height.saturating_sub(ih + 1), ..inner };
        }
        let tool = self.side_tool.as_ref().and_then(|id| self.tools.get(id).map(|t| (id, t)));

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
            Some((_, t)) if t.name == "compact" => {
                let th = crate::markdown::Theme { accent: ACCENT, code: CODE, dim: DIM };
                lines.extend(crate::markdown::render(&t.output, w, &th));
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

    fn draw_approval(&self, f: &mut Frame, area: Rect) {
        let Some(req) = self.approvals.front() else { return };
        let more = if self.approvals.len() > 1 { format!(" (+{} more)", self.approvals.len() - 1) } else { String::new() };
        let block = Block::default()
            .borders(Borders::ALL)
            .border_type(BorderType::Double)
            .border_style(Style::default().fg(ERR))
            .title(Line::styled(format!(" ⚠ {} wants to run{more} ", if req.agent == "main" { "the agent".to_string() } else { format!("subagent \"{}\"", req.agent) }), Style::default().fg(ERR).add_modifier(Modifier::BOLD)));
        let inner = block.inner(area);
        f.render_widget(Clear, area);
        f.render_widget(block, area);
        let w = inner.width as usize;
        let cmd: String = req.command.replace('\n', " ⏎ ").chars().take(w.saturating_sub(4) * 2).collect();
        let mut lines: Vec<Line> = wrap(&format!("$ {cmd}"), w).into_iter().take(2).map(|l| Line::styled(l, Style::default().fg(CODE).add_modifier(Modifier::BOLD))).collect();
        let reason: Vec<&str> = req.reason.lines().collect();
        for (i, l) in reason.iter().take(15).enumerate() {
            let text: String = if i == 14 && reason.len() > 15 { format!("… {} more lines", reason.len() - 14) } else { l.chars().take(w).collect() };
            let color = if l.starts_with("+ ") { OK } else if l.starts_with("- ") { ERR } else { WARN };
            lines.push(Line::styled(text, Style::default().fg(color)));
        }
        lines.push(Line::from(vec![
            Span::styled(" y ", Style::default().fg(Color::Black).bg(OK)),
            Span::raw(" allow once   "),
            Span::styled(" a ", Style::default().fg(Color::Black).bg(WARN)),
            Span::raw(" allow this for the session   "),
            Span::styled(" n ", Style::default().fg(Color::Black).bg(ERR)),
            Span::raw(" deny (Esc)"),
        ]));
        f.render_widget(Paragraph::new(lines), inner);
    }

    fn draw_queue(&self, f: &mut Frame, area: Rect) {
        if !self.attachments.is_empty() && self.queue.is_empty() {
            let mut spans = vec![Span::styled(" attachments: ", Style::default().fg(ACCENT).add_modifier(Modifier::BOLD))];
            for a in &self.attachments {
                let name = a.rsplit(['/', '\\']).next().unwrap_or(a);
                spans.push(Span::styled(format!(" 📎 {name} "), Style::default().fg(Color::Black).bg(ACCENT)));
                spans.push(Span::raw(" "));
            }
            spans.push(Span::styled(" sent with your next message · /detach to remove", Style::default().fg(DIM)));
            f.render_widget(Paragraph::new(Line::from(spans)), area);
            return;
        }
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
        let shell_mode = self.editor.text().trim_start().starts_with('!');
        let border = if shell_mode { CODE } else if busy { WARN } else { ACCENT };
        let block = Block::default().borders(Borders::ALL).border_type(BorderType::Rounded).border_style(Style::default().fg(border));
        let inner = block.inner(area);
        f.render_widget(block, area);
        let inner = Rect { x: inner.x + 1, width: inner.width.saturating_sub(1), ..inner };
        let h = inner.height as usize;
        let top = cursor.0.saturating_sub(h.saturating_sub(1));
        let text: Vec<Line> = if self.editor.is_empty() {
            vec![Line::styled(
                if busy { "prompt — type to queue it for the agent's next step…" } else { "prompt — !cmd runs a shell command · /help" },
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
            AgentState::Compacting => (format!("{spin} compacting context"), REASON),
            AgentState::Digesting => (format!("{spin} writing session digest… (Ctrl+C to skip)"), REASON),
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
        let ctx = if self.ctx_limit > 0 {
            let pct = (self.ctx_used * 100 / self.ctx_limit).min(100);
            let filled = (pct as usize * 8).div_ceil(100).min(8);
            let bar = format!("{}{}", "▰".repeat(filled), "▱".repeat(8 - filled));
            let color = if pct >= 85 { ERR } else if pct >= 60 { WARN } else { DIM };
            Span::styled(format!(" ctx {}/{} {bar} ", fmt_k(self.ctx_used), fmt_k(self.ctx_limit)), Style::default().fg(color))
        } else {
            Span::raw("")
        };
        let left = vec![
            Span::styled(" qwenlake ", Style::default().fg(Color::Black).bg(ACCENT).add_modifier(Modifier::BOLD)),
            Span::styled(format!(" {} ", self.model), Style::default().fg(ACCENT)),
            Span::styled(format!("· {} ", self.provider), Style::default().fg(DIM)),
            Span::styled(format!(" {state} "), Style::default().fg(color).add_modifier(Modifier::BOLD)),
            Span::styled(night_tag, Style::default().fg(REASON)),
            ctx,
            Span::styled(if self.voice_status.is_empty() { String::new() } else { format!(" {} ", self.voice_status) }, Style::default().fg(ERR).add_modifier(Modifier::BOLD)),
            Span::styled(
                if self.skills_loaded.is_empty() {
                    String::new()
                } else {
                    format!(
                        " skills: {} ",
                        self.skills_loaded.iter().map(|(n, t)| format!("{n} {}", fmt_k(*t as u64))).collect::<Vec<_>>().join(", ")
                    )
                },
                Style::default().fg(OK),
            ),
        ];
        let quit_hint = if self.quit_armed.is_some() { " press Ctrl+C again to quit " } else { "" };
        let quota = if self.quota.is_empty() { String::new() } else { format!("{} · ", self.quota) };
        let running = self.jobs.values().filter(|j| j.status == ql_core::jobs::JobStatus::Running).count();
        let quota = if running > 0 { format!("⚙ {running} job{} · {quota}", if running == 1 { "" } else { "s" }) } else { quota };
        // The left side up to the state must stay readable; drop right-side details (session id,
        // token counts, quota) as the terminal gets narrower. The quit hint is never dropped.
        // name, model, provider, state, night tag, context meter
        let essential: usize = left.iter().take(6).map(|s| s.content.chars().count()).sum::<usize>() + 1;
        let avail = (area.width as usize).saturating_sub(essential);
        let tokens = format!("in {} (cached {}) · out {}", fmt_k(u.prompt_tokens), fmt_k(u.cached_tokens), fmt_k(u.completion_tokens));
        let quota_only = quota.trim_end_matches(" · ").to_string();
        let right = [
            format!("{quit_hint} {quota}{tokens} · {} ", &self.session),
            format!("{quit_hint} {quota}{tokens} "),
            format!("{quit_hint} {quota_only} "),
            format!("{quit_hint} "),
        ]
        .into_iter()
        .find(|r| r.chars().count() <= avail)
        .unwrap_or_else(|| quit_hint.to_string());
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

fn skill_result_summary(out: &str) -> String {
    if out.starts_with("<skill ") {
        format!("loaded (~{} tokens)", fmt_k((out.len() as f64 / 3.5) as u64))
    } else if out.starts_with("Skills matching") {
        let names: Vec<&str> = out.lines().filter_map(|l| l.strip_prefix("- ")).map(|l| l.split([' ', ':']).next().unwrap_or("")).collect();
        format!("{} found: {}", names.len(), names.join(", "))
    } else {
        out.lines().next().unwrap_or("").to_string()
    }
}

/// Whether a character key types text. Ctrl+letter keys are commands, but Windows reports AltGr
/// (`@ \ { } [ ] $ €` on most European layouts) as Ctrl+Alt: those carry the produced character.
pub(crate) fn is_text_key(c: char, m: KeyModifiers) -> bool {
    !m.contains(KeyModifiers::CONTROL) || (m.contains(KeyModifiers::ALT) && !c.is_ascii_alphabetic())
}

/// Existing image files referenced in text: `@path`, bare or quoted paths, `file://` URIs.
fn image_paths(text: &str) -> Vec<String> {
    let mut out = vec![];
    for raw in text.split_whitespace() {
        let t = raw.trim_matches(['\'', '"', ',', ';', ')', '(']);
        let t = t.strip_prefix('@').unwrap_or(t);
        let t = t.strip_prefix("file://").unwrap_or(t);
        let t = t.replace("%20", " ");
        let lower = t.to_ascii_lowercase();
        if [".png", ".jpg", ".jpeg", ".webp", ".gif", ".bmp"].iter().any(|e| lower.ends_with(e)) {
            let p = if t.starts_with("~/") { dirs::home_dir().map(|h| h.join(&t[2..]).display().to_string()).unwrap_or(t.clone()) } else { t.clone() };
            let abs = std::fs::canonicalize(&p).ok().filter(|p| p.is_file());
            if let Some(a) = abs {
                out.push(plain_path(a).display().to_string());
            }
        }
    }
    out
}

/// `canonicalize` on Windows returns verbatim paths (`\\?\C:\…`, `\\?\UNC\server\share\…`); give the
/// ordinary form for display, the model and other programs. Unchanged elsewhere.
fn plain_path(p: std::path::PathBuf) -> std::path::PathBuf {
    #[cfg(windows)]
    if let Some(s) = p.to_str() {
        if let Some(rest) = s.strip_prefix(r"\\?\UNC\") {
            return format!(r"\\{rest}").into();
        }
        if let Some(rest) = s.strip_prefix(r"\\?\")
            && rest.as_bytes().get(1) == Some(&b':')
        {
            return rest.into();
        }
    }
    p
}

fn summarize_args(args: &str) -> String {
    match serde_json::from_str::<serde_json::Value>(args) {
        Ok(v) if v.get("task").is_some() => v["description"].as_str().unwrap_or("subagent").to_string(),
        Ok(v) if v.get("action").is_some() => {
            let a = v["action"].as_str().unwrap_or("");
            let arg = v.get("name").or_else(|| v.get("query")).and_then(|x| x.as_str()).unwrap_or("");
            format!("{a} {arg}")
        }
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
            compact_at: 160_000,
            keep_recent_tokens: 20_000,
            cache_ttl_secs: 300,
            parallel_tools: true,
            tool_concurrency: 3,
            skills: None,
            skill_hint_min_score: None,
            memory: None,
            embeddings: None,
            subagent: None,
            max_steps: None,
            role_prompt: None,
            shared_embedder: None,
            mcp_pool: None,
            safety: None,
            approvals: None,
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
        app.on_core(Event::UserMessage { text: "rename the greeting".into(), source: UserSource::Typed, images: vec![] });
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

    fn alt(code: KeyCode) -> TermEvent {
        TermEvent::Key(KeyEvent { code, modifiers: KeyModifiers::ALT, kind: KeyEventKind::Press, state: KeyEventState::NONE })
    }
    fn ctrl(c: char) -> TermEvent {
        TermEvent::Key(KeyEvent { code: KeyCode::Char(c), modifiers: KeyModifiers::CONTROL, kind: KeyEventKind::Press, state: KeyEventState::NONE })
    }

    #[test]
    fn browse_expand_compact_and_user_shell() {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = App::new(tx, "qwen4-max".into(), "mock".into());
        let mut term = Terminal::new(TestBackend::new(120, 40)).unwrap();
        for (id, cmd, out) in [("a", "ls -la", "file1\nfile2\nfile3\nfile4\nfile5"), ("b", "cargo build", "Compiling x\nFinished")] {
            app.on_core(Event::ToolStarted { call_id: id.into(), name: "shell".into(), arguments: format!(r#"{{"command":"{cmd}"}}"#) });
            app.on_core(Event::ToolFinished { call_id: id.into(), is_error: false, output: out.into(), diff: None });
        }
        app.on_core(Event::Compacted { call_id: "compact-x".into(), summary: "## Goal\nShip it.\n## Next steps\n1. Test.".into(), before: 150_000, after: 22_000 });
        app.on_core(Event::Context { used: 22_000, limit: 160_000 });

        app.on_term(alt(KeyCode::Up)); // selects most recent (compaction)
        app.on_term(alt(KeyCode::Up)); // cargo build
        app.on_term(alt(KeyCode::Up)); // ls -la
        app.on_term(ctrl('o')); // expand it inline
        term.draw(|f| app.draw(f)).unwrap();
        let sc = screen(&term);
        if let Ok(p) = std::env::var("QL_DUMP_SCREEN3") { std::fs::write(p, &sc).unwrap(); }
        assert!(sc.contains("▶"), "selected tool is marked");
        assert!(sc.contains("│ file5"), "expanded output shown inline");
        assert!(sc.contains("⟲ compact"));
        assert!(sc.contains("ctx 22.0k/160.0k"));

        type_str(&mut app, "!echo hi");
        app.on_term(key(KeyCode::Enter));
        let mut got = None;
        while let Ok(c) = rx.try_recv() {
            if let Command::UserShell(c) = c { got = Some(c); }
        }
        assert_eq!(got.as_deref(), Some("echo hi"));
    }

    #[test]
    fn renders_skill_calls_and_loaded_skills() {
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = App::new(tx, "qwen4-max".into(), "mock".into());
        let mut term = Terminal::new(TestBackend::new(120, 20)).unwrap();
        app.on_core(Event::ToolStarted { call_id: "s1".into(), name: "skill".into(), arguments: r#"{"action":"search","query":"nfs stale handle"}"#.into() });
        app.on_core(Event::ToolFinished { call_id: "s1".into(), is_error: false, output: "Skills matching \"x\" (best first):\n\n- nfs-debug (user, ~300 tokens): Debug NFS.\n- zfs-pools (user, ~200 tokens): ZFS.\n".into(), diff: None });
        app.on_core(Event::ToolStarted { call_id: "s2".into(), name: "skill".into(), arguments: r#"{"action":"load","name":"nfs-debug"}"#.into() });
        app.on_core(Event::ToolFinished { call_id: "s2".into(), is_error: false, output: format!("<skill name=\"nfs-debug\">{}</skill>", "x".repeat(3500)), diff: None });
        app.on_core(Event::SkillsChanged(vec![("nfs-debug".into(), 1000)]));
        app.on_core(Event::SkillHint(vec!["nfs-debug".into()]));
        term.draw(|f| app.draw(f)).unwrap();
        let sc = screen(&term);
        assert!(sc.contains("skill  search nfs stale handle"), "{sc}");
        assert!(sc.contains("2 found: nfs-debug, zfs-pools"));
        assert!(sc.contains("loaded (~1.0k tokens)"));
        assert!(sc.contains("skills: nfs-debug 1.0k"));
        assert!(sc.contains("suggested to the agent: nfs-debug"));
    }

    #[test]
    fn renders_generated_image_inline_and_in_side_pane() {
        let img = std::env::temp_dir().join(format!("ql-ui-img-{}.png", std::process::id()));
        image::RgbImage::from_pixel(64, 64, image::Rgb([220, 30, 30])).save(&img).unwrap();
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = App::new(tx, "qwen4-max".into(), "mock".into());
        app.picker = Some(ratatui_image::picker::Picker::halfblocks());
        let mut term = Terminal::new(TestBackend::new(110, 40)).unwrap();
        app.on_core(Event::ToolStarted { call_id: "g1".into(), name: "shell".into(), arguments: r#"{"command":"qwenlake gen image \"red square\""}"#.into() });
        app.on_core(Event::ToolFinished { call_id: "g1".into(), is_error: false, output: format!("[artifact] {}\n1 image(s)\n[exit code: 0]", img.display()), diff: None });
        term.draw(|f| app.draw(f)).unwrap();
        let sc = screen(&term);
        assert!(sc.contains("🖼"), "{sc}");
        assert!(sc.contains('▀') || sc.contains('▄') || sc.contains('█'), "image should render as half-blocks:\n{sc}");
        // the image cell colors come from the picture
        let buf = term.backend().buffer();
        let red = (0..buf.area.height).flat_map(|y| (0..buf.area.width).map(move |x| (x, y))).any(|(x, y)| matches!(buf[(x, y)].fg, Color::Rgb(r, g, _) if r > 180 && g < 80));
        assert!(red, "expected red image cells");
        let _ = std::fs::remove_file(img);
    }

    #[test]
    fn voice_plumbing_turn_answer_keys_and_dictation() {
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = App::new(tx, "qwen4-max".into(), "mock".into());
        app.on_core(Event::UserMessage { text: "check disk".into(), source: UserSource::Typed, images: vec![] });
        app.on_core(Event::State(AgentState::Responding));
        app.on_core(Event::TextDelta("Running df.".into()));
        app.on_core(Event::AssistantDone { interrupted: false });
        app.on_core(Event::State(AgentState::RunningTool("shell".into())));
        app.on_core(Event::TextDelta("You have 180 GB free.".into()));
        app.on_core(Event::AssistantDone { interrupted: false });
        assert!(app.turn_done.is_none(), "turn not finished yet");
        app.on_core(Event::State(AgentState::Idle));
        assert_eq!(app.turn_done.take().as_deref(), Some("You have 180 GB free."));

        app.on_term(key(KeyCode::F(4)));
        assert_eq!(app.voice_action.take(), Some(crate::voice::Action::ToggleDictation));
        type_str(&mut app, "/voice");
        app.on_term(key(KeyCode::Enter));
        assert_eq!(app.voice_action.take(), Some(crate::voice::Action::ToggleRealtime));
        type_str(&mut app, "please");
        app.insert_dictation("list the files");
        assert_eq!(app.editor.text(), "please list the files");
    }

    #[test]
    fn approval_prompt_is_modal_and_answers() {
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = App::new(tx, "qwen4-max".into(), "mock".into());
        let (rtx, mut rrx) = tokio::sync::oneshot::channel();
        app.push_approval(ql_core::safety::ApprovalRequest {
            command: "rm -rf /srv/old-backups".into(),
            reason: "recursive delete outside the project folder: /srv/old-backups".into(),
            agent: "main".into(),
            respond: rtx,
        });
        let mut term = Terminal::new(TestBackend::new(100, 30)).unwrap();
        term.draw(|f| app.draw(f)).unwrap();
        let sc = screen(&term);
        assert!(sc.contains("wants to run") && sc.contains("$ rm -rf /srv/old-backups") && sc.contains("allow once"), "{sc}");
        // Typing that was already in flight when the prompt appeared does nothing.
        type_str(&mut app, "yes, also");
        assert!(app.editor.is_empty());
        assert!(rrx.try_recv().is_err(), "no decision yet");
        // After the guard period, keys answer; other keys are swallowed while the prompt is open.
        app.approval_shown = Some(Instant::now() - std::time::Duration::from_secs(1));
        type_str(&mut app, "x");
        assert!(app.editor.is_empty());
        app.on_term(key(KeyCode::Char('n')));
        assert_eq!(rrx.try_recv().unwrap(), ql_core::safety::Decision::Deny);
    }

    #[test]
    fn jobs_view_and_status() {
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = App::new(tx, "qwen4-max".into(), "mock".into());
        let job = |id, status| ql_core::jobs::JobInfo {
            id,
            command: format!("cargo build --release # {id}"),
            started: Instant::now(),
            ended: None,
            status,
            log: std::path::PathBuf::from("/nonexistent/job.log"),
            tail: Default::default(),
        };
        app.on_core(Event::JobUpdate(job(1, ql_core::jobs::JobStatus::Running)));
        app.on_core(Event::JobUpdate(job(2, ql_core::jobs::JobStatus::Done(0))));
        app.on_term(key(KeyCode::F(3)));
        let mut term = Terminal::new(TestBackend::new(110, 30)).unwrap();
        term.draw(|f| app.draw(f)).unwrap();
        let sc = screen(&term);
        assert!(sc.contains("background jobs") && sc.contains("#1 running") && sc.contains("#2 done"), "{sc}");
        assert!(sc.contains("⚙ 1 job"), "status bar shows running jobs");
    }

    #[test]
    fn attachments_from_at_path_and_paste() {
        #[cfg(windows)]
        {
            assert_eq!(plain_path(r"\\?\C:\a\b.png".into()), std::path::PathBuf::from(r"C:\a\b.png"));
            assert_eq!(plain_path(r"\\?\UNC\srv\share\b.png".into()), std::path::PathBuf::from(r"\\srv\share\b.png"));
            assert_eq!(plain_path(r"\\?\Volume{x}\b.png".into()), std::path::PathBuf::from(r"\\?\Volume{x}\b.png"));
        }
        let img = std::env::temp_dir().join(format!("ql-attach-{}.png", std::process::id()));
        image::RgbImage::from_pixel(8, 8, image::Rgb([0, 200, 0])).save(&img).unwrap();
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = App::new(tx, "qwen4-max".into(), "mock".into());
        // dragged-in path (quoted) becomes an attachment, not text
        app.on_term(TermEvent::Paste(format!("'{}' ", img.display())));
        assert!(app.editor.is_empty());
        type_str(&mut app, "what is in this picture?");
        app.on_term(key(KeyCode::Enter));
        match rx.try_recv().unwrap() {
            Command::SubmitWithImages(t, imgs) => {
                assert_eq!(t, "what is in this picture?");
                assert_eq!(imgs, vec![plain_path(std::fs::canonicalize(&img).unwrap()).display().to_string()]);
                assert!(!imgs[0].starts_with(r"\\?\"), "{}", imgs[0]);
            }
            other => panic!("unexpected {other:?}"),
        }
        // @path inside a message
        type_str(&mut app, &format!("compare with @{}", img.display()));
        app.on_term(key(KeyCode::Enter));
        assert!(matches!(rx.try_recv().unwrap(), Command::SubmitWithImages(_, i) if i.len() == 1));
        // plain text with a non-existent path stays text
        type_str(&mut app, "see @/nonexistent/x.png");
        app.on_term(key(KeyCode::Enter));
        assert!(matches!(rx.try_recv().unwrap(), Command::Submit(_)));
        let _ = std::fs::remove_file(img);
    }

    #[test]
    fn session_picker_filters_and_resumes() {
        let root = std::env::temp_dir().join(format!("ql-picker-{}", std::process::id()));
        let (sd, kd) = (root.join("s"), root.join("k"));
        std::fs::create_dir_all(&sd).unwrap();
        for (id, first) in [("aaa111", "fix the nfs mount on nas01"), ("bbb222", "write release notes")] {
            let start = serde_json::json!({"type":"session_start","id":id,"created_at":"2026-12-01T10:00:00Z","cwd":"/w","host":"h","os":"linux","model":"m","metadata":{"project":"github.com/x/ops"}});
            let user = serde_json::json!({"type":"user","id":"u","text":first,"source":"typed"});
            std::fs::write(sd.join(format!("2026-{id}.jsonl")), format!("{start}\n{user}\n")).unwrap();
        }
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = App::new(tx, "qwen4-max".into(), "mock".into());
        app.paths = Some(crate::MemPaths { sessions: sd.clone(), knowledge: kd, sync: false });
        type_str(&mut app, "/sessions");
        app.on_term(key(KeyCode::Enter));
        type_str(&mut app, "nfs");
        let mut term = Terminal::new(TestBackend::new(120, 30)).unwrap();
        term.draw(|f| app.draw(f)).unwrap();
        let sc = screen(&term);
        assert!(sc.contains("filter: nfs") && sc.contains("fix the nfs mount") && !sc.contains("release notes"), "{sc}");
        app.on_term(key(KeyCode::Enter));
        assert!(app.quit);
        assert!(app.resume_request.as_ref().unwrap().to_string_lossy().contains("aaa111"));
        let _ = std::fs::remove_dir_all(root);
    }

    /// Long-session render benchmark: `cargo test -p ql-tui --release bench_long -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn bench_long_session_frame() {
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = App::new(tx, "qwen4-max".into(), "mock".into());
        for i in 0..500 {
            app.on_core(Event::UserMessage { text: format!("question {i}: please look at the build and fix the failing test"), source: UserSource::Typed, images: vec![] });
            app.on_core(Event::ReasoningDelta("Let me inspect the files first, then run the tests and check the error output carefully. ".repeat(4)));
            app.on_core(Event::ToolStarted { call_id: format!("c{i}"), name: "shell".into(), arguments: r#"{"command":"cargo test 2>&1 | tail -20"}"#.into() });
            app.on_core(Event::ToolFinished { call_id: format!("c{i}"), is_error: false, output: "running 12 tests\ntest a ... ok\ntest b ... ok\n[exit code: 0]".into(), diff: None });
            app.on_core(Event::TextDelta(format!("## Result {i}\n\nThe **build** passes now. Changes:\n\n- fixed `parse_config`\n- added a test\n\n```rust\nfn main() {{ println!(\"ok\"); }}\n```\n\n| file | change |\n|---|---|\n| src/lib.rs | +3 -1 |\n")));
            app.on_core(Event::AssistantDone { interrupted: false });
        }
        let mut term = Terminal::new(TestBackend::new(140, 45)).unwrap();
        term.draw(|f| app.draw(f)).unwrap(); // warm-up
        let t = Instant::now();
        let n = 20;
        for k in 0..n {
            app.on_tick();
            if k % 2 == 0 { app.conv_scroll += 3; }
            term.draw(|f| app.draw(f)).unwrap();
        }
        let per = t.elapsed() / n;
        eprintln!("items: {} · frame: {per:?}", app.items.len());
    }

    #[test]
    fn learnings_review_accepts_checked() {
        let k = std::env::temp_dir().join(format!("ql-learnui-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&k);
        let meta = ql_memory::files::DigestMeta {
            session: "s9".into(),
            title: "Upgrade postgres".into(),
            tags: vec!["postgres".into()],
            started: "2026-12-05T10:00:00Z".into(),
            written: chrono::Utc::now().to_rfc3339(),
            ..Default::default()
        };
        ql_memory::files::write_digest(&k, &meta, "## Goal\nx\n## Learned\n- [postgres, db01] pg_upgrade on db01 needs --link to fit on the data disk.\n- [postgres] The app pool reconnects only after a full service restart.").unwrap();
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = App::new(tx, "qwen4-max".into(), "mock".into());
        app.paths = Some(crate::MemPaths { sessions: k.join("s"), knowledge: k.clone(), sync: false });
        type_str(&mut app, "/learnings");
        app.on_term(key(KeyCode::Enter));
        let mut term = Terminal::new(TestBackend::new(120, 30)).unwrap();
        term.draw(|f| app.draw(f)).unwrap();
        let sc = screen(&term);
        assert!(sc.contains("proposed learnings (2)") && sc.contains("[x] [postgres, db01]"), "{sc}");
        app.on_term(key(KeyCode::Down));
        app.on_term(key(KeyCode::Char(' '))); // uncheck the second
        app.on_term(key(KeyCode::Enter));
        let ls = ql_memory::files::learning_files(&k);
        assert_eq!(ls.len(), 1);
        assert!(ql_memory::files::read_learning(&ls[0]).unwrap().fact.contains("--link"));
        assert!(ql_memory::proposals::pending(&k).is_empty(), "the unchecked one is dismissed");
        assert!(std::iter::from_fn(|| rx.try_recv().ok()).any(|c| matches!(c, Command::MemoryChanged)));
        let _ = std::fs::remove_dir_all(k);
    }

    #[test]
    fn ctrl_c_twice_quits_even_when_busy() {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = App::new(tx, "qwen4-max".into(), "mock".into());
        app.on_core(Event::State(AgentState::RunningTool("shell".into())));
        let ctrl_c = TermEvent::Key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL));
        app.on_term(ctrl_c.clone());
        assert!(matches!(rx.try_recv(), Ok(Command::Cancel)) && !app.quit);
        app.on_term(ctrl_c.clone());
        assert!(app.quit, "second Ctrl+C while busy quits");
        // while exiting: first press skips the digest, second leaves immediately
        app.exiting = true;
        app.on_term(ctrl_c.clone());
        assert!(!app.force_exit);
        app.on_term(ctrl_c);
        assert!(app.force_exit);
    }

    #[test]
    fn status_bar_never_hides_the_state() {
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = App::new(tx, "qwen4-max".into(), "mock".into());
        app.quota = "credits 31% left · resets 12-08 18:00".into();
        for width in [70u16, 90, 120, 200] {
            let mut term = Terminal::new(TestBackend::new(width, 20)).unwrap();
            term.draw(|f| app.draw(f)).unwrap();
            let sc = screen(&term);
            let status = sc.lines().last().unwrap_or("");
            assert!(status.contains("ready"), "width {width}: {status}");
        }
        let mut term = Terminal::new(TestBackend::new(200, 20)).unwrap();
        term.draw(|f| app.draw(f)).unwrap();
        assert!(screen(&term).contains("credits 31% left"), "wide terminals still show the quota");
    }
}
