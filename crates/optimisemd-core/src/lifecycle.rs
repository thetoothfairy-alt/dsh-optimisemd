//! Read-only document lifecycle metadata.
//!
//! A file-level marker is an HTML comment on line 1, or immediately after the top H1.
//! Unmarked markdown is implicitly current. Nothing here writes or rewrites a document.

use chrono::NaiveDate;
use serde::Serialize;
use std::collections::HashSet;
use std::fs;
use std::io::{BufRead, BufReader, Read};
use std::path::Path;

const PREFIX: &str = "optimisemd: lifecycle";

#[derive(Serialize, Debug, Clone, PartialEq, Eq)]
pub struct Record {
    pub path: String,
    pub line: usize,
    pub status: String,
    pub successor: Option<String>,
}

#[derive(Serialize, Debug, Clone, PartialEq, Eq)]
pub struct Issue {
    pub path: String,
    pub line: usize,
    pub message: String,
}

#[derive(Debug)]
enum MarkerKind {
    Body(String),
    Unterminated,
}

#[derive(Debug)]
struct Marker {
    line: usize,
    kind: MarkerKind,
}

/// Return a trimmed comment body when the comment is a lifecycle marker.
fn lifecycle_body(comment: &str) -> Option<&str> {
    let body = comment.trim();
    if body == PREFIX {
        return Some("");
    }
    match body.strip_prefix(PREFIX) {
        Some(rest) => match rest.chars().next() {
            Some(ch) if ch.is_whitespace() => Some(rest.trim()),
            _ => None,
        },
        None => None,
    }
}

fn find_markers(lines: &[&str]) -> Vec<Marker> {
    let mut markers = Vec::new();
    for (index, line) in lines.iter().enumerate() {
        let mut offset = 0usize;
        while offset < line.len() {
            let Some(start_rel) = line[offset..].find("<!--") else {
                break;
            };
            let start = offset + start_rel;
            let content_start = start + "<!--".len();
            if let Some(close_rel) = line[content_start..].find("-->") {
                let close = content_start + close_rel;
                if let Some(body) = lifecycle_body(&line[content_start..close]) {
                    markers.push(Marker {
                        line: index + 1,
                        kind: MarkerKind::Body(body.to_string()),
                    });
                }
                offset = close + "-->".len();
            } else {
                if lifecycle_body(&line[content_start..]).is_some() {
                    markers.push(Marker {
                        line: index + 1,
                        kind: MarkerKind::Unterminated,
                    });
                }
                break;
            }
        }
    }
    markers
}

fn is_h1(line: &str) -> bool {
    let line = line.strip_prefix('\u{feff}').unwrap_or(line);
    let spaces = line.len() - line.trim_start_matches(' ').len();
    if spaces > 3 {
        return false;
    }
    let Some(after_hashes) = line[spaces..].strip_prefix('#') else {
        return false;
    };
    after_hashes.is_empty() || after_hashes.starts_with(' ') || after_hashes.starts_with('\t')
}

fn marker_line_allowed(lines: &[&str], line: usize) -> bool {
    if line == 0 || line > lines.len() {
        return false;
    }
    if line == 1 {
        return true;
    }
    let index = line - 1;
    is_h1(lines[index - 1])
        && lines[..index - 1]
            .iter()
            .all(|earlier| earlier.trim().is_empty())
}

fn check_relative_markdown_path(rel: &str) -> Result<(), String> {
    if rel.is_empty() {
        return Err("path is empty".to_string());
    }
    if rel.starts_with('/') {
        return Err("path must be relative, not absolute".to_string());
    }
    if rel.contains('\\') {
        return Err("path must use `/` separators".to_string());
    }
    if !rel.ends_with(".md") {
        return Err("path must end with `.md`".to_string());
    }
    for part in rel.split('/') {
        if part.is_empty() {
            return Err("path must not contain empty segments".to_string());
        }
        if part == "." || part == ".." {
            return Err("path must not contain `.` or `..` segments".to_string());
        }
        if part.contains(':') {
            return Err("path must not contain `:`".to_string());
        }
        if part.chars().any(char::is_control) {
            return Err("path must not contain control characters".to_string());
        }
    }
    Ok(())
}

fn valid_date(value: &str) -> bool {
    let bytes = value.as_bytes();
    if bytes.len() != 10
        || bytes[4] != b'-'
        || bytes[7] != b'-'
        || !bytes[..4].iter().all(u8::is_ascii_digit)
        || !bytes[5..7].iter().all(u8::is_ascii_digit)
        || !bytes[8..].iter().all(u8::is_ascii_digit)
    {
        return false;
    }
    let year = value[..4].parse::<i32>().ok();
    let month = value[5..7].parse::<u32>().ok();
    let day = value[8..].parse::<u32>().ok();
    matches!(
        (year, month, day),
        (Some(year), Some(month), Some(day))
            if NaiveDate::from_ymd_opt(year, month, day).is_some()
    )
}

fn parse_marker(body: &str, path: &str, line: usize) -> Result<Record, String> {
    let mut status: Option<String> = None;
    let mut successor: Option<String> = None;
    let mut date: Option<String> = None;
    let mut rest = body.trim();

    while !rest.is_empty() {
        if let Some(reason) = rest.strip_prefix("reason=") {
            // A reason consumes the remaining comment, including any spaces in it.
            let _ = reason;
            break;
        }
        let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
        let token = &rest[..end];
        if token.is_empty() {
            break;
        }
        let Some((key, value)) = token.split_once('=') else {
            return Err(format!("malformed token `{token}`; expected key=value"));
        };
        match key {
            "status" => {
                if status.is_some() {
                    return Err("duplicate `status` key".to_string());
                }
                status = Some(value.to_string());
            }
            "successor" => {
                if successor.is_some() {
                    return Err("duplicate `successor` key".to_string());
                }
                successor = Some(value.to_string());
            }
            "date" => {
                if date.is_some() {
                    return Err("duplicate `date` key".to_string());
                }
                date = Some(value.to_string());
            }
            _ => return Err(format!("unknown lifecycle key `{key}`")),
        }
        rest = rest[end..].trim_start();
    }

    let status = status.ok_or_else(|| "missing required `status` key".to_string())?;
    match status.as_str() {
        "current" | "superseded" | "retired" => {}
        _ => {
            return Err(format!(
                "invalid status `{status}`; expected `current`, `superseded`, or `retired`"
            ))
        }
    }

    if status == "superseded" {
        let next = successor.as_deref().unwrap_or("");
        if next.is_empty() {
            return Err("superseded document requires a `successor`".to_string());
        }
        check_relative_markdown_path(next)
            .map_err(|why| format!("invalid `successor` `{next}`: {why}"))?;
    } else if successor.is_some() {
        return Err(format!("`{status}` document must not have a `successor`"));
    }

    if let Some(value) = date.as_deref() {
        if !valid_date(value) {
            return Err(format!(
                "invalid `date` `{value}`; expected a real calendar date as YYYY-MM-DD"
            ));
        }
    }

    Ok(Record {
        path: path.to_string(),
        line,
        status,
        successor,
    })
}

/// Inspect proposed document text without writing it. Invalid markers are errors; an unmarked
/// document returns `None`. Successor existence and the workspace graph are checked separately.
pub fn inspect_text(rel: &str, content: &str) -> Result<Option<Record>, String> {
    let (record, issues) = inspect_document(rel, content);
    if let Some(issue) = issues.into_iter().next() {
        return Err(format!("line {}: {}", issue.line, issue.message));
    }
    Ok(record)
}

fn inspect_document(rel: &str, content: &str) -> (Option<Record>, Vec<Issue>) {
    let lines: Vec<&str> = content.lines().collect();
    let markers = find_markers(&lines);
    if markers.is_empty() {
        return (None, Vec::new());
    }

    let mut issues = Vec::new();
    let mut first_record = None;
    for (index, marker) in markers.iter().enumerate() {
        if index > 0 {
            issues.push(Issue {
                path: rel.to_string(),
                line: marker.line,
                message: "only one lifecycle marker is allowed per file".to_string(),
            });
            continue;
        }
        if !marker_line_allowed(&lines, marker.line) {
            issues.push(Issue {
                path: rel.to_string(),
                line: marker.line,
                message: "lifecycle marker must be on line 1 or immediately after the top H1"
                    .to_string(),
            });
        }
        match &marker.kind {
            MarkerKind::Unterminated => issues.push(Issue {
                path: rel.to_string(),
                line: marker.line,
                message: "unterminated lifecycle marker".to_string(),
            }),
            MarkerKind::Body(body) => match parse_marker(body, rel, marker.line) {
                Ok(record) => first_record = Some(record),
                Err(message) => issues.push(Issue {
                    path: rel.to_string(),
                    line: marker.line,
                    message: format!("invalid lifecycle marker: {message}"),
                }),
            },
        }
    }

    if markers.len() != 1 || !issues.is_empty() {
        first_record = None;
    }
    (first_record, issues)
}

fn is_markdown_name(name: &str) -> bool {
    name.ends_with(".md")
}

fn excluded_directory(name: &str) -> bool {
    matches!(
        name,
        ".git" | "target" | "node_modules" | "archive" | "reports"
    )
}

fn excluded_relative(rel: &str) -> bool {
    rel == "memory/logs" || rel.starts_with("memory/logs/")
}

fn walk_markdown(root: &Path, rel: &str, files: &mut Vec<String>, issues: &mut Vec<Issue>) {
    let dir = root.join(rel);
    let read_dir = match fs::read_dir(&dir) {
        Ok(read_dir) => read_dir,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return,
        Err(error) => {
            issues.push(Issue {
                path: rel.to_string(),
                line: 0,
                message: format!("cannot read directory: {error}"),
            });
            return;
        }
    };

    let mut entries = Vec::new();
    for entry in read_dir {
        match entry {
            Ok(entry) => entries.push(entry),
            Err(error) => issues.push(Issue {
                path: rel.to_string(),
                line: 0,
                message: format!("cannot read directory entry: {error}"),
            }),
        }
    }
    entries.sort_by_key(|left| left.file_name());

    for entry in entries {
        let name = match entry.file_name().into_string() {
            Ok(name) => name,
            Err(name) => {
                issues.push(Issue {
                    path: format!("{rel}/{}", name.to_string_lossy()),
                    line: 0,
                    message: "cannot represent a document name as UTF-8".to_string(),
                });
                continue;
            }
        };
        let child_rel = format!("{rel}/{name}");
        let file_type = match entry.file_type() {
            Ok(file_type) => file_type,
            Err(error) => {
                issues.push(Issue {
                    path: child_rel,
                    line: 0,
                    message: format!("cannot inspect directory entry: {error}"),
                });
                continue;
            }
        };
        if file_type.is_dir() {
            if excluded_directory(&name) || excluded_relative(&child_rel) {
                continue;
            }
            walk_markdown(root, &child_rel, files, issues);
        } else if file_type.is_file() && is_markdown_name(&name) {
            files.push(child_rel);
        }
    }
}

/// Membership in the same active set used by lifecycle validation and docs checks.
pub(crate) fn is_active_markdown(root: &Path, rel: &str) -> bool {
    collect_active_markdown(root)
        .0
        .iter()
        .any(|path| path == rel)
}

fn collect_active_markdown(root: &Path) -> (Vec<String>, Vec<Issue>) {
    let mut files = Vec::new();
    let mut issues = Vec::new();

    match fs::read_dir(root) {
        Ok(read_dir) => {
            let mut entries = Vec::new();
            for entry in read_dir {
                match entry {
                    Ok(entry) => entries.push(entry),
                    Err(error) => issues.push(Issue {
                        path: String::new(),
                        line: 0,
                        message: format!("cannot read workspace entry: {error}"),
                    }),
                }
            }
            entries.sort_by_key(|left| left.file_name());
            for entry in entries {
                let name = match entry.file_name().into_string() {
                    Ok(name) => name,
                    Err(name) => {
                        issues.push(Issue {
                            path: name.to_string_lossy().to_string(),
                            line: 0,
                            message: "cannot represent a document name as UTF-8".to_string(),
                        });
                        continue;
                    }
                };
                match entry.file_type() {
                    Ok(file_type) if file_type.is_file() && is_markdown_name(&name) => {
                        files.push(name);
                    }
                    Ok(_) => {}
                    Err(error) => issues.push(Issue {
                        path: name,
                        line: 0,
                        message: format!("cannot inspect workspace entry: {error}"),
                    }),
                }
            }
        }
        Err(error) => issues.push(Issue {
            path: String::new(),
            line: 0,
            message: format!("cannot read workspace directory: {error}"),
        }),
    }

    walk_markdown(root, "docs", &mut files, &mut issues);
    walk_markdown(root, "skills", &mut files, &mut issues);
    files.sort();
    files.dedup();
    (files, issues)
}

fn open_document(root: &Path, rel: &str) -> Result<fs::File, String> {
    check_relative_markdown_path(rel)
        .map_err(|why| format!("invalid relative markdown path `{rel}`: {why}"))?;
    let mut full = root.to_path_buf();
    for component in Path::new(rel).components() {
        full.push(component);
        let metadata = fs::symlink_metadata(&full)
            .map_err(|error| format!("cannot open document `{rel}`: {error}"))?;
        if metadata.file_type().is_symlink() {
            return Err(format!(
                "document `{rel}` traverses a symbolic link; refusing to read it"
            ));
        }
    }
    let root =
        fs::canonicalize(root).map_err(|error| format!("cannot resolve workspace: {error}"))?;
    let full = fs::canonicalize(&full)
        .map_err(|error| format!("cannot open document `{rel}`: {error}"))?;
    if !full.starts_with(root) {
        return Err(format!(
            "document `{rel}` leaves the workspace; refusing to read it"
        ));
    }
    let metadata =
        fs::metadata(&full).map_err(|error| format!("cannot open document `{rel}`: {error}"))?;
    if !metadata.is_file() {
        return Err(format!("document `{rel}` is not a regular file"));
    }
    fs::File::open(&full).map_err(|error| format!("cannot open document `{rel}`: {error}"))
}

/// The one contained read used when serving resolved document text.
pub(crate) fn contained_text(root: &Path, rel: &str) -> Result<String, String> {
    let mut file = open_document(root, rel)?;
    let mut content = String::new();
    file.read_to_string(&mut content)
        .map_err(|error| format!("cannot read document `{rel}`: {error}"))?;
    Ok(content)
}

fn read_full_document(root: &Path, rel: &str) -> Result<Option<Record>, String> {
    let content = contained_text(root, rel)?;
    let (record, issues) = inspect_document(rel, &content);
    if let Some(issue) = issues.into_iter().next() {
        return Err(format!("line {}: {}", issue.line, issue.message));
    }
    Ok(record)
}

fn validate_successor_chain(root: &Path, rel: &str, start: &Record) -> Result<(), String> {
    if start.status != "superseded" {
        return Ok(());
    }

    let mut seen = HashSet::new();
    seen.insert(rel.to_string());
    let mut current = start.clone();

    loop {
        if current.status != "superseded" {
            return Ok(());
        }
        let next = current
            .successor
            .clone()
            .ok_or_else(|| "superseded document is missing a successor".to_string())?;
        if !seen.insert(next.clone()) {
            return Err(format!("lifecycle successor cycle includes `{next}`"));
        }

        let target = read_full_document(root, &next)
            .map_err(|error| format!("successor `{next}` is invalid: {error}"))?;
        match target {
            None => return Ok(()),
            Some(record) if record.status == "current" => return Ok(()),
            Some(record) if record.status == "retired" => {
                return Err(format!(
                    "successor `{next}` is retired; lifecycle chain does not resolve to current"
                ))
            }
            Some(record) if record.status == "superseded" => current = record,
            Some(record) => {
                return Err(format!(
                    "successor `{next}` has invalid status `{}`",
                    record.status
                ))
            }
        }
    }
}

/// Validate every active markdown document's lifecycle metadata.
///
/// Active files are root `*.md`, `docs/**/*.md`, and `skills/**/*.md`. Directory names
/// `.git`, `target`, `node_modules`, `archive`, `reports`, and `memory/logs` are skipped.
pub fn validate(root: &Path) -> Vec<Issue> {
    let (files, mut issues) = collect_active_markdown(root);

    for rel in files {
        let full = root.join(&rel);
        let content = match fs::read_to_string(&full) {
            Ok(content) => content,
            Err(error) => {
                issues.push(Issue {
                    path: rel,
                    line: 1,
                    message: format!("cannot read document: {error}"),
                });
                continue;
            }
        };
        let (record, file_issues) = inspect_document(&rel, &content);
        issues.extend(file_issues);
        if let Some(record) = record {
            if record.status == "superseded" {
                if let Err(message) = validate_successor_chain(root, &rel, &record) {
                    issues.push(Issue {
                        path: rel,
                        line: record.line,
                        message,
                    });
                }
            }
        }
    }

    issues
}

/// Read the first three lines of a document and parse its lifecycle marker, if present.
///
/// This checks marker syntax (including its date and successor path shape), not whether the
/// successor exists or whether the chain resolves. A missing marker is an implicitly current file.
pub fn status(root: &Path, rel: &str) -> Result<Option<Record>, String> {
    let file = open_document(root, rel)?;
    let reader = BufReader::new(file);
    let mut initial_lines = Vec::new();
    for line in reader.lines().take(3) {
        initial_lines.push(line.map_err(|error| format!("cannot read document `{rel}`: {error}"))?);
    }
    let lines: Vec<&str> = initial_lines.iter().map(String::as_str).collect();
    let markers = find_markers(&lines);
    match markers.len() {
        0 => Ok(None),
        1 => {
            let marker = &markers[0];
            match &marker.kind {
                MarkerKind::Unterminated => Err(format!(
                    "unterminated lifecycle marker at line {}",
                    marker.line
                )),
                MarkerKind::Body(body) => {
                    parse_marker(body, rel, marker.line)
                        .map(Some)
                        .map_err(|message| {
                            format!(
                                "invalid lifecycle marker at line {}: {message}",
                                marker.line
                            )
                        })
                }
            }
        }
        _ => {
            let lines = markers
                .iter()
                .map(|marker| marker.line.to_string())
                .collect::<Vec<_>>()
                .join(", ");
            Err(format!(
                "multiple lifecycle markers found within the first 3 lines (lines {lines})"
            ))
        }
    }
}

/// Resolve a document's explicit lifecycle records, following successors to a current file.
///
/// An unmarked source returns an empty vector. An explicitly retired source returns its single
/// record. Missing files, invalid markers, missing or retired successors, and cycles are errors.
pub fn resolution(root: &Path, rel: &str) -> Result<Vec<Record>, String> {
    let first = match read_full_document(root, rel)? {
        Some(record) => record,
        None => return Ok(Vec::new()),
    };
    if first.status == "current" || first.status == "retired" {
        return Ok(vec![first]);
    }

    let mut records = vec![first.clone()];
    let mut current = first;
    let mut seen = HashSet::new();
    seen.insert(rel.to_string());

    loop {
        if current.status != "superseded" {
            break;
        }
        let next = current
            .successor
            .clone()
            .ok_or_else(|| "superseded document is missing a successor".to_string())?;
        if !seen.insert(next.clone()) {
            return Err(format!("lifecycle successor cycle includes `{next}`"));
        }

        let target = read_full_document(root, &next)
            .map_err(|error| format!("successor `{next}` is invalid: {error}"))?;
        match target {
            None => break,
            Some(record) if record.status == "retired" => {
                return Err(format!(
                    "successor `{next}` is retired; lifecycle chain does not resolve to current"
                ))
            }
            Some(record) => {
                records.push(record.clone());
                current = record;
            }
        }
    }
    Ok(records)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT_WORKSPACE: AtomicU64 = AtomicU64::new(0);

    struct TempWorkspace {
        root: PathBuf,
    }

    impl TempWorkspace {
        fn new() -> Self {
            let sequence = NEXT_WORKSPACE.fetch_add(1, Ordering::Relaxed);
            let root = std::env::temp_dir().join(format!(
                "optimisemd-lifecycle-test-{}-{}-{}",
                std::process::id(),
                sequence,
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|duration| duration.as_nanos())
                    .unwrap_or(0)
            ));
            fs::create_dir_all(&root).unwrap();
            Self { root }
        }

        fn write(&self, rel: &str, body: &str) {
            let path = self.root.join(rel);
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent).unwrap();
            }
            fs::write(path, body).unwrap();
        }

        fn root(&self) -> &Path {
            &self.root
        }
    }

    impl Drop for TempWorkspace {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.root);
        }
    }

    fn issue_at<'a>(issues: &'a [Issue], path: &str, line: usize) -> &'a Issue {
        issues
            .iter()
            .find(|issue| issue.path == path && issue.line == line)
            .unwrap_or_else(|| panic!("no issue at {path}:{line}; issues: {issues:?}"))
    }

    #[test]
    fn valid_current_and_unmarked_documents() {
        let workspace = TempWorkspace::new();
        workspace.write("README.md", "# Readme\n\nThis file has no marker.\n");
        workspace.write(
            "docs/current.md",
            "# Current\n<!-- optimisemd: lifecycle status=current date=2024-02-29 -->\nBody\n",
        );

        assert!(validate(workspace.root()).is_empty());
        let record = status(workspace.root(), "docs/current.md")
            .unwrap()
            .unwrap();
        assert_eq!(record.path, "docs/current.md");
        assert_eq!(record.line, 2);
        assert_eq!(record.status, "current");
        assert_eq!(record.successor, None);
        assert_eq!(
            resolution(workspace.root(), "docs/current.md").unwrap(),
            vec![record]
        );

        assert_eq!(status(workspace.root(), "README.md").unwrap(), None);
        assert!(resolution(workspace.root(), "README.md")
            .unwrap()
            .is_empty());
    }

    #[test]
    fn superseded_chain_resolves_through_every_record() {
        let workspace = TempWorkspace::new();
        workspace.write(
            "docs/a.md",
            "# A\n<!-- optimisemd: lifecycle status=superseded successor=docs/b.md date=2024-01-01 -->\n",
        );
        workspace.write(
            "docs/b.md",
            "<!-- optimisemd: lifecycle status=superseded successor=docs/c.md -->\n",
        );
        workspace.write(
            "docs/c.md",
            "# C\n<!-- optimisemd: lifecycle status=current -->\n",
        );

        assert!(validate(workspace.root()).is_empty());
        let records = resolution(workspace.root(), "docs/a.md").unwrap();
        assert_eq!(records.len(), 3);
        assert_eq!(records[0].path, "docs/a.md");
        assert_eq!(records[0].line, 2);
        assert_eq!(records[0].status, "superseded");
        assert_eq!(records[0].successor.as_deref(), Some("docs/b.md"));
        assert_eq!(records[1].path, "docs/b.md");
        assert_eq!(records[1].line, 1);
        assert_eq!(records[1].status, "superseded");
        assert_eq!(records[1].successor.as_deref(), Some("docs/c.md"));
        assert_eq!(records[2].path, "docs/c.md");
        assert_eq!(records[2].line, 2);
        assert_eq!(records[2].status, "current");
        assert_eq!(records[2].successor, None);
    }

    #[test]
    fn retired_is_valid_but_cannot_terminate_a_successor_chain() {
        let workspace = TempWorkspace::new();
        workspace.write(
            "docs/retired.md",
            "# Retired\n<!-- optimisemd: lifecycle status=retired reason=replaced by the new guide date=2024-05-06 -->\n",
        );

        assert!(validate(workspace.root()).is_empty());
        let record = status(workspace.root(), "docs/retired.md")
            .unwrap()
            .unwrap();
        assert_eq!(record.status, "retired");
        assert_eq!(record.successor, None);
        assert_eq!(
            resolution(workspace.root(), "docs/retired.md").unwrap(),
            vec![record]
        );

        workspace.write(
            "docs/from.md",
            "# From\n<!-- optimisemd: lifecycle status=superseded successor=docs/retired.md -->\n",
        );
        let issues = validate(workspace.root());
        assert_eq!(issues.len(), 1);
        let issue = issue_at(&issues, "docs/from.md", 2);
        assert!(issue.message.contains("retired"));
        assert!(resolution(workspace.root(), "docs/from.md").is_err());
    }

    #[test]
    fn missing_successor_is_reported_at_the_source() {
        let workspace = TempWorkspace::new();
        workspace.write(
            "docs/a.md",
            "<!-- optimisemd: lifecycle status=superseded successor=docs/missing.md -->\n",
        );

        let issues = validate(workspace.root());
        assert_eq!(issues.len(), 1);
        let issue = issue_at(&issues, "docs/a.md", 1);
        assert!(issue.message.contains("successor"));
        assert!(issue.message.contains("docs/missing.md"));
        let error = resolution(workspace.root(), "docs/a.md").unwrap_err();
        assert!(error.contains("docs/missing.md"));
    }

    #[test]
    fn invalid_status_and_non_superseded_successors_are_rejected() {
        let workspace = TempWorkspace::new();
        workspace.write(
            "docs/target.md",
            "<!-- optimisemd: lifecycle status=current -->\n",
        );
        workspace.write(
            "docs/bad-status.md",
            "<!-- optimisemd: lifecycle status=Current -->\n",
        );
        workspace.write(
            "docs/current-with-successor.md",
            "# Current\n<!-- optimisemd: lifecycle status=current successor=docs/target.md -->\n",
        );

        let issues = validate(workspace.root());
        assert_eq!(issues.len(), 2);
        let bad_status = issue_at(&issues, "docs/bad-status.md", 1);
        assert!(bad_status.message.contains("invalid status"));
        let current = issue_at(&issues, "docs/current-with-successor.md", 2);
        assert!(current.message.contains("must not have a `successor`"));
        assert!(status(workspace.root(), "docs/bad-status.md").is_err());
    }

    #[test]
    fn malformed_dates_are_rejected() {
        let workspace = TempWorkspace::new();
        let marker = "<!-- optimisemd: lifecycle status=current date=";
        workspace.write("docs/not-leap.md", &format!("{marker}2023-02-29 -->\n"));
        workspace.write("docs/no-month.md", &format!("{marker}2024-13-01 -->\n"));
        workspace.write("docs/short.md", &format!("{marker}2024-2-09 -->\n"));
        workspace.write("docs/leap.md", &format!("{marker}2024-02-29 -->\n"));

        let issues = validate(workspace.root());
        assert_eq!(issues.len(), 3);
        for path in ["docs/not-leap.md", "docs/no-month.md", "docs/short.md"] {
            let issue = issue_at(&issues, path, 1);
            assert!(issue.message.contains("date"), "message: {}", issue.message);
        }
        assert!(resolution(workspace.root(), "docs/not-leap.md").is_err());
        assert!(status(workspace.root(), "docs/leap.md").unwrap().is_some());
    }

    #[test]
    fn successor_cycles_are_rejected() {
        let workspace = TempWorkspace::new();
        workspace.write(
            "docs/a.md",
            "<!-- optimisemd: lifecycle status=superseded successor=docs/b.md -->\n",
        );
        workspace.write(
            "docs/b.md",
            "<!-- optimisemd: lifecycle status=superseded successor=docs/a.md -->\n",
        );

        let issues = validate(workspace.root());
        assert_eq!(issues.len(), 2);
        assert!(issue_at(&issues, "docs/a.md", 1).message.contains("cycle"));
        assert!(issue_at(&issues, "docs/b.md", 1).message.contains("cycle"));
        let error = resolution(workspace.root(), "docs/a.md").unwrap_err();
        assert!(error.contains("cycle"));
    }

    #[test]
    fn markers_are_file_level_and_keys_are_known() {
        let workspace = TempWorkspace::new();
        workspace.write(
            "docs/too-low.md",
            "# Too low\n\n<!-- optimisemd: lifecycle status=current -->\n",
        );
        workspace.write(
            "docs/twice.md",
            "# Twice\n<!-- optimisemd: lifecycle status=current -->\n<!-- optimisemd: lifecycle status=current -->\n",
        );
        workspace.write(
            "docs/unknown.md",
            "<!-- optimisemd: lifecycle status=current owner=someone -->\n",
        );
        workspace.write(
            "docs/escape.md",
            "<!-- optimisemd: lifecycle status=superseded successor=../outside.md -->\n",
        );
        workspace.write(
            "docs/trailing.md",
            "Trailing prose <!-- optimisemd: lifecycle status=current -->\n",
        );

        let issues = validate(workspace.root());
        assert_eq!(issues.len(), 4);
        let misplaced = issue_at(&issues, "docs/too-low.md", 3);
        assert!(misplaced.message.contains("top H1"));
        let duplicate = issue_at(&issues, "docs/twice.md", 3);
        assert!(duplicate.message.contains("only one lifecycle marker"));
        let unknown = issue_at(&issues, "docs/unknown.md", 1);
        assert!(unknown.message.contains("unknown lifecycle key"));
        let escape = issue_at(&issues, "docs/escape.md", 1);
        assert!(escape.message.contains("invalid `successor`"));
        assert!(status(workspace.root(), "docs/trailing.md")
            .unwrap()
            .is_some());
    }

    #[test]
    fn validation_is_scoped_and_status_errors_on_missing_documents() {
        let workspace = TempWorkspace::new();
        let bad = "<!-- optimisemd: lifecycle status=Current -->\n";
        for path in [
            "memory/logs/session.md",
            "archive/old.md",
            "reports/old.md",
            "notes/not-active.md",
            "docs/archive/old.md",
            "docs/reports/old.md",
            "docs/target/old.md",
            "docs/node_modules/old.md",
            "skills/archive/old.md",
        ] {
            workspace.write(path, bad);
        }
        workspace.write("README.md", "# Readme\n");
        workspace.write("docs/active.md", "# Active\n");
        workspace.write("skills/demo/SKILL.md", "# Skill\n");

        assert!(validate(workspace.root()).is_empty());
        assert!(status(workspace.root(), "docs/nope.md").is_err());
        assert!(status(workspace.root(), "../outside.md").is_err());

        workspace.write(
            "docs/late.md",
            "# Late\n\n\n<!-- optimisemd: lifecycle status=current -->\n",
        );
        let issues = validate(workspace.root());
        assert_eq!(issues.len(), 1);
        assert_eq!(issues[0].path, "docs/late.md");
        assert_eq!(issues[0].line, 4);
        // status intentionally reads only the first three lines.
        assert_eq!(status(workspace.root(), "docs/late.md").unwrap(), None);
    }
}
