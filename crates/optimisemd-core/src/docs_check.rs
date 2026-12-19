//! Read-only documentation checks.
//!
//! `check` walks the active Markdown surfaces (`*.md` at the workspace root, `docs/**`, `skills/**`),
//! masks fenced and inline code before reading links, and reports missing local targets, missing or
//! duplicated heading anchors, and rows in the two shipped evidence indexes that do not carry the
//! evidence their convention requires. It never writes anything.

use std::collections::HashMap;
use std::fs;
use std::path::{Component, Path, PathBuf};

use serde::Serialize;

/// One documentation finding. `path` is relative to the check root, with `/` separators; `line` is 1-based.
#[derive(Serialize, Debug, Clone, PartialEq)]
pub struct Issue {
    pub path: String,
    pub line: usize,
    pub code: String,
    pub message: String,
}

const HISTORICAL: &str = "<!-- optimisemd: historical-link -->";
const EVIDENCE_EXEMPT: &str = "<!-- optimisemd: evidence-exempt:";
const ROOT_FALLBACK_DIRS: [&str; 8] = [
    "docs/", "skills/", "memory/", "scripts/", "bin/", "tools/", "crates/", "tests/",
];
const EXCLUDED_COMPONENTS: [&str; 6] = [
    ".git",
    "target",
    "node_modules",
    "archive",
    "archives",
    "reports",
];

/// Check the active Markdown files under `root`. Read-only; issues are sorted by path, line, code, message.
pub fn check(root: &Path) -> Vec<Issue> {
    let mut checker = Checker {
        root,
        anchors: HashMap::new(),
        issues: Vec::new(),
    };
    for (absolute, relative) in collect_markdown(root) {
        checker.check_file(&absolute, &relative);
    }
    check_section_indexes(root, &mut checker.issues);
    // Lifecycle metadata is part of the same gate: active documents must not carry an
    // unknown status, malformed successor, cycle, retired target or missing successor.
    checker.issues.extend(
        crate::lifecycle::validate(root)
            .into_iter()
            .map(|issue| Issue {
                path: issue.path,
                line: issue.line,
                code: "lifecycle".to_string(),
                message: issue.message,
            }),
    );
    checker.issues.sort_by(|a, b| {
        a.path
            .cmp(&b.path)
            .then(a.line.cmp(&b.line))
            .then(a.code.cmp(&b.code))
            .then(a.message.cmp(&b.message))
    });
    checker.issues
}

struct Checker<'a> {
    root: &'a Path,
    // Cache heading-anchor counts per absolute file; `None` means the file could not be read as UTF-8.
    anchors: HashMap<PathBuf, Option<HashMap<String, usize>>>,
    issues: Vec<Issue>,
}

impl<'a> Checker<'a> {
    fn push(&mut self, path: &str, line: usize, code: &str, message: String) {
        self.issues.push(Issue {
            path: path.to_string(),
            line,
            code: code.to_string(),
            message,
        });
    }

    fn anchor_counts(&mut self, path: &Path) -> Option<&HashMap<String, usize>> {
        if !self.anchors.contains_key(path) {
            let counts = fs::read_to_string(path)
                .ok()
                .map(|src| heading_anchor_counts(&mask_fences(&src)));
            self.anchors.insert(path.to_path_buf(), counts);
        }
        self.anchors.get(path).and_then(|entry| entry.as_ref())
    }

    fn check_file(&mut self, absolute: &Path, relative: &Path) {
        let rel = relative_display(relative);
        let Ok(src) = fs::read_to_string(absolute) else {
            return;
        };
        self.check_links(absolute, &rel, &src);
        if rel == "docs/RULES.md" {
            self.check_rules(&rel, &src);
        }
        if rel == "docs/lesson-details.md" {
            self.check_lessons(&rel, &src);
        }
        let headings = heading_entries(&mask_fences(&src));
        let mut occurrences: HashMap<&str, Vec<usize>> = HashMap::new();
        for heading in &headings {
            occurrences
                .entry(&heading.anchor)
                .or_default()
                .push(heading.line);
        }
        for heading in &headings {
            let lines = &occurrences[heading.anchor.as_str()];
            if lines.len() < 2 {
                continue;
            }
            let others: Vec<_> = lines
                .iter()
                .filter(|line| **line != heading.line)
                .map(|line| format!("line {line}"))
                .collect();
            self.push(
                &rel,
                heading.line,
                "duplicate-anchor",
                format!(
                    "heading anchor '{}' also occurs at {}",
                    heading.anchor,
                    others.join(", ")
                ),
            );
        }
    }

    fn check_links(&mut self, absolute: &Path, rel: &str, src: &str) {
        let fenced = mask_fences(src);
        let masked = mask_inline_code(&fenced);
        for (index, line) in masked.split('\n').enumerate() {
            let line_no = index + 1;
            let historical = line.contains(HISTORICAL);
            let mut targets = find_inline_links(line);
            if let Some(target) = parse_reference_definition(line) {
                targets.push(target);
            }
            let redirect = line.find("<!-- optimisemd: redirect:").and_then(|start| {
                let rest = &line[start + "<!-- optimisemd: redirect:".len()..];
                rest.split_once("-->").map(|(dest, _)| dest.trim())
            });
            for target in targets {
                if let Some(dest) = redirect {
                    if let Err(reason) = self.redirect_destination(absolute, dest) {
                        self.push(rel, line_no, "redirect", reason);
                        continue;
                    }
                    let mut redirected = dest.to_string();
                    if let Some((_, fragment)) = target.split_once('#') {
                        redirected.push('#');
                        redirected.push_str(fragment);
                    }
                    self.check_target(absolute, rel, line_no, &redirected, historical);
                } else {
                    self.check_target(absolute, rel, line_no, &target, historical);
                }
            }
        }
    }

    fn check_target(
        &mut self,
        current_absolute: &Path,
        current_rel: &str,
        line: usize,
        raw: &str,
        historical: bool,
    ) {
        let raw = raw.trim();
        if raw.is_empty() || is_external(raw) {
            return;
        }
        let (raw_path, fragment) = match raw.split_once('#') {
            Some((path, fragment)) => (path, Some(fragment)),
            None => (raw, None),
        };
        // A literal query selects a representation of the same file; an encoded question mark
        // remains part of the filename. Keep the fragment for the heading check below.
        let raw_path = raw_path.split_once('?').map_or(raw_path, |(path, _)| path);
        let decoded_path = percent_decode(raw_path);

        if decoded_path.is_empty() {
            // Same-page fragment: never complain about an unknown heading, but duplicate headings
            // still make the intended target ambiguous.
            let Some(fragment) = fragment.filter(|f| !f.is_empty()) else {
                return;
            };
            if historical {
                return;
            }
            let fragment = percent_decode(fragment);
            let count = match self.anchor_counts(current_absolute) {
                Some(counts) => counts.get(&fragment).copied().unwrap_or(0),
                None => return,
            };
            if count > 1 {
                self.push(
                    current_rel,
                    line,
                    "ambiguous-anchor",
                    format!("heading anchor #{fragment} appears {count} times in {current_rel}"),
                );
            }
            return;
        }

        let Some(target) = self.resolve_target(current_absolute, raw_path, &decoded_path) else {
            // The historical-link exemption covers fragments only, never a missing path.
            self.push(
                current_rel,
                line,
                "link",
                format!("missing local target: {raw}"),
            );
            return;
        };

        let Some(fragment) = fragment.filter(|f| !f.is_empty()) else {
            return;
        };
        let is_markdown = Path::new(&decoded_path)
            .extension()
            .map(|ext| ext.eq_ignore_ascii_case("md"))
            .unwrap_or(false);
        if !is_markdown || historical {
            return;
        }
        let fragment = percent_decode(fragment);
        let count = match self.anchor_counts(&target) {
            Some(counts) => counts.get(&fragment).copied().unwrap_or(0),
            None => return,
        };
        if count == 0 {
            self.push(
                current_rel,
                line,
                "anchor",
                format!("missing heading anchor #{fragment} in {raw}"),
            );
        } else if count > 1 {
            self.push(
                current_rel,
                line,
                "ambiguous-anchor",
                format!("heading anchor #{fragment} appears {count} times in {raw}"),
            );
        }
    }

    /// Existing local links must resolve inside the checked workspace. Canonicalisation catches
    /// a symlinked parent or file that points at content outside it.
    fn contained(&self, candidate: &Path) -> bool {
        let (Ok(root), Ok(path)) = (fs::canonicalize(self.root), fs::canonicalize(candidate))
        else {
            return false;
        };
        path.starts_with(root)
    }

    /// Redirects do not get to turn an original missing target into an external URL, directory or
    /// escaping path. They name an existing regular file inside this workspace.
    fn redirect_destination(&self, current_absolute: &Path, dest: &str) -> Result<(), String> {
        if dest.is_empty() || dest.contains('#') || dest.contains('?') {
            return Err(
                "redirect requires one local destination without a fragment or query".into(),
            );
        }
        if is_external(dest) {
            return Err("redirect must name a local destination inside the workspace".into());
        }
        let decoded = percent_decode(dest);
        let destination = Path::new(&decoded);
        if destination.is_absolute() {
            return Err("redirect must name a local destination inside the workspace".into());
        }
        let Some(parent) = current_absolute.parent() else {
            return Err("redirect must name a local destination inside the workspace".into());
        };
        let candidate = parent.join(destination);
        if !self.contained(&candidate) {
            return Err(
                "redirect must name an existing local destination inside the workspace".into(),
            );
        }
        if !fs::metadata(&candidate).is_ok_and(|m| m.is_file()) {
            return Err("redirect destination must be an existing regular file".into());
        }
        Ok(())
    }

    fn resolve_target(
        &self,
        current_absolute: &Path,
        raw_path: &str,
        decoded_path: &str,
    ) -> Option<PathBuf> {
        let target = Path::new(decoded_path);
        let relative_candidate = match current_absolute.parent() {
            Some(dir) => dir.join(target),
            None => target.to_path_buf(),
        };
        if self.contained(&relative_candidate) {
            return Some(relative_candidate);
        }
        // A bare workspace-relative path is accepted only for the known top-level directories.
        if ROOT_FALLBACK_DIRS
            .iter()
            .any(|prefix| raw_path.starts_with(prefix))
        {
            let root_candidate = self.root.join(target);
            if self.contained(&root_candidate) {
                return Some(root_candidate);
            }
        }
        None
    }

    fn check_rules(&mut self, rel: &str, src: &str) {
        let fenced = mask_fences(src);
        let masked = mask_inline_code(&fenced);
        for (index, line) in masked.split('\n').enumerate() {
            let Some(cells) = split_table_cells(line) else {
                continue;
            };
            let Some(first) = cells.first() else {
                continue;
            };
            if !is_rule_id(first) {
                continue;
            }
            let has_link = find_inline_links(line)
                .iter()
                .any(|target| is_local_markdown_link(target));
            let exempt = has_evidence_exemption(line);
            if !has_link && !exempt {
                self.push(
                    rel,
                    index + 1,
                    "evidence",
                    "rule row needs a local markdown link or an evidence-exempt comment"
                        .to_string(),
                );
            }
        }
    }

    fn check_lessons(&mut self, rel: &str, src: &str) {
        let fenced = mask_fences(src);
        for (index, line) in fenced.split('\n').enumerate() {
            let line_no = index + 1;
            let Some(cells) = split_table_cells(line) else {
                continue;
            };
            if cells.len() < 2 {
                continue;
            }
            let token = strip_token_wrappers(cells[0].trim());
            for cell in &cells {
                let Some(path_text) = backticked_lesson_path(cell) else {
                    continue;
                };
                let target = self.root.join(path_text);
                let is_regular = fs::symlink_metadata(&target)
                    .map(|meta| meta.is_file())
                    .unwrap_or(false);
                if !is_regular {
                    self.push(
                        rel,
                        line_no,
                        "evidence",
                        format!("lesson file is missing or not a regular file: {path_text}"),
                    );
                    continue;
                }
                let Ok(body) = fs::read_to_string(&target) else {
                    self.push(
                        rel,
                        line_no,
                        "evidence",
                        format!("lesson file is unreadable: {path_text}"),
                    );
                    continue;
                };
                if token.is_empty() || !body.contains(token.as_str()) {
                    self.push(
                        rel,
                        line_no,
                        "evidence-token",
                        format!("lesson file {path_text} does not contain token {token}"),
                    );
                }
            }
        }
    }
}

fn is_markdown_name(name: &std::ffi::OsStr) -> bool {
    Path::new(name)
        .extension()
        .map(|ext| ext.eq_ignore_ascii_case("md"))
        .unwrap_or(false)
}

/// Whether a path relative to the workspace root has an excluded component or the `memory/logs` pair.
fn skip_components(relative: &Path) -> bool {
    let components: Vec<String> = relative
        .components()
        .filter_map(|component| match component {
            Component::Normal(part) => Some(part.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect();
    if components
        .iter()
        .any(|part| EXCLUDED_COMPONENTS.contains(&part.as_str()))
    {
        return true;
    }
    components
        .windows(2)
        .any(|pair| pair[0] == "memory" && pair[1] == "logs")
}

fn collect_markdown(root: &Path) -> Vec<(PathBuf, PathBuf)> {
    let mut files = Vec::new();
    let Ok(entries) = fs::read_dir(root) else {
        return files;
    };
    let mut entries: Vec<_> = entries.flatten().collect();
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        // `file_type` from `DirEntry` does not follow symlinks.
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if file_type.is_symlink() {
            continue;
        }
        let path = entry.path();
        let name = entry.file_name();
        if file_type.is_file() && is_markdown_name(&name) {
            files.push((path, PathBuf::from(&name)));
        } else if file_type.is_dir() && (name == "docs" || name == "skills") {
            let relative = PathBuf::from(&name);
            if !skip_components(&relative) {
                walk_markdown(&path, &relative, &mut files);
            }
        }
    }
    files.sort_by(|a, b| a.1.cmp(&b.1));
    files
}

fn walk_markdown(dir: &Path, relative: &Path, files: &mut Vec<(PathBuf, PathBuf)>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<_> = entries.flatten().collect();
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if file_type.is_symlink() {
            continue;
        }
        let path = entry.path();
        let child_relative = relative.join(entry.file_name());
        if skip_components(&child_relative) {
            continue;
        }
        if file_type.is_dir() {
            walk_markdown(&path, &child_relative, files);
        } else if file_type.is_file() && is_markdown_name(&entry.file_name()) {
            files.push((path, child_relative));
        }
    }
}

fn relative_display(relative: &Path) -> String {
    relative
        .components()
        .filter_map(|component| match component {
            Component::Normal(part) => Some(part.to_string_lossy().into_owned()),
            Component::CurDir => None,
            other => Some(other.as_os_str().to_string_lossy().into_owned()),
        })
        .collect::<Vec<_>>()
        .join("/")
}

/// Replace fenced code blocks (including their fence lines) with blank lines, preserving line count.
fn mask_fences(src: &str) -> String {
    let mut lines = Vec::new();
    let mut fence: Option<(char, usize)> = None;
    for line in src.split('\n') {
        let bare = line.strip_suffix('\r').unwrap_or(line);
        let trimmed = bare.trim_start_matches(' ');
        let indent = bare.len() - trimmed.len();
        let mut masked = false;

        if let Some((fence_char, fence_len)) = fence {
            masked = true;
            if indent <= 3 {
                let run = trimmed.chars().take_while(|&c| c == fence_char).count();
                let after = &trimmed[run..];
                if run >= fence_len && after.trim().is_empty() {
                    fence = None;
                }
            }
        } else if indent <= 3 {
            if let Some(fence_char) = trimmed.chars().next().filter(|&c| c == '`' || c == '~') {
                let run = trimmed.chars().take_while(|&c| c == fence_char).count();
                if run >= 3 {
                    let after = &trimmed[run..];
                    // A backtick fence's info string may not contain a backtick.
                    if !(fence_char == '`' && after.contains('`')) {
                        fence = Some((fence_char, run));
                        masked = true;
                    }
                }
            }
        }

        lines.push(if masked {
            String::new()
        } else {
            line.to_string()
        });
    }
    lines.join("\n")
}

/// Replace inline code spans (with their backticks) with spaces, preserving newlines.
fn mask_inline_code(src: &str) -> String {
    let chars: Vec<char> = src.chars().collect();
    let mut out = String::with_capacity(src.len());
    let mut i = 0;
    while i < chars.len() {
        if chars[i] != '`' {
            out.push(chars[i]);
            i += 1;
            continue;
        }
        let start = i;
        let mut opening_end = i;
        while opening_end < chars.len() && chars[opening_end] == '`' {
            opening_end += 1;
        }
        let run_len = opening_end - start;
        let mut cursor = opening_end;
        let mut closing_end = None;
        while cursor < chars.len() {
            if chars[cursor] != '`' {
                cursor += 1;
                continue;
            }
            let run_start = cursor;
            while cursor < chars.len() && chars[cursor] == '`' {
                cursor += 1;
            }
            if cursor - run_start == run_len {
                closing_end = Some(cursor);
                break;
            }
        }
        match closing_end {
            Some(end) => {
                for ch in &chars[start..end] {
                    out.push(if *ch == '\n' { '\n' } else { ' ' });
                }
                i = end;
            }
            None => {
                // An unmatched run is literal text, not a code span.
                for ch in &chars[start..opening_end] {
                    out.push(*ch);
                }
                i = opening_end;
            }
        }
    }
    out
}

fn heading_anchor(text: &str) -> String {
    let mut anchor = String::new();
    for ch in text.trim().to_lowercase().chars() {
        if ch.is_alphanumeric() || ch == '_' || ch == '-' || ch == ' ' {
            anchor.push(if ch == ' ' { '-' } else { ch });
        }
    }
    anchor
}

struct HeadingEntry {
    line: usize,
    level: usize,
    text: String,
    anchor: String,
}

/// Extract ATX headings from already fence-masked source without assigning GitHub's collision suffixes.
fn heading_entries(fenced: &str) -> Vec<HeadingEntry> {
    let mut headings = Vec::new();
    for (index, line) in fenced.split('\n').enumerate() {
        let bare = line.strip_suffix('\r').unwrap_or(line);
        let trimmed = bare.trim_start_matches(' ');
        if bare.len() - trimmed.len() > 3 {
            continue;
        }
        let hashes = trimmed.chars().take_while(|&c| c == '#').count();
        if hashes == 0 || hashes > 6 {
            continue;
        }
        let rest = &trimmed[hashes..];
        if !rest.is_empty() && !rest.starts_with(' ') && !rest.starts_with('\t') {
            continue;
        }
        let mut text = rest.trim();
        let without_closing = text.trim_end_matches('#');
        if without_closing.len() != text.len()
            && (without_closing.is_empty()
                || without_closing.ends_with(' ')
                || without_closing.ends_with('\t'))
        {
            text = without_closing.trim_end();
        }
        let anchor = heading_anchor(text);
        if !anchor.is_empty() {
            headings.push(HeadingEntry {
                line: index + 1,
                level: hashes,
                text: text.to_string(),
                anchor,
            });
        }
    }
    headings
}

/// Count GitHub-like anchors from ATX headings in already fence-masked source.
fn heading_anchor_counts(fenced: &str) -> HashMap<String, usize> {
    let mut counts = HashMap::new();
    for heading in heading_entries(fenced) {
        *counts.entry(heading.anchor).or_insert(0) += 1;
    }
    counts
}

struct SectionRow {
    line: usize,
    token: String,
    path: Option<String>,
}

struct SectionHeading {
    line: usize,
    token: String,
    path: String,
}

fn generated_section_token(text: &str) -> Option<String> {
    let token = text.trim().strip_prefix('§')?;
    let end = token
        .find(|ch: char| !(ch.is_ascii_alphanumeric() || ch == '-' || ch == '_'))
        .unwrap_or(token.len());
    if end == 0 {
        return None;
    }
    let rest = &token[end..];
    if !rest.is_empty() && !rest.starts_with(char::is_whitespace) && !rest.starts_with('—') {
        return None;
    }
    Some(format!("§{}", &token[..end]))
}

fn backticked_path(cell: &str, prefix: &str) -> Option<String> {
    let mut parts = cell.split('`');
    while let Some(_outside) = parts.next() {
        let code = parts.next()?;
        let code = code.trim();
        if code.starts_with(prefix) && code.ends_with(".md") {
            return Some(code.to_string());
        }
    }
    None
}

fn section_rows(src: &str, prefix: &str) -> Vec<SectionRow> {
    let mut rows = Vec::new();
    for (index, line) in mask_fences(src).split('\n').enumerate() {
        let Some(cells) = split_table_cells(line) else {
            continue;
        };
        let Some(first) = cells.first() else {
            continue;
        };
        let token = strip_token_wrappers(first);
        if generated_section_token(&token).as_deref() != Some(token.as_str()) {
            continue;
        }
        let path = cells
            .iter()
            .skip(1)
            .find_map(|cell| backticked_path(cell, prefix));
        rows.push(SectionRow {
            line: index + 1,
            token,
            path,
        });
    }
    rows
}

fn generated_headings(root: &Path, prefix: &str, rules: bool) -> Vec<SectionHeading> {
    let mut headings = Vec::new();
    for (absolute, relative) in collect_markdown(root) {
        let rel = relative_display(&relative);
        if !rel.starts_with(prefix) {
            continue;
        }
        let Ok(src) = fs::read_to_string(absolute) else {
            continue;
        };
        for heading in heading_entries(&mask_fences(&src)) {
            if heading.level != 3 {
                continue;
            }
            let token = if rules {
                let id = heading.text.trim();
                if !is_rule_id(id) {
                    continue;
                }
                format!("§{}", id.to_ascii_lowercase())
            } else {
                let Some(token) = generated_section_token(&heading.text) else {
                    continue;
                };
                token
            };
            headings.push(SectionHeading {
                line: heading.line,
                token,
                path: rel.clone(),
            });
        }
    }
    headings
}

fn registered_rules(root: &Path) -> Vec<(usize, String)> {
    let Ok(src) = fs::read_to_string(root.join("docs/RULES.md")) else {
        return Vec::new();
    };
    let mut rules = Vec::new();
    let fenced = mask_fences(&src);
    for (index, line) in mask_inline_code(&fenced).split('\n').enumerate() {
        let Some(cells) = split_table_cells(line) else {
            continue;
        };
        let Some(first) = cells.first() else {
            continue;
        };
        if !is_rule_id(first) {
            continue;
        }
        let id = strip_token_wrappers(first);
        if is_rule_id(&id) {
            rules.push((index + 1, id));
        }
    }
    rules
}

fn check_section_indexes(root: &Path, issues: &mut Vec<Issue>) {
    for (index, prefix, rules) in [
        ("MEMORY.md", "docs/memory-details/", false),
        ("docs/lesson-details.md", "docs/lessons/", false),
        ("docs/rules-evidence.md", "docs/rules-evidence/", true),
    ] {
        let headings = generated_headings(root, prefix, rules);
        let index_exists = root.join(index).is_file();
        let rows = if index_exists {
            fs::read_to_string(root.join(index))
                .map(|src| section_rows(&src, prefix))
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        let registered = if rules {
            registered_rules(root)
        } else {
            Vec::new()
        };
        let code = if rules {
            "rule-index"
        } else if index == "MEMORY.md" {
            "memory-index"
        } else {
            "lesson-index"
        };
        if rows.is_empty() {
            // An absent or empty index is one problem, not one problem per section or rule.
            if !headings.is_empty() || (rules && !registered.is_empty()) {
                issues.push(Issue {
                    path: index.to_string(),
                    line: 1,
                    code: code.to_string(),
                    message: format!(
                        "{} has no section rows for the generated {} sections",
                        index,
                        if rules {
                            "rule evidence"
                        } else if index == "MEMORY.md" {
                            "memory detail"
                        } else {
                            "lesson"
                        }
                    ),
                });
            }
            continue;
        }
        // Legacy stores can use other heading levels or hand-written sections. Only a store
        // that has adopted generated `###` sections opts into the heading-to-row cross-check.
        if headings.is_empty() {
            if rules {
                for (line, id) in &registered {
                    let token = format!("§{}", id.to_ascii_lowercase());
                    if !rows.iter().any(|row| row.token == token) {
                        issues.push(Issue {
                            path: "docs/RULES.md".to_string(),
                            line: *line,
                            code: code.to_string(),
                            message: format!(
                                "{} is registered in docs/RULES.md but has no row in docs/rules-evidence.md",
                                id
                            ),
                        });
                    }
                }
            }
            continue;
        }
        for heading in &headings {
            let has_row = rows.iter().any(|row| row.token == heading.token);
            // A wrong destination is reported once, on its index row. Only a section with no
            // row at all is reported on the section itself.
            if !has_row {
                issues.push(Issue {
                    path: heading.path.clone(),
                    line: heading.line,
                    code: code.to_string(),
                    message: format!(
                        "section {} has no row naming {} in {}",
                        heading.token, heading.path, index
                    ),
                });
            }
        }
        for row in &rows {
            let matching: Vec<_> = headings
                .iter()
                .filter(|heading| heading.token == row.token)
                .collect();
            if matching
                .iter()
                .any(|heading| row.path.as_deref() == Some(heading.path.as_str()))
            {
                continue;
            }
            let message = if let Some(path) = &row.path {
                let locations: Vec<_> = matching.iter().map(|h| h.path.as_str()).collect();
                format!(
                    "{} row points to {}, but that file has no matching ### heading for {} (found in: {})",
                    row.token,
                    path,
                    row.token,
                    if locations.is_empty() {
                        "no active section".to_string()
                    } else {
                        locations.join(", ")
                    }
                )
            } else {
                format!(
                    "{} row has no backticked destination under {}",
                    row.token, prefix
                )
            };
            issues.push(Issue {
                path: index.to_string(),
                line: row.line,
                code: code.to_string(),
                message,
            });
        }
        if rules {
            for (line, id) in &registered {
                let token = format!("§{}", id.to_ascii_lowercase());
                if !rows.iter().any(|row| row.token == token) {
                    issues.push(Issue {
                        path: "docs/RULES.md".to_string(),
                        line: *line,
                        code: code.to_string(),
                        message: format!(
                            "{} is registered in docs/RULES.md but has no row in docs/rules-evidence.md",
                            id
                        ),
                    });
                }
            }
        }
    }
}

fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

/// Decode `%XX` escapes. Invalid escapes are left as written; `+` is not a space (these are not query strings).
fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(high), Some(low)) = (hex_value(bytes[i + 1]), hex_value(bytes[i + 2])) {
                decoded.push(high * 16 + low);
                i += 3;
                continue;
            }
        }
        decoded.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&decoded).into_owned()
}

fn is_external(target: &str) -> bool {
    let lower = target.to_ascii_lowercase();
    if lower.starts_with("//") {
        return true;
    }
    ["http:", "https:", "mailto:", "tel:", "data:"]
        .iter()
        .any(|scheme| lower.starts_with(scheme))
}

fn is_escaped(bytes: &[u8], index: usize) -> bool {
    let mut backslashes = 0;
    let mut i = index;
    while i > 0 && bytes[i - 1] == b'\\' {
        backslashes += 1;
        i -= 1;
    }
    backslashes % 2 == 1
}

fn matching_bracket(bytes: &[u8], open: usize) -> Option<usize> {
    let mut depth = 0usize;
    let mut i = open;
    while i < bytes.len() {
        if bytes[i] == b'[' && !is_escaped(bytes, i) {
            depth += 1;
        } else if bytes[i] == b']' && !is_escaped(bytes, i) {
            depth = depth.checked_sub(1)?;
            if depth == 0 {
                return Some(i);
            }
        }
        i += 1;
    }
    None
}

/// Parse the destination of an inline link after its opening `(`. Returns the target and the index
/// just past the closing `)`.
fn parse_inline_destination(line: &str, start: usize) -> Option<(String, usize)> {
    let bytes = line.as_bytes();
    let len = bytes.len();
    let mut i = start;
    while i < len && (bytes[i] == b' ' || bytes[i] == b'\t') {
        i += 1;
    }
    if i >= len {
        return None;
    }
    if bytes[i] == b')' {
        return Some((String::new(), i + 1));
    }

    let destination;
    if bytes[i] == b'<' {
        i += 1;
        let start_of_dest = i;
        while i < len && bytes[i] != b'>' {
            if bytes[i] == b'\\' && i + 1 < len {
                i += 2;
            } else {
                i += 1;
            }
        }
        if i >= len {
            return None;
        }
        destination = line[start_of_dest..i].to_string();
        i += 1;
    } else {
        let start_of_dest = i;
        let mut depth = 0usize;
        while i < len {
            let ch = bytes[i];
            if ch == b'\\' && i + 1 < len {
                i += 2;
                continue;
            }
            match ch {
                b'(' => {
                    depth += 1;
                    i += 1;
                }
                b')' => {
                    if depth == 0 {
                        break;
                    }
                    depth -= 1;
                    i += 1;
                }
                b' ' | b'\t' | b'\n' | b'\r' => break,
                _ => i += 1,
            }
        }
        if i == start_of_dest || depth != 0 {
            return None;
        }
        destination = line[start_of_dest..i].to_string();
    }

    // Find the outer `)`, tolerating whitespace and an optional title after the destination.
    let mut j = i;
    let mut depth = 0usize;
    while j < len {
        let ch = bytes[j];
        if ch == b'\\' && j + 1 < len {
            j += 2;
            continue;
        }
        match ch {
            b'(' => {
                depth += 1;
                j += 1;
            }
            b')' => {
                if depth == 0 {
                    return Some((destination, j + 1));
                }
                depth -= 1;
                j += 1;
            }
            _ => j += 1,
        }
    }
    None
}

/// Destinations of inline links and images in one already-masked line.
fn find_inline_links(line: &str) -> Vec<String> {
    let bytes = line.as_bytes();
    let mut destinations = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'[' && !is_escaped(bytes, i) {
            if let Some(close) = matching_bracket(bytes, i) {
                if close + 1 < bytes.len() && bytes[close + 1] == b'(' {
                    if let Some((destination, _end)) = parse_inline_destination(line, close + 2) {
                        if !destination.is_empty() {
                            destinations.push(destination);
                        }
                    }
                }
            }
        }
        // Advance one byte rather than past the link: a linked image `[![alt](img)](target)`
        // is two links and both destinations need checking.
        i += 1;
    }
    destinations
}

fn parse_reference_definition(line: &str) -> Option<String> {
    let bare = line.strip_suffix('\r').unwrap_or(line);
    let trimmed = bare.trim_start_matches(' ');
    if bare.len() - trimmed.len() > 3 || !trimmed.starts_with('[') {
        return None;
    }
    let close = trimmed.find("]:")?;
    let id = &trimmed[1..close];
    if id.is_empty() || id.contains('[') || id.contains(']') {
        return None;
    }
    let rest = trimmed[close + 2..].trim_start();
    if rest.is_empty() {
        return None;
    }
    let destination = if let Some(rest) = rest.strip_prefix('<') {
        let end = rest.find('>')?;
        rest[..end].to_string()
    } else {
        rest.split_whitespace().next()?.to_string()
    };
    if destination.is_empty() {
        None
    } else {
        Some(destination)
    }
}

/// Split a Markdown table row on unescaped `|`; outer pipes do not create empty cells.
fn split_table_cells(line: &str) -> Option<Vec<String>> {
    let mut cells = Vec::new();
    let mut current = String::new();
    let mut saw_pipe = false;
    let mut escaped = false;
    for ch in line.chars() {
        if escaped {
            if ch == '|' {
                current.push('|');
            } else {
                current.push('\\');
                current.push(ch);
            }
            escaped = false;
            continue;
        }
        match ch {
            '\\' => escaped = true,
            '|' => {
                saw_pipe = true;
                cells.push(std::mem::take(&mut current));
            }
            _ => current.push(ch),
        }
    }
    if escaped {
        current.push('\\');
    }
    if !saw_pipe {
        return None;
    }
    cells.push(current);
    if cells
        .first()
        .map(|cell| cell.trim().is_empty())
        .unwrap_or(false)
    {
        cells.remove(0);
    }
    if cells
        .last()
        .map(|cell| cell.trim().is_empty())
        .unwrap_or(false)
    {
        cells.pop();
    }
    Some(
        cells
            .into_iter()
            .map(|cell| cell.trim().to_string())
            .collect(),
    )
}

fn is_rule_id(cell: &str) -> bool {
    let mut token = cell.trim();
    if token.len() >= 4 && token.starts_with("**") && token.ends_with("**") {
        token = token[2..token.len() - 2].trim();
    }
    let Some(rest) = token.strip_prefix("R-") else {
        return false;
    };
    !rest.is_empty()
        && rest
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' || ch == '.')
}

fn has_evidence_exemption(line: &str) -> bool {
    let mut remaining = line;
    while let Some(position) = remaining.find(EVIDENCE_EXEMPT) {
        let after = &remaining[position + EVIDENCE_EXEMPT.len()..];
        let Some(end) = after.find("-->") else {
            return false;
        };
        if !after[..end].trim().is_empty() {
            return true;
        }
        remaining = &after[end + 3..];
    }
    false
}

fn is_local_markdown_link(target: &str) -> bool {
    let target = target.trim();
    if target.is_empty() || target.starts_with('#') || is_external(target) {
        return false;
    }
    let path = target.split('#').next().unwrap_or(target);
    let path = path.split('?').next().unwrap_or(path);
    let lower = percent_decode(path).to_ascii_lowercase();
    lower.len() > 3 && lower.ends_with(".md")
}

/// If the cell is exactly a backticked path under `docs/lessons/`, return that path.
fn backticked_lesson_path(cell: &str) -> Option<&str> {
    let trimmed = cell.trim();
    if !trimmed.starts_with('`') {
        return None;
    }
    let ticks = trimmed.chars().take_while(|&ch| ch == '`').count();
    if trimmed.len() < ticks * 2 || !trimmed.ends_with('`') {
        return None;
    }
    let inner = &trimmed[ticks..trimmed.len() - ticks];
    if inner.contains('`') {
        return None;
    }
    let path = inner.trim();
    if path.starts_with("docs/lessons/") {
        Some(path)
    } else {
        None
    }
}

/// Strip matching inline-code / emphasis wrappers from a lesson token cell.
fn strip_token_wrappers(cell: &str) -> String {
    let mut token = cell.trim();
    loop {
        let before = token;
        if token.len() >= 2 && token.starts_with('`') && token.ends_with('`') {
            let inner = &token[1..token.len() - 1];
            if !inner.contains('`') {
                token = inner.trim();
            }
        }
        if token.len() >= 4 && token.starts_with("**") && token.ends_with("**") {
            token = token[2..token.len() - 2].trim();
        } else if token.len() >= 2
            && token.starts_with('*')
            && token.ends_with('*')
            && !token.starts_with("**")
        {
            token = token[1..token.len() - 1].trim();
        }
        if token == before {
            break;
        }
    }
    token.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static NEXT_TEMP: AtomicUsize = AtomicUsize::new(0);

    struct Temp {
        root: PathBuf,
    }

    impl Temp {
        fn new(tag: &str) -> Temp {
            let root = std::env::temp_dir().join(format!(
                "optimisemd-docs-check-{}-{}-{}",
                std::process::id(),
                tag,
                NEXT_TEMP.fetch_add(1, Ordering::SeqCst)
            ));
            let _ = fs::remove_dir_all(&root);
            fs::create_dir_all(&root).unwrap();
            Temp { root }
        }

        fn write(&self, relative: &str, body: &str) {
            let path = self.root.join(relative);
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent).unwrap();
            }
            fs::write(path, body).unwrap();
        }

        fn issues(&self) -> Vec<Issue> {
            check(&self.root)
        }
    }

    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.root);
        }
    }

    fn summary(issues: &[Issue]) -> Vec<(String, usize, String)> {
        issues
            .iter()
            .map(|issue| (issue.code.clone(), issue.line, issue.path.clone()))
            .collect()
    }

    #[test]
    fn missing_local_link_is_reported_and_code_is_masked() {
        let ws = Temp::new("missing-link");
        ws.write(
            "README.md",
            "# Readme\n\n[missing](nope.md)\n\n```\n[in fence](fenced-missing.md)\n```\n\nInline `[in code](inline-missing.md)` is not a link.\n\n[external](https://example.com/x.md) and ![img](missing.png)\n",
        );
        let issues = ws.issues();
        assert_eq!(
            summary(&issues),
            vec![
                ("link".to_string(), 3, "README.md".to_string()),
                ("link".to_string(), 11, "README.md".to_string()),
            ]
        );
        assert!(issues[0].message.contains("nope.md"));
    }

    #[test]
    fn heading_anchors_and_percent_decoding_are_accepted() {
        let ws = Temp::new("anchors");
        ws.write(
            "docs/guide.md",
            "# Guide Title\n\n## Set Up (v2) — Now\n\n## Use `cargo` Now\n\n### \n\n## Second Part\n",
        );
        ws.write("docs/my guide.md", "# My Heading\n");
        ws.write(
            "docs/index.md",
            "[title](guide.md#guide-title)\n[punct](guide.md#set-up-v2--now)\n[code](guide.md#use-cargo-now)\n[second](guide.md#second-part)\n[encoded](my%20guide.md#my-heading)\n[same](#guide-title)\n[same-missing](#not-a-heading)\n[ext](https://example.com/a.md#nothing)\n",
        );
        let issues = ws.issues();
        assert!(issues.is_empty(), "unexpected issues: {issues:?}");
    }

    #[test]
    fn duplicate_heading_anchors_are_ambiguous() {
        let ws = Temp::new("ambiguous");
        ws.write("docs/guide.md", "# Same\n\n## Same\n\n[local](#same)\n");
        ws.write("docs/index.md", "[other](guide.md#same)\n");
        let issues = ws.issues();
        assert_eq!(
            summary(&issues),
            vec![
                (
                    "duplicate-anchor".to_string(),
                    1,
                    "docs/guide.md".to_string()
                ),
                (
                    "duplicate-anchor".to_string(),
                    3,
                    "docs/guide.md".to_string()
                ),
                (
                    "ambiguous-anchor".to_string(),
                    5,
                    "docs/guide.md".to_string()
                ),
                (
                    "ambiguous-anchor".to_string(),
                    1,
                    "docs/index.md".to_string()
                ),
            ]
        );
    }

    #[test]
    fn historical_link_exemption_is_same_line_and_fragment_only() {
        let ws = Temp::new("historical");
        ws.write("docs/guide.md", "# Real Heading\n");
        ws.write(
            "docs/index.md",
            concat!(
                "- [suppressed](guide.md#gone) <!-- optimisemd: historical-link -->\n",
                "- [flagged](guide.md#gone)\n",
                "- [missing path](nope.md#gone) <!-- optimisemd: historical-link -->\n",
                "<!-- optimisemd: historical-link -->\n",
                "- [wrong line](guide.md#gone)\n",
                "- `<!-- optimisemd: historical-link -->` [comment in code](guide.md#gone)\n",
                "- [suppressed too](guide.md#gone) <!-- optimisemd: historical-link --> extra\n",
                "[definition]: guide.md#gone <!-- optimisemd: historical-link -->\n",
                "[hardcoded]: guide.md#gone\n",
            ),
        );
        let issues = ws.issues();
        assert_eq!(
            summary(&issues),
            vec![
                ("anchor".to_string(), 2, "docs/index.md".to_string()),
                ("link".to_string(), 3, "docs/index.md".to_string()),
                ("anchor".to_string(), 5, "docs/index.md".to_string()),
                ("anchor".to_string(), 6, "docs/index.md".to_string()),
                ("anchor".to_string(), 9, "docs/index.md".to_string()),
            ]
        );
    }

    #[test]
    fn root_fallback_only_for_known_top_level_dirs() {
        let ws = Temp::new("fallback");
        ws.write("docs/guide.md", "# Guide\n");
        ws.write(
            "docs/nested/page.md",
            "[root docs](docs/guide.md)\n[relative up](../guide.md)\n[skills](skills/thing.md)\n[scripts](scripts/tool.md)\n[notes](notes/thing.md)\n[other](other/thing.md)\n",
        );
        ws.write("skills/thing.md", "# Skill\n");
        ws.write("scripts/tool.md", "# Tool\n");
        ws.write("notes/thing.md", "# Note\n");
        ws.write("other/thing.md", "# Other\n");
        let issues = ws.issues();
        assert_eq!(
            summary(&issues),
            vec![
                ("link".to_string(), 5, "docs/nested/page.md".to_string()),
                ("link".to_string(), 6, "docs/nested/page.md".to_string()),
            ]
        );
    }

    #[test]
    fn rules_rows_need_a_local_markdown_link_or_exemption() {
        let ws = Temp::new("rules");
        ws.write("docs/guide.md", "# Guide\n");
        ws.write(
            "docs/RULES.md",
            concat!(
                "| ID | Rule | Evidence |\n",
                "| --- | --- | --- |\n",
                "| R-001 | linked | [guide](guide.md) |\n",
                "| R-002 | exempt | <!-- optimisemd: evidence-exempt: superseded by R-001 --> |\n",
                "| R-003 | missing | none |\n",
                "| R-004 | external | [guide](https://example.com/guide.md) |\n",
                "| R-005 | plain | docs/guide.md |\n",
                "| R-006 | code only | `[guide](guide.md)` |\n",
                "| R-007 | linked with anchor | [guide](guide.md#guide) |\n",
                "| R-008 | empty reason | <!-- optimisemd: evidence-exempt: --> |\n",
            ),
        );
        let issues = ws.issues();
        assert_eq!(
            summary(&issues),
            vec![
                ("evidence".to_string(), 5, "docs/RULES.md".to_string()),
                ("evidence".to_string(), 6, "docs/RULES.md".to_string()),
                ("evidence".to_string(), 7, "docs/RULES.md".to_string()),
                ("evidence".to_string(), 8, "docs/RULES.md".to_string()),
                ("evidence".to_string(), 10, "docs/RULES.md".to_string()),
                (
                    "rule-index".to_string(),
                    1,
                    "docs/rules-evidence.md".to_string()
                ),
            ]
        );
    }

    #[test]
    fn lesson_rows_check_file_and_literal_token() {
        let ws = Temp::new("lessons");
        ws.write("docs/lessons/one.md", "## §good\n\nBody.\n");
        ws.write("docs/lessons/two.md", "# §other\n");
        ws.write(
            "docs/lesson-details.md",
            concat!(
                "| Token | Detail |\n",
                "| --- | --- |\n",
                "| §good | `docs/lessons/one.md` |\n",
                "| `§good` | `docs/lessons/one.md` |\n",
                "| §nogood | `docs/lessons/two.md` |\n",
                "| §gone | `docs/lessons/three.md` |\n",
                "| §piped | a \\| b | `docs/lessons/one.md` |\n",
            ),
        );
        let issues = ws.issues();
        assert_eq!(
            summary(&issues),
            vec![
                (
                    "evidence-token".to_string(),
                    5,
                    "docs/lesson-details.md".to_string()
                ),
                (
                    "evidence".to_string(),
                    6,
                    "docs/lesson-details.md".to_string()
                ),
                (
                    "evidence-token".to_string(),
                    7,
                    "docs/lesson-details.md".to_string()
                ),
            ]
        );
    }

    #[test]
    fn inactive_paths_and_symlinks_are_not_scanned() {
        let ws = Temp::new("paths");
        for relative in [
            ".git/x.md",
            "target/x.md",
            "node_modules/x.md",
            "docs/archive/x.md",
            "docs/archives/x.md",
            "docs/reports/x.md",
            "docs/memory/logs/x.md",
            "skills/archive/x.md",
            "other/x.md",
        ] {
            ws.write(relative, "[x](missing.md)\n");
        }
        ws.write("docs/real.md", "[x](missing.md)\n");
        #[cfg(unix)]
        std::os::unix::fs::symlink(ws.root.join("docs/real.md"), ws.root.join("docs/link.md"))
            .unwrap();
        let issues = ws.issues();
        assert_eq!(
            summary(&issues),
            vec![("link".to_string(), 1, "docs/real.md".to_string())]
        );
    }

    #[test]
    fn active_links_still_fail_while_history_and_redirects_are_exempt() {
        let ws = Temp::new("active-links");
        ws.write("docs/guide.md", "# Guide\n");
        ws.write(
            "docs/index.md",
            concat!(
                "[broken](gone.md)\n",
                "[historical](#retired) <!-- optimisemd: historical-link -->\n",
                "[old address](retired.md) <!-- optimisemd: redirect: guide.md -->\n",
            ),
        );
        assert_eq!(
            summary(&ws.issues()),
            vec![("link".to_string(), 1, "docs/index.md".to_string())]
        );
    }

    #[test]
    fn unreferenced_duplicate_heading_anchors_are_reported() {
        let ws = Temp::new("duplicate-anchors");
        ws.write(
            "docs/guide.md",
            concat!(
                "# Guide\n",
                "## Same\n",
                "[retired](#gone) <!-- optimisemd: historical-link -->\n",
                "[old address](retired.md) <!-- optimisemd: redirect: guide.md -->\n",
                "## Same\n",
            ),
        );
        let issues = ws.issues();
        assert_eq!(
            summary(&issues),
            vec![
                (
                    "duplicate-anchor".to_string(),
                    2,
                    "docs/guide.md".to_string()
                ),
                (
                    "duplicate-anchor".to_string(),
                    5,
                    "docs/guide.md".to_string()
                ),
            ]
        );
        assert!(issues[0].message.contains("same"));
        assert!(issues[0].message.contains("line 5"));
    }

    #[test]
    fn registered_rules_require_an_exact_evidence_row_and_matching_heading() {
        let ws = Temp::new("rule-index");
        ws.write(
            "docs/RULES.md",
            concat!(
                "| ID | Rule | Evidence |\n",
                "| --- | --- | --- |\n",
                "| R-01 | valid | [part one](rules-evidence/one.md) |\n",
                "| R-02 | valid | [part one](rules-evidence/one.md) |\n",
                "| R-02b | missing exact row | [part one](rules-evidence/one.md) |\n",
                "| R-03 | wrong target | [part two](rules-evidence/two.md) |\n",
                "| R-04 | continuation allowed | [part two](rules-evidence/two.md) |\n",
                "| R-58 | distinct | [part two](rules-evidence/two.md) |\n",
                "| R-499 | distinct | [part two](rules-evidence/two.md) |\n",
            ),
        );
        ws.write(
            "docs/rules-evidence/one.md",
            "# Evidence\n\n### R-01\n\nBody.\n\n### R-02\n\nBody.\n",
        );
        ws.write(
            "docs/rules-evidence/two.md",
            concat!(
                "# Evidence\n\n",
                "```md\n### R-03\n```\n\n",
                "### R-04\n\nBody.\n\n### R-04 (row 2 of 2)\n\nMore.\n\n",
                "### R-58\n\nBody.\n\n### R-499\n\nBody.\n",
            ),
        );
        ws.write(
            "docs/rules-evidence.md",
            concat!(
                "| § | Part |\n",
                "| --- | --- |\n",
                "| §r-01 | `docs/rules-evidence/one.md` |\n",
                "| §r-02 | `docs/rules-evidence/one.md` |\n",
                "| §r-03 | `docs/rules-evidence/two.md` |\n",
                "| §r-04 | `docs/rules-evidence/two.md` |\n",
                "| §r-58 | `docs/rules-evidence/two.md` |\n",
                "| §r-499 | `docs/rules-evidence/two.md` |\n",
            ),
        );
        let issues: Vec<_> = ws
            .issues()
            .into_iter()
            .filter(|issue| issue.code == "rule-index")
            .collect();
        assert_eq!(
            summary(&issues),
            vec![
                ("rule-index".to_string(), 5, "docs/RULES.md".to_string()),
                (
                    "rule-index".to_string(),
                    5,
                    "docs/rules-evidence.md".to_string()
                ),
            ]
        );
        assert!(issues[0].message.contains("R-02b"));
        assert!(issues[1].message.contains("docs/rules-evidence/two.md"));
    }

    #[test]
    fn lesson_sections_and_rows_must_name_each_other_by_heading() {
        let ws = Temp::new("lesson-index");
        ws.write(
            "docs/lessons/one.md",
            concat!(
                "### §good\n\nBody.\n\n",
                "### §lost\n\nBody.\n\n",
                "Body mentions §bodyonly and §clean, not as headings.\n",
            ),
        );
        ws.write("docs/lessons/two.md", "### §clean\n\nBody.\n");
        ws.write(
            "docs/lesson-details.md",
            concat!(
                "| Token | Detail |\n",
                "| --- | --- |\n",
                "| §good | `docs/lessons/one.md` |\n",
                "| §bodyonly | `docs/lessons/one.md` |\n",
                "| §clean | `docs/lessons/one.md` |\n",
            ),
        );
        let issues: Vec<_> = ws
            .issues()
            .into_iter()
            .filter(|issue| issue.code == "lesson-index")
            .collect();
        assert_eq!(
            summary(&issues),
            vec![
                (
                    "lesson-index".to_string(),
                    4,
                    "docs/lesson-details.md".to_string()
                ),
                (
                    "lesson-index".to_string(),
                    5,
                    "docs/lesson-details.md".to_string()
                ),
                (
                    "lesson-index".to_string(),
                    5,
                    "docs/lessons/one.md".to_string()
                ),
            ]
        );
        assert!(issues[0].message.contains("§bodyonly"));
        assert!(issues[1].message.contains("§clean"));
        assert!(issues[2].message.contains("§lost"));
    }

    #[test]
    fn memory_sections_and_rows_must_name_each_other_by_heading() {
        let ws = Temp::new("memory-index");
        ws.write(
            "MEMORY.md",
            concat!(
                "# MEMORY.md\n\n## Detail sections\n\n",
                "| § | File |\n",
                "| --- | --- |\n",
                "| §good | `docs/memory-details/one.md` |\n",
                "| §bodyonly | `docs/memory-details/one.md` |\n",
                "| §wrong | `docs/memory-details/one.md` |\n",
            ),
        );
        ws.write(
            "docs/memory-details/one.md",
            concat!(
                "### §good — a description\n\nBody.\n\n",
                "### Generic heading\n\nBody.\n\n",
                "### §lost — another description\n\nBody.\n\n",
                "Body mentions §bodyonly and §wrong, not as headings.\n",
            ),
        );
        ws.write("docs/memory-details/two.md", "### §wrong — elsewhere\n");
        let issues: Vec<_> = ws
            .issues()
            .into_iter()
            .filter(|issue| issue.code == "memory-index")
            .collect();
        assert_eq!(
            summary(&issues),
            vec![
                ("memory-index".to_string(), 8, "MEMORY.md".to_string()),
                ("memory-index".to_string(), 9, "MEMORY.md".to_string()),
                (
                    "memory-index".to_string(),
                    9,
                    "docs/memory-details/one.md".to_string()
                ),
            ]
        );
        assert!(issues[0].message.contains("§bodyonly"));
        assert!(issues[1].message.contains("§wrong"));
        assert!(issues[2].message.contains("§lost"));
    }

    #[test]
    fn absent_or_header_only_rule_index_is_one_finding() {
        for index in [None, Some("| § | Rule |\n| --- | --- |\n")] {
            let ws = Temp::new("missing-rule-index");
            ws.write(
                "docs/RULES.md",
                "| Rule | Details |\n| --- | --- |\n| R-01 | [evidence](rules-evidence/one.md) |\n| R-02 | [evidence](rules-evidence/one.md) |\n",
            );
            ws.write("docs/rules-evidence/one.md", "### R-01\n\nEvidence.\n");
            if let Some(index) = index {
                ws.write("docs/rules-evidence.md", index);
            }
            let issues: Vec<_> = ws
                .issues()
                .into_iter()
                .filter(|issue| issue.code == "rule-index")
                .collect();
            assert_eq!(
                summary(&issues),
                vec![(
                    "rule-index".to_string(),
                    1,
                    "docs/rules-evidence.md".to_string()
                )]
            );
        }
    }
}
