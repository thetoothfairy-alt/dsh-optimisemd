//! Reproducible, read-only observation of the files this tool contributes to context.
//! It reports bytes and rows it can read. It deliberately does not guess prompt token counts,
//! which belong to the host's tokenizer and prompt assembly, not this plugin.
use serde::Serialize;
use std::fs;
use std::path::Path;

#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct Baseline {
    pub schema: u32,
    pub memory_bytes: usize,
    pub memory_rows: usize,
    pub active_markdown_files: usize,
    pub active_markdown_bytes: usize,
    pub prompt_tokens: Option<u64>,
    pub token_telemetry: &'static str,
}
fn scan(dir: &Path, out: &mut (usize, usize)) {
    let Ok(read) = fs::read_dir(dir) else { return };
    let mut entries: Vec<_> = read.flatten().collect();
    entries.sort_by_key(|e| e.file_name());
    for e in entries {
        let p = e.path();
        let name = e.file_name();
        let name = name.to_string_lossy();
        if name == ".git"
            || name == "target"
            || name == "node_modules"
            || name == "logs"
            || name == "archive"
        {
            continue;
        }
        let Ok(meta) = fs::symlink_metadata(&p) else {
            continue;
        };
        if meta.file_type().is_symlink() {
            continue;
        }
        if meta.is_dir() {
            scan(&p, out);
        } else if name.ends_with(".md") {
            if let Ok(b) = fs::read(&p) {
                out.0 += 1;
                out.1 += b.len();
            }
        }
    }
}
/// No write path is reachable from this function.
pub fn measure(root: &Path) -> Baseline {
    let memory = fs::read(root.join("MEMORY.md")).unwrap_or_default();
    let rows = String::from_utf8_lossy(&memory)
        .lines()
        .filter(|l| {
            let t = l.trim();
            t.starts_with('|')
                && !t
                    .replace('|', "")
                    .chars()
                    .all(|c| matches!(c, '-' | ':' | ' '))
        })
        .count();
    let mut count = (0, 0);
    scan(root, &mut count);
    Baseline {
        schema: 1,
        memory_bytes: memory.len(),
        memory_rows: rows,
        active_markdown_files: count.0,
        active_markdown_bytes: count.1,
        prompt_tokens: None,
        token_telemetry: "unavailable: prompt assembly happens outside optimisemd",
    }
}
