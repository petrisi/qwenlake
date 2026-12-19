//! Built-in tools (P1: `shell`, `read`). `edit`, `write`, `skill`, `agent` arrive in later prototypes.

use ql_provider::ToolDef;
use serde_json::{Value, json};
use std::path::PathBuf;
use std::process::Stdio;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncRead, BufReader};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

pub const MAX_OUTPUT_CHARS: usize = 30_000;

/// Extra environment for the commands one agent runs (session id, project, model, artifacts dir),
/// so `qwenlake` CLI calls made by the agent know which session they belong to. Owned by each agent
/// core and passed to every command it starts: subagents have their own (no process-wide state).
pub type ChildEnv = std::sync::Arc<Vec<(String, String)>>;

/// Where and how tools run: the shell, the extra environment for child processes, and the
/// working folder. Relative paths in file tools and every shell command use `cwd`, the same
/// folder the system prompt and the command safeguard name.
#[derive(Clone)]
pub struct ToolCtx {
    pub shell: ShellKind,
    pub env: ChildEnv,
    pub cwd: PathBuf,
}

impl ToolCtx {
    /// Current process folder, no extra environment (tests and simple callers).
    pub fn new(shell: ShellKind) -> Self {
        Self { shell, env: ChildEnv::default(), cwd: std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")) }
    }

    /// `path` as given if absolute, else under `cwd`.
    pub fn resolve(&self, path: &str) -> String {
        let p = std::path::Path::new(path);
        if p.is_absolute() { path.to_string() } else { self.cwd.join(p).display().to_string() }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ShellKind {
    Bash,
    Pwsh,
}

impl ShellKind {
    pub fn platform_default() -> Self {
        if cfg!(windows) { ShellKind::Pwsh } else { ShellKind::Bash }
    }
    pub fn label(&self) -> &'static str {
        match self {
            ShellKind::Bash => "bash",
            ShellKind::Pwsh => "PowerShell 7 (pwsh)",
        }
    }
}

pub fn definitions(shell: ShellKind) -> Vec<ToolDef> {
    vec![
        ToolDef {
            name: "shell".into(),
            description: format!(
                "Run a command in {} in the session working directory. Non-interactive (no stdin). Returns combined stdout/stderr and exit code. \
                 Use for builds, git, package managers, system inspection, and the `qwenlake` CLI. \
                 Default timeout 120 s (max 1800); with `background`, default 7200 s (max 86400). \
                 Several `qwenlake gen` calls sent in one reply run in parallel; all other calls run in order.",
                shell.label()
            ),
            parameters: json!({
                "type": "object",
                "properties": {
                    "command": {"type": "string", "description": "The command to run."},
                    "timeout_secs": {"type": "integer", "description": "Optional timeout in seconds."},
                    "background": {"type": "boolean", "description": "Run as a background job without waiting (long builds, servers, video generation). You get a job id now and a message with the result when it ends; do not poll."}
                },
                "required": ["command"]
            }),
        },
        ToolDef {
            name: "read".into(),
            description: "Read a text file (numbered lines; use offset/limit for large files) or view an image file \
                          (png, jpg, webp, gif, bmp, svg: the image is shown to you)."
                .into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "path": {"type": "string"},
                    "offset": {"type": "integer", "description": "1-based first line"},
                    "limit": {"type": "integer", "description": "max lines (default 2000)"}
                },
                "required": ["path"]
            }),
        },
        ToolDef {
            name: "edit".into(),
            description: "Replace exact text in a file. `old_string` must match exactly once (including whitespace and \
                          indentation) unless `replace_all` is true. Read the file first. Prefer several small edits over \
                          rewriting files."
                .into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "path": {"type": "string"},
                    "old_string": {"type": "string", "description": "Exact existing text to replace"},
                    "new_string": {"type": "string", "description": "Replacement text"},
                    "replace_all": {"type": "boolean", "description": "Replace every occurrence (default false)"}
                },
                "required": ["path", "old_string", "new_string"]
            }),
        },
        ToolDef {
            name: "write".into(),
            description: "Create a file or overwrite it entirely with `content`. Creates parent directories. \
                          Use `edit` for changes to existing files."
                .into(),
            parameters: json!({
                "type": "object",
                "properties": {"path": {"type": "string"}, "content": {"type": "string"}},
                "required": ["path", "content"]
            }),
        },
    ]
}

pub struct ToolOutcome {
    pub output: String,
    pub is_error: bool,
    /// Unified diff for file-changing tools (shown in the UI, not sent to the model).
    pub diff: Option<String>,
    /// Image files to show the model (vision).
    pub images: Vec<String>,
}

impl ToolOutcome {
    pub fn error(msg: String) -> Self {
        Self { output: msg, is_error: true, diff: None, images: vec![] }
    }
}

/// Execute a tool. Streams incremental output through `progress`. Honors `cancel`.
pub async fn execute(
    name: &str,
    arguments: &str,
    ctx: &ToolCtx,
    cancel: CancellationToken,
    progress: mpsc::UnboundedSender<String>,
) -> ToolOutcome {
    let args: Value = match serde_json::from_str(if arguments.trim().is_empty() { "{}" } else { arguments }) {
        Ok(v) => v,
        Err(e) => return err(format!("invalid JSON arguments: {e}")),
    };
    match name {
        "shell" => {
            let Some(cmd) = args["command"].as_str() else { return err("missing `command`".into()) };
            let timeout = args["timeout_secs"].as_u64().unwrap_or(120).clamp(1, 1800);
            run_shell(cmd, ctx, Duration::from_secs(timeout), cancel, progress).await
        }
        "read" => {
            let Some(path) = args["path"].as_str() else { return err("missing `path`".into()) };
            let full = ctx.resolve(path);
            if crate::vision::is_image(&full) {
                return match crate::vision::dimensions(&full) {
                    Ok((w, h)) => ToolOutcome {
                        output: format!("Image {path} ({w}×{h}). It is attached for you to view, as it is now (later changes to the file do not change this view)."),
                        is_error: false,
                        diff: None,
                        images: vec![full],
                    },
                    Err(e) => err(format!("{path}: {e}")),
                };
            }
            // An SVG is shown as a picture. Its source follows when it is short or asked for with
            // offset or limit (models often pass a limit, so that alone must not cost the picture).
            let (mut svg_note, mut svg_images) = (String::new(), vec![]);
            // Further pages of a long source come without it.
            if crate::vision::is_svg(&full) && args["offset"].as_u64().unwrap_or(1) <= 1 {
                let file = full.clone();
                let drawn = tokio::task::spawn_blocking(move || {
                    let img = crate::vision::open(&file)?;
                    let source = std::fs::read_to_string(&file).unwrap_or_default();
                    Ok::<_, String>((img.width(), img.height(), source.lines().count(), source.len()))
                })
                .await;
                match drawn {
                    Ok(Ok((w, h, lines, bytes))) => {
                        svg_note = format!("SVG drawing {path}, rendered at {w}×{h}. It is attached for you to view, as it is now.");
                        svg_images.push(full.clone());
                        if args["offset"].is_null() && args["limit"].is_null() && bytes > SVG_SOURCE_MAX {
                            svg_note.push_str(&format!(" The source ({lines} lines, {bytes} bytes) is not shown: use offset/limit to read it."));
                            return ToolOutcome { output: svg_note, is_error: false, diff: None, images: svg_images };
                        }
                        svg_note.push_str(" Source:\n");
                    }
                    Ok(Err(e)) if std::path::Path::new(&full).exists() => svg_note = format!("[can't be shown as a picture: {e}]\n"),
                    _ => {}
                }
            }
            let offset = usize::try_from(args["offset"].as_u64().unwrap_or(1).max(1)).unwrap_or(usize::MAX);
            let limit = match args["limit"].as_u64() {
                Some(0) => return err("`limit` must be at least 1 (it is the number of lines to show; default 2000)".into()),
                Some(n) => usize::try_from(n).unwrap_or(usize::MAX),
                None => 2000,
            };
            let shown = path.to_string();
            match tokio::task::spawn_blocking(move || crate::fileops::read_lines(std::path::Path::new(&full), &shown, offset, limit)).await {
                Ok(Ok(out)) => ToolOutcome {
                    output: svg_note + &truncate_middle(&out, MAX_OUTPUT_CHARS),
                    is_error: false,
                    diff: None,
                    images: svg_images,
                },
                Ok(Err(e)) => err(e),
                Err(e) => err(format!("{path}: {e}")),
            }
        }
        "write" => {
            let (Some(path), Some(content)) = (args["path"].as_str(), args["content"].as_str()) else {
                return err("`write` needs `path` and `content`".into());
            };
            crate::fileops::write(&ctx.resolve(path), content).await
        }
        "edit" => {
            let (Some(path), Some(old), Some(new)) = (args["path"].as_str(), args["old_string"].as_str(), args["new_string"].as_str()) else {
                return err("`edit` needs `path`, `old_string` and `new_string`".into());
            };
            crate::fileops::edit(&ctx.resolve(path), old, new, args["replace_all"].as_bool().unwrap_or(false)).await
        }
        other => err(format!("unknown tool `{other}`")),
    }
}

/// PATH for the commands a session runs, so that `qwenlake …` in them is the running program
/// (`exe`) and not an older copy earlier on PATH. `None` when the first `qwenlake` on `path`
/// already is `exe` (the usual case): PATH then stays as it is. `exts`: the name endings a shell
/// tries, `[""]` on Unix, PATHEXT on Windows.
pub fn session_path(path: Option<&std::ffi::OsStr>, exe: &std::path::Path, exts: &[String]) -> Option<std::ffi::OsString> {
    let dirs: Vec<PathBuf> = path.map(|p| std::env::split_paths(p).collect()).unwrap_or_default();
    let first = dirs.iter().filter(|d| !d.as_os_str().is_empty()).find_map(|d| {
        exts.iter().map(|x| d.join(format!("qwenlake{x}"))).find(|p| is_program(p))
    });
    let same = |a: &std::path::Path| match (a.canonicalize(), exe.canonicalize()) {
        (Ok(a), Ok(b)) => a == b,
        _ => a == exe,
    };
    if first.as_deref().is_some_and(same) {
        return None;
    }
    let own = exe.parent()?.to_path_buf();
    std::env::join_paths(std::iter::once(own).chain(dirs)).ok()
}

/// The name endings `session_path` tries for this platform.
pub fn program_exts() -> Vec<String> {
    if cfg!(windows) {
        let pe = std::env::var("PATHEXT").unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".into());
        let mut v: Vec<String> = pe.split(';').filter(|x| !x.is_empty()).map(|x| x.to_ascii_lowercase()).collect();
        // pwsh also runs a `qwenlake.ps1` on PATH, though .PS1 is not in PATHEXT.
        if !v.iter().any(|x| x == ".ps1") {
            v.push(".ps1".into());
        }
        v
    } else {
        vec![String::new()]
    }
}

fn is_program(p: &std::path::Path) -> bool {
    let Ok(m) = std::fs::metadata(p) else { return false };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        m.is_file() && m.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        m.is_file()
    }
}

fn err(msg: String) -> ToolOutcome {
    ToolOutcome { output: msg, is_error: true, diff: None, images: vec![] }
}

pub(crate) async fn run_shell(
    cmd: &str,
    ctx: &ToolCtx,
    timeout: Duration,
    cancel: CancellationToken,
    progress: mpsc::UnboundedSender<String>,
) -> ToolOutcome {
    let (shell, env) = (ctx.shell, &ctx.env);
    if !ctx.cwd.is_dir() {
        return err(format!("working folder {} does not exist", ctx.cwd.display()));
    }
    let mut c = match shell {
        ShellKind::Bash => {
            let mut c = tokio::process::Command::new("bash");
            c.arg("-c").arg(cmd);
            c
        }
        ShellKind::Pwsh => {
            let mut c = tokio::process::Command::new("pwsh");
            c.args(["-NoProfile", "-NonInteractive", "-Command", &pwsh_script(cmd)]);
            c
        }
    };
    // Own hidden console: the command's code page (set by `pwsh_script`, or by `chcp` in the
    // command) does not leak into the terminal qwenlake runs in, and children cannot read its input.
    #[cfg(windows)]
    c.creation_flags(CREATE_NO_WINDOW);
    c.current_dir(&ctx.cwd);
    c.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
    // Into a pipe, Python on Windows encodes its output as ANSI (cp1252) whatever the console code
    // page is, and stops at the first character that has no code there. The user's setting wins.
    #[cfg(windows)]
    if ["PYTHONIOENCODING", "PYTHONUTF8"].iter().all(|k| std::env::var_os(k).is_none()) {
        c.env("PYTHONIOENCODING", "utf-8");
    }
    c.envs(env.iter().map(|(k, v)| (k.as_str(), v.as_str())));
    #[cfg(unix)]
    c.process_group(0);

    let mut child = match c.spawn() {
        Ok(ch) => ch,
        Err(e) => return err(format!("failed to start {}: {e}", shell.label())),
    };
    let pid = child.id();
    let (ltx, mut lrx) = mpsc::unbounded_channel::<String>();
    let readers = [
        tokio::spawn(pump(child.stdout.take().unwrap(), ltx.clone())),
        tokio::spawn(pump(child.stderr.take().unwrap(), ltx)),
    ];

    let mut out = Collector::new(spill_dir(env));
    let mut notes = String::new();
    // One deadline for the whole command: output must not push it back.
    let deadline = tokio::time::sleep(timeout);
    tokio::pin!(deadline);
    let status = loop {
        tokio::select! {
            // A closed channel (both pipes ended) disables this branch instead of spinning.
            Some(l) = lrx.recv() => {
                let _ = progress.send(l.clone());
                out.push(&l);
            }
            st = child.wait() => break Some(st),
            _ = cancel.cancelled() => { kill_tree(pid).await; let _ = child.kill().await; break None; }
            _ = &mut deadline => { kill_tree(pid).await; let _ = child.kill().await;
                notes.push_str(&format!("\n[timed out after {} s]\n", timeout.as_secs())); break None; }
        }
    };
    // The command has ended (or was stopped). Background processes it started (`server &`,
    // `Xvfb &`) inherit its stdout/stderr and keep the pipe open, so never wait for the end of
    // output: allow a short grace period, then return and tell the agent what is still running.
    // A command that was stopped (cancel, timeout) had its process tree killed: collect what is
    // left briefly and add no note (it would claim the command finished and left processes).
    let stopped = status.is_none();
    let mut lingering = false;
    let deadline = tokio::time::Instant::now() + if stopped { STOPPED_GRACE } else { LINGER_GRACE };
    for r in readers {
        tokio::select! {
            res = tokio::time::timeout_at(deadline, r) => if res.is_err() && !stopped { lingering = true },
            _ = cancel.cancelled(), if !stopped => lingering = true,
        }
    }
    while let Ok(l) = lrx.try_recv() {
        let _ = progress.send(l.clone());
        out.push(&l);
    }
    if lingering {
        notes.push_str(&lingering_note(pid, shell));
    }
    let output = out.finish() + &notes;
    match status {
        Some(Ok(st)) => {
            let code = st.code().map(|c| c.to_string()).unwrap_or_else(|| "signal".into());
            ToolOutcome { output: format!("{output}\n[exit code: {code}]"), is_error: !st.success(), diff: None, images: vec![] }
        }
        Some(Err(e)) => err(format!("{output}\n[wait failed: {e}]")),
        None if cancel.is_cancelled() => err(format!("{output}\n[cancelled by user]")),
        None => err(output),
    }
}

/// `read` includes the source of an SVG up to this many bytes next to the picture.
const SVG_SOURCE_MAX: usize = 8_000;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// PowerShell writes redirected output in the console code page (OEM, e.g. 437), not UTF-8:
/// switch it to UTF-8 first. Native programs run by the command inherit the code page.
/// PowerShell 7.2+ also colours errors with ANSI escapes even into a pipe: plain text instead.
/// And when the command fails, exit with the failed native program's own code (`cmd /c exit 5`
/// → 5), not PowerShell's 1. The last line runs only if the command ends normally, so its own
/// `exit N` still decides.
fn pwsh_script(cmd: &str) -> String {
    format!(
        "[Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)\n\
         if ($PSStyle) {{ $PSStyle.OutputRendering = 'PlainText' }}\n\
         {cmd}\n\
         if (-not $?) {{ if ($LASTEXITCODE) {{ exit $LASTEXITCODE }} else {{ exit 1 }} }}"
    )
}

/// Forwards output line by line. Reads bytes, so output that is not valid UTF-8 (another code
/// page, binary data) is decoded lossily instead of ending the stream. A very long line goes on in
/// pieces, so that it is never held in memory whole.
async fn pump(r: impl AsyncRead + Unpin, tx: mpsc::UnboundedSender<String>) {
    let mut r = BufReader::new(r);
    let mut buf = Vec::new();
    while let Ok(chunk) = r.fill_buf().await {
        if chunk.is_empty() {
            break;
        }
        let end = chunk.iter().position(|b| *b == b'\n');
        let n = end.map_or(chunk.len(), |i| i + 1);
        buf.extend_from_slice(&chunk[..n]);
        r.consume(n);
        let text = if end.is_some() {
            let t = decode_line(&buf);
            buf.clear();
            t
        } else if buf.len() >= MAX_PIECE {
            let rest = buf.split_off(piece_end(&buf));
            let t = decode_text(&buf);
            buf = rest;
            t
        } else {
            continue;
        };
        if tx.send(text).is_err() {
            return;
        }
    }
    if !buf.is_empty() {
        let _ = tx.send(decode_line(&buf));
    }
}

/// A line longer than this is passed on in pieces.
const MAX_PIECE: usize = 64 * 1024;

/// Where to cut an unfinished line: not inside a character, an escape sequence or a CRLF.
fn piece_end(b: &[u8]) -> usize {
    let near = b.len().saturating_sub(256);
    if let Some(i) = b[near..].iter().rposition(|c| *c == 0x1b) {
        return near + i;
    }
    for back in 1..=3.min(b.len()) {
        let c = b[b.len() - back];
        let len = match c {
            0xF0.. => 4,
            0xE0.. => 3,
            0xC0.. => 2,
            0x80.. => continue,
            _ => 1,
        };
        return if len > back || c == b'\r' { b.len() - back } else { b.len() };
    }
    b.len()
}

/// One output line (with or without its `\n`/`\r\n`) as text ending in `\n`.
fn decode_line(raw: &[u8]) -> String {
    let raw = raw.strip_suffix(b"\n").unwrap_or(raw);
    let raw = raw.strip_suffix(b"\r").unwrap_or(raw);
    decode_text(raw) + "\n"
}

fn decode_text(raw: &[u8]) -> String {
    strip_ansi(&String::from_utf8_lossy(raw))
}

/// Removes ANSI escape sequences (colours, cursor moves, window titles): the agent never sees a
/// terminal, and they cost tokens and break text matching.
fn strip_ansi(s: &str) -> String {
    if !s.contains('\x1b') {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    let mut it = s.chars().peekable();
    while let Some(c) = it.next() {
        if c != '\x1b' {
            out.push(c);
            continue;
        }
        match it.next() {
            // CSI: ESC [ parameters/intermediates, ended by one byte in @..~
            Some('[') => {
                for c in it.by_ref() {
                    if ('@'..='~').contains(&c) {
                        break;
                    }
                }
            }
            // OSC: ESC ] text, ended by BEL or ESC \
            Some(']') => {
                while let Some(c) = it.next() {
                    if c == '\x07' {
                        break;
                    }
                    if c == '\x1b' {
                        if it.peek() == Some(&'\\') {
                            it.next();
                        }
                        break;
                    }
                }
            }
            // Character set selection: ESC ( B and the like
            Some('(' | ')') => {
                it.next();
            }
            // Other two-character sequences (ESC =, ESC >, ESC 7 …)
            _ => {}
        }
    }
    out
}

/// How long to wait for remaining output after the command's main process has ended.
const LINGER_GRACE: Duration = Duration::from_secs(2);
/// After a cancel or timeout killed the command's process tree: remaining output, briefly.
const STOPPED_GRACE: Duration = Duration::from_millis(300);

/// Processes of the command's process group that are still running (unix: /proc scan).
#[cfg(target_os = "linux")]
pub fn group_members(pgid: u32) -> Vec<(u32, String)> {
    let mut out = vec![];
    let Ok(rd) = std::fs::read_dir("/proc") else { return out };
    for e in rd.flatten() {
        let Ok(pid) = e.file_name().to_string_lossy().parse::<u32>() else { continue };
        let Ok(stat) = std::fs::read_to_string(e.path().join("stat")) else { continue };
        // pid (comm) state ppid pgrp …; comm may contain spaces, so parse after the last ')'.
        let fields: Vec<&str> = stat.rsplit_once(')').map(|(_, r)| r.split_whitespace().collect()).unwrap_or_default();
        if fields.get(2).and_then(|g| g.parse::<u32>().ok()) == Some(pgid) {
            let cmd = std::fs::read(e.path().join("cmdline")).map(|b| String::from_utf8_lossy(&b).replace('\0', " ").trim().to_string()).unwrap_or_default();
            out.push((pid, cmd));
        }
    }
    out.sort();
    out
}

fn lingering_note(pid: Option<u32>, shell: ShellKind) -> String {
    #[cfg(target_os = "linux")]
    let procs: Vec<String> = pid.map(group_members).unwrap_or_default().into_iter().map(|(p, c)| format!("  {p} {}", c.chars().take(120).collect::<String>())).collect();
    #[cfg(not(target_os = "linux"))]
    let procs: Vec<String> = {
        let _ = pid;
        vec![]
    };
    let list = if procs.is_empty() { String::new() } else { format!(":\n{}", procs.join("\n")) };
    let advice = match shell {
        ShellKind::Bash => "Redirect the output of background processes (e.g. `cmd >/tmp/cmd.log 2>&1 &`) and stop them when \
                            done (`kill <pid>`)",
        _ => "Start background processes with their output in a file (`Start-Process … -RedirectStandardOutput <file>`, \
              or `Start-Job`) and stop them when done (`Stop-Process -Id <pid>`)",
    };
    format!(
        "\n[note: the command finished, but background process(es) it started are still running and keep its \
         output open{list}\nTheir later output is not shown. {advice}, unless they should keep running.]"
    )
}

#[cfg(unix)]
async fn kill_tree(pid: Option<u32>) {
    if let Some(pid) = pid.and_then(|p| i32::try_from(p).ok()).filter(|p| *p > 1) {
        // Negative pid = the whole process group created with process_group(0). A direct system
        // call: `kill -KILL -<pid>` is parsed differently by procps versions and can miss the group.
        unsafe {
            libc::kill(-pid, libc::SIGKILL);
        }
    }
}
/// Windows: `taskkill /T` stops the command with its child processes. Its report ("SUCCESS:
/// The process with PID …") must not reach qwenlake's own terminal (it was printed over the
/// TUI), and it gets no console window of its own.
#[cfg(not(unix))]
async fn kill_tree(pid: Option<u32>) {
    if let Some(pid) = pid {
        let mut c = tokio::process::Command::new("taskkill");
        c.args(["/T", "/F", "/PID", &pid.to_string()]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
        #[cfg(windows)]
        c.creation_flags(CREATE_NO_WINDOW);
        let _ = c.status().await;
    }
}

/// Where full output goes when it is cut: the session's artifacts folder, else the temp folder.
fn spill_dir(env: &ChildEnv) -> PathBuf {
    env.iter().find(|(k, _)| k == "QWENLAKE_ARTIFACTS").map(|(_, v)| PathBuf::from(v)).unwrap_or_else(std::env::temp_dir)
}

/// Collects command output in bounded memory. Up to `MAX_OUTPUT_CHARS` it is kept whole; beyond
/// that the first and last halves are kept for the agent and everything goes to a file, which the
/// truncation marker names (so the agent can grep it instead of re-running the command).
struct Collector {
    text: String,
    tail: String,
    total: usize,
    dir: PathBuf,
    cut: bool,
    file: Option<(PathBuf, std::fs::File)>,
}

impl Collector {
    fn new(dir: PathBuf) -> Self {
        Self { text: String::new(), tail: String::new(), total: 0, dir, cut: false, file: None }
    }

    fn push(&mut self, s: &str) {
        use std::io::Write;
        self.total += s.len();
        if !self.cut && self.text.len() + s.len() <= MAX_OUTPUT_CHARS {
            self.text.push_str(s);
            return;
        }
        if !self.cut {
            self.cut = true;
            // The head comes from everything so far, this piece included: a single piece larger
            // than the limit (one very long line) must not leave the head empty.
            self.text.push_str(s);
            static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
            let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let path = self.dir.join(format!("shell-output-{}-{}-{n}.log", chrono::Local::now().format("%Y%m%d-%H%M%S"), std::process::id()));
            if let Ok(mut f) = std::fs::create_dir_all(&self.dir).and_then(|_| std::fs::File::create(&path)) {
                let _ = f.write_all(self.text.as_bytes());
                self.file = Some((path, f));
            }
            let head = floor_char(&self.text, MAX_OUTPUT_CHARS / 2);
            self.tail = self.text[head..].to_string();
            self.text.truncate(head);
        } else {
            if let Some((_, f)) = self.file.as_mut() {
                let _ = f.write_all(s.as_bytes());
            }
            self.tail.push_str(s);
        }
        if self.tail.len() > MAX_OUTPUT_CHARS {
            let cut = ceil_char(&self.tail, self.tail.len() - MAX_OUTPUT_CHARS / 2);
            self.tail.drain(..cut);
        }
    }

    fn finish(self) -> String {
        if !self.cut {
            return self.text;
        }
        let tail_start = ceil_char(&self.tail, self.tail.len().saturating_sub(MAX_OUTPUT_CHARS / 2));
        let tail = &self.tail[tail_start..];
        let hidden = self.total - self.text.len() - tail.len();
        let full = match &self.file {
            Some((path, _)) => format!("; full output ({} bytes): {}", self.total, path.display()),
            None => String::new(),
        };
        format!("{}\n[… {hidden} bytes truncated{full}]\n{tail}", self.text)
    }
}

pub fn truncate_middle(s: &str, max: usize) -> String {
    if s.len() <= max {
        return s.to_string();
    }
    let head = floor_char(s, max / 2);
    let tail = ceil_char(s, s.len() - max / 2);
    format!("{}\n[… {} bytes truncated …]\n{}", &s[..head], tail - head, &s[tail..])
}
fn floor_char(s: &str, mut i: usize) -> usize {
    while !s.is_char_boundary(i) {
        i -= 1;
    }
    i
}
fn ceil_char(s: &str, mut i: usize) -> usize {
    while !s.is_char_boundary(i) {
        i += 1;
    }
    i
}

#[cfg(all(test, windows))]
mod windows_spill_tests {
    use super::*;

    async fn run_in(cmd: &str, dir: &std::path::Path) -> ToolOutcome {
        let (tx, _rx) = mpsc::unbounded_channel();
        let env: ChildEnv = std::sync::Arc::new(vec![("QWENLAKE_ARTIFACTS".into(), dir.display().to_string())]);
        let args = json!({ "command": cmd }).to_string();
        execute("shell", &args, &ToolCtx { env, ..ToolCtx::new(ShellKind::Pwsh) }, CancellationToken::new(), tx).await
    }

    fn spill_path(out: &str) -> Option<std::path::PathBuf> {
        out.lines().find_map(|l| l.split("full output (").nth(1)).and_then(|r| r.split("): ").nth(1)).map(|p| std::path::PathBuf::from(p.trim_end_matches(']')))
    }

    #[tokio::test]
    async fn long_output_keeps_real_tail_and_spills_everything_pwsh() {
        let dir = std::env::temp_dir().join(format!("ql-spill-win-{}", std::process::id()));
        // paced like a build log: the reader keeps up while the command runs
        let out = run_in("foreach ($i in 1..60000) { \"line-$i-xxxxxxxxxxxxxxxxxxxx\"; if ($i % 1000 -eq 0) { Start-Sleep -Milliseconds 20 } }; 'FINAL-ERROR-AT-END'", &dir).await;
        assert!(out.output.contains("FINAL-ERROR-AT-END"), "real end shown");
        assert!(out.output.contains("line-1-x"), "real start shown");
        assert!(out.output.len() < MAX_OUTPUT_CHARS + 500, "context bounded: {}", out.output.len());
        let f = spill_path(&out.output).expect("marker names the file");
        assert!(f.starts_with(&dir), "in the session artifacts dir: {}", f.display());
        assert!(f.to_string_lossy().contains('\\'), "a Windows path: {}", f.display());
        let full = std::fs::read_to_string(&f).unwrap();
        assert_eq!(full.lines().filter(|l| l.starts_with("line-")).count(), 60000);
        assert!(full.ends_with("FINAL-ERROR-AT-END\n"));
        // fast producer: same guarantees
        let fast = run_in("1..200000", &dir).await;
        assert!(fast.output.contains("\n200000\n") && fast.output.len() < MAX_OUTPUT_CHARS + 500);
        let f2 = spill_path(&fast.output).unwrap();
        assert_eq!(std::fs::read_to_string(&f2).unwrap().lines().count(), 200000);
        // short output: untouched, no file
        let before = std::fs::read_dir(&dir).unwrap().count();
        let short = run_in("'short'", &dir).await;
        assert!(short.output.starts_with("short\n") && !short.output.contains("truncated"));
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), before);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(all(test, unix))]
mod tests {

    async fn run_in(cmd: &str, dir: &std::path::Path) -> ToolOutcome {
        let (tx, _rx) = mpsc::unbounded_channel();
        let env: ChildEnv = std::sync::Arc::new(vec![("QWENLAKE_ARTIFACTS".into(), dir.display().to_string())]);
        let args = json!({ "command": cmd }).to_string();
        execute("shell", &args, &ToolCtx { env, ..ToolCtx::new(ShellKind::Bash) }, CancellationToken::new(), tx).await
    }

    fn spill_path(out: &str) -> Option<std::path::PathBuf> {
        out.lines().find_map(|l| l.split("full output (").nth(1)).and_then(|r| r.split("): ").nth(1)).map(|p| std::path::PathBuf::from(p.trim_end_matches(']')))
    }

    #[tokio::test]
    async fn long_output_keeps_real_tail_and_spills_everything() {
        let dir = std::env::temp_dir().join(format!("ql-spill-{}", std::process::id()));
        // paced like a build log: the reader keeps up while the command runs
        let out = run_in("for i in $(seq 1 60000); do echo line-$i-xxxxxxxxxxxxxxxxxxxx; [ $((i % 1000)) = 0 ] && sleep 0.02; done; echo FINAL-ERROR-AT-END", &dir).await;
        assert!(out.output.contains("FINAL-ERROR-AT-END"), "real end shown");
        assert!(out.output.contains("line-1-x"), "real start shown");
        assert!(out.output.len() < MAX_OUTPUT_CHARS + 500, "context bounded: {}", out.output.len());
        let f = spill_path(&out.output).expect("marker names the file");
        assert!(f.starts_with(&dir), "in the session artifacts dir: {}", f.display());
        let full = std::fs::read_to_string(&f).unwrap();
        assert_eq!(full.lines().filter(|l| l.starts_with("line-")).count(), 60000);
        assert!(full.ends_with("FINAL-ERROR-AT-END\n"));
        // fast producer: same guarantees
        let fast = run_in("seq 1 200000", &dir).await;
        assert!(fast.output.contains("\n200000\n") && fast.output.len() < MAX_OUTPUT_CHARS + 500);
        let f2 = spill_path(&fast.output).unwrap();
        assert_eq!(std::fs::read_to_string(&f2).unwrap().lines().count(), 200000);
        // short output: untouched, no file
        let before = std::fs::read_dir(&dir).unwrap().count();
        let short = run_in("echo short", &dir).await;
        assert!(short.output.starts_with("short\n") && !short.output.contains("truncated"));
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), before);
        let _ = std::fs::remove_dir_all(&dir);
    }

    use super::*;

    #[tokio::test]
    async fn shell_runs_and_streams() {
        let (tx, mut rx) = mpsc::unbounded_channel();
        let out = execute("shell", r#"{"command":"echo a; echo b >&2; exit 3"}"#, &ToolCtx::new(ShellKind::Bash), CancellationToken::new(), tx).await;
        assert!(out.is_error);
        assert!(out.output.contains("a") && out.output.contains("b") && out.output.contains("exit code: 3"));
        assert!(rx.recv().await.is_some());
    }

    #[tokio::test]
    async fn shell_cancel_kills_group() {
        let (tx, _rx) = mpsc::unbounded_channel();
        let cancel = CancellationToken::new();
        let c2 = cancel.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(200)).await;
            c2.cancel();
        });
        let t = std::time::Instant::now();
        let out = execute("shell", r#"{"command":"sleep 30 | cat"}"#, &ToolCtx::new(ShellKind::Bash), cancel, tx).await;
        assert!(t.elapsed() < Duration::from_secs(5));
        assert!(out.output.contains("cancelled"));
    }

    #[tokio::test]
    async fn cancel_while_waiting_for_background_output() {
        // The command exits at once but `sleep` keeps the output open; Esc must end the wait now.
        let (tx, _rx) = mpsc::unbounded_channel();
        let cancel = CancellationToken::new();
        let c2 = cancel.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(300)).await;
            c2.cancel();
        });
        let t = std::time::Instant::now();
        let out = execute("shell", r#"{"command":"sleep 30 & echo \"bg=$!\""}"#, &ToolCtx::new(ShellKind::Bash), cancel, tx).await;
        assert!(t.elapsed() < Duration::from_millis(1500), "took {:?}", t.elapsed());
        if let Some(pid) = out.output.split("bg=").nth(1).and_then(|s| s.split_whitespace().next()).and_then(|p| p.parse::<i32>().ok()) {
            unsafe { libc::kill(pid, libc::SIGKILL) };
        }
    }

    #[tokio::test]
    async fn shell_cancel_returns_despite_detached_child() {
        // `setsid` puts a child outside the process group; it keeps stdout open for 8 s.
        let (tx, _rx) = mpsc::unbounded_channel();
        let cancel = CancellationToken::new();
        let c2 = cancel.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(300)).await;
            c2.cancel();
        });
        let t = std::time::Instant::now();
        let out = execute("shell", r#"{"command":"setsid sleep 8 & sleep 30 | cat"}"#, &ToolCtx::new(ShellKind::Bash), cancel, tx).await;
        assert!(t.elapsed() < Duration::from_secs(5), "took {:?}", t.elapsed());
        assert!(out.output.contains("cancelled"));
    }

    #[tokio::test]
    async fn background_process_does_not_block_the_shell() {
        // `sleep 30 &` keeps stdout open after the shell exits; the tool must return anyway.
        let (tx, _rx) = mpsc::unbounded_channel();
        let t = std::time::Instant::now();
        let out = execute("shell", r#"{"command":"echo started; sleep 30 & echo \"bg=$!\""}"#, &ToolCtx::new(ShellKind::Bash), CancellationToken::new(), tx).await;
        assert!(t.elapsed() < Duration::from_secs(5), "took {:?}", t.elapsed());
        assert!(!out.is_error && out.output.contains("started") && out.output.contains("exit code: 0"), "{}", out.output);
        assert!(out.output.contains("still running") && out.output.contains("sleep 30"), "{}", out.output);
        if let Some(pid) = out.output.split("bg=").nth(1).and_then(|s| s.split_whitespace().next()).and_then(|p| p.parse::<i32>().ok()) {
            unsafe { libc::kill(pid, libc::SIGKILL) };
        }
    }

    #[test]
    fn truncation_is_utf8_safe() {
        let s = "ä".repeat(100);
        let t = truncate_middle(&s, 51);
        assert!(t.contains("truncated"));
    }
}

/// Cancel/timeout behaviour of the shell tool, on every platform (the `tests` module above is
/// Unix-only).
#[cfg(test)]
mod stop_tests {
    use super::*;

    /// A command stopped by cancel or timeout was killed with its children: the result must not
    /// claim that it finished and left background processes running (#525).
    #[tokio::test]
    async fn stopped_commands_get_no_lingering_note() {
        let ctx = ToolCtx::new(ShellKind::platform_default());
        let long = if cfg!(windows) { "'started'; Start-Sleep 30" } else { "echo started; sleep 30" };
        for _ in 0..5 {
            // the false note came from a random choice between two ready branches: repeat
            let (tx, _rx) = mpsc::unbounded_channel();
            let cancel = CancellationToken::new();
            let c2 = cancel.clone();
            tokio::spawn(async move {
                tokio::time::sleep(Duration::from_millis(1500)).await;
                c2.cancel();
            });
            let out = run_shell(long, &ctx, Duration::from_secs(60), cancel, tx).await;
            assert!(out.output.contains("[cancelled by user]"), "{}", out.output);
            assert!(!out.output.contains("still running"), "{}", out.output);
        }
        let (tx, _rx) = mpsc::unbounded_channel();
        let out = run_shell(long, &ctx, Duration::from_secs(2), CancellationToken::new(), tx).await;
        assert!(out.output.contains("[timed out after 2 s]") && !out.output.contains("still running"), "{}", out.output);
    }

    #[test]
    fn lingering_advice_fits_the_shell() {
        let bash = lingering_note(None, ShellKind::Bash);
        assert!(bash.contains("kill <pid>") && !bash.contains("Stop-Process"), "{bash}");
        for s in [ShellKind::Pwsh, ShellKind::platform_default()].into_iter().filter(|s| *s != ShellKind::Bash) {
            let ps = lingering_note(None, s);
            assert!(ps.contains("Stop-Process -Id <pid>") && !ps.contains("/tmp/"), "{ps}");
        }
        // no process list: no dangling colon
        assert!(bash.contains("keep its output open\nTheir"), "{bash}");
    }

    /// Windows: cancelling must not print taskkill's "SUCCESS: The process with PID …" lines into
    /// qwenlake's terminal (they appeared over the TUI). Runs the helper below in a child test
    /// process and checks what reached that process's own stdout/stderr.
    #[cfg(windows)]
    #[test]
    fn cancel_prints_nothing_to_the_terminal() {
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--ignored", "--exact", "tools::stop_tests::cancel_helper_for_terminal_check", "--nocapture", "--test-threads=1"])
            .output()
            .unwrap();
        let all = String::from_utf8_lossy(&out.stdout).to_string() + &String::from_utf8_lossy(&out.stderr);
        assert!(all.contains("1 passed"), "{all}");
        assert!(!all.contains("SUCCESS") && !all.contains("has been terminated"), "{all}");
    }

    #[cfg(windows)]
    #[ignore]
    #[tokio::test]
    async fn cancel_helper_for_terminal_check() {
        let (tx, _rx) = mpsc::unbounded_channel();
        let cancel = CancellationToken::new();
        let c2 = cancel.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(1500)).await;
            c2.cancel();
        });
        let out = run_shell("cmd /c ping -n 30 127.0.0.1", &ToolCtx::new(ShellKind::platform_default()), Duration::from_secs(60), cancel, tx).await;
        assert!(out.output.contains("[cancelled by user]"), "{}", out.output);
    }
}

#[cfg(test)]
mod output_decoding_tests {
    use super::*;

    #[tokio::test]
    async fn shell_and_file_tools_use_the_context_folder() {
        let dir = std::env::temp_dir().join(format!("ql-cwd-{}", crate::log::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let ctx = ToolCtx { cwd: dir.clone(), ..ToolCtx::new(ShellKind::platform_default()) };
        let run = |name: &'static str, args: Value| {
            let ctx = ctx.clone();
            async move {
                let (tx, _rx) = mpsc::unbounded_channel();
                execute(name, &args.to_string(), &ctx, CancellationToken::new(), tx).await
            }
        };
        let out = run("shell", json!({ "command": "echo here > from-shell.txt" })).await;
        assert!(!out.is_error && dir.join("from-shell.txt").exists(), "{}", out.output);
        let out = run("write", json!({ "path": "from-write.txt", "content": "x\n" })).await;
        assert!(!out.is_error, "{}", out.output);
        assert_eq!(std::fs::read_to_string(dir.join("from-write.txt")).unwrap(), "x\n");
        let out = run("edit", json!({ "path": "from-write.txt", "old_string": "x", "new_string": "y" })).await;
        assert!(!out.is_error, "{}", out.output);
        let out = run("read", json!({ "path": "from-write.txt" })).await;
        assert!(!out.is_error && out.output.contains('y'), "{}", out.output);
        let gone = ToolCtx { cwd: dir.join("missing"), ..ctx.clone() };
        let (tx, _rx) = mpsc::unbounded_channel();
        let out = execute("shell", &json!({ "command": "echo hi" }).to_string(), &gone, CancellationToken::new(), tx).await;
        assert!(out.is_error && out.output.contains("does not exist"), "{}", out.output);
        // Absolute paths are used as given.
        let abs = dir.join("abs.txt");
        let out = run("write", json!({ "path": abs.display().to_string(), "content": "a" })).await;
        assert!(!out.is_error && abs.exists(), "{}", out.output);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn read_shows_an_svg_and_its_source() {
        let dir = std::env::temp_dir().join(format!("ql-readsvg-{}", crate::log::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let ctx = ToolCtx { cwd: dir.clone(), ..ToolCtx::new(ShellKind::platform_default()) };
        let read = |args: Value| {
            let ctx = ctx.clone();
            async move { execute("read", &args.to_string(), &ctx, CancellationToken::new(), mpsc::unbounded_channel().0).await }
        };
        let svg = |n: usize| format!("<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 9 9\">\n{}</svg>\n", "<rect width=\"5\" height=\"5\"/>\n".repeat(n));
        std::fs::write(dir.join("small.svg"), svg(1)).unwrap();
        std::fs::write(dir.join("big.SVG"), svg(1000)).unwrap();
        std::fs::write(dir.join("broken.svg"), "<svg").unwrap();
        let o = read(json!({ "path": "small.svg" })).await;
        assert!(o.images.len() == 1 && o.output.contains("<rect"), "{}", o.output);
        let o = read(json!({ "path": "big.SVG" })).await;
        assert!(o.images.len() == 1 && !o.output.contains("<rect") && o.output.contains("1002 lines"), "{}", o.output);
        let o = read(json!({ "path": "big.SVG", "offset": 1, "limit": 3 })).await;
        assert!(o.images.len() == 1 && o.output.matches("<rect").count() == 2, "{}", o.output);
        let o = read(json!({ "path": "big.SVG", "offset": 500 })).await;
        assert!(o.images.is_empty() && o.output.contains("<rect"), "{}", o.output);
        let o = read(json!({ "path": "broken.svg" })).await;
        assert!(!o.is_error && o.images.is_empty() && o.output.contains("can't be shown") && o.output.contains("<svg"), "{}", o.output);
        assert!(read(json!({ "path": "none.svg" })).await.is_error);
        let _ = std::fs::remove_dir_all(&dir);
    }

    async fn shell(cmd: &str) -> ToolOutcome {
        let (tx, _rx) = mpsc::unbounded_channel();
        let args = json!({ "command": cmd }).to_string();
        execute("shell", &args, &ToolCtx::new(ShellKind::platform_default()), CancellationToken::new(), tx).await
    }

    #[test]
    fn decode_line_handles_crlf_and_invalid_bytes() {
        assert_eq!(decode_line(b"abc\r\n"), "abc\n");
        assert_eq!(decode_line(b"abc"), "abc\n");
        assert_eq!(decode_line("äö\n".as_bytes()), "äö\n");
        assert_eq!(decode_line(b"x\x84y\n"), "x\u{FFFD}y\n");
    }

    #[tokio::test]
    async fn a_very_long_line_comes_in_pieces_without_damage() {
        // Shifted by 0..8 bytes, so that cuts fall at every place in the pattern.
        for shift in 0..8 {
            let unit = "a€\x1b[32mö\x1b[0m";
            let raw = format!("{}{}\r\nnext\nend", "x".repeat(shift), unit.repeat(40_000));
            let (tx, mut rx) = mpsc::unbounded_channel();
            pump(raw.as_bytes(), tx).await;
            let mut pieces = vec![];
            while let Some(p) = rx.recv().await {
                pieces.push(p);
            }
            assert!(pieces.len() > 5 && pieces.iter().all(|p| p.len() < 2 * MAX_PIECE), "{}", pieces.len());
            assert!(pieces.concat() == format!("{}{}\nnext\nend\n", "x".repeat(shift), "a€ö".repeat(40_000)), "shift {shift}");
        }
    }

    #[tokio::test]
    async fn invalid_utf8_does_not_end_the_output() {
        // A line in another encoding used to stop the reader: everything after it was lost.
        let cmd = if cfg!(windows) {
            "$o = [Console]::OpenStandardOutput(); $o.Write([byte[]](0x61,0x0a,0x84,0x0a,0x62,0x0a), 0, 6); $o.Flush()"
        } else {
            r"printf 'a\n\204\nb\n'"
        };
        let out = shell(cmd).await;
        assert!(!out.is_error, "{}", out.output);
        assert!(out.output.contains("a\n\u{FFFD}\nb\n"), "{:?}", out.output);
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn pwsh_and_native_output_is_utf8() {
        let out = shell("'äöå 日本語 🐦'; cmd /c echo ä-native").await;
        assert!(!out.is_error, "{}", out.output);
        assert!(out.output.contains("äöå 日本語 🐦") && out.output.contains("ä-native"), "{:?}", out.output);
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn python_output_is_utf8() {
        if std::process::Command::new("python").arg("--version").output().is_ok_and(|o| o.status.success()) {
            let out = shell(r#"python -c "print('\u2084 \u65e5')""#).await;
            assert!(!out.is_error && out.output.contains("\u{2084} \u{65e5}"), "{:?}", out.output);
        }
        let own = shell("$env:PYTHONIOENCODING").await;
        let expect = match (std::env::var("PYTHONIOENCODING"), std::env::var_os("PYTHONUTF8")) {
            (Ok(v), _) => v,
            (_, Some(_)) => String::new(),
            _ => "utf-8".into(),
        };
        assert!(own.output.starts_with(&expect), "{:?}", own.output);
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn chcp_in_a_command_stays_in_its_own_console() {
        let before = std::process::Command::new("chcp.com").output().unwrap().stdout;
        let out = shell("chcp.com 850").await;
        assert!(!out.is_error, "{}", out.output);
        let after = std::process::Command::new("chcp.com").output().unwrap().stdout;
        assert_eq!(before, after);
    }

    async fn shell_with_timeout(cmd: &str, secs: u64) -> ToolOutcome {
        let (tx, _rx) = mpsc::unbounded_channel();
        let args = json!({ "command": cmd, "timeout_secs": secs }).to_string();
        execute("shell", &args, &ToolCtx::new(ShellKind::platform_default()), CancellationToken::new(), tx).await
    }

    #[tokio::test]
    async fn timeout_fires_even_when_the_command_keeps_printing() {
        let cmd = if cfg!(windows) {
            "1..40 | ForEach-Object { \"tick $_\"; Start-Sleep -Milliseconds 250 }"
        } else {
            "for i in $(seq 40); do echo tick $i; sleep 0.25; done"
        };
        let t = std::time::Instant::now();
        let out = shell_with_timeout(cmd, 2).await;
        assert!(out.is_error && out.output.contains("[timed out after 2 s]"), "{}", out.output);
        assert!(t.elapsed() < Duration::from_secs(8), "took {:?}", t.elapsed());
    }

    #[test]
    fn one_line_longer_than_the_limit_keeps_head_and_tail() {
        let dir = std::env::temp_dir().join(format!("ql-collector-{}", crate::log::new_id()));
        let mut c = Collector::new(dir.clone());
        c.push("first line\n");
        let long = format!("H{}T\n", "x".repeat(MAX_OUTPUT_CHARS + 2_000));
        c.push(&long);
        let total = "first line\n".len() + long.len();
        let out = c.finish();
        assert!(out.starts_with("first line\nHxxx"), "head lost: {:?}", &out[..40]);
        assert!(out.trim_end().ends_with('T'), "tail lost");
        let hidden = total - MAX_OUTPUT_CHARS / 2 - MAX_OUTPUT_CHARS / 2;
        assert!(out.contains(&format!("[… {hidden} bytes truncated")), "{}", &out[MAX_OUTPUT_CHARS / 2..MAX_OUTPUT_CHARS / 2 + 200]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn ansi_sequences_are_removed() {
        assert_eq!(strip_ansi("\x1b[31;1mException: \x1b[0mboom"), "Exception: boom");
        assert_eq!(strip_ansi("\x1b]0;title\x07text\x1b]8;;http://x\x1b\\link"), "textlink");
        assert_eq!(strip_ansi("a\x1b(Bb\x1b=c"), "abc");
        assert_eq!(strip_ansi("plain äö"), "plain äö");
        assert_eq!(decode_line(b"\x1b[32mok\x1b[0m\r\n"), "ok\n");
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn powershell_errors_have_no_colour_codes() {
        let out = shell("throw 'boom'").await;
        assert!(out.is_error && out.output.contains("boom"), "{}", out.output);
        assert!(!out.output.contains('\x1b'), "{:?}", out.output);
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn native_exit_codes_are_reported() {
        for (cmd, code) in [
            ("cmd /c exit 5", "5"),
            ("cmd /c exit 0", "0"),
            ("cmd /c exit 5; 'then text'", "0"),
            ("Get-Item K:\\definitely-not-here-ql", "1"),
            ("cmd /c exit 4; exit 3", "3"),
            ("'just text'", "0"),
        ] {
            let out = shell(cmd).await;
            assert!(out.output.contains(&format!("[exit code: {code}]")), "{cmd}: {}", out.output);
            assert_eq!(out.is_error, code != "0", "{cmd}: {}", out.output);
        }
    }
}

#[cfg(test)]
mod session_path_tests {
    use super::*;
    use std::path::Path;

    fn program(dir: &Path, name: &str) -> PathBuf {
        std::fs::create_dir_all(dir).unwrap();
        let p = dir.join(name);
        std::fs::write(&p, b"x").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        p
    }

    /// The running qwenlake first on PATH: PATH stays. Another copy first, or none: the running
    /// program's folder goes first (an old copy on PATH took session-held MCP calls, #782).
    #[test]
    fn session_path_puts_the_running_program_first() {
        let root = std::env::temp_dir().join(format!("ql-session-path-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let exts = program_exts();
        let name = format!("qwenlake{}", if cfg!(windows) { ".exe" } else { "" });
        let (own, old, other) = (root.join("own"), root.join("old"), root.join("other"));
        let exe = program(&own, &name);
        program(&old, &name);
        std::fs::create_dir_all(&other).unwrap();
        let join = |d: &[&PathBuf]| std::env::join_paths(d.iter().map(|p| p.as_path())).unwrap();

        assert_eq!(session_path(Some(&join(&[&other, &own, &old])), &exe, &exts), None);
        let got = session_path(Some(&join(&[&other, &old, &own])), &exe, &exts).unwrap();
        assert_eq!(got, join(&[&own, &other, &old, &own]));
        let got = session_path(Some(&join(&[&other])), &exe, &exts).unwrap();
        assert_eq!(got, join(&[&own, &other]));
        assert_eq!(session_path(None, &exe, &exts).unwrap(), join(&[&own]));
        // not a program: a folder named qwenlake, or (Unix) a file without the execute bit
        std::fs::create_dir_all(other.join(&name)).unwrap();
        assert_eq!(session_path(Some(&join(&[&other, &own])), &exe, &exts), None);
        #[cfg(windows)]
        {
            // pwsh runs a script copy too
            let ps = root.join("ps");
            program(&ps, "qwenlake.ps1");
            assert_eq!(session_path(Some(&join(&[&ps, &own])), &exe, &exts).unwrap(), join(&[&own, &ps, &own]));
        }
        #[cfg(unix)]
        {
            let plain = root.join("plain");
            std::fs::create_dir_all(&plain).unwrap();
            std::fs::write(plain.join("qwenlake"), b"x").unwrap();
            assert_eq!(session_path(Some(&join(&[&plain, &own])), &exe, &exts), None);
        }
        let _ = std::fs::remove_dir_all(&root);
    }
}
