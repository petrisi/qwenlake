//! `edit` and `write` tools with unified diffs for the UI.

use crate::tools::ToolOutcome;
use similar::{ChangeTag, TextDiff};
use std::path::Path;

pub struct DiffStats {
    pub added: usize,
    pub removed: usize,
}

pub fn unified_diff(path: &str, old: &str, new: &str) -> (String, DiffStats) {
    let diff = TextDiff::from_lines(old, new);
    let mut stats = DiffStats { added: 0, removed: 0 };
    for c in diff.iter_all_changes() {
        match c.tag() {
            ChangeTag::Insert => stats.added += 1,
            ChangeTag::Delete => stats.removed += 1,
            ChangeTag::Equal => {}
        }
    }
    let text = diff.unified_diff().context_radius(3).header(&format!("a/{path}"), &format!("b/{path}")).to_string();
    (text, stats)
}

pub async fn write(path: &str, content: &str) -> ToolOutcome {
    let p = Path::new(path);
    let old = tokio::fs::read_to_string(p).await.ok();
    if let Some(parent) = p.parent().filter(|d| !d.as_os_str().is_empty()) {
        if let Err(e) = tokio::fs::create_dir_all(parent).await {
            return ToolOutcome::error(format!("{path}: cannot create directory: {e}"));
        }
    }
    if let Err(e) = tokio::fs::write(p, content).await {
        return ToolOutcome::error(format!("{path}: {e}"));
    }
    let (diff, s) = unified_diff(path, old.as_deref().unwrap_or(""), content);
    let verb = if old.is_some() { "Overwrote" } else { "Created" };
    ToolOutcome {
        output: format!("{verb} {path} ({} lines, +{} −{})", content.lines().count(), s.added, s.removed),
        is_error: false,
        diff: Some(diff),
        images: vec![],
    }
}

pub async fn edit(path: &str, old_string: &str, new_string: &str, replace_all: bool) -> ToolOutcome {
    if old_string.is_empty() {
        return ToolOutcome::error("old_string must not be empty (use `write` to create a file)".into());
    }
    if old_string == new_string {
        return ToolOutcome::error("old_string and new_string are identical".into());
    }
    let old = match tokio::fs::read_to_string(path).await {
        Ok(s) => s,
        Err(e) => return ToolOutcome::error(format!("{path}: {e}")),
    };
    // Tolerate CRLF files when the model sends LF.
    let crlf = old.contains("\r\n") && !old_string.contains("\r\n");
    let (needle, repl) = if crlf {
        (old_string.replace('\n', "\r\n"), new_string.replace('\n', "\r\n"))
    } else {
        (old_string.to_string(), new_string.to_string())
    };
    let count = old.matches(&needle).count();
    if count == 0 {
        return ToolOutcome::error(format!(
            "{path}: old_string not found. Read the file again and copy the exact text (including whitespace)."
        ));
    }
    if count > 1 && !replace_all {
        return ToolOutcome::error(format!(
            "{path}: old_string matches {count} times. Add surrounding context to make it unique, or set replace_all."
        ));
    }
    let new = if replace_all { old.replace(&needle, &repl) } else { old.replacen(&needle, &repl, 1) };
    if let Err(e) = tokio::fs::write(path, &new).await {
        return ToolOutcome::error(format!("{path}: {e}"));
    }
    let (diff, s) = unified_diff(path, &old, &new);
    let n = if replace_all { format!("{count} replacements") } else { "1 replacement".into() };
    ToolOutcome { output: format!("Edited {path}: {n} (+{} −{})", s.added, s.removed), is_error: false, diff: Some(diff), images: vec![] }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> String {
        let d = std::env::temp_dir().join(format!("ql-test-{}", crate::log::new_id()));
        std::fs::create_dir_all(&d).unwrap();
        d.join(name).display().to_string()
    }

    #[tokio::test]
    async fn write_then_edit_with_diff() {
        let p = tmp("a.txt");
        let w = write(&p, "one\ntwo\nthree\n").await;
        assert!(!w.is_error && w.output.starts_with("Created"));
        let e = edit(&p, "two", "TWO", false).await;
        assert!(!e.is_error, "{}", e.output);
        let d = e.diff.unwrap();
        assert!(d.contains("-two") && d.contains("+TWO"));
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "one\nTWO\nthree\n");
    }

    #[tokio::test]
    async fn edit_rejects_ambiguous_and_missing() {
        let p = tmp("b.txt");
        write(&p, "x\nx\n").await;
        assert!(edit(&p, "x", "y", false).await.output.contains("matches 2 times"));
        assert!(edit(&p, "zzz", "y", false).await.output.contains("not found"));
        let all = edit(&p, "x", "y", true).await;
        assert!(!all.is_error);
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "y\ny\n");
    }

    #[tokio::test]
    async fn edit_handles_crlf() {
        let p = tmp("c.txt");
        std::fs::write(&p, "a\r\nb\r\nc\r\n").unwrap();
        let e = edit(&p, "a\nb", "A\nB", false).await;
        assert!(!e.is_error, "{}", e.output);
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "A\r\nB\r\nc\r\n");
    }
}
