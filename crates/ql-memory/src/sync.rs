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

/// Stage `paths` (relative or absolute), commit with `message` if anything changed, then push.
pub fn commit_push(dir: &Path, paths: &[&Path], message: &str, push: bool) -> Result<bool, String> {
    if !is_repo(dir) {
        return Ok(false);
    }
    for p in paths {
        git(dir, &["add", "--", &p.display().to_string()])?;
    }
    if git(dir, &["diff", "--cached", "--quiet"]).is_ok() {
        return Ok(false); // nothing staged
    }
    git(dir, &["commit", "-q", "-m", message])?;
    if push && has_remote(dir) {
        // Retry once after a rebase if another machine pushed first.
        if git(dir, &["push", "-q"]).is_err() {
            git(dir, &["pull", "--rebase", "--autostash", "-q"])?;
            git(dir, &["push", "-q"])?;
        }
    }
    Ok(true)
}
