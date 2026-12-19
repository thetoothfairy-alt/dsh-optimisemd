//! Safe, recorded wording revisions in one active document.
//!
//! `plan` is read-only. `apply` writes the replacement and its audit row together, then runs the
//! caller's document validator against the resulting files. A validation failure restores both.
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fs;
use std::path::{Component, Path};

pub const HISTORY: &str = "memory/logs/revisions.jsonl";

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct Request {
    pub path: String,
    pub find: String,
    pub replace: String,
    pub reason: String,
    #[serde(default)]
    pub evidence: Vec<String>,
    /// Optional explicit timestamp; otherwise local date and time.
    #[serde(default)]
    pub date: Option<String>,
    /// When the replacement supersedes the document, name its successor (normally also written
    /// as the lifecycle marker by the replacement). It is recorded in the history.
    #[serde(default)]
    pub successor: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Revision {
    pub id: String,
    pub at: String,
    pub path: String,
    pub reason: String,
    pub evidence: Vec<String>,
    pub old_wording: String,
    pub new_wording: String,
    /// The previous wording is retained in this record and in `old_wording`.
    pub preserved_old_wording: bool,
    pub successor: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct Plan {
    pub revision: Revision,
    pub changed: bool,
    pub target: String,
    #[serde(skip)]
    pub after: String,
}

fn safe_rel(p: &str) -> Result<(), String> {
    let path = Path::new(p);
    if p.is_empty()
        || path.is_absolute()
        || path
            .components()
            .any(|c| !matches!(c, Component::Normal(_)))
    {
        return Err("path must be a plain relative path inside the workspace".into());
    }
    if !p.ends_with(".md") || p.starts_with("memory/logs/") || p.contains('\\') {
        return Err("only active Markdown documents can be revised".into());
    }
    Ok(())
}

/// The marker's successor must resolve through valid metadata to a current document. Following an
/// explicit chain is read-only; a missing link, cycle, retired target or bad marker is refused.
fn check_successor(root: &Path, rel: &str, successor: &str) -> Result<(), String> {
    let mut seen = HashSet::from([rel.to_string()]);
    let mut next = successor.to_string();
    loop {
        if !seen.insert(next.clone()) {
            return Err(format!("successor chain cycles at `{next}`"));
        }
        match crate::lifecycle::status(root, &next)? {
            None => return Ok(()), // unmarked Markdown is implicitly current
            Some(record) if record.status == "current" => return Ok(()),
            Some(record) if record.status == "superseded" => {
                next = record
                    .successor
                    .ok_or_else(|| format!("`{}` is missing its successor", record.path))?;
            }
            Some(_) => {
                return Err(format!(
                    "successor `{next}` is retired; the chain does not resolve to current"
                ))
            }
        }
    }
}

pub fn plan(root: &Path, req: &Request) -> Result<Plan, String> {
    safe_rel(&req.path)?;
    // Refuse a symlinked file or parent before reading it: the lexical path is not a boundary.
    let mut target = root.to_path_buf();
    for component in Path::new(&req.path).components() {
        target.push(component);
        let metadata = fs::symlink_metadata(&target).map_err(|e| format!("{}: {e}", req.path))?;
        if metadata.file_type().is_symlink() {
            return Err(format!(
                "{} is a symbolic link; only regular active documents can be revised",
                req.path
            ));
        }
    }
    if !fs::canonicalize(&target)
        .is_ok_and(|p| fs::canonicalize(root).is_ok_and(|workspace| p.starts_with(workspace)))
    {
        return Err("path must be a regular file inside the workspace".into());
    }
    if !crate::lifecycle::is_active_markdown(root, &req.path) {
        return Err("only active Markdown documents can be revised".into());
    }
    if req.find.is_empty() {
        return Err("find must contain the exact old wording".into());
    }
    if req.find == req.replace {
        return Err("the replacement is identical to the old wording".into());
    }
    if req.reason.trim().is_empty() {
        return Err("a reason is required".into());
    }
    if let Some(d) = &req.date {
        if !crate::repo::valid_date(d) {
            return Err("date must be a real YYYY-MM-DD date".into());
        }
    }
    let before = fs::read_to_string(&target).map_err(|e| format!("{}: {e}", req.path))?;
    let count = before.matches(&req.find).count();
    if count != 1 {
        return Err(format!(
            "old wording occurs {count} times in {}; it must occur exactly once",
            req.path
        ));
    }
    let before_status = crate::lifecycle::inspect_text(&req.path, &before)?;
    if let Some(record) = before_status {
        if record.status != "current" {
            return Err(format!(
                "cannot revise a {} document; only active documents can be revised",
                record.status
            ));
        }
    }

    let after = before.replacen(&req.find, &req.replace, 1);
    let after_status = crate::lifecycle::inspect_text(&req.path, &after)?;
    let successor = match after_status {
        None => {
            if req.successor.is_some() {
                return Err("a successor was requested but the revision writes no superseded lifecycle marker".into());
            }
            None
        }
        Some(record) if record.status == "current" => {
            if req.successor.is_some() {
                return Err(
                    "a successor was requested but the revision leaves the document current".into(),
                );
            }
            None
        }
        Some(record) if record.status == "retired" => return Err(
            "a revision cannot retire a document; only a superseded successor can be recorded here"
                .into(),
        ),
        Some(record) => {
            let next = record
                .successor
                .clone()
                .ok_or_else(|| "superseded document is missing a successor".to_string())?;
            if let Some(requested) = &req.successor {
                if requested != &next {
                    return Err(format!("request names successor `{requested}` but the replacement marker names `{next}`"));
                }
            }
            check_successor(root, &req.path, &next)?;
            Some(next)
        }
    };
    let id = uuid::Uuid::new_v4().to_string();
    let at = req.date.clone().unwrap_or_else(crate::util::local_now);
    let rev = Revision {
        id,
        at,
        path: req.path.clone(),
        reason: req.reason.trim().into(),
        evidence: req.evidence.clone(),
        old_wording: req.find.clone(),
        new_wording: req.replace.clone(),
        preserved_old_wording: true,
        successor,
    };
    Ok(Plan {
        revision: rev,
        changed: true,
        target: req.path.clone(),
        after,
    })
}

/// Return a no-write preview. Nothing is appended to history.
pub fn dry_run(root: &Path, req: &Request) -> Result<Plan, String> {
    plan(root, req)
}

/// Existing history must be readable, newline-terminated JSON objects with unique nonempty ids.
/// An absent history is empty; every other read or parse failure stops the revision.
fn readable_history(root: &Path) -> Result<Option<Vec<u8>>, String> {
    let hist = root.join(HISTORY);
    let bytes = match fs::read(&hist) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("cannot read {HISTORY}: {e}")),
    };
    let text = std::str::from_utf8(&bytes).map_err(|_| format!("{HISTORY} is not valid UTF-8"))?;
    if !text.is_empty() && !text.ends_with('\n') {
        return Err(format!(
            "{HISTORY} has an incomplete final record; repair it before revising"
        ));
    }
    let mut ids = HashSet::new();
    for (i, line) in text.lines().enumerate() {
        let value: serde_json::Value = serde_json::from_str(line)
            .map_err(|e| format!("{HISTORY} line {} is not valid JSON: {e}", i + 1))?;
        let id = value
            .get("id")
            .and_then(|v| v.as_str())
            .filter(|id| !id.is_empty())
            .ok_or_else(|| format!("{HISTORY} line {} has no id", i + 1))?;
        if !ids.insert(id.to_string()) {
            return Err(format!("{HISTORY} repeats record id `{id}`"));
        }
    }
    Ok(Some(bytes))
}

/// Commit the replacement and its history row together. The expected original bytes are checked
/// again at write time. A validation failure or this writer's failed write restores original
/// content and removes the history row if this transaction created it. A competing edit found by
/// rollback is retained and reported. This is a compare-checked write, not a lock against another
/// process writing between the check and the write.
pub fn apply<F>(root: &Path, req: &Request, gate: F) -> Result<Plan, String>
where
    F: FnOnce(&Path) -> Result<(), String>,
{
    let p = plan(root, req)?;
    let target_rel = p.revision.path.clone();
    let old_target = fs::read(root.join(&target_rel)).map_err(|e| e.to_string())?;
    let changes = vec![crate::txn::Change {
        path: root.join(&target_rel),
        before: Some(old_target),
        after: Some(p.after.as_bytes().to_vec()),
    }];
    let hist = root.join(HISTORY);
    let previous = readable_history(root)?;
    if let Some(bytes) = &previous {
        let rows =
            std::str::from_utf8(bytes).map_err(|_| format!("{HISTORY} is not valid UTF-8"))?;
        if rows.lines().any(|line| {
            serde_json::from_str::<Revision>(line)
                .ok()
                .is_some_and(|r| r.id == p.revision.id)
        }) {
            return Err(format!(
                "{HISTORY} already contains record id `{}`",
                p.revision.id
            ));
        }
    }
    let line = serde_json::to_string(&p.revision).map_err(|e| e.to_string())? + "\n";
    let mut combined = changes;
    let mut new_hist = previous.clone().unwrap_or_default();
    new_hist.extend_from_slice(line.as_bytes());
    combined.push(crate::txn::Change {
        path: hist.clone(),
        before: previous,
        after: Some(new_hist),
    });
    crate::txn::apply_at(root, combined, || {
        gate(root)?;
        if let Some(issue) = crate::lifecycle::validate(root)
            .into_iter()
            .find(|i| i.path == target_rel)
        {
            return Err(format!("lifecycle: line {}: {}", issue.line, issue.message));
        }
        Ok(())
    })
    .map_err(|e| e.to_string())?;
    Ok(p)
}
