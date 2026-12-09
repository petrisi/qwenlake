//! Background jobs: shell commands the agent starts with `background: true` (long builds,
//! servers, `qwenlake gen video …`). Output goes to a log file; when a job ends, a message is
//! delivered to the agent at the next step boundary (or starts a turn when idle).

use crate::tools;
use crate::{Command, Event};
use std::collections::{BTreeMap, VecDeque};
use std::io::Write;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

pub const MAX_RUNNING: usize = 4;

#[derive(Debug, Clone, PartialEq)]
pub enum JobStatus {
    Running,
    Done(i32),
    Failed(String),
    Cancelled,
}

#[derive(Debug, Clone)]
pub struct JobInfo {
    pub id: u32,
    pub command: String,
    pub started: Instant,
    pub ended: Option<Instant>,
    pub status: JobStatus,
    pub log: PathBuf,
    /// Last lines of output (for the UI and the completion message).
    pub tail: VecDeque<String>,
}

impl JobInfo {
    pub fn elapsed(&self) -> Duration {
        self.ended.unwrap_or_else(Instant::now) - self.started
    }
}

#[derive(Clone, Default)]
pub struct Jobs {
    inner: Arc<Mutex<BTreeMap<u32, (JobInfo, CancellationToken)>>>,
    seq: Arc<std::sync::atomic::AtomicU32>,
}

fn fmt_dur(d: Duration) -> String {
    let s = d.as_secs();
    if s >= 3600 { format!("{}h{:02}m", s / 3600, s / 60 % 60) } else if s >= 60 { format!("{}m{:02}s", s / 60, s % 60) } else { format!("{s}s") }
}

impl Jobs {
    pub fn list(&self) -> Vec<JobInfo> {
        self.inner.lock().map(|m| m.values().map(|(j, _)| j.clone()).collect()).unwrap_or_default()
    }

    pub fn running(&self) -> usize {
        self.list().iter().filter(|j| j.status == JobStatus::Running).count()
    }

    pub fn cancel(&self, id: u32) -> bool {
        if let Some((j, c)) = self.inner.lock().ok().and_then(|m| m.get(&id).cloned()) {
            if j.status == JobStatus::Running {
                c.cancel();
                return true;
            }
        }
        false
    }

    pub fn cancel_all(&self) {
        if let Ok(m) = self.inner.lock() {
            for (_, c) in m.values() {
                c.cancel();
            }
        }
    }

    /// Start `cmd` in the background. Completion is reported with `Command::JobDone`.
    pub fn start(&self, cmd: String, ctx: tools::ToolCtx, timeout: Duration, log_dir: PathBuf, ev: mpsc::UnboundedSender<Event>, done: mpsc::UnboundedSender<Command>) -> Result<JobInfo, String> {
        if self.running() >= MAX_RUNNING {
            return Err(format!("{MAX_RUNNING} background jobs are already running; wait for one to finish or cancel one"));
        }
        let id = self.seq.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
        std::fs::create_dir_all(&log_dir).map_err(|e| e.to_string())?;
        let log = log_dir.join(format!("job-{id}.log"));
        let info = JobInfo { id, command: cmd.clone(), started: Instant::now(), ended: None, status: JobStatus::Running, log: log.clone(), tail: VecDeque::new() };
        let cancel = CancellationToken::new();
        self.inner.lock().unwrap().insert(id, (info.clone(), cancel.clone()));
        let _ = ev.send(Event::JobUpdate(info.clone()));
        let jobs = self.clone();
        tokio::spawn(async move {
            let (ptx, mut prx) = mpsc::unbounded_channel::<String>();
            // Straight to the shell runner: `execute` caps timeouts at the foreground maximum
            // (1800 s), which used to end every job after 30 minutes.
            let run = tools::run_shell(&cmd, &ctx, timeout, cancel.clone(), ptx);
            tokio::pin!(run);
            let mut file = std::fs::OpenOptions::new().create(true).append(true).open(&log).ok();
            let outcome = loop {
                tokio::select! {
                    o = &mut run => break o,
                    Some(chunk) = prx.recv() => {
                        if let Some(f) = file.as_mut() { let _ = f.write_all(chunk.as_bytes()); }
                        if let Ok(mut m) = jobs.inner.lock() {
                            if let Some((j, _)) = m.get_mut(&id) {
                                for l in chunk.lines() {
                                    j.tail.push_back(l.to_string());
                                    if j.tail.len() > 40 { j.tail.pop_front(); }
                                }
                            }
                        }
                    }
                }
            };
            while let Ok(chunk) = prx.try_recv() {
                if let Some(f) = file.as_mut() {
                    let _ = f.write_all(chunk.as_bytes());
                }
            }
            let code = outcome.output.rsplit("[exit code: ").next().and_then(|s| s.trim_end_matches(|c: char| !c.is_ascii_digit()).parse::<i32>().ok());
            let status = if cancel.is_cancelled() {
                JobStatus::Cancelled
            } else if let Some(c) = code {
                JobStatus::Done(c)
            } else {
                JobStatus::Failed(outcome.output.lines().last().unwrap_or("").to_string())
            };
            let info = {
                let mut m = jobs.inner.lock().unwrap();
                let (j, _) = m.get_mut(&id).unwrap();
                j.status = status.clone();
                j.ended = Some(Instant::now());
                j.clone()
            };
            let _ = ev.send(Event::JobUpdate(info.clone()));
            let tail: Vec<String> = info.tail.iter().rev().take(30).rev().cloned().collect();
            let st = match &status {
                JobStatus::Done(0) => "finished successfully (exit 0)".to_string(),
                JobStatus::Done(c) => format!("FAILED (exit {c})"),
                JobStatus::Failed(e) => format!("FAILED ({e})"),
                JobStatus::Cancelled => "was cancelled by the user".into(),
                JobStatus::Running => "is running".into(),
            };
            let text = format!(
                "{} Background job #{id} {st} after {}: `{}`\nLast output:\n{}\nFull log: {}",
                crate::log::NOTICE,
                fmt_dur(info.elapsed()),
                info.command,
                tools::truncate_middle(&tail.join("\n"), 4000),
                info.log.display()
            );
            let _ = done.send(Command::JobDone(text));
        });
        Ok(info)
    }
}

pub fn status_label(j: &JobInfo) -> String {
    match &j.status {
        JobStatus::Running => format!("running {}", fmt_dur(j.elapsed())),
        JobStatus::Done(0) => format!("done in {}", fmt_dur(j.elapsed())),
        JobStatus::Done(c) => format!("exit {c} after {}", fmt_dur(j.elapsed())),
        JobStatus::Failed(_) => "failed".into(),
        JobStatus::Cancelled => "cancelled".into(),
    }
}
