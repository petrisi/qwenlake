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

/// Replace `path`'s content without ever leaving it half-written: write a temporary file next to
/// it, flush it to disk, then rename it over the original (a crash or a full disk leaves the
/// original as it was). A symlink is written through to its target and stays a link (a dangling
/// one gets its target created); Unix permissions are kept. Where the file can't be replaced
/// faithfully (Windows: another program holds it open; Unix: other hard links, or another owner
/// or group than a new file would get) it is written in place and the returned note says so.
/// Not carried over to the replacement: extended attributes, POSIX ACLs and SELinux labels
/// (a new file gets its folder's defaults), and on Windows explicit per-file ACLs.
pub fn atomic_write(path: &Path, content: &[u8]) -> std::io::Result<Option<&'static str>> {
    use std::io::Write;
    let target = match std::fs::symlink_metadata(path) {
        Ok(m) if m.file_type().is_symlink() => match std::fs::canonicalize(path) {
            Ok(t) => t,
            // Dangling link: create its target (as a plain write would), never replace the link.
            Err(_) => {
                let l = std::fs::read_link(path)?;
                if l.is_absolute() { l } else { path.parent().unwrap_or(Path::new(".")).join(l) }
            }
        },
        _ => path.to_path_buf(),
    };
    let meta = std::fs::metadata(&target).ok();
    if meta.as_ref().is_some_and(|m| m.permissions().readonly()) {
        return Err(std::io::Error::new(std::io::ErrorKind::PermissionDenied, "the file is read-only"));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if meta.as_ref().is_some_and(|m| m.nlink() > 1) {
            std::fs::write(&target, content)?;
            return Ok(Some("written in place: the file has other hard links, which replacing it would separate"));
        }
    }
    let dir = target.parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let name = target.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "file".into());
    static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp = dir.join(format!(".{name}.ql-tmp-{}-{n}", std::process::id()));
    // Ok(true): the replacement would get another owner or group than the file has (someone
    // else's file in a shared folder, a setgid folder): don't replace it.
    let staged = (|| {
        let mut f = std::fs::OpenOptions::new().write(true).create_new(true).open(&tmp)?;
        f.write_all(content)?;
        f.sync_all()?;
        #[cfg(unix)]
        if let Some(m) = &meta {
            use std::os::unix::fs::MetadataExt;
            let t = f.metadata()?;
            if t.uid() != m.uid() || t.gid() != m.gid() {
                return Ok(true);
            }
            std::fs::set_permissions(&tmp, m.permissions())?;
        }
        Ok::<_, std::io::Error>(false)
    })();
    match staged {
        Err(e) => {
            let _ = std::fs::remove_file(&tmp);
            return Err(e);
        }
        Ok(true) => {
            let _ = std::fs::remove_file(&tmp);
            std::fs::write(&target, content)?;
            return Ok(Some("written in place: the file belongs to another user or group, which replacing it would change"));
        }
        Ok(false) => {}
    }
    match std::fs::rename(&tmp, &target) {
        Ok(()) => {
            // Make the rename itself durable (Unix: the folder entry).
            #[cfg(unix)]
            if let Ok(d) = std::fs::File::open(dir) {
                let _ = d.sync_all();
            }
            Ok(None)
        }
        Err(e) => {
            let _ = std::fs::remove_file(&tmp);
            if meta.is_none() {
                return Err(e);
            }
            std::fs::write(&target, content)?;
            Ok(Some("written in place: the file couldn't be replaced (another program may have it open)"))
        }
    }
}

async fn write_file(path: &str, content: String) -> Result<Option<&'static str>, String> {
    let p = Path::new(path).to_path_buf();
    tokio::task::spawn_blocking(move || atomic_write(&p, content.as_bytes()))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())
}

pub async fn write(path: &str, content: &str) -> ToolOutcome {
    let p = Path::new(path);
    let old = tokio::fs::read_to_string(p).await.ok();
    if let Some(parent) = p.parent().filter(|d| !d.as_os_str().is_empty()) {
        if let Err(e) = tokio::fs::create_dir_all(parent).await {
            return ToolOutcome::error(format!("{path}: cannot create directory: {e}"));
        }
    }
    let note = match write_file(path, content.to_string()).await {
        Ok(n) => n.map(|n| format!(" [{n}]")).unwrap_or_default(),
        Err(e) => return ToolOutcome::error(format!("{path}: {e}")),
    };
    let (diff, s) = unified_diff(path, old.as_deref().unwrap_or(""), content);
    let verb = if old.is_some() { "Overwrote" } else { "Created" };
    ToolOutcome {
        output: format!("{verb} {path} ({} lines, +{} −{}){note}", content.lines().count(), s.added, s.removed),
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
        // The new text may have CRLF already: don't turn that into CR CR LF.
        (old_string.replace('\n', "\r\n"), new_string.replace("\r\n", "\n").replace('\n', "\r\n"))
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
    let note = match write_file(path, new.clone()).await {
        Ok(n) => n.map(|n| format!(" [{n}]")).unwrap_or_default(),
        Err(e) => return ToolOutcome::error(format!("{path}: {e}")),
    };
    let (diff, s) = unified_diff(path, &old, &new);
    let n = if replace_all { format!("{count} replacements") } else { "1 replacement".into() };
    ToolOutcome { output: format!("Edited {path}: {n} (+{} −{}){note}", s.added, s.removed), is_error: false, diff: Some(diff), images: vec![] }
}

/// Longest line `read` shows in full.
const MAX_LINE_CHARS: usize = 2000;
/// Beyond this size `read` stops counting lines after the requested range.
const COUNT_ALL_LINES_UP_TO: u64 = 256 * 1024 * 1024;

/// Bytes of a line kept in memory: enough for `MAX_LINE_CHARS` characters of any size.
const MAX_LINE_BYTES: usize = MAX_LINE_CHARS * 4 + 4;

/// Read one line into `buf` (with its line end), but only the first `MAX_LINE_BYTES` of it.
/// Returns the line's length in bytes and in characters (line end not counted); None at the end.
fn read_line_start(r: &mut impl std::io::BufRead, buf: &mut Vec<u8>) -> std::io::Result<Option<(u64, usize)>> {
    buf.clear();
    let (mut bytes, mut chars, mut last) = (0u64, 0usize, 0u8);
    loop {
        let chunk = match r.fill_buf() {
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            c => c?,
        };
        if chunk.is_empty() {
            return Ok((bytes > 0).then_some((bytes, chars)));
        }
        let end = chunk.iter().position(|b| *b == b'\n');
        let part = &chunk[..end.map_or(chunk.len(), |i| i + 1)];
        buf.extend_from_slice(&part[..part.len().min(MAX_LINE_BYTES - buf.len())]);
        bytes += part.len() as u64;
        chars += part.iter().filter(|b| **b & 0xC0 != 0x80).count(); // not UTF-8 continuation bytes
        if end.is_some() {
            let before = if part.len() > 1 { part[part.len() - 2] } else { last };
            chars -= 1 + usize::from(before == b'\r');
        }
        last = part[part.len() - 1];
        let n = part.len();
        r.consume(n);
        if end.is_some() {
            return Ok(Some((bytes, chars)));
        }
    }
}

/// The `read` tool's text part: numbered lines `offset..offset+limit` (1-based), read as a
/// stream so a huge file is never loaded whole, not even if it is one long line. Binary files are described, not dumped;
/// UTF-16 files (with a BOM, common on Windows) are decoded. Err for problems the agent
/// should notice (missing file, offset past the end).
pub fn read_lines(path: &Path, shown: &str, offset: usize, limit: usize) -> Result<String, String> {
    use std::io::Read;
    let mut f = std::fs::File::open(path).map_err(|e| format!("{shown}: {e}"))?;
    let size = f.metadata().map(|m| m.len()).unwrap_or(0);
    let mut head = vec![0u8; 8192];
    let n = f.read(&mut head).map_err(|e| format!("{shown}: {e}"))?;
    head.truncate(n);
    let utf16 = head.starts_with(&[0xFF, 0xFE]) || head.starts_with(&[0xFE, 0xFF]);
    if !utf16 && head.contains(&0) {
        return Ok(format!(
            "{shown} is a binary file ({size} bytes); not shown as text. Inspect it with a tool for its format, \
             or a hex dump (Format-Hex / xxd) for raw bytes."
        ));
    }
    let cut_line = |i: usize, cut: &str, chars: usize| format!("{:>6}\t{cut}… [line cut: {chars} characters]\n", i + 1);
    let numbered = |i: usize, l: &str| -> String {
        let chars = l.chars().count();
        if chars > MAX_LINE_CHARS {
            let cut: String = l.chars().take(MAX_LINE_CHARS).collect();
            cut_line(i, &cut, chars)
        } else {
            format!("{:>6}\t{l}\n", i + 1)
        }
    };
    let end = offset.saturating_sub(1).saturating_add(limit);
    let mut out = String::new();
    let mut total = 0usize;
    let mut counted_all = true;
    if utf16 {
        if size > COUNT_ALL_LINES_UP_TO {
            return Ok(format!("{shown} is a {size}-byte UTF-16 text file, too large to read here; convert it to UTF-8 first."));
        }
        let mut bytes = head;
        f.read_to_end(&mut bytes).map_err(|e| format!("{shown}: {e}"))?;
        let le = bytes.starts_with(&[0xFF, 0xFE]);
        let units: Vec<u16> = bytes[2..].as_chunks::<2>().0.iter().map(|c| if le { u16::from_le_bytes(*c) } else { u16::from_be_bytes(*c) }).collect();
        let text = String::from_utf16_lossy(&units);
        for (i, l) in text.lines().enumerate() {
            total = i + 1;
            if i + 1 >= offset && i < end {
                out.push_str(&numbered(i, l));
            }
        }
    } else {
        let mut r = std::io::BufReader::new(std::io::Cursor::new(head).chain(f));
        let mut buf = Vec::new();
        loop {
            let (bytes, chars) = match read_line_start(&mut r, &mut buf) {
                Ok(Some(n)) => n,
                Ok(None) => break,
                Err(e) => return Err(format!("{shown}: {e}")),
            };
            let i = total;
            total += 1;
            if i + 1 >= offset && i < end {
                let l = String::from_utf8_lossy(&buf);
                if bytes > buf.len() as u64 {
                    let cut: String = l.chars().take(MAX_LINE_CHARS).collect();
                    out.push_str(&cut_line(i, &cut, chars));
                } else {
                    out.push_str(&numbered(i, l.trim_end_matches(['\n', '\r'])));
                }
            } else if i >= end && size > COUNT_ALL_LINES_UP_TO {
                counted_all = false;
                break;
            }
        }
    }
    if total == 0 {
        return Ok(format!("{shown} is empty."));
    }
    if offset > total {
        return Err(format!("{shown} has {total} lines; offset {offset} is past the end."));
    }
    if !counted_all {
        out.push_str(&format!("[… more lines follow; the file has {size} bytes]\n"));
    } else if end < total {
        out.push_str(&format!("[… {} more lines; total {total}]\n", total - end));
    }
    Ok(out)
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
    async fn crlf_in_the_new_text_is_not_doubled() {
        let p = tmp("crlf.txt");
        for new in ["new\r\nline", "new\nline"] {
            std::fs::write(&p, "old\r\nend\r\n").unwrap();
            assert!(!edit(&p, "old", new, false).await.is_error);
            assert_eq!(std::fs::read_to_string(&p).unwrap(), "new\r\nline\r\nend\r\n", "{new:?}");
        }
    }

    #[test]
    fn only_the_start_of_a_long_line_is_kept() {
        // 3-byte characters, so that buffer ends fall inside some of them; CRLF; then short lines.
        let data = format!("{}\r\nshort\n\nlast", "€".repeat(100_000)).into_bytes();
        let (mut r, mut buf) = (std::io::BufReader::with_capacity(1000, &data[..]), vec![]);
        assert_eq!(read_line_start(&mut r, &mut buf).unwrap(), Some((300_002, 100_000)));
        assert_eq!(buf.len(), MAX_LINE_BYTES);
        for (line, n) in [("short\n", (6, 5)), ("\n", (1, 0)), ("last", (4, 4))] {
            assert_eq!(read_line_start(&mut r, &mut buf).unwrap(), Some(n));
            assert_eq!(buf, line.as_bytes());
        }
        assert_eq!(read_line_start(&mut r, &mut buf).unwrap(), None);
        let p = tmp("long.txt");
        std::fs::write(&p, &data).unwrap();
        let out = read_lines(Path::new(&p), "long.txt", 1, 10).unwrap();
        assert!(out.starts_with(&format!("     1\t{}… [line cut: 100000 characters]\n     2\tshort\n", "€".repeat(MAX_LINE_CHARS))), "{out}");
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

    fn leftovers(p: &str) -> Vec<String> {
        let dir = Path::new(p).parent().unwrap();
        std::fs::read_dir(dir).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| n.contains(".ql-tmp-")).collect()
    }

    #[tokio::test]
    async fn writes_replace_the_file_and_leave_no_temp_files() {
        let p = tmp("d.txt");
        write(&p, "old\n").await;
        let w = write(&p, "new\n").await;
        assert!(!w.is_error && w.output.starts_with("Overwrote") && !w.output.contains('['), "{}", w.output);
        assert!(!edit(&p, "new", "newer", false).await.is_error);
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "newer\n");
        assert!(leftovers(&p).is_empty(), "{:?}", leftovers(&p));
    }

    #[tokio::test]
    async fn read_only_file_is_refused_and_unchanged() {
        let p = tmp("ro.txt");
        std::fs::write(&p, "keep\n").unwrap();
        let mut perm = std::fs::metadata(&p).unwrap().permissions();
        perm.set_readonly(true);
        std::fs::set_permissions(&p, perm.clone()).unwrap();
        let w = write(&p, "lost\n").await;
        assert!(w.is_error && w.output.contains("read-only"), "{}", w.output);
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "keep\n");
        assert!(leftovers(&p).is_empty());
        #[allow(clippy::permissions_set_readonly_false)]
        perm.set_readonly(false);
        std::fs::set_permissions(&p, perm).unwrap();
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn unix_permissions_symlinks_and_hard_links_survive() {
        use std::os::unix::fs::PermissionsExt;
        let p = tmp("perm.sh");
        std::fs::write(&p, "#!/bin/sh\n").unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o750)).unwrap();
        assert!(!write(&p, "#!/bin/sh\necho hi\n").await.is_error);
        assert_eq!(std::fs::metadata(&p).unwrap().permissions().mode() & 0o777, 0o750);
        // a symlink is written through and stays a link
        let link = Path::new(&p).with_file_name("link.sh");
        std::os::unix::fs::symlink(&p, &link).unwrap();
        assert!(!write(link.to_str().unwrap(), "via link\n").await.is_error);
        assert!(std::fs::symlink_metadata(&link).unwrap().file_type().is_symlink());
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "via link\n");
        // a hard-linked file is written in place, so both names keep the same content
        let hard = Path::new(&p).with_file_name("hard.sh");
        std::fs::hard_link(&p, &hard).unwrap();
        let w = write(&p, "both\n").await;
        assert!(w.output.contains("hard links"), "{}", w.output);
        assert_eq!(std::fs::read_to_string(&hard).unwrap(), "both\n");
        // a dangling symlink: its target is created, the link stays a link
        let dangling = Path::new(&p).with_file_name("dangling.txt");
        std::os::unix::fs::symlink("made-by-write.txt", &dangling).unwrap();
        assert!(!write(dangling.to_str().unwrap(), "created\n").await.is_error);
        assert!(std::fs::symlink_metadata(&dangling).unwrap().file_type().is_symlink());
        assert_eq!(std::fs::read_to_string(Path::new(&p).with_file_name("made-by-write.txt")).unwrap(), "created\n");
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn windows_file_held_open_is_written_in_place() {
        use std::os::windows::fs::OpenOptionsExt;
        let p = tmp("open.txt");
        std::fs::write(&p, "old\n").unwrap();
        // Another program holding the file open without FILE_SHARE_DELETE: it can't be replaced.
        let _held = std::fs::OpenOptions::new().read(true).share_mode(0x1 | 0x2).open(&p).unwrap();
        let w = write(&p, "new\n").await;
        assert!(!w.is_error && w.output.contains("written in place"), "{}", w.output);
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "new\n");
        assert!(leftovers(&p).is_empty());
    }

    #[test]
    fn read_lines_edge_cases() {
        let p = tmp("r.txt");
        let path = Path::new(&p);
        std::fs::write(path, "a\nb\r\nc").unwrap();
        assert_eq!(read_lines(path, "r.txt", 1, 2000).unwrap(), "     1\ta\n     2\tb\n     3\tc\n");
        assert_eq!(read_lines(path, "r.txt", 2, 1).unwrap(), "     2\tb\n[… 1 more lines; total 3]\n");
        assert!(read_lines(path, "r.txt", 9, 5).unwrap_err().contains("has 3 lines; offset 9 is past the end"));
        assert!(read_lines(path, "r.txt", usize::MAX, usize::MAX).is_err());
        assert!(read_lines(path, "r.txt", 1, usize::MAX).is_ok());
        // empty
        std::fs::write(path, "").unwrap();
        assert!(read_lines(path, "r.txt", 1, 10).unwrap().contains("is empty"));
        // binary
        std::fs::write(path, [0x89, b'P', b'N', b'G', 0, 0, 1, 2]).unwrap();
        assert!(read_lines(path, "r.txt", 1, 10).unwrap().contains("binary file (8 bytes)"));
        // UTF-16LE with BOM (e.g. a .reg export)
        let mut b = vec![0xFF, 0xFE];
        b.extend("Windows Registry Editor\r\nkey=ä\r\n".encode_utf16().flat_map(|u| u.to_le_bytes()));
        std::fs::write(path, b).unwrap();
        assert_eq!(read_lines(path, "r.txt", 2, 1).unwrap(), "     2\tkey=ä\n");
        // a very long line is cut
        std::fs::write(path, "y".repeat(5000)).unwrap();
        let out = read_lines(path, "r.txt", 1, 1).unwrap();
        assert!(out.contains("[line cut: 5000 characters]") && out.len() < 2100, "{}", out.len());
        // missing
        assert!(read_lines(&path.with_file_name("nope"), "nope", 1, 1).is_err());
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
