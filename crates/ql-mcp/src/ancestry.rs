//! Is this process running under qwenlake (shell tool → … → `qwenlake mcp`)? A terminal prompt
//! is only offered to a human, i.e. when no ancestor is qwenlake: an agent could fake a terminal
//! (`script -c`, `unbuffer`, a pty) and type the answer itself.

/// Names of the ancestors of this process, nearest first (at most 64).
pub fn ancestor_names() -> Vec<String> {
    let mut out = vec![];
    let mut pid = std::process::id();
    for _ in 0..64 {
        let Some((parent, name)) = parent_of(pid) else { break };
        if parent == 0 || parent == pid {
            break;
        }
        pid = parent;
        match parent_of(pid) {
            Some((_, n)) => out.push(n),
            None => break,
        }
        let _ = name;
    }
    out
}

pub fn under_qwenlake() -> bool {
    ancestor_names().iter().any(|n| {
        let n = n.to_ascii_lowercase();
        let n = n.strip_suffix(".exe").unwrap_or(&n);
        n == "qwenlake"
    })
}

/// (parent pid, own executable name) of `pid`.
#[cfg(target_os = "linux")]
fn parent_of(pid: u32) -> Option<(u32, String)> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    // pid (comm) state ppid …; comm may contain spaces and parentheses: take the last ')'.
    let close = stat.rfind(')')?;
    let name = stat[stat.find('(')? + 1..close].to_string();
    let ppid = stat[close + 2..].split_whitespace().nth(1)?.parse().ok()?;
    Some((ppid, name))
}

#[cfg(windows)]
fn parent_of(pid: u32) -> Option<(u32, String)> {
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS};
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap == INVALID_HANDLE_VALUE {
            return None;
        }
        let mut e: PROCESSENTRY32W = std::mem::zeroed();
        e.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        let mut found = None;
        if Process32FirstW(snap, &mut e) != 0 {
            loop {
                if e.th32ProcessID == pid {
                    let len = e.szExeFile.iter().position(|&c| c == 0).unwrap_or(e.szExeFile.len());
                    found = Some((e.th32ParentProcessID, String::from_utf16_lossy(&e.szExeFile[..len])));
                    break;
                }
                if Process32NextW(snap, &mut e) == 0 {
                    break;
                }
            }
        }
        CloseHandle(snap);
        found
    }
}

#[cfg(all(unix, not(target_os = "linux")))]
fn parent_of(pid: u32) -> Option<(u32, String)> {
    let out = std::process::Command::new("ps").args(["-o", "ppid=,comm=", "-p", &pid.to_string()]).output().ok()?;
    let s = String::from_utf8_lossy(&out.stdout);
    let mut it = s.trim().splitn(2, char::is_whitespace);
    let ppid = it.next()?.trim().parse().ok()?;
    let name = it.next()?.trim().rsplit('/').next()?.to_string();
    Some((ppid, name))
}

#[cfg(test)]
mod tests {
    #[test]
    fn sees_its_own_ancestors() {
        // cargo test runs under cargo: the chain is not empty, and no qwenlake in it.
        let names = super::ancestor_names();
        assert!(!names.is_empty(), "no ancestors found");
        assert!(names.iter().any(|n| n.to_ascii_lowercase().starts_with("cargo")), "{names:?}");
        assert!(!super::under_qwenlake());
    }
}
