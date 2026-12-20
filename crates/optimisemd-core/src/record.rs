//! Destination-first records and deliberately admitted warnings.
//! A record changes one existing owner. A warning copies its reference into MEMORY.md without
//! touching the evidence. Both use the transaction journal, gate, backup and index refresh.

use crate::counts;
use crate::repo::{valid_date, Repo, RepoError};
use crate::txn::Change;
use serde::Serialize;
use std::fs;
use std::path::{Component, Path, PathBuf};

const WARNINGS: &str = "## Read these first when something looks wrong";

#[derive(Debug, Clone, Serialize)]
pub struct Recorded {
    pub owner: String,
    pub anchor: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct Warning {
    pub row: String,
}

/// An owner document whose evidence wording was changed in place.
#[derive(Debug, Clone)]
pub struct Amended {
    pub owner: String,
}

fn invalid(message: impl Into<String>) -> RepoError {
    RepoError::Invalid(message.into())
}

fn owner_path(root: &Path, owner: &str) -> Result<(String, PathBuf), RepoError> {
    if owner.is_empty()
        || owner.contains('\\')
        || owner.contains('\0')
        || owner.contains('\n')
        || owner.contains('\r')
    {
        return Err(invalid(
            "owner must be a relative markdown path inside this workspace",
        ));
    }
    let rel = Path::new(owner);
    if rel.is_absolute() || rel.components().any(|c| !matches!(c, Component::Normal(_))) {
        return Err(invalid(
            "owner must be a relative markdown path inside this workspace",
        ));
    }
    let allowed = owner.starts_with("docs/")
        || (owner.starts_with("skills/") && owner.ends_with("/SKILL.md"));
    let generated = matches!(
        owner,
        "docs/docs-index.md"
            | "docs/lesson-details.md"
            | "docs/hard-won.md"
            | "docs/memory-process.md"
            | "docs/md-slimming-report.md"
            | "docs/memory-log-index.md"
            | "docs/session-index.md"
            | "docs/session-commits.md"
    );
    if !allowed || !owner.ends_with(".md") {
        return Err(invalid(
            "owner must be an existing subject document under docs/ or an existing skill",
        ));
    }
    if generated {
        return Err(invalid(
            "generated documents cannot be edited as evidence owners; update their source instead",
        ));
    }
    let canonical_root = fs::canonicalize(root)?;
    let canonical_owner = fs::canonicalize(root.join(rel)).map_err(|_| {
        invalid(format!(
            "owner does not exist: {owner}; no file was created"
        ))
    })?;
    if !canonical_owner.starts_with(&canonical_root)
        || canonical_owner != canonical_root.join(owner)
        || !canonical_owner.is_file()
    {
        return Err(invalid(
            "owner must be a regular document at its stated path inside this workspace, not a link",
        ));
    }
    Ok((owner.to_string(), canonical_owner))
}

fn check_text(text: &str) -> Result<(), RepoError> {
    if text.trim().is_empty() || text.contains('\0') || text.contains('\r') {
        return Err(invalid(
            "the recorded text must be nonempty text without NUL or carriage returns",
        ));
    }
    Ok(())
}

fn heading(line: &str) -> bool {
    let trimmed = line.trim_end_matches('\r');
    let hashes = trimmed.bytes().take_while(|b| *b == b'#').count();
    (1..=6).contains(&hashes) && matches!(trimmed.as_bytes().get(hashes), Some(b' ' | b'\t'))
}

/// Headings inside fenced code examples are text, not sections. Fences are recognized on
/// unindented or up to three-space-indented backtick/tilde runs, with a matching closer.
fn heading_flags(lines: &[&str]) -> Vec<bool> {
    let mut flags = Vec::with_capacity(lines.len());
    let mut fence: Option<(u8, usize)> = None;
    for line in lines {
        let trimmed = line.trim_end_matches('\r').trim_start_matches(' ');
        let indent = line.trim_end_matches('\r').len() - trimmed.len();
        let run = trimmed
            .bytes()
            .take_while(|b| *b == b'`' || *b == b'~')
            .count();
        let marker = trimmed.as_bytes().first().copied();
        let rest = trimmed.get(run..).unwrap_or("").trim();
        if let Some((ch, count)) = fence {
            flags.push(false);
            if indent <= 3 && marker == Some(ch) && run >= count && rest.is_empty() {
                fence = None;
            }
        } else if indent <= 3
            && run >= 3
            && matches!(marker, Some(b'`' | b'~'))
            && !(marker == Some(b'`') && rest.contains('`'))
        {
            flags.push(false);
            fence = Some((marker.unwrap(), run));
        } else {
            flags.push(heading(line));
        }
    }
    flags
}

fn heading_text(line: &str) -> &str {
    line.trim_end_matches('\r').trim_start_matches('#').trim()
}

/// Find one exact heading and return its line index. Ambiguous anchors are refused.
fn anchor_line(lines: &[&str], anchor: &str) -> Result<usize, RepoError> {
    if anchor.is_empty() || anchor.trim() != anchor || anchor.contains(['\n', '\r', '\0', '#']) {
        return Err(invalid(
            "anchor must be the exact title of one existing section",
        ));
    }
    let flags = heading_flags(lines);
    let hits: Vec<usize> = lines
        .iter()
        .enumerate()
        .filter(|(i, line)| flags[*i] && heading_text(line) == anchor)
        .map(|(i, _)| i)
        .collect();
    match hits.as_slice() {
        [one] => Ok(*one),
        [] => Err(invalid(format!("owner has no section named {anchor:?}"))),
        _ => Err(invalid(format!(
            "owner has more than one section named {anchor:?}; choose one exact title"
        ))),
    }
}

/// Append a block inside a section, before its child headings and trailing blank lines.
fn insert_in_section(source: &str, anchor: &str, block: &str) -> Result<String, RepoError> {
    let lines: Vec<&str> = source.split_inclusive('\n').collect();
    let bare: Vec<&str> = lines.iter().map(|l| l.trim_end_matches('\n')).collect();
    let at = anchor_line(&bare, anchor)?;
    let flags = heading_flags(&bare);
    let mut end = lines.len();
    for (i, _) in bare.iter().enumerate().skip(at + 1) {
        if flags[i] {
            end = i;
            break;
        }
    }
    let mut insert = end;
    while insert > at + 1 && bare[insert - 1].trim().is_empty() {
        insert -= 1;
    }
    let mut prefix = lines[..insert].concat();
    if !prefix.ends_with('\n') {
        prefix.push('\n');
    }
    let adjacent_list = insert > at + 1
        && bare[at + 1..insert]
            .iter()
            .rev()
            .find(|l| !l.trim().is_empty())
            .is_some_and(|l| l.trim_start().starts_with("- "));
    if !adjacent_list && !prefix.ends_with("\n\n") {
        prefix.push('\n');
    }
    let rest_start = lines[insert..]
        .iter()
        .position(|l| !l.trim().is_empty())
        .map(|i| insert + i)
        .unwrap_or(lines.len());
    let rest = lines[rest_start..].concat();
    let separator = if rest.is_empty() { "" } else { "\n" };
    Ok(format!("{prefix}{block}\n{separator}{rest}"))
}

/// Edit one lookup row in MEMORY.md without touching its headings or admitted warnings.
fn memory_after_edit(before: &str, old: &str, new: &str) -> Result<String, RepoError> {
    if old.is_empty() || old.contains(['\r', '\n', '\0']) || !old.starts_with("- ") {
        return Err(invalid(
            "name one complete non-warning MEMORY.md lookup row",
        ));
    }
    if old == new {
        return Err(invalid("the replacement is identical; nothing changed"));
    }
    if !new.is_empty()
        && (new.contains(['\r', '\n', '\0']) || !new.starts_with("- ") || new.trim() == "-")
    {
        return Err(invalid("a replacement MEMORY.md row must be one line starting with '- ', or empty to remove it"));
    }
    let lines: Vec<&str> = before.split_inclusive('\n').collect();
    let plain: Vec<&str> = lines.iter().map(|l| l.trim_end_matches('\n')).collect();
    let flags = heading_flags(&plain);
    let heads: Vec<usize> = plain
        .iter()
        .enumerate()
        .filter(|(i, l)| flags[*i] && heading_text(l) == heading_text(WARNINGS))
        .map(|(i, _)| i)
        .collect();
    let [head] = heads.as_slice() else {
        return Err(invalid(
            "MEMORY.md must have exactly one warnings section before a lookup row can be edited",
        ));
    };
    let end = plain
        .iter()
        .enumerate()
        .skip(head + 1)
        .find(|(i, _)| flags[*i])
        .map(|(i, _)| i)
        .unwrap_or(plain.len());
    let hits: Vec<usize> = plain
        .iter()
        .enumerate()
        .filter(|(_, l)| **l == old)
        .map(|(i, _)| i)
        .collect();
    if hits.len() != 1 {
        return Err(invalid(
            "that exact lookup row was not found once in MEMORY.md; nothing was changed",
        ));
    }
    let at = hits[0];
    if at >= *head && at < end {
        return Err(invalid("admitted warnings are not ordinary lookup rows; use their admission and withdrawal operations"));
    }
    if !new.is_empty() && plain.iter().enumerate().any(|(i, l)| i != at && *l == new) {
        return Err(RepoError::Duplicate(new.chars().take(80).collect()));
    }
    let mut after = String::with_capacity(before.len() + new.len());
    for (i, l) in lines.iter().enumerate() {
        if i == at {
            if !new.is_empty() {
                after.push_str(new);
                if l.ends_with('\n') {
                    after.push('\n');
                }
            }
        } else {
            after.push_str(l);
        }
    }
    Ok(after)
}

/// Number of byte positions at which one exact passage begins, including overlapping repeats.
fn occurrences(text: &str, needle: &str) -> Vec<usize> {
    text.as_bytes()
        .windows(needle.len())
        .enumerate()
        .filter(|(_, part)| *part == needle.as_bytes())
        .map(|(i, _)| i)
        .collect()
}

fn read_text(path: &Path) -> Result<String, RepoError> {
    let bytes = fs::read(path)?;
    String::from_utf8(bytes).map_err(|_| invalid("owner is not valid UTF-8"))
}

fn backup(root: &Path, kind: &str, changes: &[Change]) -> Result<(), RepoError> {
    let dir = root
        .join("memory/logs")
        .join(format!("{kind}-{}", uuid::Uuid::new_v4()));
    fs::create_dir_all(&dir)?;
    for (i, change) in changes.iter().enumerate() {
        if let Some(before) = &change.before {
            let name = if i == 0 {
                "before.md".to_string()
            } else {
                format!("before-{i}.md")
            };
            fs::write(dir.join(name), before)?;
        }
    }
    Ok(())
}

/// Include the generated counts document when admission or withdrawal changes the row count.
/// A missing process document is not invented; when present, its measured block must be valid.
fn reconciled_counts(
    root: &Path,
    doc_path: &Path,
    memory_after: &str,
) -> Result<Option<Change>, RepoError> {
    if !doc_path.exists() {
        return Ok(None);
    }
    let doc = read_text(doc_path)?;
    let updated = counts::document_for_memory(root, &doc, memory_after)
        .map_err(|e| invalid(format!("cannot reconcile generated counts: {e}")))?;
    if updated == doc {
        return Ok(None);
    }
    Change::put(root, counts::DOC, updated.into_bytes())
        .map(Some)
        .map_err(|e| invalid(e.to_string()))
}

fn refresh_discovery(root: &Path) -> Result<(), String> {
    let installed = root.join("bin/dsh-belfind");
    let built = root.join("tools/belfind/target/release/dsh-belfind");
    let finder = if installed.is_file() {
        installed
    } else if built.is_file() {
        built
    } else {
        return Err("search indexer is not installed; the change was not kept".into());
    };
    let output = crate::util::run_script_with_args(&finder, root, &["index"])
        .map_err(|e| format!("search index could not run: {e}"))?;
    if output.status.success() {
        Ok(())
    } else {
        let detail = String::from_utf8_lossy(&output.stderr)
            .trim()
            .chars()
            .take(240)
            .collect::<String>();
        Err(format!(
            "search index refresh failed; the change was not kept: {detail}"
        ))
    }
}

fn checked_write(
    repo: &Repo,
    action: &str,
    changes: Vec<Change>,
    touched: &[String],
) -> Result<(), RepoError> {
    backup(repo.root(), action, &changes)?;
    let outcome = crate::txn::apply_at(&repo.root(), changes, || {
        repo.run_memory_gate()?;
        refresh_discovery(&repo.root())
    });
    match outcome {
        Ok(()) => {
            let _ = crate::audit::record(&repo.root(), action, "applied", touched);
            Ok(())
        }
        Err(e) => {
            let _ = crate::audit::record(&repo.root(), action, &e.rollback_status(), touched);
            // The first refresh may have written a partial index. Rebuild it after restoring evidence.
            let _ = refresh_discovery(&repo.root());
            Err(invalid(e.to_string()))
        }
    }
}

impl Repo {
    /// Add one dated fact with its source to a uniquely named section of an existing owner.
    /// MEMORY.md and the daily log are not touched.
    pub fn record_checked(
        &self,
        text: &str,
        date: &str,
        owner: &str,
        anchor: &str,
        provenance: &str,
    ) -> Result<Recorded, RepoError> {
        check_text(text)?;
        if !valid_date(date) {
            return Err(invalid(
                "date must be a real calendar date in YYYY-MM-DD form",
            ));
        }
        if provenance.trim().is_empty() || provenance.contains(['\r', '\n', '\0']) {
            return Err(invalid(
                "provenance must be one nonempty line naming the source",
            ));
        }
        let (owner, path) = owner_path(&self.root(), owner)?;
        let before = read_text(&path)?;
        if before.contains(text) {
            return Err(RepoError::Duplicate(text.chars().take(80).collect()));
        }
        let body = text
            .lines()
            .enumerate()
            .map(|(i, line)| {
                if i == 0 {
                    line.to_string()
                } else {
                    format!("  {line}")
                }
            })
            .collect::<Vec<_>>()
            .join("\n");
        let block = format!("- **{date}** — {body}\n  Source: {}", provenance.trim());
        let after = insert_in_section(&before, anchor, &block)?;
        let change = Change::put(&self.root(), &owner, after.into_bytes())
            .map_err(|e| invalid(e.to_string()))?;
        checked_write(self, "record", vec![change], std::slice::from_ref(&owner))?;
        Ok(Recorded {
            owner,
            anchor: anchor.to_string(),
        })
    }

    /// Revise or remove one exact passage in an existing owner. On MEMORY.md only one complete
    /// ordinary lookup row may change; warnings, headings and structure use their own operations.
    pub fn amend_checked(&self, owner: &str, old: &str, new: &str) -> Result<Amended, RepoError> {
        if old.is_empty() || old == new || old.contains('\0') || new.contains('\0') {
            return Err(invalid(
                "name a nonempty exact passage and a different replacement (empty removes it)",
            ));
        }
        if owner == "MEMORY.md" {
            let before = read_text(&self.root().join(owner))?;
            let after = memory_after_edit(&before, old, new)?;
            let change = Change::put(&self.root(), owner, after.as_bytes().to_vec())
                .map_err(|e| invalid(e.to_string()))?;
            let mut changes = vec![change];
            let mut touched = vec!["MEMORY.md".to_string()];
            if let Some(counts_change) =
                reconciled_counts(&self.root(), &self.root().join(counts::DOC), &after)?
            {
                changes.push(counts_change);
                touched.push(counts::DOC.to_string());
            }
            checked_write(self, "memory-amend", changes, &touched)?;
            return Ok(Amended {
                owner: owner.to_string(),
            });
        }
        if owner == counts::DOC {
            return Err(invalid("the memory process document is not evidence; edit its prose outside the memory tools and regenerate counts separately"));
        }
        let (owner, path) = owner_path(&self.root(), owner)?;
        let before = read_text(&path)?;
        let hits = occurrences(&before, old);
        if hits.len() != 1 {
            return Err(invalid(format!(
                "the exact passage must occur once in {owner}; found {} occurrence(s)",
                hits.len()
            )));
        }
        let at = hits[0];
        let after = format!("{}{}{}", &before[..at], new, &before[at + old.len()..]);
        if after.trim().is_empty() {
            return Err(invalid("that change would empty the owner; remove the document through its own lifecycle instead"));
        }
        let change = Change::put(&self.root(), &owner, after.into_bytes())
            .map_err(|e| invalid(e.to_string()))?;
        checked_write(
            self,
            "memory-amend",
            vec![change],
            std::slice::from_ref(&owner),
        )?;
        Ok(Amended { owner })
    }

    /// Move one ordinary MEMORY.md lookup row into an existing owner section as dated evidence.
    /// The lookup removal, evidence append and reconciled counts share one transaction.
    pub fn move_checked(
        &self,
        row: &str,
        text: &str,
        date: &str,
        owner: &str,
        anchor: &str,
        provenance: &str,
    ) -> Result<Recorded, RepoError> {
        check_text(text)?;
        if !valid_date(date) {
            return Err(invalid(
                "date must be a real calendar date in YYYY-MM-DD form",
            ));
        }
        if provenance.trim().is_empty() || provenance.contains(['\r', '\n', '\0']) {
            return Err(invalid(
                "provenance must be one nonempty line naming the source",
            ));
        }
        if owner == counts::DOC {
            return Err(invalid(
                "the memory process document is not an evidence owner",
            ));
        }
        let (owner, path) = owner_path(&self.root(), owner)?;
        let before = read_text(&path)?;
        if before.contains(text) {
            return Err(RepoError::Duplicate(text.chars().take(80).collect()));
        }
        let body = text
            .lines()
            .enumerate()
            .map(|(i, line)| {
                if i == 0 {
                    line.to_string()
                } else {
                    format!("  {line}")
                }
            })
            .collect::<Vec<_>>()
            .join("\n");
        let block = format!("- **{date}** — {body}\n  Source: {}", provenance.trim());
        let owner_after = insert_in_section(&before, anchor, &block)?;
        let memory_before = read_text(&self.root().join("MEMORY.md"))?;
        let memory_after = memory_after_edit(&memory_before, row, "")?;
        let mut changes = vec![
            Change::put(&self.root(), &owner, owner_after.into_bytes())
                .map_err(|e| invalid(e.to_string()))?,
            Change::put(&self.root(), "MEMORY.md", memory_after.as_bytes().to_vec())
                .map_err(|e| invalid(e.to_string()))?,
        ];
        let mut touched = vec![owner.clone(), "MEMORY.md".to_string()];
        if let Some(counts_change) =
            reconciled_counts(&self.root(), &self.root().join(counts::DOC), &memory_after)?
        {
            changes.push(counts_change);
            touched.push(counts::DOC.to_string());
        }
        checked_write(self, "memory-move", changes, &touched)?;
        Ok(Recorded {
            owner,
            anchor: anchor.to_string(),
        })
    }

    /// Deliberately admit a short operative warning, with its existing evidence as the reference.
    /// This changes MEMORY.md and regenerates the measured block that counts its rows. It does not
    /// create or amend evidence or a daily log.
    pub fn keep_in_view_checked(
        &self,
        text: &str,
        date: &str,
        owner: &str,
        anchor: &str,
    ) -> Result<Warning, RepoError> {
        check_text(text)?;
        if text.contains('\n') || text.chars().count() > 200 {
            return Err(invalid(
                "a warning must be one line of at most 200 characters",
            ));
        }
        if !valid_date(date) {
            return Err(invalid(
                "date must be a real calendar date in YYYY-MM-DD form",
            ));
        }
        let (owner, path) = owner_path(&self.root(), owner)?;
        let evidence = read_text(&path)?;
        let evidence_lines: Vec<&str> = evidence.lines().collect();
        anchor_line(&evidence_lines, anchor)?;
        let memory_path = self.root().join("MEMORY.md");
        let before = read_text(&memory_path)?;
        let row = format!("- **{}** ({}) — `{}`", text.trim(), date, owner);
        let lines: Vec<&str> = before.lines().collect();
        let flags = heading_flags(&lines);
        let warning_headings: Vec<&str> = lines
            .iter()
            .copied()
            .enumerate()
            .filter(|(i, l)| flags[*i] && l.trim_end() == WARNINGS)
            .map(|(_, l)| l)
            .collect();
        if warning_headings.len() != 1 {
            return Err(invalid(
                "MEMORY.md must have exactly one warnings section before admission",
            ));
        }
        if before.contains(&format!("- **{}**", text.trim())) {
            return Err(RepoError::Duplicate(text.chars().take(80).collect()));
        }
        let after = insert_in_section(&before, heading_text(WARNINGS), &row)?;
        let change = Change::put(&self.root(), "MEMORY.md", after.as_bytes().to_vec())
            .map_err(|e| invalid(e.to_string()))?;
        let mut changes = vec![change];
        let mut touched = vec!["MEMORY.md".to_string()];
        if let Some(counts_change) =
            reconciled_counts(&self.root(), &self.root().join(counts::DOC), &after)?
        {
            changes.push(counts_change);
            touched.push(counts::DOC.to_string());
        }
        checked_write(self, "warning-admit", changes, &touched)?;
        Ok(Warning { row })
    }

    /// Remove one exact admitted warning row. Canonical evidence is never consulted for deletion.
    pub fn withdraw_warning_checked(&self, row: &str) -> Result<Warning, RepoError> {
        if !row.starts_with("- **") || row.contains(['\r', '\n', '\0']) {
            return Err(invalid("name the exact admitted warning row to withdraw"));
        }
        let memory_path = self.root().join("MEMORY.md");
        let before = read_text(&memory_path)?;
        let lines: Vec<&str> = before.split_inclusive('\n').collect();
        let hits: Vec<usize> = lines
            .iter()
            .enumerate()
            .filter(|(_, l)| l.trim_end_matches('\n') == row)
            .map(|(i, _)| i)
            .collect();
        if hits.len() != 1 {
            return Err(invalid("that exact warning row was not found exactly once in MEMORY.md; nothing was withdrawn"));
        }
        let flags = heading_flags(&lines);
        let warning_heads: Vec<usize> = lines
            .iter()
            .enumerate()
            .filter(|(i, l)| flags[*i] && l.trim_end() == WARNINGS)
            .map(|(i, _)| i)
            .collect();
        let [head] = warning_heads.as_slice() else {
            return Err(invalid(
                "MEMORY.md must have exactly one warnings section; nothing was withdrawn",
            ));
        };
        let end = lines
            .iter()
            .enumerate()
            .skip(head + 1)
            .find(|(i, _)| flags[*i])
            .map(|(i, _)| i)
            .unwrap_or(lines.len());
        if hits[0] <= *head || hits[0] >= end {
            return Err(invalid(
                "that row is not an admitted warning; canonical evidence is never removed by withdrawal",
            ));
        }
        let after = lines
            .iter()
            .enumerate()
            .filter(|(i, _)| *i != hits[0])
            .map(|(_, l)| *l)
            .collect::<String>();
        let change = Change::put(&self.root(), "MEMORY.md", after.as_bytes().to_vec())
            .map_err(|e| invalid(e.to_string()))?;
        let mut changes = vec![change];
        let mut touched = vec!["MEMORY.md".to_string()];
        if let Some(counts_change) =
            reconciled_counts(&self.root(), &self.root().join(counts::DOC), &after)?
        {
            changes.push(counts_change);
            touched.push(counts::DOC.to_string());
        }
        checked_write(self, "warning-withdraw", changes, &touched)?;
        Ok(Warning {
            row: row.to_string(),
        })
    }
}
