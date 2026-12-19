//! Optional git sync of the knowledge folder: pull at start, commit (+ push) after writes.

use std::path::Path;
use std::process::Command;

fn git(dir: &Path, args: &[&str]) -> Result<String, String> {
    let o = Command::new("git").arg("-C").arg(dir).args(args).output().map_err(|e| e.to_string())?;
    if o.status.success() {
        Ok(String::from_utf8_lossy(&o.stdout).trim().to_string())
    } else {
        Err(String::from_utf8_lossy(&o.stderr).trim().to_string())
    }
}

pub fn is_repo(dir: &Path) -> bool {
    dir.join(".git").exists()
}

fn has_remote(dir: &Path) -> bool {
    git(dir, &["remote"]).map(|r| !r.is_empty()).unwrap_or(false)
}

pub fn pull(dir: &Path) -> Result<(), String> {
    if !is_repo(dir) || !has_remote(dir) {
        return Ok(());
    }
    git(dir, &["pull", "--rebase", "--autostash", "-q"]).map(|_| ())
}

/// Commits that the remote doesn't have yet, as of the last contact with it (no network used).
/// True too if the branch has no upstream: then only the push can tell.
fn unpushed(dir: &Path) -> bool {
    git(dir, &["rev-list", "--count", "@{u}..HEAD"]).map(|n| n != "0").unwrap_or(true)
}

/// Commit the changes in `paths` (relative or absolute) with `message`, and nothing else: other
/// files the user has staged stay staged. With `push`, also push, including earlier commits that
/// were not pushed. True if it committed or pushed something.
pub fn commit_push(dir: &Path, paths: &[&Path], message: &str, push: bool) -> Result<bool, String> {
    if !is_repo(dir) {
        return Ok(false);
    }
    // Git refuses a path it doesn't know: a new knowledge folder may have no learnings yet. A
    // deleted file is known as long as it is tracked.
    let names: Vec<String> = paths.iter().map(|p| p.display().to_string()).collect();
    let mut known: Vec<&str> = vec![];
    for n in &names {
        let pending = git(dir, &["ls-files", "--cached", "--others", "--exclude-standard", "--", n])?;
        if !pending.is_empty() {
            known.push(n);
        }
    }
    let with = |args: &[&'static str]| -> Vec<String> { args.iter().copied().chain(["--"]).chain(known.iter().copied()).map(String::from).collect() };
    let run = |args: Vec<String>| git(dir, &args.iter().map(String::as_str).collect::<Vec<_>>());
    let mut done = false;
    if !known.is_empty() {
        run(with(&["add"]))?;
        if run(with(&["diff", "--cached", "--quiet"])).is_err() {
            let mut args = vec!["commit".to_string(), "-q".into(), "-m".into(), message.into()];
            args.extend(with(&[]));
            run(args)?;
            done = true;
        }
    }
    if push && has_remote(dir) && unpushed(dir) {
        // Retry once after a rebase if another machine pushed first.
        if git(dir, &["push", "-q"]).is_err() {
            git(dir, &["pull", "--rebase", "--autostash", "-q"])?;
            git(dir, &["push", "-q"])?;
        }
        done = true;
    }
    Ok(done)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    /// A fresh folder for the test, with a repository set up for commits.
    fn repo(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("ql-sync-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        for a in [&["init", "-q"][..], &["config", "user.name", "T"], &["config", "user.email", "t@example.invalid"], &["config", "commit.gpgsign", "false"], &["config", "core.hooksPath", ".none"]] {
            git(&d, a).unwrap();
        }
        d
    }

    fn write(d: &Path, file: &str, text: &str) {
        std::fs::create_dir_all(d.join(file).parent().unwrap()).unwrap();
        std::fs::write(d.join(file), text).unwrap();
    }

    fn all() -> [&'static Path; 2] {
        [Path::new("digests"), Path::new("learnings")]
    }

    #[test]
    fn commits_only_its_own_paths() {
        let d = repo("own");
        assert_eq!(commit_push(&d, &all(), "nothing there yet", false), Ok(false));
        // No learnings folder yet.
        write(&d, "digests/2026/a.md", "a");
        write(&d, "mine.txt", "staged by the user");
        git(&d, &["add", "mine.txt"]).unwrap();
        assert_eq!(commit_push(&d, &all(), "digest", false), Ok(true));
        assert_eq!(git(&d, &["show", "--format=", "--name-only", "HEAD"]).unwrap(), "digests/2026/a.md");
        assert_eq!(git(&d, &["diff", "--cached", "--name-only"]).unwrap(), "mine.txt");
        assert_eq!(commit_push(&d, &all(), "again", false), Ok(false));
        // A deleted file, by absolute path, as `learn rm` does.
        write(&d, "learnings/x.md", "x");
        let x = d.join("learnings").join("x.md");
        assert_eq!(commit_push(&d, &[&x], "add", false), Ok(true));
        std::fs::remove_file(&x).unwrap();
        assert_eq!(commit_push(&d, &[&x], "remove", false), Ok(true));
        assert_eq!(git(&d, &["ls-files", "learnings"]).unwrap(), "");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn pushes_earlier_commits_too() {
        let (d, remote) = (repo("push"), repo("remote"));
        let bare = remote.join("r.git");
        git(&remote, &["init", "-q", "--bare", "r.git"]).unwrap();
        git(&d, &["remote", "add", "origin", &bare.display().to_string()]).unwrap();
        write(&d, "learnings/x.md", "1");
        commit_push(&d, &all(), "first", false).unwrap();
        git(&d, &["push", "-q", "-u", "origin", "HEAD"]).unwrap();
        write(&d, "learnings/x.md", "2");
        commit_push(&d, &all(), "local only", false).unwrap();
        assert_eq!(commit_push(&d, &all(), "final", true), Ok(true));
        assert_eq!(git(&bare, &["rev-list", "--all", "--count"]).unwrap(), "2");
        // Nothing to push: the remote is not contacted (it is gone).
        std::fs::remove_dir_all(&remote).unwrap();
        assert_eq!(commit_push(&d, &all(), "final", true), Ok(false));
        write(&d, "learnings/x.md", "3");
        assert!(commit_push(&d, &all(), "offline", true).is_err());
        let _ = std::fs::remove_dir_all(&d);
    }
}
