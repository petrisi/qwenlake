//! `/sessions`: browse past sessions with a live filter and a preview; resume one or pull its
//! digest into the current input.

use ql_core::sessions::SessionSummary;
use std::collections::HashMap;
use std::path::PathBuf;

pub struct Picker {
    pub all: Vec<SessionSummary>,
    pub filter: String,
    pub selected: usize,
    digests: HashMap<String, PathBuf>,
}

pub struct Row<'a> {
    pub s: &'a SessionSummary,
    pub title: String,
    pub has_digest: bool,
}

impl Picker {
    pub fn open(sessions_dir: &std::path::Path, knowledge: &std::path::Path, current: &str) -> Self {
        let all: Vec<SessionSummary> = ql_core::sessions::list(sessions_dir).into_iter().filter(|s| s.role.as_deref() != Some("subagent") && s.id != current).collect();
        let digests = ql_memory::files::digest_files(knowledge)
            .into_iter()
            .filter_map(|p| p.file_stem().and_then(|s| s.to_string_lossy().get(11..).map(String::from)).map(|id| (id, p.clone())))
            .collect();
        Self { all, filter: String::new(), selected: 0, digests }
    }

    fn title(&self, s: &SessionSummary) -> (String, bool) {
        match self.digests.get(&s.id).and_then(|p| ql_memory::files::read_digest(p)) {
            Some(d) => (d.meta.title, true),
            None => (s.first_user.chars().take(100).collect(), false),
        }
    }

    pub fn rows(&self) -> Vec<Row<'_>> {
        let words: Vec<String> = self.filter.to_lowercase().split_whitespace().map(String::from).collect();
        self.all
            .iter()
            .filter_map(|s| {
                let (title, has_digest) = self.title(s);
                let hay = format!("{} {} {} {} {}", title, s.first_user, s.project, s.id, s.agent_name.clone().unwrap_or_default()).to_lowercase();
                words.iter().all(|w| hay.contains(w)).then_some(Row { s, title, has_digest })
            })
            .collect()
    }

    pub fn current_row(&self) -> Option<SessionSummary> {
        self.rows().get(self.selected).map(|r| r.s.clone())
    }

    pub fn move_by(&mut self, d: isize) {
        let n = self.rows().len();
        if n == 0 {
            self.selected = 0;
            return;
        }
        self.selected = (self.selected as isize + d).clamp(0, n as isize - 1) as usize;
    }

    /// Digest body (or the first user messages) of the selected session.
    pub fn preview(&self) -> String {
        let Some(s) = self.current_row() else { return "No sessions match.".into() };
        if let Some(d) = self.digests.get(&s.id).and_then(|p| ql_memory::files::read_digest(p)) {
            return format!("# {}\n\n{}", d.meta.title, d.body);
        }
        match ql_memory::read_session(&s.path) {
            Some(info) => {
                let users: Vec<String> = info
                    .entries
                    .iter()
                    .filter(|e| e["type"] == "user" && matches!(e["source"].as_str(), Some("typed") | Some("queued") | Some("voice")))
                    .filter_map(|e| e["text"].as_str().map(|t| format!("❯ {}", t.chars().take(400).collect::<String>())))
                    .take(8)
                    .collect();
                format!("(no digest yet)\n\n{}", users.join("\n\n"))
            }
            None => "(cannot read session)".into(),
        }
    }

    /// Text to insert into the input for using a past session as context.
    pub fn context_snippet(&self) -> Option<String> {
        let s = self.current_row()?;
        let d = self.digests.get(&s.id).and_then(|p| ql_memory::files::read_digest(p))?;
        Some(format!("Context from earlier session {} (\"{}\"):\n{}\n", s.id, d.meta.title, d.body.trim()))
    }
}
