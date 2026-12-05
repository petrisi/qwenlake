//! qwenlake core: session log, context projection, agent turn loop with queue and cancellation.
//! The core never depends on the UI: it takes `Command`s and emits `Event`s.

pub mod fileops;
pub mod log;
pub mod sessions;
pub mod tools;

use log::{Entry, SessionLog, UserSource, new_id, project};
use ql_provider::{ChatRequest, Provider, StreamEvent, ToolCall, Usage, models};
use std::collections::{BTreeMap, VecDeque};
use std::path::PathBuf;
use std::sync::Arc;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;
use tools::ShellKind;

#[derive(Debug, Clone)]
pub enum Command {
    Submit(String),
    Cancel,
    /// Remove a queued message by index.
    RemoveQueued(usize),
    /// Remove the most recently queued message and hand it back to the editor.
    PopQueued,
    /// Continue sending queued messages after a cancel paused the queue.
    ResumeQueue,
    SetModel(String),
    Shutdown,
}

#[derive(Debug, Clone, PartialEq)]
pub enum AgentState {
    Idle,
    Waiting,
    Thinking,
    Responding,
    RunningTool(String),
}

#[derive(Debug, Clone)]
pub enum Event {
    SessionStarted { id: String, path: Option<PathBuf>, model: String },
    /// Entries of a resumed session, for rebuilding the transcript.
    History(Vec<Entry>),
    State(AgentState),
    UserMessage { text: String, source: UserSource },
    ReasoningDelta(String),
    TextDelta(String),
    AssistantDone { interrupted: bool },
    ToolStarted { call_id: String, name: String, arguments: String },
    ToolOutput { call_id: String, chunk: String },
    ToolFinished { call_id: String, is_error: bool, output: String, diff: Option<String> },
    QueueChanged { items: Vec<String>, paused: bool },
    QueuePopped(String),
    Usage { last: Usage, total: Usage },
    ModelChanged(String),
    Notice(String),
    Error(String),
}

#[derive(Debug, Clone)]
pub struct CoreConfig {
    pub model: String,
    pub shell: ShellKind,
    pub cwd: PathBuf,
    /// Directory for session JSONL files; `None` keeps the log in memory only.
    pub sessions_dir: Option<PathBuf>,
    /// Resume this session file instead of starting a new one.
    pub resume: Option<PathBuf>,
    /// Reasoning effort (only sent if the model supports the value).
    pub effort: Option<String>,
    pub metadata: BTreeMap<String, serde_json::Value>,
}

pub fn default_sessions_dir() -> Option<PathBuf> {
    dirs::data_local_dir().map(|d| d.join("qwenlake").join("sessions"))
}

pub struct CoreHandle {
    pub commands: mpsc::UnboundedSender<Command>,
    pub events: mpsc::UnboundedReceiver<Event>,
    pub task: tokio::task::JoinHandle<()>,
}

pub fn spawn(provider: Arc<dyn Provider>, cfg: CoreConfig) -> CoreHandle {
    let (ctx, crx) = mpsc::unbounded_channel();
    let (etx, erx) = mpsc::unbounded_channel();
    let task = tokio::spawn(async move {
        let mut agent = Agent::new(provider, cfg, crx, etx);
        agent.run().await;
    });
    CoreHandle { commands: ctx, events: erx, task }
}

struct Agent {
    provider: Arc<dyn Provider>,
    cfg: CoreConfig,
    log: SessionLog,
    queue: VecDeque<String>,
    queue_paused: bool,
    total: Usage,
    cmd_rx: mpsc::UnboundedReceiver<Command>,
    ev: mpsc::UnboundedSender<Event>,
    shutdown: bool,
}

enum Busy {
    Continue,
    Cancel,
}

enum Step {
    Done(Vec<ToolCall>),
    Interrupted,
    Failed,
}

impl Agent {
    fn new(provider: Arc<dyn Provider>, cfg: CoreConfig, cmd_rx: mpsc::UnboundedReceiver<Command>, ev: mpsc::UnboundedSender<Event>) -> Self {
        let id = new_id();
        let resumed = cfg.resume.as_ref().and_then(|p| match SessionLog::open(p) {
            Ok(l) => Some(l),
            Err(e) => {
                let _ = ev.send(Event::Error(format!("cannot resume {}: {e}", p.display())));
                None
            }
        });
        let log = match (resumed, &cfg.sessions_dir) {
            (Some(l), _) => l,
            (None, dir) => match dir {
            Some(dir) => SessionLog::create(dir, id.clone()).unwrap_or_else(|e| {
                let _ = ev.send(Event::Error(format!("cannot create session file: {e}")));
                SessionLog::in_memory(id.clone())
            }),
            None => SessionLog::in_memory(id.clone()),
            },
        };
        Self { provider, cfg, log, queue: VecDeque::new(), queue_paused: false, total: Usage::default(), cmd_rx, ev, shutdown: false }
    }

    fn emit(&self, e: Event) {
        let _ = self.ev.send(e);
    }

    fn emit_queue(&self) {
        self.emit(Event::QueueChanged { items: self.queue.iter().cloned().collect(), paused: self.queue_paused });
    }

    async fn run(&mut self) {
        if !self.log.entries.is_empty() {
            for e in &self.log.entries {
                if let Entry::Usage { usage, .. } = e {
                    self.total.add(usage);
                }
            }
            self.emit(Event::History(self.log.entries.clone()));
            self.log.append(Entry::Note { text: format!("resumed with model {}", self.cfg.model) });
            self.emit(Event::SessionStarted { id: self.log.id.clone(), path: self.log.path.clone(), model: self.cfg.model.clone() });
            self.emit(Event::Usage { last: Usage::default(), total: self.total.clone() });
            self.emit(Event::State(AgentState::Idle));
            return self.main_loop().await;
        }
        let host = hostname();
        self.log.append(Entry::SessionStart {
            id: self.log.id.clone(),
            created_at: chrono::Utc::now(),
            cwd: self.cfg.cwd.display().to_string(),
            host,
            os: std::env::consts::OS.into(),
            model: self.cfg.model.clone(),
            metadata: self.cfg.metadata.clone(),
        });
        self.emit(Event::SessionStarted { id: self.log.id.clone(), path: self.log.path.clone(), model: self.cfg.model.clone() });
        self.emit(Event::State(AgentState::Idle));
        self.main_loop().await
    }

    async fn main_loop(&mut self) {
        while !self.shutdown {
            if !self.queue.is_empty() && !self.queue_paused {
                self.run_turn().await;
                self.emit(Event::State(AgentState::Idle));
                continue;
            }
            match self.cmd_rx.recv().await {
                None => break,
                Some(cmd) => {
                    let _ = self.handle(cmd);
                }
            }
        }
    }

    /// Handle a command in any state. Returns Cancel if the current work should stop.
    fn handle(&mut self, cmd: Command) -> Busy {
        match cmd {
            Command::Submit(text) => {
                if !text.trim().is_empty() {
                    self.queue.push_back(text);
                }
                self.queue_paused = false;
                self.emit_queue();
            }
            Command::ResumeQueue => {
                self.queue_paused = false;
                self.emit_queue();
            }
            Command::RemoveQueued(i) => {
                self.queue.remove(i);
                self.emit_queue();
            }
            Command::PopQueued => {
                if let Some(t) = self.queue.pop_back() {
                    self.emit(Event::QueuePopped(t));
                    self.emit_queue();
                }
            }
            Command::SetModel(m) => {
                if models::lookup(&m).is_none() {
                    self.emit(Event::Notice(format!("model `{m}` is not in the built-in registry; using it anyway")));
                }
                self.cfg.model = m.clone();
                self.log.append(Entry::Note { text: format!("model switched to {m}") });
                self.emit(Event::ModelChanged(m));
            }
            Command::Cancel => return Busy::Cancel,
            Command::Shutdown => {
                self.shutdown = true;
                return Busy::Cancel;
            }
        }
        Busy::Continue
    }

    /// Step boundary: move queued messages into the log. Returns true if anything was added.
    fn drain_queue(&mut self, source: UserSource) -> bool {
        if self.queue.is_empty() {
            return false;
        }
        while let Some(text) = self.queue.pop_front() {
            self.emit(Event::UserMessage { text: text.clone(), source: source.clone() });
            self.log.append(Entry::User { id: new_id(), text, source: source.clone() });
        }
        self.emit_queue();
        true
    }

    async fn run_turn(&mut self) {
        // The first queued message starts the turn; any others that piled up go with it.
        self.drain_queue(UserSource::Typed);
        loop {
            match self.request().await {
                Step::Failed | Step::Interrupted => return,
                Step::Done(calls) if calls.is_empty() => return, // outer loop picks up any queued input
                Step::Done(calls) => {
                    if !self.run_tools(calls).await {
                        return;
                    }
                    // Step boundary: queued user input joins before the next model call.
                    self.drain_queue(UserSource::Queued);
                }
            }
            if self.shutdown {
                return;
            }
        }
    }

    fn system_prompt(&self) -> String {
        format!(
            "You are qwenlake, an interactive coding and system-maintenance agent running in the user's terminal.\n\
             OS: {os}. Shell for the `shell` tool: {shell}. Working directory: {cwd}. Date: {date}.\n\
             Inspect before you change things. Prefer small, verifiable steps. Be concise in prose; \
             put commands and code in fenced blocks.\n\
             The user can type while you work: their extra messages arrive between your steps. \
             Take them into account immediately.",
            os = std::env::consts::OS,
            shell = self.cfg.shell.label(),
            cwd = self.cfg.cwd.display(),
            date = chrono::Local::now().format("%Y-%m-%d %H:%M %Z"),
        )
    }

    async fn request(&mut self) -> Step {
        let info = models::lookup(&self.cfg.model);
        let req = ChatRequest {
            model: self.cfg.model.clone(),
            messages: project(&self.log.entries, &self.system_prompt()),
            tools: tools::definitions(self.cfg.shell),
            extra: models::registry().thinking_extra(&self.cfg.model, self.cfg.effort.as_deref()),
            replay_reasoning: info.map(|i| i.replay_reasoning).unwrap_or(true),
        };
        self.emit(Event::State(AgentState::Waiting));
        let mut rx = self.provider.stream_chat(req);

        let mut reasoning = String::new();
        let mut text = String::new();
        let mut calls: BTreeMap<usize, (Option<String>, String, String)> = BTreeMap::new();
        let mut finish = None;
        let mut usage = None;
        let mut interrupted = false;
        let mut failed = None;

        enum Sel {
            Ev(Option<Result<StreamEvent, ql_provider::ProviderError>>),
            Cmd(Option<Command>),
        }
        loop {
            let sel = tokio::select! {
                ev = rx.recv() => Sel::Ev(ev),
                cmd = self.cmd_rx.recv() => Sel::Cmd(cmd),
            };
            match sel {
                Sel::Ev(None) => break,
                Sel::Ev(Some(Err(e))) => {
                    failed = Some(e);
                    break;
                }
                Sel::Ev(Some(Ok(ev))) => match ev {
                    StreamEvent::ReasoningDelta(d) => {
                        if reasoning.is_empty() {
                            self.emit(Event::State(AgentState::Thinking));
                        }
                        reasoning.push_str(&d);
                        self.emit(Event::ReasoningDelta(d));
                    }
                    StreamEvent::TextDelta(d) => {
                        if text.is_empty() {
                            self.emit(Event::State(AgentState::Responding));
                        }
                        text.push_str(&d);
                        self.emit(Event::TextDelta(d));
                    }
                    StreamEvent::ToolCallDelta { index, id, name, arguments } => {
                        let slot = calls.entry(index).or_insert((None, String::new(), String::new()));
                        if id.is_some() {
                            slot.0 = id;
                        }
                        if let Some(n) = name {
                            slot.1.push_str(&n);
                        }
                        slot.2.push_str(&arguments);
                    }
                    StreamEvent::Usage(u) => usage = Some(u),
                    StreamEvent::Finish(f) => finish = Some(f),
                },
                Sel::Cmd(None) => {
                    self.shutdown = true;
                    interrupted = true;
                    break;
                }
                Sel::Cmd(Some(cmd)) => {
                    if let Busy::Cancel = self.handle(cmd) {
                        interrupted = true;
                        break;
                    }
                }
            }
        }
        drop(rx); // aborts the HTTP request if still running

        let tool_calls: Vec<ToolCall> = if interrupted || failed.is_some() {
            vec![]
        } else {
            calls
                .into_iter()
                .map(|(i, (id, name, args))| ToolCall { id: id.unwrap_or_else(|| format!("call_{i}_{}", new_id())), name, arguments: args })
                .collect()
        };
        let partial = interrupted || failed.is_some();
        if !(text.is_empty() && reasoning.is_empty() && tool_calls.is_empty()) {
            self.log.append(Entry::Assistant {
                id: new_id(),
                model: self.cfg.model.clone(),
                reasoning: (!reasoning.is_empty()).then_some(reasoning),
                text,
                tool_calls: tool_calls.clone(),
                finish_reason: finish,
                interrupted: partial,
            });
        }
        self.emit(Event::AssistantDone { interrupted: partial });
        if let Some(u) = usage {
            self.total.add(&u);
            self.log.append(Entry::Usage { model: self.cfg.model.clone(), usage: u.clone() });
            self.emit(Event::Usage { last: u, total: self.total.clone() });
        }
        if let Some(e) = failed {
            self.emit(Event::Error(e.to_string()));
            return Step::Failed;
        }
        if interrupted {
            self.pause_queue_after_cancel();
            return Step::Interrupted;
        }
        Step::Done(tool_calls)
    }

    fn pause_queue_after_cancel(&mut self) {
        self.log.append(Entry::Note { text: "interrupted by user".into() });
        if !self.queue.is_empty() {
            self.queue_paused = true;
            self.emit_queue();
        }
        self.emit(Event::Notice("interrupted".into()));
    }

    /// Run tool calls sequentially. Returns false if cancelled.
    async fn run_tools(&mut self, calls: Vec<ToolCall>) -> bool {
        for call in calls {
            self.emit(Event::State(AgentState::RunningTool(call.name.clone())));
            self.emit(Event::ToolStarted { call_id: call.id.clone(), name: call.name.clone(), arguments: call.arguments.clone() });
            let cancel = CancellationToken::new();
            let (ptx, mut prx) = mpsc::unbounded_channel::<String>();
            let fut = tools::execute(&call.name, &call.arguments, self.cfg.shell, cancel.clone(), ptx);
            tokio::pin!(fut);

            enum Sel {
                Out(tools::ToolOutcome),
                Progress(Option<String>),
                Cmd(Option<Command>),
            }
            let mut cancelled = false;
            let outcome = loop {
                let sel = tokio::select! {
                    out = &mut fut => Sel::Out(out),
                    p = prx.recv() => Sel::Progress(p),
                    cmd = self.cmd_rx.recv(), if !cancelled => Sel::Cmd(cmd),
                };
                match sel {
                    Sel::Out(o) => break o,
                    Sel::Progress(Some(chunk)) => self.emit(Event::ToolOutput { call_id: call.id.clone(), chunk }),
                    Sel::Progress(None) => {}
                    Sel::Cmd(None) => {
                        self.shutdown = true;
                        cancelled = true;
                        cancel.cancel();
                    }
                    Sel::Cmd(Some(cmd)) => {
                        if let Busy::Cancel = self.handle(cmd) {
                            cancelled = true;
                            cancel.cancel();
                        }
                    }
                }
            };
            while let Ok(chunk) = prx.try_recv() {
                self.emit(Event::ToolOutput { call_id: call.id.clone(), chunk });
            }
            self.log.append(Entry::ToolResult {
                id: new_id(),
                call_id: call.id.clone(),
                name: call.name.clone(),
                output: outcome.output.clone(),
                is_error: outcome.is_error,
                diff: outcome.diff.clone(),
            });
            self.emit(Event::ToolFinished { call_id: call.id, is_error: outcome.is_error, output: outcome.output, diff: outcome.diff });
            if cancelled {
                self.pause_queue_after_cancel();
                return false;
            }
        }
        true
    }
}

fn hostname() -> String {
    std::env::var("HOSTNAME")
        .or_else(|_| std::env::var("COMPUTERNAME"))
        .ok()
        .or_else(|| std::fs::read_to_string("/etc/hostname").ok().map(|s| s.trim().to_string()))
        .unwrap_or_else(|| "unknown".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use ql_provider::mock::MockProvider;
    use std::time::Duration;

    fn cfg() -> CoreConfig {
        CoreConfig {
            model: "mock".into(),
            shell: ShellKind::platform_default(),
            cwd: std::env::temp_dir(),
            sessions_dir: None,
            resume: None,
            effort: None,
            metadata: Default::default(),
        }
    }

    async fn collect_until_idle(h: &mut CoreHandle, idles: usize) -> Vec<Event> {
        let mut out = vec![];
        let mut seen = 0;
        while let Ok(Some(e)) = tokio::time::timeout(Duration::from_secs(20), h.events.recv()).await {
            let idle = matches!(e, Event::State(AgentState::Idle));
            out.push(e);
            if idle {
                seen += 1;
                if seen > idles {
                    break;
                }
            }
        }
        out
    }

    #[tokio::test]
    async fn queued_message_joins_at_step_boundary() {
        let p = Arc::new(MockProvider { delay: Duration::from_millis(5) });
        let mut h = spawn(p, cfg());
        h.commands.send(Command::Submit("please run something".into())).unwrap();
        // Wait until the tool starts, then queue a message.
        loop {
            if let Some(Event::ToolStarted { .. }) = h.events.recv().await {
                break;
            }
        }
        h.commands.send(Command::Submit("also this".into())).unwrap();
        let evs = collect_until_idle(&mut h, 0).await;
        let queued = evs.iter().any(|e| matches!(e, Event::UserMessage { source: UserSource::Queued, text } if text == "also this"));
        assert!(queued, "queued message should be injected at the step boundary");
    }

    #[tokio::test]
    async fn resume_replays_history_and_appends() {
        let dir = std::env::temp_dir().join(format!("ql-sess-{}", new_id()));
        let mut c = cfg();
        c.sessions_dir = Some(dir.clone());
        let p = Arc::new(MockProvider { delay: Duration::from_millis(1) });
        let mut h = spawn(p.clone(), c.clone());
        h.commands.send(Command::Submit("first question".into())).unwrap();
        collect_until_idle(&mut h, 1).await;
        h.commands.send(Command::Shutdown).unwrap();
        let _ = h.task.await;

        let s = sessions::list(&dir);
        assert_eq!(s.len(), 1);
        assert_eq!(s[0].first_user, "first question");
        c.resume = Some(s[0].path.clone());
        let mut h = spawn(p, c);
        let first = h.events.recv().await.unwrap();
        match first {
            Event::History(entries) => assert!(entries.iter().any(|e| matches!(e, Entry::User { text, .. } if text == "first question"))),
            other => panic!("expected History, got {other:?}"),
        }
        h.commands.send(Command::Submit("second".into())).unwrap();
        collect_until_idle(&mut h, 1).await;
        let entries = sessions::load_entries(&s[0].path).unwrap();
        assert_eq!(entries.iter().filter(|e| matches!(e, Entry::User { .. })).count(), 2);
        assert_eq!(entries.iter().filter(|e| matches!(e, Entry::SessionStart { .. })).count(), 1);
    }

    #[tokio::test]
    async fn cancel_interrupts_stream() {
        let p = Arc::new(MockProvider { delay: Duration::from_millis(50) });
        let mut h = spawn(p, cfg());
        h.commands.send(Command::Submit("hello".into())).unwrap();
        loop {
            if let Some(Event::ReasoningDelta(_)) = h.events.recv().await {
                break;
            }
        }
        h.commands.send(Command::Cancel).unwrap();
        let evs = collect_until_idle(&mut h, 0).await;
        assert!(evs.iter().any(|e| matches!(e, Event::AssistantDone { interrupted: true })));
    }
}
