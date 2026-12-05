//! Project identity (normalised git remote, else path) and host name.

use std::path::Path;

/// `git@github.com:Owner/Repo.git`, `https://user@github.com/Owner/Repo` → `github.com/owner/repo`.
pub fn normalize_remote(url: &str) -> String {
    let mut u = url.trim().to_string();
    if let Some(i) = u.find("://") {
        u = u[i + 3..].to_string();
    } else if let Some((host, path)) = u.split_once(':') {
        // scp-like syntax
        u = format!("{host}/{path}");
    }
    if let Some(i) = u.find('@') {
        if !u[..i].contains('/') {
            u = u[i + 1..].to_string();
        }
    }
    let u = u.trim_end_matches('/').trim_end_matches(".git");
    // strip port
    let u = match u.split_once('/') {
        Some((host, rest)) => format!("{}/{rest}", host.split(':').next().unwrap_or(host)),
        None => u.to_string(),
    };
    u.to_lowercase()
}

pub fn project_id(cwd: &Path) -> String {
    let out = std::process::Command::new("git").arg("-C").arg(cwd).args(["remote", "get-url", "origin"]).output();
    if let Ok(o) = out {
        if o.status.success() {
            let url = String::from_utf8_lossy(&o.stdout).trim().to_string();
            if !url.is_empty() {
                return normalize_remote(&url);
            }
        }
    }
    cwd.display().to_string()
}

/// Short display name for a project id.
pub fn short_name(project: &str) -> &str {
    project.trim_end_matches(['/', '\\']).rsplit(['/', '\\']).next().unwrap_or(project)
}

pub fn hostname() -> String {
    std::env::var("HOSTNAME")
        .or_else(|_| std::env::var("COMPUTERNAME"))
        .ok()
        .filter(|s| !s.is_empty())
        .or_else(|| std::fs::read_to_string("/etc/hostname").ok().map(|s| s.trim().to_string()))
        .or_else(|| std::process::Command::new("hostname").output().ok().map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string()))
        .unwrap_or_else(|| "unknown".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remotes_normalize_to_one_identity() {
        for u in [
            "git@github.com:Petri/QwenLake.git",
            "https://github.com/petri/qwenlake",
            "https://user@github.com/petri/qwenlake.git/",
            "ssh://git@github.com:22/petri/qwenlake.git",
        ] {
            assert_eq!(normalize_remote(u), "github.com/petri/qwenlake", "{u}");
        }
        assert_eq!(short_name("github.com/petri/qwenlake"), "qwenlake");
        assert_eq!(short_name("/home/x/Projects/nas/"), "nas");
    }
}
