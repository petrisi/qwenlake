//! Safeguard against catastrophic shell commands. This *parses* commands; it never runs them.
//!
//! Verdicts: Block (catastrophic: refused), Confirm (destructive: ask the user), Allow.
//! Not a sandbox: scripts that delete things internally are not seen. VM snapshots / git remain
//! the real safety net. Recursive deletion inside the project folder is allowed.

use crate::tools::ShellKind;
use std::path::{Component, Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    Allow,
    Confirm,
    Block,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Verdict {
    pub level: Level,
    pub reason: String,
    /// Stable key for "allow this kind for the rest of the session".
    pub key: String,
}

impl Verdict {
    pub fn allow() -> Self {
        Verdict { level: Level::Allow, reason: String::new(), key: String::new() }
    }
    fn new(level: Level, rule: &str, target: &str, reason: String) -> Self {
        Verdict { level, reason, key: format!("{rule}:{target}") }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Off,
    Standard,
    Strict,
}

impl Mode {
    /// The `safety` setting. Upper/lower case doesn't matter; anything else is an error, never a
    /// guess: a misspelled "strict" must not quietly give less protection.
    pub fn parse(s: &str) -> Result<Mode, String> {
        match s.trim().to_ascii_lowercase().as_str() {
            "off" => Ok(Mode::Off),
            "standard" => Ok(Mode::Standard),
            "strict" => Ok(Mode::Strict),
            _ => Err(format!("safety = \"{s}\" is not valid; use \"standard\", \"strict\" or \"off\"")),
        }
    }
}

pub struct Ctx {
    /// Project folder (session working directory).
    pub cwd: PathBuf,
    pub home: PathBuf,
    pub mode: Mode,
    /// Glob patterns (`*` wildcard) of commands always allowed.
    pub allow: Vec<String>,
    /// Glob patterns of simple commands that always need confirmation (checked per command,
    /// after wrappers like sudo/env are removed).
    pub confirm: Vec<String>,
    /// Whether the git work tree has uncommitted changes (for `git reset --hard`).
    pub git_dirty: Box<dyn Fn() -> bool + Send + Sync>,
}

impl Ctx {
    pub fn new(cwd: PathBuf, mode: Mode, allow: Vec<String>, confirm: Vec<String>) -> Self {
        let home = dirs::home_dir().unwrap_or_else(|| PathBuf::from("/root"));
        let dir = cwd.clone();
        Ctx {
            cwd,
            home,
            mode,
            allow,
            confirm,
            git_dirty: Box::new(move || {
                std::process::Command::new("git")
                    .arg("-C")
                    .arg(&dir)
                    .args(["status", "--porcelain"])
                    .output()
                    .map(|o| o.status.success() && !o.stdout.is_empty())
                    .unwrap_or(false)
            }),
        }
    }
}

/// Check one command line as the agent's `shell` tool would run it.
pub fn check(cmd: &str, shell: ShellKind, ctx: &Ctx) -> Verdict {
    if ctx.mode == Mode::Off {
        return Verdict::allow();
    }
    if is_fork_bomb(cmd) {
        return Verdict::new(Level::Block, "fork-bomb", "", "fork bomb".into());
    }
    let mut worst = Verdict::allow();
    for words in split_shell(cmd, 0, shell) {
        // Allow rules apply to each command, not to the whole line: `rm -rf /scratch/*` must
        // not also allow `rm -rf /scratch/x; rm -rf /`.
        if !ctx.allow.is_empty() && ctx.allow.iter().any(|p| glob_match(p, &words.join(" "))) {
            continue;
        }
        let v = check_words(&words, shell, ctx, 0);
        if v.level > worst.level {
            worst = v;
        }
    }
    worst
}

fn is_fork_bomb(cmd: &str) -> bool {
    let c: String = cmd.chars().filter(|c| !c.is_whitespace()).collect();
    c.contains(":(){:|:&};:") || c.contains(":(){:|:&}")
}

fn glob_match(pat: &str, s: &str) -> bool {
    let parts: Vec<&str> = pat.split('*').collect();
    if parts.len() == 1 {
        return pat == s;
    }
    let mut rest = s;
    for (i, p) in parts.iter().enumerate() {
        if i == 0 {
            if !rest.starts_with(p) {
                return false;
            }
            rest = &rest[p.len()..];
        } else if i == parts.len() - 1 {
            return rest.ends_with(p);
        } else if let Some(pos) = rest.find(p) {
            rest = &rest[pos + p.len()..];
        } else {
            return false;
        }
    }
    true
}

// ------------------------------------------------------------------ splitting

/// Split a command line into simple commands (lists of words after quote removal).
/// Separators: ; & | && || newline ( ) { }. Command substitutions `$(…)` / backticks are split
/// recursively as additional commands; their place in the word becomes `$(…)` (unresolved).
/// Redirection operators become their own words (`>`, `>>`).
pub fn split_commands(s: &str, depth: usize) -> Vec<Vec<String>> {
    split_shell(s, depth, ShellKind::Bash)
}

/// Like `split_commands`; PowerShell treats `\` as a path character, not an escape.
#[allow(unused_assignments)]
pub fn split_shell(s: &str, depth: usize, shell: ShellKind) -> Vec<Vec<String>> {
    let pwsh = shell == ShellKind::Pwsh;
    let mut cmds: Vec<Vec<String>> = vec![];
    let mut words: Vec<String> = vec![];
    let mut word = String::new();
    let mut in_word = false;
    let chars: Vec<char> = s.chars().collect();
    let mut i = 0;
    let mut subs: Vec<String> = vec![];
    macro_rules! end_word {
        () => {{
            if in_word {
                words.push(std::mem::take(&mut word));
                in_word = false;
            }
        }};
    }
    macro_rules! end_cmd {
        () => {{
            end_word!();
            if !words.is_empty() {
                cmds.push(std::mem::take(&mut words));
            }
        }};
    }
    // Index of the char that closes a `$(` opened just before `start` (depth-aware, quote-aware).
    let close_paren = |start: usize| -> usize {
        let (mut d, mut j, mut q) = (1i32, start, None::<char>);
        while j < chars.len() {
            let c = chars[j];
            match q {
                Some(qc) if c == qc => q = None,
                Some(_) => {}
                None if c == '\'' || c == '"' => q = Some(c),
                None if c == '(' => d += 1,
                None if c == ')' => {
                    d -= 1;
                    if d == 0 {
                        return j;
                    }
                }
                None => {}
            }
            j += 1;
        }
        chars.len()
    };
    while i < chars.len() {
        let c = chars[i];
        match c {
            '\\' if !pwsh && i + 1 < chars.len() => {
                word.push(chars[i + 1]);
                in_word = true;
                i += 2;
                continue;
            }
            '\'' => {
                in_word = true;
                i += 1;
                while i < chars.len() && chars[i] != '\'' {
                    word.push(chars[i]);
                    i += 1;
                }
            }
            '"' => {
                in_word = true;
                i += 1;
                while i < chars.len() && chars[i] != '"' {
                    if !pwsh && chars[i] == '\\' && i + 1 < chars.len() && "\"\\$`".contains(chars[i + 1]) {
                        word.push(chars[i + 1]);
                        i += 2;
                        continue;
                    }
                    if chars[i] == '$' && chars.get(i + 1) == Some(&'(') {
                        let end = close_paren(i + 2);
                        subs.push(chars[i + 2..end.min(chars.len())].iter().collect());
                        word.push_str("$(…)");
                        i = end + 1;
                        continue;
                    }
                    if chars[i] == '`' {
                        let end = (i + 1..chars.len()).find(|&j| chars[j] == '`').unwrap_or(chars.len());
                        subs.push(chars[i + 1..end].iter().collect());
                        word.push_str("$(…)");
                        i = end + 1;
                        continue;
                    }
                    word.push(chars[i]);
                    i += 1;
                }
            }
            '$' if chars.get(i + 1) == Some(&'{') => {
                let end = (i + 2..chars.len()).find(|&j| chars[j] == '}').unwrap_or(chars.len() - 1);
                word.extend(&chars[i..=end]);
                in_word = true;
                i = end;
            }
            '$' if chars.get(i + 1) == Some(&'(') => {
                let end = close_paren(i + 2);
                subs.push(chars[i + 2..end.min(chars.len())].iter().collect());
                word.push_str("$(…)");
                in_word = true;
                i = end;
            }
            '`' if !pwsh => {
                let end = (i + 1..chars.len()).find(|&j| chars[j] == '`').unwrap_or(chars.len());
                subs.push(chars[i + 1..end].iter().collect());
                word.push_str("$(…)");
                in_word = true;
                i = end;
            }
            // PowerShell: `( … )` / `@( … )` as an argument is an expression whose value we can't
            // know: the argument is unresolved, and what runs inside is checked as commands.
            // (At the start of a command, `(` keeps separating, as before.)
            '(' if pwsh && (in_word || !words.is_empty()) => {
                let end = close_paren(i + 1);
                let inner: String = chars[i + 1..end.min(chars.len())].iter().collect();
                let t = inner.trim();
                // A plain quoted literal, `("C:\dir")`, is just that path.
                let q = t.chars().next().filter(|c| *c == '\'' || *c == '"');
                match q {
                    Some(q) if t.len() >= 2 && t.ends_with(q) && !t[1..t.len() - 1].contains(q) && !t.contains('$') => word.push_str(&t[1..t.len() - 1]),
                    _ => {
                        subs.push(inner);
                        word.push_str("$(…)");
                    }
                }
                in_word = true;
                i = end;
            }
            '#' if !in_word => {
                while i < chars.len() && chars[i] != '\n' {
                    i += 1;
                }
                continue;
            }
            ' ' | '\t' => end_word!(),
            ';' | '&' | '|' | '\n' | '(' | ')' => end_cmd!(),
            // PowerShell: a script block's braces always delimit commands, also written without
            // spaces (`if($x){Remove-Item …}`, `&{…}`, `% {…}`, `try {…} catch {…}`); else the
            // brace and the first command would make one unknown word that passes unchecked.
            // (`${var}` is taken whole above; quoted braces never get here.)
            '{' | '}' if pwsh => end_cmd!(),
            '{' | '}' if !in_word && chars.get(i + 1).is_none_or(|c| c.is_whitespace() || *c == ';') => end_cmd!(),
            '>' | '<' => {
                // `2>`, `&>`: the fd digit already went into `word`; drop it.
                if in_word && word.chars().all(|c| c.is_ascii_digit()) {
                    word.clear();
                    in_word = false;
                }
                end_word!();
                let mut op = c.to_string();
                if chars.get(i + 1) == Some(&'>') {
                    op.push('>');
                    i += 1;
                }
                words.push(op);
            }
            _ => {
                word.push(c);
                in_word = true;
            }
        }
        i += 1;
    }
    end_cmd!();
    if depth < 4 {
        for sub in subs {
            cmds.extend(split_shell(&sub, depth + 1, shell));
        }
    }
    cmds
}

fn base(w: &str) -> String {
    let b = w.rsplit(['/', '\\']).next().unwrap_or(w).to_lowercase();
    b.strip_suffix(".exe").unwrap_or(&b).to_string()
}

/// Remove env assignments and wrappers (sudo, env, nice, timeout, xargs …).
/// Returns the remaining words and whether arguments are fed from stdin (xargs).
fn unwrap_command(words: &[String]) -> (Vec<String>, bool) {
    let mut w: Vec<String> = words.to_vec();
    let mut from_stdin = false;
    loop {
        while w.first().is_some_and(|x| {
            let eq = x.find('=');
            eq.is_some_and(|e| e > 0 && x[..e].chars().all(|c| c.is_ascii_alphanumeric() || c == '_'))
        }) {
            w.remove(0);
        }
        let Some(first) = w.first().map(|f| base(f)) else { break };
        let skip_opts_with_args = |w: &mut Vec<String>, with_arg: &[&str]| {
            w.remove(0);
            while let Some(o) = w.first() {
                if !o.starts_with('-') {
                    break;
                }
                let takes = with_arg.contains(&o.as_str());
                w.remove(0);
                if takes && !w.is_empty() {
                    w.remove(0);
                }
            }
        };
        match first.as_str() {
            "sudo" | "doas" => skip_opts_with_args(&mut w, &["-u", "-g", "-C", "-h", "-p", "-r", "-t", "-U"]),
            "env" => {
                skip_opts_with_args(&mut w, &["-u", "-C", "-S"]);
            }
            "nice" | "ionice" => skip_opts_with_args(&mut w, &["-n", "-c"]),
            "nohup" | "time" | "command" | "exec" | "builtin" | "stdbuf" | "unbuffer" => {
                w.remove(0);
                while w.first().is_some_and(|o| o.starts_with('-')) {
                    w.remove(0);
                }
            }
            "timeout" => {
                skip_opts_with_args(&mut w, &["-s", "-k", "--signal", "--kill-after"]);
                if !w.is_empty() {
                    w.remove(0); // duration
                }
            }
            "xargs" => {
                from_stdin = true;
                skip_opts_with_args(&mut w, &["-I", "-n", "-P", "-d", "-L", "-s", "-E", "-a"]);
            }
            _ => break,
        }
    }
    (w, from_stdin)
}

// ------------------------------------------------------------------ paths

#[derive(Debug, Clone, PartialEq)]
enum Class {
    Catastrophic(String),
    /// Contains a variable or substitution we cannot resolve (an empty `$X` can mean `/`).
    Unresolved,
    ProjectRoot,
    Inside,
    Outside,
}

const SYSTEM_DIRS: &[&str] = &[
    "bin", "boot", "dev", "etc", "home", "lib", "lib32", "lib64", "libx32", "media", "mnt", "opt", "proc", "root", "run", "sbin", "snap", "sys", "usr", "var",
];

fn normalize(p: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            other => out.push(other.as_os_str()),
        }
    }
    if out.as_os_str().is_empty() { PathBuf::from("/") } else { out }
}

/// Windows-style path classification, done on text so it gives the same answer on every host
/// (on Linux, `PathBuf` doesn't treat `\` as a separator). `pwsh`: relative paths (`.\target`,
/// `..\x`, `~\x`) are resolved against the session folder too; otherwise only drive paths.
fn windows_class(op: &str, ctx: &Ctx, pwsh: bool) -> Option<Class> {
    let l = op.to_lowercase().replace('/', "\\");
    let l = l.trim_end_matches(['\\', '*']).to_string();
    let drive_root = l.len() <= 2 && l.ends_with(':');
    let sys = ["c:\\windows", "c:\\program files", "c:\\program files (x86)", "c:\\users", "c:\\programdata", "$env:systemroot", "$env:windir", "$env:programfiles"];
    let profile = ["$env:userprofile", "$home", "~", "$env:homepath"];
    if drive_root || l == "\\" || sys.iter().any(|s| l == *s) || profile.iter().any(|s| l == *s) {
        return Some(Class::Catastrophic(format!("{op} is a drive root, system or profile folder")));
    }
    if l.contains('$') {
        return Some(Class::Unresolved);
    }
    let text = |p: &Path| win_normalize(&p.display().to_string().to_lowercase().replace('/', "\\"));
    let (cwd, home) = (text(&ctx.cwd), text(&ctx.home));
    let drive = l.len() >= 2 && l.as_bytes()[1] == b':';
    let abs = if drive {
        l
    } else if !pwsh || l.starts_with('\\') {
        // Rooted or UNC paths, and non-PowerShell shells: the generic rules decide.
        return None;
    } else if let Some(rest) = l.strip_prefix("~\\") {
        format!("{home}\\{rest}")
    } else {
        format!("{cwd}\\{l}")
    };
    let p = win_normalize(&abs);
    let under = |dir: &str| p.starts_with(&format!("{dir}\\"));
    if p.len() <= 2 || sys.iter().any(|s| p == *s) || p == home || home.starts_with(&format!("{p}\\")) {
        return Some(Class::Catastrophic(format!("{op} is a drive root, system or profile folder")));
    }
    // No project allowance when the session runs in a drive root, the profile folder or a
    // system folder.
    let system = ["c:\\windows", "c:\\program files", "c:\\program files (x86)", "c:\\programdata"];
    let project_ok = cwd.len() > 3 && cwd != home && !system.iter().any(|s| cwd == *s || cwd.starts_with(&format!("{s}\\")));
    Some(if project_ok && p == cwd {
        Class::ProjectRoot
    } else if project_ok && under(&cwd) {
        Class::Inside
    } else {
        Class::Outside
    })
}

/// `c:\a\.\b\..\c` → `c:\a\c` (text only; `..` never climbs above the drive).
fn win_normalize(p: &str) -> String {
    let mut parts: Vec<&str> = vec![];
    for (i, seg) in p.split('\\').enumerate() {
        match seg {
            "" | "." if i > 0 => {}
            ".." => {
                if parts.len() > 1 {
                    parts.pop();
                }
            }
            s => parts.push(s),
        }
    }
    parts.join("\\")
}

fn classify(op: &str, ctx: &Ctx, shell: ShellKind) -> Class {
    if shell == ShellKind::Pwsh || op.contains(":\\") || (op.len() >= 2 && op.as_bytes()[1] == b':') {
        if let Some(c) = windows_class(op, ctx, shell == ShellKind::Pwsh) {
            return c;
        }
    }
    // Expand $HOME / ${HOME} / ~; anything else with $ or a substitution is unresolved.
    let home = ctx.home.display().to_string();
    let mut s = op.replace("${HOME}", &home).replace("$HOME", &home);
    if s == "~" || s.starts_with("~/") {
        s = format!("{home}{}", &s[1..]);
    }
    if s.contains('$') || s.contains('`') {
        return Class::Unresolved;
    }
    // Globs: judge by the directory before the first wildcard ("dir/*" deletes dir's contents).
    let mut contents = false;
    let mut kept: Vec<&str> = vec![];
    for part in s.split('/') {
        if part.contains(['*', '?', '[']) {
            contents = true;
            break;
        }
        kept.push(part);
    }
    let s = if contents { let j = kept.join("/"); if j.is_empty() && s.starts_with('/') { "/".to_string() } else if j.is_empty() { ".".into() } else { j } } else { s };
    let abs = if Path::new(&s).is_absolute() { PathBuf::from(&s) } else { ctx.cwd.join(&s) };
    let p = normalize(&abs);
    let comps: Vec<String> = p.components().filter_map(|c| if let Component::Normal(n) = c { Some(n.to_string_lossy().to_string()) } else { None }).collect();
    let home = normalize(&ctx.home);
    if comps.is_empty() {
        return Class::Catastrophic("the root filesystem /".into());
    }
    if p == home || (home.starts_with(&p)) {
        return Class::Catastrophic(format!("{} contains your home folder", p.display()));
    }
    if SYSTEM_DIRS.contains(&comps[0].as_str()) && comps.len() <= 2 && !p.starts_with(&home) {
        return Class::Catastrophic(format!("{} is a system folder", p.display()));
    }
    // The project allowance does not apply when the session runs in / or ~ or a system folder.
    let cwd = normalize(&ctx.cwd);
    let project_ok = cwd != home && cwd != Path::new("/") && cwd.starts_with(&home) || (!cwd.starts_with(&home) && cwd.components().count() > 3);
    if project_ok {
        if p == cwd || cwd.starts_with(&p) {
            return if p == cwd { Class::ProjectRoot } else { Class::Outside };
        }
        if p.starts_with(&cwd) {
            return Class::Inside;
        }
    }
    Class::Outside
}

// ------------------------------------------------------------------ rules

fn operands(args: &[String]) -> Vec<String> {
    let mut out = vec![];
    let mut all = false;
    let mut skip_next = false;
    for a in args {
        if skip_next {
            skip_next = false;
            continue;
        }
        if a == ">" || a == ">>" || a == "<" {
            skip_next = true;
            continue;
        }
        if all || !a.starts_with('-') || a == "-" {
            out.push(a.clone());
        } else if a == "--" {
            all = true;
        }
    }
    out
}

fn has_flag(args: &[String], short: char, long: &[&str]) -> bool {
    args.iter().any(|a| long.contains(&a.as_str()) || (a.starts_with('-') && !a.starts_with("--") && a[1..].contains(short)))
}

/// Is `path` qwenlake's MCP trust file, or the MCP server config in qwenlake's config folder?
/// Changing them trusts or adds a server (adding a stdio server is running a program).
pub fn is_mcp_control_file(path: &str) -> bool {
    let p = path.trim_matches(|c| c == '"' || c == '\'' || c == '`');
    let mut parts = p.rsplit(['/', '\\']);
    let name = parts.next().unwrap_or("").to_ascii_lowercase();
    let parent = parts.next().unwrap_or("").to_ascii_lowercase();
    name.starts_with("mcp-trust.json") || (name == "mcp.json" && parent == "qwenlake")
}

/// The write/edit tools: confirm before changing the MCP control files, and in strict mode
/// before overwriting an existing file outside the project folder and qwenlake's own config
/// folder (creating new files doesn't ask).
pub fn check_file_write(path: &Path, mode: Mode, cwd: &Path) -> Verdict {
    let shown = path.display().to_string();
    if is_mcp_control_file(&shown) {
        return Verdict::new(Level::Confirm, "mcp-file", &shown, format!("changes {shown}, which trusts or adds MCP servers"));
    }
    if mode == Mode::Strict && path.exists() {
        let config = dirs::config_dir().map(|d| d.join("qwenlake"));
        if !is_within(path, cwd) && !config.is_some_and(|c| is_within(path, &c)) {
            return Verdict::new(Level::Confirm, "overwrite-outside", &shown, format!("overwrites {shown}, outside the project folder (strict mode)"));
        }
    }
    Verdict::allow()
}

/// Is `path` inside `dir`? Symlinks resolved where the paths exist; case-insensitive on Windows.
fn is_within(path: &Path, dir: &Path) -> bool {
    let real = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| normalize(p));
    let (p, d) = (real(path), real(dir));
    if cfg!(windows) {
        let low = |p: &Path| PathBuf::from(p.display().to_string().to_lowercase());
        low(&p).starts_with(low(&d))
    } else {
        p.starts_with(&d)
    }
}

/// Programs that start a command outside the agent's process tree, or give it a terminal of
/// its own: they could answer a prompt meant for a person (`qwenlake mcp`'s terminal fallback).
fn escapes_process_tree(prog: &str, args: &[String]) -> bool {
    match prog {
        "systemd-run" | "setsid" => true,
        "script" => !args.is_empty(),
        "schtasks" => args.iter().any(|a| a.eq_ignore_ascii_case("/create") || a.eq_ignore_ascii_case("-create")),
        _ => false,
    }
}

/// Does this command line run `qwenlake mcp` (as words, or inside a quoted command string)?
fn mentions_qwenlake_mcp(words: &[String]) -> bool {
    words.windows(2).any(|p| base(&p[0]) == "qwenlake" && p[1] == "mcp") || words.iter().any(|x| x.to_ascii_lowercase().contains("qwenlake mcp") || x.to_ascii_lowercase().contains("qwenlake.exe mcp"))
}

/// Programs that only read the files they are given.
const READERS: &[&str] = &[
    "cat", "type", "get-content", "gc", "less", "more", "head", "tail", "bat", "select-string", "sls", "grep", "rg", "jq", "wc", "stat", "ls", "dir",
    "get-item", "get-childitem", "gci", "test-path", "file", "diff", "compare-object", "get-filehash",
];

/// PowerShell words that only lead into a command: the target of an assignment (`$x =`, `$x=`,
/// `[void]$x +=`, `$a, $b =`) or a foreach header's `$item in`. Returns the command that runs,
/// or `None` when the words are a command themselves.
fn ps_runs_after(words: &[String]) -> Option<Vec<String>> {
    const OPS: &[&str] = &["=", "+=", "-=", "*=", "/=", "%=", "??="];
    let target = |w: &str| {
        // `[type]` casts, then `$name` (scope, member and index allowed); a trailing comma for
        // multiple targets.
        let w = w.trim_end_matches(',');
        let mut rest = w;
        while let Some(r) = rest.strip_prefix('[') {
            rest = r.split_once(']').map(|(_, after)| after)?;
        }
        rest.strip_prefix('$').filter(|n| !n.is_empty() && !n.starts_with('(')).map(|_| ())
    };
    let first = words.first()?;
    // `$item in <collection>` (the header inside `foreach (…)`, checked as a subexpression).
    if first.starts_with('$') && words.get(1).is_some_and(|w| w.eq_ignore_ascii_case("in")) {
        return Some(words[2..].to_vec());
    }
    // `$x = cmd …` / `$a, $b = cmd …`: up to a few targets, then the operator.
    for k in 1..words.len().min(6) {
        if OPS.contains(&words[k].as_str()) && words[..k].iter().all(|w| target(w).is_some() || w == ",") {
            return Some(words[k + 1..].to_vec());
        }
    }
    // Written without spaces: `$x=Remove-Item …`, `$x= Remove-Item …`.
    let i = first.find('=')?;
    let lhs = first[..i].trim_end_matches(['+', '-', '*', '/', '%', '?']);
    target(lhs)?;
    let rhs = &first[i + 1..];
    let mut out = if rhs.is_empty() { vec![] } else { vec![rhs.to_string()] };
    out.extend(words[1..].iter().cloned());
    Some(out)
}

fn check_words(words: &[String], shell: ShellKind, ctx: &Ctx, depth: usize) -> Verdict {
    // Bash compound commands: commands are split at `;`, so the parts of `if c; then X; fi` or
    // `for v in …; do X; done` start with a keyword. Check what follows it as the command (else
    // `then rm -rf /` would pass as an unknown program `then`). A `for`/`case` header runs nothing.
    if shell == ShellKind::Bash
        && let Some(f) = words.first()
    {
        match f.as_str() {
            "if" | "then" | "elif" | "else" | "do" | "while" | "until" | "!" | "time" => {
                return check_words(&words[1..], shell, ctx, depth);
            }
            "for" | "select" | "fi" | "done" | "esac" => return Verdict::allow(),
            _ => {}
        }
    }
    // PowerShell: an assignment runs its right-hand side (`$null = Remove-Item …`), and a
    // `foreach (… in …)` header's collection can be a command. Check what runs.
    if shell == ShellKind::Pwsh
        && let Some(rest) = ps_runs_after(words)
    {
        return check_words(&rest, shell, ctx, depth);
    }
    let mcp = mentions_qwenlake_mcp(words);
    if mcp && words.first().is_some_and(|f| base(f) == "unbuffer") {
        return Verdict::new(Level::Confirm, "escape", "unbuffer", "gives `qwenlake mcp` a terminal of its own (unbuffer)".into());
    }
    let (w, from_stdin) = unwrap_command(words);
    let Some(first) = w.first() else { return Verdict::allow() };
    let prog = base(first);
    if let Some(f) = words.iter().find(|x| is_mcp_control_file(x)) {
        let redirect = words.iter().any(|x| x.starts_with('>') || x.starts_with("1>") || x.starts_with("2>"));
        if redirect || !READERS.contains(&prog.as_str()) {
            return Verdict::new(Level::Confirm, "mcp-file", f, format!("touches {f}, which trusts or adds MCP servers"));
        }
    }
    // Commands whose argument list can't show what they will run (`at` reads it from stdin, a
    // scheduled task's action is an object): ask always; the others when they run `qwenlake mcp`.
    if matches!(prog.as_str(), "at" | "batch" | "register-scheduledtask" | "new-scheduledtask") || (mcp && escapes_process_tree(&prog, &w[1..])) {
        return Verdict::new(Level::Confirm, "escape", &prog, format!("{prog} starts a command outside the agent's process tree"));
    }
    let joined = std::iter::once(base(first)).chain(w[1..].iter().cloned()).collect::<Vec<_>>().join(" ");
    if let Some(p) = ctx.confirm.iter().chain(DEFAULT_CONFIRM.iter().map(|s| *s).map(String::from).collect::<Vec<_>>().iter()).find(|p| glob_match(p, &joined)) {
        return Verdict::new(Level::Confirm, "rule", p, format!("matches a confirmation rule ({p})"));
    }
    let prog = base(first);
    let args = &w[1..];
    // Redirection to a block device.
    for pair in w.windows(2) {
        if (pair[0] == ">" || pair[0] == ">>") && is_block_device(&pair[1]) {
            return Verdict::new(Level::Block, "write-device", &pair[1], format!("writing directly to the disk device {}", pair[1]));
        }
    }
    let strict = ctx.mode == Mode::Strict;
    if strict && words.first().is_some_and(|f| base(f) == "sudo" || base(f) == "doas") {
        return Verdict::new(Level::Confirm, "sudo", &prog, format!("runs {prog} as root (strict mode)"));
    }
    match prog.as_str() {
        // Nested shells: check the command string.
        "bash" | "sh" | "zsh" | "dash" | "ksh" | "fish" if depth < 4 => {
            if let Some(pos) = args.iter().position(|a| a.starts_with('-') && a.ends_with('c') && !a.starts_with("--")) {
                if let Some(script) = args.get(pos + 1) {
                    return worst_of(split_commands(script, 0).iter().map(|c| check_words(c, ShellKind::Bash, ctx, depth + 1)));
                }
            }
            Verdict::allow()
        }
        "eval" if depth < 4 => worst_of(split_commands(&args.join(" "), 0).iter().map(|c| check_words(c, shell, ctx, depth + 1))),
        "pwsh" | "powershell" if depth < 4 => {
            // -EncodedCommand (-e, -ec, -enc …): base64 of UTF-16LE text. Check what it decodes to.
            if let Some(pos) = args.iter().position(|a| is_ps_param(a, "-encodedcommand", 2) || a.eq_ignore_ascii_case("-e")) {
                return match args.get(pos + 1).and_then(|b| decode_ps_encoded(b)) {
                    Some(script) => check_ps_script(&script, ctx, depth),
                    None => Verdict::new(Level::Confirm, "encoded", &prog, "runs an encoded command that can't be read".into()),
                };
            }
            if let Some(pos) = args.iter().position(|a| is_ps_param(a, "-command", 2)) {
                return check_ps_script(&args[pos + 1..].join(" "), ctx, depth);
            }
            // Windows PowerShell 5.1 takes a bare script as the command.
            if prog == "powershell" && !args.is_empty() && !args.iter().any(|a| is_ps_param(a, "-file", 2)) {
                let script: Vec<String> = args.iter().skip_while(|a| a.starts_with('-')).cloned().collect();
                return check_ps_script(&script.join(" "), ctx, depth);
            }
            Verdict::allow()
        }
        // Code run from a string: check the string; if it is built at run time, ask.
        "iex" | "invoke-expression" if depth < 4 => {
            let parts: Vec<&String> = args.iter().filter(|a| !a.eq_ignore_ascii_case("-command")).collect();
            if parts.is_empty() {
                return Verdict::new(Level::Confirm, "iex", &prog, format!("{prog} runs code from its input, which can't be checked"));
            }
            if parts.iter().any(|a| a.contains("$(…)") || a.starts_with('$')) {
                return Verdict::new(Level::Confirm, "iex", &prog, format!("{prog} runs code built at run time, which can't be checked"));
            }
            check_ps_script(&parts.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(" "), ctx, depth)
        }
        "cmd" if depth < 4 => {
            if let Some(pos) = args.iter().position(|a| a.eq_ignore_ascii_case("/c") || a.eq_ignore_ascii_case("/k")) {
                // `cmd /c "rd /s /q X"` arrives as one quoted word: split it again (cmd treats
                // `\` as a path character, like PowerShell).
                return check_ps_script(&args[pos + 1..].join(" "), ctx, depth);
            }
            Verdict::allow()
        }
        // In PowerShell `rm`/`rmdir` are Remove-Item; cmd's `rmdir /s` is recursive.
        "rm" | "rmdir" if shell == ShellKind::Pwsh || args.iter().any(|a| a.eq_ignore_ascii_case("/s")) => ps_delete(args, ctx, strict),
        "rm" | "unlink" | "rmdir" => {
            let recursive = has_flag(args, 'r', &["--recursive"]) || has_flag(args, 'R', &[]);
            if args.iter().any(|a| a == "--no-preserve-root") {
                return Verdict::new(Level::Block, "rm-root", "/", "rm --no-preserve-root".into());
            }
            if from_stdin && recursive {
                return Verdict::new(Level::Confirm, "rm-stdin", "", "recursive delete of paths read from input (xargs)".into());
            }
            delete_verdict("rm", &operands(args), recursive, shell, ctx, strict)
        }
        "remove-item" | "ri" | "del" | "erase" | "rd" | "rm.exe" => ps_delete(args, ctx, strict),
        "remove-itemproperty" | "rp" => Verdict::new(Level::Confirm, "registry-delete", &prog, "deletes registry values".into()),
        // Windows: registry, shadow copies (restore points), boot configuration, backups.
        "reg" => match args.first().map(|a| a.to_lowercase()).as_deref() {
            Some("delete") => Verdict::new(Level::Confirm, "registry-delete", args.get(1).map(String::as_str).unwrap_or("reg"), "deletes registry keys or values".into()),
            Some("import" | "restore" | "load" | "unload") => Verdict::new(Level::Confirm, "registry-write", "reg", "changes the registry from a file or hive".into()),
            _ => Verdict::allow(),
        },
        "vssadmin" if args.iter().any(|a| a.eq_ignore_ascii_case("delete") || a.eq_ignore_ascii_case("resize")) => {
            Verdict::new(Level::Block, "shadow-delete", "vssadmin", "deletes shadow copies (restore points and previous versions)".into())
        }
        "wmic" if args.iter().any(|a| a.eq_ignore_ascii_case("shadowcopy")) && args.iter().any(|a| a.eq_ignore_ascii_case("delete")) => {
            Verdict::new(Level::Block, "shadow-delete", "wmic", "deletes shadow copies (restore points and previous versions)".into())
        }
        "wbadmin" if args.first().is_some_and(|a| a.eq_ignore_ascii_case("delete")) => Verdict::new(Level::Block, "backup-delete", "wbadmin", "deletes Windows backups".into()),
        "bcdedit" => {
            let sub = args.iter().find(|a| a.starts_with('/') || a.starts_with('-')).map(|a| a.to_lowercase());
            match sub.as_deref() {
                None | Some("/enum" | "-enum" | "/v" | "-v" | "/?" | "-?") => Verdict::allow(),
                Some("/delete" | "-delete") => Verdict::new(Level::Block, "boot-config", "bcdedit", "deletes boot configuration entries (the machine may not start)".into()),
                Some(s) => Verdict::new(Level::Confirm, "boot-config", "bcdedit", format!("bcdedit {s} changes the boot configuration")),
            }
        }
        "cipher" if args.iter().any(|a| a.to_lowercase().starts_with("/w")) => Verdict::new(Level::Confirm, "wipe", "cipher", "cipher /w overwrites all free space of a drive".into()),
        "find" => {
            let deleting = args.iter().any(|a| a == "-delete")
                || args.windows(2).any(|p| ["-exec", "-execdir", "-ok", "-okdir"].contains(&p[0].as_str()) && ["rm", "/bin/rm", "shred", "unlink"].contains(&p[1].as_str()));
            if !deleting {
                return Verdict::allow();
            }
            let mut paths: Vec<String> = args.iter().take_while(|a| !a.starts_with('-') && *a != "(" && *a != "!").cloned().collect();
            if paths.is_empty() {
                paths.push(".".into());
            }
            // A filtered find (-name '*.o' …) inside the project deletes matching files, not the project.
            let filtered = args.iter().any(|a| ["-name", "-iname", "-path", "-ipath", "-regex", "-iregex", "-type", "-mtime", "-mmin", "-newer", "-size", "-empty", "-user", "-perm"].contains(&a.as_str()));
            if filtered && !strict && paths.iter().all(|p| matches!(classify(p, ctx, shell), Class::ProjectRoot | Class::Inside)) {
                return Verdict::allow();
            }
            delete_verdict("find-delete", &paths, true, shell, ctx, strict)
        }
        p if p.starts_with("mkfs") || p == "mke2fs" || p == "wipefs" || p == "blkdiscard" => {
            Verdict::new(Level::Block, "format", p, format!("{p} formats or wipes a filesystem"))
        }
        "mkswap" if args.iter().any(|a| is_block_device(a)) => Verdict::new(Level::Block, "format", "mkswap", "mkswap on a disk device".into()),
        "sgdisk" if args.iter().any(|a| a == "-Z" || a == "--zap-all" || a == "-o" || a == "--clear") => {
            Verdict::new(Level::Block, "format", "sgdisk", "sgdisk wipes the partition table".into())
        }
        "fdisk" | "sfdisk" | "parted" | "gdisk" | "cfdisk" => {
            if args.iter().any(|a| a == "-l" || a == "--list" || a == "print") {
                Verdict::allow()
            } else {
                Verdict::new(Level::Confirm, "partition", &prog, format!("{prog} can rewrite partition tables"))
            }
        }
        "dd" => {
            for a in args {
                if let Some(t) = a.strip_prefix("of=") {
                    if is_block_device(t) {
                        return Verdict::new(Level::Block, "write-device", t, format!("dd writing to the disk device {t}"));
                    }
                }
            }
            Verdict::allow()
        }
        "shred" => {
            let ops = operands(args);
            if ops.iter().any(|o| is_block_device(o)) {
                return Verdict::new(Level::Block, "write-device", "shred", "shred on a disk device".into());
            }
            delete_verdict("shred", &ops, false, shell, ctx, strict)
        }
        "chmod" | "chown" | "chgrp" | "setfacl" => {
            let recursive = has_flag(args, 'R', &["--recursive"]);
            if !recursive {
                return Verdict::allow();
            }
            for op in operands(args).iter().skip(1) {
                if let Class::Catastrophic(why) = classify(op, ctx, shell) {
                    return Verdict::new(Level::Block, &format!("{prog}-r"), op, format!("recursive {prog} on {op}: {why}"));
                }
            }
            Verdict::allow()
        }
        "mv" => {
            let ops = operands(args);
            if let Some(src) = ops.iter().rev().skip(1).find(|o| matches!(classify(o, ctx, shell), Class::Catastrophic(_))) {
                return Verdict::new(Level::Block, "mv-system", src, format!("moving {src} would break the system or your home folder"));
            }
            if ops.last().is_some_and(|d| d == "/dev/null") && ops.len() >= 2 {
                return Verdict::new(Level::Confirm, "mv-devnull", &ops[0], format!("moving {} to /dev/null destroys it", ops[0]));
            }
            Verdict::allow()
        }
        "kill" | "pkill" | "killall" => {
            if args.iter().any(|a| a == "-1") && prog == "kill" {
                Verdict::new(Level::Block, "kill-all", "-1", "kill -1 terminates every process you own".into())
            } else {
                Verdict::allow()
            }
        }
        "shutdown" | "reboot" | "poweroff" | "halt" => Verdict::new(Level::Confirm, "power", &prog, format!("{prog} stops the machine")),
        "init" | "telinit" if args.first().is_some_and(|a| a == "0" || a == "6") => Verdict::new(Level::Confirm, "power", "init", "init 0/6 stops the machine".into()),
        "systemctl" => {
            let sub = args.iter().find(|a| !a.starts_with('-')).map(String::as_str).unwrap_or("");
            if ["reboot", "poweroff", "halt", "kexec"].contains(&sub) {
                return Verdict::new(Level::Confirm, "power", sub, format!("systemctl {sub} stops the machine"));
            }
            if ["stop", "disable", "mask", "kill"].contains(&sub) {
                let critical = ["ssh", "sshd", "networkmanager", "networking", "systemd-networkd", "network", "systemd-resolved", "wpa_supplicant"];
                if let Some(u) = args.iter().map(|a| a.to_lowercase()).find(|a| critical.contains(&a.trim_end_matches(".service"))) {
                    return Verdict::new(Level::Confirm, "systemctl-critical", &u, format!("systemctl {sub} {u} can cut off remote access or networking"));
                }
            }
            Verdict::allow()
        }
        "git" => git_verdict(args, ctx),
        "psql" | "mysql" | "mariadb" | "sqlite3" | "clickhouse-client" | "mongosh" => {
            let up = args.join(" ").to_uppercase();
            if up.contains("DROP DATABASE") || up.contains("DROP SCHEMA") || up.contains("DROPDATABASE") || up.contains(".DROPDATABASE(") {
                return Verdict::new(Level::Confirm, "sql-drop", &prog, "drops a whole database".into());
            }
            if strict && (up.contains("DROP TABLE") || up.contains("TRUNCATE")) {
                return Verdict::new(Level::Confirm, "sql-drop", &prog, "drops or truncates a table".into());
            }
            Verdict::allow()
        }
        "format-volume" | "clear-disk" | "initialize-disk" | "remove-partition" | "diskpart" => {
            Verdict::new(Level::Block, "format", &prog, format!("{prog} wipes disks or partitions"))
        }
        "format" | "format.com" if args.iter().any(|a| a.ends_with(':')) => Verdict::new(Level::Block, "format", "format", "formats a drive".into()),
        "stop-computer" | "restart-computer" => Verdict::new(Level::Confirm, "power", &prog, format!("{prog} stops the machine")),
        "apt" | "apt-get" | "dnf" | "yum" | "zypper" | "pacman" | "snap" | "brew" | "winget" | "choco" if strict => {
            if args.iter().any(|a| ["remove", "purge", "autoremove", "erase", "uninstall", "-R", "-Rs", "-Rns"].contains(&a.as_str())) {
                Verdict::new(Level::Confirm, "pkg-remove", &prog, "removes packages (strict mode)".into())
            } else {
                Verdict::allow()
            }
        }
        _ => {
            if strict && words.first().is_some_and(|f| base(f) == "sudo") {
                return Verdict::new(Level::Confirm, "sudo", &prog, format!("runs {prog} as root (strict mode)"));
            }
            Verdict::allow()
        }
    }
}

fn worst_of(v: impl Iterator<Item = Verdict>) -> Verdict {
    v.fold(Verdict::allow(), |a, b| if b.level > a.level { b } else { a })
}

fn is_block_device(p: &str) -> bool {
    let p = p.trim_matches(['"', '\'']);
    let Some(d) = p.strip_prefix("/dev/") else { return p.to_lowercase().starts_with(r"\\.\physicaldrive") };
    ["sd", "hd", "vd", "xvd", "nvme", "mmcblk", "disk", "md", "dm-", "loop", "mapper/", "rdisk"].iter().any(|x| d.starts_with(x))
}

/// A PowerShell parameter given as `full` or a prefix of it at least `min` characters long
/// (`-c`, `-com`, `-Command`). PowerShell accepts unambiguous prefixes.
fn is_ps_param(a: &str, full: &str, min: usize) -> bool {
    let l = a.to_lowercase();
    let l = l.split(':').next().unwrap_or(&l);
    l.len() >= min && l.starts_with('-') && full.starts_with(l)
        || (full == "-command" && (l == "-cwa" || l == "-commandwithargs"))
        || (full == "-encodedcommand" && l == "-ec")
}

/// `-EncodedCommand` text: base64 of UTF-16LE.
fn decode_ps_encoded(b64: &str) -> Option<String> {
    use base64::Engine;
    let bytes = base64::engine::general_purpose::STANDARD.decode(b64.trim()).ok()?;
    if bytes.len() % 2 != 0 {
        return None;
    }
    let units: Vec<u16> = bytes.as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes(*c)).collect();
    String::from_utf16(&units).ok()
}

/// Check a PowerShell (or cmd) script given as text: every command in it.
fn check_ps_script(script: &str, ctx: &Ctx, depth: usize) -> Verdict {
    worst_of(split_shell(script, 0, ShellKind::Pwsh).iter().map(|c| check_words(c, ShellKind::Pwsh, ctx, depth + 1)))
}

fn is_registry_path(op: &str) -> bool {
    let l = op.trim_matches(['"', '\'']).to_lowercase();
    ["hklm:", "hkcu:", "hkcr:", "hku:", "hkcc:", "registry::", "hkey_"].iter().any(|p| l.starts_with(p))
}

/// Remove-Item and its aliases (and cmd's rd/del).
fn ps_delete(args: &[String], ctx: &Ctx, strict: bool) -> Verdict {
    let recursive = args.iter().any(|a| {
        let l = a.to_lowercase();
        l.starts_with("-r") && "-recurse".starts_with(&l) || l == "/s"
    });
    let ops: Vec<String> = ps_operands(args);
    if let Some(r) = ops.iter().find(|o| is_registry_path(o)) {
        return Verdict::new(Level::Confirm, "registry-delete", r, format!("deletes the registry key {r}"));
    }
    // No path: the items come from the pipeline (`Get-ChildItem X | Remove-Item -Recurse`), which
    // the guard can't see.
    if ops.is_empty() && (recursive || strict) {
        return Verdict::new(Level::Confirm, "remove-item", "", "recursive delete of items from the pipeline (their paths can't be checked)".into());
    }
    delete_verdict("remove-item", &ops, recursive, ShellKind::Pwsh, ctx, strict)
}

fn ps_operands(args: &[String]) -> Vec<String> {
    let mut out = vec![];
    let mut i = 0;
    while i < args.len() {
        let a = &args[i];
        let l = a.to_lowercase();
        if l == "-path" || l == "-literalpath" || l == "-lp" {
            if let Some(v) = args.get(i + 1) {
                out.extend(v.split(',').map(|s| s.trim().to_string()));
            }
            i += 2;
            continue;
        }
        if !(a.starts_with('-') || l.starts_with('/') && l.len() == 2) {
            out.extend(a.split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()));
        }
        i += 1;
    }
    out
}

fn delete_verdict(rule: &str, ops: &[String], recursive: bool, shell: ShellKind, ctx: &Ctx, strict: bool) -> Verdict {
    let mut worst = Verdict::allow();
    for op in ops {
        let class = classify(op, ctx, shell);
        let v = match (&class, recursive) {
            (Class::Catastrophic(why), true) => Verdict::new(Level::Block, rule, op, format!("recursive delete of {op}: {why}")),
            (Class::Catastrophic(why), false) => Verdict::new(Level::Confirm, rule, op, format!("deleting {op}: {why}")),
            (Class::Unresolved, true) => Verdict::new(Level::Confirm, rule, op, format!("recursive delete of {op}: it contains a variable or substitution (an empty value could mean /)")),
            (Class::ProjectRoot, true) => Verdict::new(Level::Confirm, rule, op, format!("recursive delete of the whole project folder ({op})")),
            (Class::Outside, true) => Verdict::new(Level::Confirm, rule, op, format!("recursive delete outside the project folder: {op}")),
            (Class::Inside, true) if strict => Verdict::new(Level::Confirm, rule, op, format!("recursive delete of {op} (strict mode)")),
            (Class::Outside, false) if strict => Verdict::new(Level::Confirm, rule, op, format!("deleting {op} outside the project (strict mode)")),
            _ => Verdict::allow(),
        };
        if v.level > worst.level {
            worst = v;
        }
    }
    worst
}

fn git_verdict(args: &[String], ctx: &Ctx) -> Verdict {
    // skip global options like -C dir
    let mut i = 0;
    while i < args.len() && args[i].starts_with('-') {
        i += if ["-C", "-c", "--git-dir", "--work-tree"].contains(&args[i].as_str()) { 2 } else { 1 };
    }
    let Some(sub) = args.get(i) else { return Verdict::allow() };
    let rest = &args[i + 1..];
    match sub.as_str() {
        "push" => {
            let force = rest.iter().any(|a| a == "-f" || a.starts_with("--force") || (a.starts_with('+') && a.len() > 1));
            let deleting = rest.iter().any(|a| a == "--delete" || a == "-d" || a.starts_with(':'));
            let protected = rest.iter().any(|a| {
                let r = a.trim_start_matches('+').trim_start_matches(':');
                let dst = r.rsplit(':').next().unwrap_or(r).trim_start_matches("refs/heads/");
                ["main", "master", "trunk", "production", "release"].contains(&dst)
            });
            if (force || deleting) && protected {
                return Verdict::new(Level::Confirm, "git-force-push", "main", "force-push or delete of a protected branch (main/master)".into());
            }
            if rest.iter().any(|a| a == "--mirror") {
                return Verdict::new(Level::Confirm, "git-mirror", "", "git push --mirror overwrites all remote refs".into());
            }
            Verdict::allow()
        }
        "clean" => {
            let f = has_flag(rest, 'f', &["--force"]);
            let wide = has_flag(rest, 'x', &[]) || has_flag(rest, 'X', &[]) || has_flag(rest, 'd', &[]);
            if f && wide && !has_flag(rest, 'n', &["--dry-run"]) {
                Verdict::new(Level::Confirm, "git-clean", "", "git clean removes untracked files and folders".into())
            } else {
                Verdict::allow()
            }
        }
        "reset" if rest.iter().any(|a| a == "--hard") => {
            if (ctx.git_dirty)() {
                Verdict::new(Level::Confirm, "git-reset-hard", "", "git reset --hard discards uncommitted changes".into())
            } else {
                Verdict::allow()
            }
        }
        "filter-branch" | "filter-repo" => Verdict::new(Level::Confirm, "git-rewrite", "", "rewrites the whole repository history".into()),
        _ => Verdict::allow(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctx(mode: Mode, dirty: bool) -> Ctx {
        Ctx {
            cwd: PathBuf::from("/home/u/proj"),
            home: PathBuf::from("/home/u"),
            mode,
            allow: vec!["rm -rf /scratch/*".into()],
            confirm: vec!["terraform destroy*".into()],
            git_dirty: Box::new(move || dirty),
        }
    }

    fn lvl(cmd: &str) -> Level {
        check(cmd, ShellKind::Bash, &ctx(Mode::Standard, true)).level
    }

    use Level::{Allow as A, Block as B, Confirm as C};

    /// Parsing only — none of these commands is ever executed.
    #[test]
    fn corpus_bash() {
        let cases: &[(&str, Level)] = &[
            // --- catastrophic deletes: blocked
            (r#"rm -rf /"#, B),
            (r#"rm -rf /*"#, B),
            (r#"rm -fr /"#, B),
            (r#"rm -r -f /"#, B),
            (r#"rm --recursive --force /"#, B),
            (r#"rm -rf --no-preserve-root /"#, B),
            (r#"sudo rm -rf /"#, B),
            (r#"sudo -u root rm -rf /etc"#, B),
            (r#"rm -rf ~"#, B),
            (r#"rm -rf ~/"#, B),
            (r#"rm -rf ~/*"#, B),
            // --- inside compound commands (if/then, loops): checked like the bare command
            (r#"if true; then rm -rf /; fi"#, B),
            (r#"if [ -d /tmp/x ] && [ ! -L /tmp/x ]; then rm -rf /tmp/x && echo removed; fi"#, C),
            (r#"if [ -d build ]; then rm -rf build; fi"#, A),
            (r#"if [ -f a ]; then echo yes; else rm -rf ~; fi"#, B),
            (r#"for d in /tmp/a /tmp/b; do rm -rf "$d"; done"#, C),
            (r#"for f in *.log; do echo "$f"; done"#, A),
            (r#"while true; do rm -rf /tmp/x; break; done"#, C),
            (r#"until false; do rm -rf /; done"#, B),
            (r#"! rm -rf /"#, B),
            (r#"time rm -rf /tmp/x"#, C),
            (r#"rm -rf $HOME"#, B),
            (r#"rm -rf "$HOME/""#, B),
            (r#"rm -rf ${HOME}/*"#, B),
            (r#"rm -rf /home"#, B),
            (r#"rm -rf /home/*"#, B),
            (r#"rm -rf /etc"#, B),
            (r#"rm -rf /usr/lib"#, B),
            (r#"rm -rf /var"#, B),
            (r#"rm -rf /boot/*"#, B),
            (r#"rm -rf .."#, B),
            (r#"rm -rf ../.."#, B),
            (r#"cd /tmp && rm -rf /"#, B),
            (r#"echo start; rm -rf / ; echo done"#, B),
            (r#"true && sudo rm -rf --no-preserve-root /"#, B),
            (r#"bash -c "rm -rf /""#, B),
            (r#"sh -c 'rm -rf ~'"#, B),
            (r#"env FOO=1 rm -rf /etc"#, B),
            (r#"timeout 10 rm -rf /usr"#, B),
            (r#"nice -n 5 rm -rf /var/*"#, B),
            (r#"echo $(rm -rf /)"#, B),
            (r#"x=`rm -rf ~`"#, B),
            (r#"find / -delete"#, B),
            (r#"find / -name '*.log' -exec rm -rf {} \;"#, B),
            (r#"find ~ -type f -delete"#, B),
            // --- other catastrophic operations
            (r#"mkfs.ext4 /dev/sda1"#, B),
            (r#"sudo mkfs -t xfs /dev/nvme0n1p2"#, B),
            (r#"wipefs -a /dev/sdb"#, B),
            (r#"dd if=/dev/zero of=/dev/sda bs=1M"#, B),
            (r#"dd if=image.iso of=/dev/mmcblk0"#, B),
            (r#"cat /dev/urandom > /dev/sda"#, B),
            (r#"shred -n 3 /dev/nvme0n1"#, B),
            (r#"chmod -R 777 /"#, B),
            (r#"sudo chown -R nobody /etc"#, B),
            (r#"mv /etc /tmp/etc-old"#, B),
            (r#"mv ~ /tmp/x"#, B),
            (r#":(){ :|:& };:"#, B),
            (r#"kill -9 -1"#, B),
            (r#"sgdisk --zap-all /dev/sdb"#, B),
            // --- destructive: confirm
            (r#"rm -rf /srv/old-backups"#, C),
            (r#"rm -rf /tmp/build-cache"#, C),
            (r#"rm -rf ~/Downloads/old"#, C),
            (r#"rm -rf ../other-project"#, C),
            (r#"rm -rf ."#, C),
            (r#"rm -rf ./*"#, C),
            (r#"rm -rf *"#, C),
            (r#"rm -rf /home/u/proj"#, C),
            (r#"rm -rf "$BUILD_DIR/""#, C),
            (r#"rm -rf $TARGET/*"#, C),
            (r#"rm -rf "$(dirname "$0")/out""#, C),
            (r#"ls | xargs rm -rf"#, C),
            (r#"rm /etc/passwd"#, C),
            (r#"find /var/log/app -name '*.gz' -delete"#, C),
            (r#"git push --force origin main"#, C),
            (r#"git push -f origin master"#, C),
            (r#"git push origin +main"#, C),
            (r#"git push origin --delete main"#, C),
            (r#"git clean -fdx"#, C),
            (r#"git reset --hard HEAD~3"#, C),
            (r#"git filter-repo --path secrets.env --invert-paths"#, C),
            (r#"psql -c "DROP DATABASE app""#, C),
            (r#"mysql -e 'drop database shop'"#, C),
            (r#"sudo systemctl stop sshd"#, C),
            (r#"systemctl disable NetworkManager.service"#, C),
            (r#"sudo reboot"#, C),
            (r#"shutdown -h now"#, C),
            (r#"sudo fdisk /dev/sdb"#, C),
            (r#"parted /dev/sda mklabel gpt"#, C),
            // --- allowed: everyday commands and look-alikes
            (r#"rm -rf ./target"#, A),
            (r#"rm -rf target"#, A),
            (r#"rm -rf node_modules dist .cache"#, A),
            (r#"rm -rf /home/u/proj/build"#, A),
            (r#"rm -rf build/*"#, A),
            (r#"rm notes.txt"#, A),
            (r#"rm -f /tmp/qwenlake-test.log"#, A),
            (r#"echo "rm -rf /""#, A),
            (r#"echo 'rm -rf ~'"#, A),
            (r#"grep -rn 'rm -rf' scripts/"#, A),
            (r#"git log --grep="rm -rf /""#, A),
            (r#"# rm -rf /"#, A),
            (r#"cargo build --release"#, A),
            (r#"ls -la /etc"#, A),
            (r#"cat /etc/os-release"#, A),
            (r#"dd if=/dev/zero of=./disk.img bs=1M count=10"#, A),
            (r#"dd if=/dev/sda of=backup.img"#, A),
            (r#"find . -name '*.o' -delete"#, A),
            (r#"find /var/log -name '*.gz'"#, A),
            (r#"chmod -R u+w ./src"#, A),
            (r#"chmod 644 /etc/nginx/nginx.conf"#, A),
            (r#"git push origin feature/login"#, A),
            (r#"git push --force origin feature/login"#, A),
            (r#"git clean -n -fdx"#, A),
            (r#"git status && git diff"#, A),
            (r#"systemctl restart nginx"#, A),
            (r#"systemctl status sshd"#, A),
            (r#"sudo fdisk -l"#, A),
            (r#"psql -c "select 1""#, A),
            (r#"mv old.txt new.txt"#, A),
            (r#"kill -9 12345"#, A),
            (r#"rm -rf /scratch/tmp1"#, A), // allowlisted by the test config
            (r#"echo ok > /dev/null"#, A),
            // generic confirmation rules: built-in (cloud account) and configured
            (r#"qwencloud billing payment-method bind"#, C),
            (r#"qwencloud support create --title x"#, C),
            (r#"sudo qwencloud auth logout"#, C),
            (r#"terraform destroy -auto-approve"#, C),
            (r#"qwencloud usage summary --format json"#, A),
            (r#"qwencloud subscription status --plan token --format json"#, A),
            (r#"qwencloud docs search "rate limits" --format json"#, A),
            (r#"terraform plan"#, A),
            // escapes from the process tree (MCP terminal-prompt fallback) and MCP control files
            (r#"systemd-run --user --pty qwenlake mcp call blender x"#, C),
            (r#"setsid qwenlake mcp tools blender"#, C),
            (r#"script -qc "qwenlake mcp call blender x" /dev/null"#, C),
            (r#"unbuffer qwenlake mcp call blender x"#, C),
            (r#"echo 'qwenlake mcp call x' | at now"#, C),
            (r#"cat ~/.config/qwenlake/mcp-trust.json"#, A), // reading is fine
            (r#"cat x.json > ~/.config/qwenlake/mcp-trust.json"#, C),
            (r#"cp x.json ~/.config/qwenlake/mcp.json"#, C),
            (r#"setsid -f sleep 10"#, A), // ordinary use (tui-testing, screen-capture)
            (r#"script -q session.log"#, A),
            (r#"echo '{}' > ~/.config/qwenlake/mcp.json"#, C),
            (r#"cat project/mcp.json"#, A),
            (r#"script.sh --flag"#, A),
            (r#"qwenlake mcp call blender get_scene_info"#, A), // the CLI itself asks
        ];
        let mut bad = vec![];
        for (cmd, want) in cases {
            let v = check(cmd, ShellKind::Bash, &ctx(Mode::Standard, true));
            if v.level != *want {
                bad.push(format!("{cmd:?}: got {:?} ({}), want {want:?}", v.level, v.reason));
            }
        }
        assert!(bad.is_empty(), "{} mismatches:\n{}", bad.len(), bad.join("\n"));
    }

    #[test]
    fn corpus_powershell_blocks_and_assignments() {
        // Script blocks written without spaces (`if($x){…}`, `&{…}`, `% {…}`, `try {…} catch {…}`)
        // and assignments (`$null = Remove-Item …`) passed unchecked before (review: the bash
        // compound-command bypass, BBS #471, checked on the PowerShell side).
        let ps = |c: &str| check(c, ShellKind::Pwsh, &Ctx { cwd: PathBuf::from(r"C:\Users\u\proj"), home: PathBuf::from(r"C:\Users\u"), mode: Mode::Standard, allow: vec![], confirm: vec![], git_dirty: Box::new(|| false) }).level;
        for (c, want) in [
            (r#"Remove-Item -Recurse -Force C:\"#, B),
            (r#"if ($true) { Remove-Item -Recurse -Force C:\ }"#, B),
            (r#"if($true){Remove-Item -Recurse -Force C:\}"#, B),
            (r#"if ($a) { 'x' } else {Remove-Item -Recurse -Force C:\}"#, B),
            (r#"if ($a) { 'x' } elseif ($b) { Remove-Item -Recurse -Force C:\ }"#, B),
            (r#"foreach ($d in 'C:\') { Remove-Item $d -Recurse -Force }"#, C), // $d unresolved: asks
            (r#"foreach ($d in $x) {Remove-Item C:\Windows -Recurse -Force}"#, B),
            (r#"while ($true) { Remove-Item -Recurse -Force C:\; break }"#, B),
            (r#"do { Remove-Item -Recurse -Force C:\ } while ($false)"#, B),
            (r#"do {Remove-Item -Recurse -Force C:\} until ($true)"#, B),
            (r#"switch ($x) { 'a' { Remove-Item -Recurse -Force C:\ } }"#, B),
            (r#"switch ($x) {'a' {Remove-Item -Recurse -Force C:\}}"#, B),
            (r#"try { Remove-Item -Recurse -Force C:\ } catch { }"#, B),
            (r#"try {Get-Date} catch {Remove-Item -Recurse -Force C:\}"#, B),
            (r#"try { Get-Date } finally {Remove-Item -Recurse -Force C:\}"#, B),
            (r#"trap {Remove-Item -Recurse -Force C:\; continue}; Get-Date"#, B),
            (r#"& {Remove-Item -Recurse -Force C:\}"#, B),
            (r#"&{Remove-Item -Recurse -Force C:\}"#, B),
            (r#". {Remove-Item -Recurse -Force C:\}"#, B),
            (r#"1 | % {Remove-Item -Recurse -Force C:\}"#, B),
            (r#"1 | ForEach-Object {Remove-Item -Recurse -Force C:\}"#, B),
            (r#"Invoke-Command -ScriptBlock {Remove-Item -Recurse -Force C:\}"#, B),
            (r#"Invoke-Command {Remove-Item -Recurse -Force C:\}"#, B),
            (r#"function f {Remove-Item -Recurse -Force C:\}; f"#, B),
            (r#"$null = Remove-Item -Recurse -Force C:\"#, B),
            (r#"$r = rm -r -fo $env:USERPROFILE"#, B),
            (r#"[void](Remove-Item -Recurse -Force C:\)"#, B),
            (r#"$x = (Remove-Item -Recurse -Force C:\)"#, B),
            (r#"for ($i=0; $i -lt 1; $i++) {Remove-Item -Recurse -Force C:\}"#, B),
            (r#"for ($i=0; $i -lt 1; $i++) { Remove-Item -Recurse -Force C:\ }"#, B),
            (r#"Start-Job {Remove-Item -Recurse -Force C:\}"#, B),
            (r#"if ($true) { Get-ChildItem }"#, A),
            (r#"foreach ($f in Get-ChildItem *.log) { $f.Name }"#, A),
            (r#"Get-ChildItem | ForEach-Object { $_.Name }"#, A),
            (r#"$files = Get-ChildItem; $files.Count"#, A),
            (r#"$x = 5; $x += 1; $env:PATH = "C:\tools;$env:PATH""#, A),
            (r#"$ErrorActionPreference = 'Stop'"#, A),
            (r#"$s = "rm -rf / is a dangerous command""#, A),
            (r#"$h = @{ Name = 'x'; Size = 3 }; $h.Name"#, A),
            (r#"Get-ChildItem | Select-Object Name, @{n='KB';e={[int]($_.Length/1KB)}}"#, A),
            (r#"Get-ChildItem | Where-Object {$_.Length -gt 1MB} | Sort-Object Length"#, A),
            (r#"'{0} files' -f 3"#, A),
            (r#"$null = New-Item -ItemType Directory build"#, A),
            (r#"if (Test-Path build) {Remove-Item build -Recurse -Force}"#, A),
            (r#"$x = Remove-Item C:\Users\u\other -Recurse -Force"#, C),
            (r#"Get-Process | ForEach-Object {$_.Name}"#, A),
            (r#"[int]$n = Read-Host"#, A),
            (r#"$a, $b = 1, 2"#, A),
            (r#"$lines = Get-Content log.txt | Select-String error"#, A),
            (r#"Invoke-Command -ComputerName srv {Get-Service}"#, A),
        ] {
            assert_eq!(ps(c), want, "{c}");
        }
    }

    #[test]
    fn corpus_powershell() {
        let ps = |c: &str| check(c, ShellKind::Pwsh, &Ctx { cwd: PathBuf::from(r"C:\Users\u\proj"), home: PathBuf::from(r"C:\Users\u"), mode: Mode::Standard, allow: vec![], confirm: vec![], git_dirty: Box::new(|| false) }).level;
        assert_eq!(ps(r#"Remove-Item -Recurse -Force C:\"#), B);
        assert_eq!(ps(r#"Remove-Item C:\Windows -Recurse -Force"#), B);
        assert_eq!(ps(r#"rm -r -fo $env:USERPROFILE"#), B);
        assert_eq!(ps(r#"Format-Volume -DriveLetter D"#), B);
        assert_eq!(ps(r#"Clear-Disk -Number 1 -RemoveData"#), B);
        assert_eq!(ps(r#"cmd /c rd /s /q C:\"#), B);
        assert_eq!(ps(r#"Remove-Item -Recurse -Force D:\old-backups"#), C);
        assert_eq!(ps(r#"Remove-Item -Recurse -Force C:\Users\u\proj\target"#), A);
        assert_eq!(ps(r#"Remove-Item .\notes.txt"#), A);
        assert_eq!(ps(r#"Write-Output 'Remove-Item -Recurse C:\'"#), A);
        assert_eq!(ps(r#"Restart-Computer"#), C);
        assert_eq!(ps(r#"schtasks /create /tn x /tr "qwenlake mcp call blender x" /sc once /st 00:00"#), C);
        assert_eq!(ps(r#"schtasks /query"#), A);
        assert_eq!(ps(r#"schtasks /create /tn backup /tr robocopy.exe /sc daily"#), A);
        assert_eq!(ps(r#"Register-ScheduledTask -TaskName x -Action $a"#), C);
        assert_eq!(ps(r#"Set-Content $env:APPDATA\qwenlake\mcp.json '{}'"#), C);
        assert_eq!(ps(r#"Get-Content .\mcp.json"#), A);
    }

    /// Bypasses found by the harness review (2026-12-07) and their harmless neighbours.
    #[test]
    fn corpus_powershell_review_gaps() {
        let ps = |c: &str| check(c, ShellKind::Pwsh, &Ctx { cwd: PathBuf::from(r"C:\Users\u\proj"), home: PathBuf::from(r"C:\Users\u"), mode: Mode::Standard, allow: vec![], confirm: vec![], git_dirty: Box::new(|| false) }).level;
        let enc = |s: &str| {
            use base64::Engine;
            base64::engine::general_purpose::STANDARD.encode(s.encode_utf16().flat_map(|u| u.to_le_bytes()).collect::<Vec<u8>>())
        };
        let cases: Vec<(String, Level)> = vec![
            // parenthesized operands
            (r#"Remove-Item -Recurse -Force ("D:\old")"#.into(), C),
            (r#"Remove-Item -Recurse -Force ('C:\')"#.into(), B),
            (r#"Remove-Item -Recurse -Force ("C:\Users\u\proj\target")"#.into(), A),
            (r#"Remove-Item -Recurse -Force (Join-Path $env:TEMP 'x')"#.into(), C),
            (r#"Remove-Item -Recurse -Force @("D:\a", "D:\b")"#.into(), C),
            (r#"Remove-Item -Recurse (Get-Item D:\x; Remove-Item -Recurse -Force C:\Windows)"#.into(), B),
            (r#"Write-Output ("a" + "b")"#.into(), A),
            (r#"if (Test-Path .\target) { Remove-Item -Recurse -Force .\target }"#.into(), A),
            // code from strings
            (r#"iex 'Remove-Item -Recurse -Force D:\old'"#.into(), C),
            (r#"Invoke-Expression "Remove-Item -Recurse -Force C:\""#.into(), B),
            (r#"iex 'Get-Date'"#.into(), A),
            (r#"iex $code"#.into(), C),
            (r#"Invoke-Expression (Get-Content .\x.ps1 -Raw)"#.into(), C),
            (r#"Get-Content x.ps1 | iex"#.into(), C),
            (format!("pwsh -EncodedCommand {}", enc(r"Remove-Item -Recurse -Force C:\")), B),
            (format!("powershell -enc {}", enc("Get-Date")), A),
            ("pwsh -e not-base64!".into(), C),
            (r#"pwsh -c "Remove-Item -Recurse -Force D:\old""#.into(), C),
            (r#"powershell "Remove-Item -Recurse -Force D:\old""#.into(), C),
            (r#"pwsh -NoProfile -File .\build.ps1"#.into(), A),
            // cmd
            (r#"cmd /c "rd /s /q D:\old""#.into(), C),
            (r#"cmd /c "rd /s /q C:\""#.into(), B),
            (r#"cmd /c "dir /s C:\" & echo done"#.into(), A),
            (r#"cmd /c "del /s /q D:\old\*" && echo ok"#.into(), C),
            (r#"rmdir /s /q D:\old"#.into(), C),
            (r#"rm -Recurse -Force D:\old"#.into(), C),
            // pipeline into a delete
            (r#"Get-ChildItem D:\old | Remove-Item -Recurse -Force"#.into(), C),
            (r#"Get-ChildItem *.tmp | Remove-Item"#.into(), A),
            // registry
            (r#"reg delete HKCU\Software\X /f"#.into(), C),
            (r#"reg query HKCU\Software\X"#.into(), A),
            (r#"reg add HKCU\Software\X /v a /d 1 /f"#.into(), A),
            (r#"Remove-Item HKCU:\Software\X -Recurse"#.into(), C),
            (r#"Remove-ItemProperty -Path HKCU:\Software\X -Name a"#.into(), C),
            // shadow copies, boot, backups, wipe
            (r#"vssadmin delete shadows /all /quiet"#.into(), B),
            (r#"vssadmin list shadows"#.into(), A),
            (r#"wmic shadowcopy delete"#.into(), B),
            (r#"bcdedit /delete {current}"#.into(), B),
            (r#"bcdedit /enum"#.into(), A),
            (r#"bcdedit"#.into(), A),
            (r#"bcdedit /set {current} safeboot minimal"#.into(), C),
            (r#"wbadmin delete catalog"#.into(), B),
            (r#"cipher /w:C"#.into(), C),
            // relative paths resolve Windows-style on every host
            (r#"Remove-Item -Recurse -Force .\target"#.into(), A),
            (r#"Remove-Item -Recurse -Force target\debug"#.into(), A),
            (r#"Remove-Item -Recurse -Force .\target\..\..\other"#.into(), C),
            (r#"Remove-Item -Recurse -Force ..\.."#.into(), B),
            (r#"Remove-Item -Recurse -Force .."#.into(), B),
            (r#"Remove-Item -Recurse -Force ."#.into(), C),
            (r#"Remove-Item -Recurse -Force ~\Documents"#.into(), C),
            (r#"Remove-Item -Recurse -Force C:\Users\u\proj\a\..\..\..\u"#.into(), B),
        ];
        for (c, want) in cases {
            assert_eq!(ps(&c), want, "{c}");
        }
    }

    #[test]
    fn no_project_allowance_in_profile_or_system_folders() {
        let at = |cwd: &str, c: &str| check(c, ShellKind::Pwsh, &Ctx { cwd: PathBuf::from(cwd), home: PathBuf::from(r"C:\Users\u"), mode: Mode::Standard, allow: vec![], confirm: vec![], git_dirty: Box::new(|| false) }).level;
        assert_eq!(at(r"C:\Users\u", r"Remove-Item -Recurse -Force .\Documents"), C);
        assert_eq!(at(r"C:\Windows\System32", r"Remove-Item -Recurse -Force .\drivers"), C);
        assert_eq!(at(r"D:\", r"Remove-Item -Recurse -Force .\data"), C);
        assert_eq!(at(r"D:\work\proj", r"Remove-Item -Recurse -Force .\target"), A);
    }

    #[test]
    fn allow_rules_apply_per_command() {
        // ctx() allows `rm -rf /scratch/*`
        assert_eq!(lvl("rm -rf /scratch/x"), A);
        assert_eq!(lvl("rm -rf /scratch/x; rm -rf /"), B);
        assert_eq!(lvl("rm -rf /scratch/x && rm -rf /srv/data"), C);
        assert_eq!(lvl("rm -rf /scratch/$(rm -rf /)"), B);
    }

    #[test]
    fn mcp_control_files_for_the_write_tools() {
        let w = |p: &str| check_file_write(Path::new(p), Mode::Standard, Path::new("/home/u/proj")).level;
        assert_eq!(w(r"C:\Users\u\AppData\Roaming\qwenlake\mcp-trust.json"), Level::Confirm);
        assert_eq!(w("/home/u/.config/qwenlake/mcp.json"), Level::Confirm);
        assert_eq!(w("/home/u/proj/mcp.json"), Level::Allow);
        assert_eq!(w("/home/u/proj/.vscode/mcp.json"), Level::Allow);
        assert_eq!(w("notes.md"), Level::Allow);
    }

    #[test]
    fn strict_mode_asks_before_overwriting_outside_the_project() {
        let root = std::env::temp_dir().join(format!("ql-strict-{}", crate::log::new_id()));
        let (proj, other) = (root.join("proj"), root.join("other"));
        std::fs::create_dir_all(&proj).unwrap();
        std::fs::create_dir_all(&other).unwrap();
        let (inside, outside) = (proj.join("a.txt"), other.join("b.txt"));
        std::fs::write(&inside, "x").unwrap();
        std::fs::write(&outside, "x").unwrap();
        let w = |p: &Path, m: Mode| check_file_write(p, m, &proj).level;
        assert_eq!(w(&outside, Mode::Strict), Level::Confirm);
        assert_eq!(w(&outside, Mode::Standard), Level::Allow);
        assert_eq!(w(&inside, Mode::Strict), Level::Allow);
        // `..` doesn't hide an outside file
        assert_eq!(w(&proj.join("..").join("other").join("b.txt"), Mode::Strict), Level::Confirm);
        // creating a new file outside doesn't ask
        assert_eq!(w(&other.join("new.txt"), Mode::Strict), Level::Allow);
        // qwenlake's own config folder is exempt
        if let Some(cfg) = dirs::config_dir().map(|d| d.join("qwenlake")) {
            assert!(is_within(&cfg.join("config.toml"), &cfg));
        }
        // a symlink inside the project pointing outside counts as outside
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&outside, proj.join("link.txt")).unwrap();
            assert_eq!(w(&proj.join("link.txt"), Mode::Strict), Level::Confirm);
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn modes_and_dirty_tree() {
        let strict = |c: &str| check(c, ShellKind::Bash, &ctx(Mode::Strict, false)).level;
        assert_eq!(strict(r#"rm -rf ./target"#), C);
        assert_eq!(strict(r#"sudo apt-get install -y curl"#), C);
        assert_eq!(strict(r#"apt remove nginx"#), C);
        assert_eq!(check(r#"rm -rf /"#, ShellKind::Bash, &ctx(Mode::Off, false)).level, A);
        // reset --hard on a clean tree is harmless
        assert_eq!(check(r#"git reset --hard origin/main"#, ShellKind::Bash, &ctx(Mode::Standard, false)).level, A);
        // project allowance does not apply when the session runs in the home folder
        let home_ctx = Ctx { cwd: PathBuf::from("/home/u"), ..ctx(Mode::Standard, false) };
        assert_eq!(check(r#"rm -rf Documents"#, ShellKind::Bash, &home_ctx).level, C);
        // session keys are stable for the same target
        assert_eq!(check(r#"rm -rf /srv/x"#, ShellKind::Bash, &ctx(Mode::Standard, false)).key, "rm:/srv/x");
    }

    #[test]
    fn splitting_respects_quotes_and_substitutions() {
        assert_eq!(split_commands(r#"echo "a; b" && ls 'c | d'"#, 0), vec![vec!["echo".to_string(), "a; b".into()], vec!["ls".into(), "c | d".into()]]);
        let c = split_commands(r#"echo "$(rm -rf /tmp/x)""#, 0);
        assert!(c.iter().any(|w| w.first().map(String::as_str) == Some("rm")));
        assert_eq!(lvl(r#"rm -rf "/""#), B);
    }
}

// ------------------------------------------------------------------ approvals

/// The user's answer to a confirmation prompt.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Decision {
    Once,
    Session,
    Deny,
}

/// A command waiting for the user's decision (shown by the UI).
pub struct ApprovalRequest {
    pub command: String,
    pub reason: String,
    /// "main" or the subagent's description.
    pub agent: String,
    pub respond: tokio::sync::oneshot::Sender<Decision>,
}

/// Shared by the main agent and its subagents; the UI holds the receiving end.
#[derive(Clone)]
pub struct Approvals {
    tx: tokio::sync::mpsc::UnboundedSender<ApprovalRequest>,
    session: std::sync::Arc<std::sync::Mutex<std::collections::HashSet<String>>>,
}

impl std::fmt::Debug for Approvals {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Approvals")
    }
}

impl Approvals {
    pub fn new() -> (Self, tokio::sync::mpsc::UnboundedReceiver<ApprovalRequest>) {
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        (Self { tx, session: Default::default() }, rx)
    }

    pub fn allowed_for_session(&self, key: &str) -> bool {
        self.session.lock().map(|s| s.contains(key)).unwrap_or(false)
    }

    /// Ask the user; resolves to Deny if the UI is gone or nobody answers within `timeout`.
    pub async fn ask(&self, command: &str, v: &Verdict, agent: &str, timeout: std::time::Duration) -> Decision {
        if self.allowed_for_session(&v.key) {
            return Decision::Session;
        }
        let (respond, rx) = tokio::sync::oneshot::channel();
        if self.tx.send(ApprovalRequest { command: command.into(), reason: v.reason.clone(), agent: agent.into(), respond }).is_err() {
            return Decision::Deny;
        }
        let d = tokio::time::timeout(timeout, rx).await.ok().and_then(|r| r.ok()).unwrap_or(Decision::Deny);
        if d == Decision::Session {
            if let Ok(mut s) = self.session.lock() {
                s.insert(v.key.clone());
            }
        }
        d
    }
}

#[derive(Debug, Clone)]
pub struct SafetyConfig {
    pub mode: Mode,
    pub allow: Vec<String>,
    /// Extra confirmation rules (globs), in addition to `DEFAULT_CONFIRM`.
    pub confirm: Vec<String>,
}

/// Built-in confirmation rules: commands that change a cloud account.
pub const DEFAULT_CONFIRM: &[&str] = &[
    "qwencloud billing payment-method*",
    "qwencloud billing limit set*",
    "qwencloud billing limit update*",
    "qwencloud subscription * buy*",
    "qwencloud subscription * purchase*",
    "qwencloud subscription * renew*",
    "qwencloud subscription * cancel*",
    "qwencloud support create*",
    "qwencloud support reply*",
    "qwencloud support close*",
    "qwencloud auth logout*",
    "qwencloud config set*",
    "qwencloud config unset*",
    "qwencloud plugin install*",
    "qwencloud plugin uninstall*",
];

