//! Embeds the history-eval corpus (eval/history) so `qwenlake eval history` runs from any directory.

use std::path::Path;

fn walk(dir: &Path, root: &Path, out: &mut Vec<String>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    let mut entries: Vec<_> = rd.flatten().map(|e| e.path()).collect();
    entries.sort();
    for p in entries {
        if p.is_dir() {
            walk(&p, root, out);
        } else if p.extension().is_some_and(|x| x == "md" || x == "toml") {
            let rel = p.strip_prefix(root).unwrap().to_string_lossy().replace('\\', "/");
            let abs = p.canonicalize().unwrap().to_string_lossy().replace('\\', "/");
            out.push(format!("    ({rel:?}, include_str!({abs:?})),"));
        }
    }
}

fn main() {
    let root = Path::new("eval/history");
    println!("cargo:rerun-if-changed=eval/history");
    let mut files = vec![];
    walk(root, root, &mut files);
    let src = format!("/// (path relative to eval/history, contents)\npub const HISTORY_EVAL: &[(&str, &str)] = &[\n{}\n];\n", files.join("\n"));
    std::fs::write(Path::new(&std::env::var("OUT_DIR").unwrap()).join("history_eval.rs"), src).unwrap();
}
