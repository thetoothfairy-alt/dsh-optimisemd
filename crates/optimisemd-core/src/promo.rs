//! Promotion and demotion, ported from the workspace's shell tool with its guards intact.
//!
//! DEMOTE: a row whose date is older than the window, whose pointer is a `docs/memory-details/` part,
//! and which is not in a protected section, moves into that part under a dated heading. Nothing is
//! deleted; the index and the part both change and the caller keeps a backup.
//! PROMOTE: a part section whose words are active in the daily logs but absent from the index gets its
//! `| §slug | part |` row in the index's detail table. The section's own text is not copied into the
//! index, and no fact row is invented.

use crate::repo::RepoError;
use serde::Serialize;
use std::fs;
use std::path::PathBuf;

pub const PROTECTED: [&str; 3] = ["Read these first", "Owner preferences", "Landmines"];
pub const DETAIL_HEADING: &str = "## Detail sections — the long entries";
pub const DEMOTED_HEADING: &str = "## Demoted from the index (dated)";
pub const DEMOTED_PARAGRAPH: &str = "Facts that stopped being used often enough to earn a line in `MEMORY.md`. The row was moved, not\nremoved: the statement is kept verbatim, with the date it left the index.";

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Row {
    pub section: String,
    pub text: String,
    pub date: String,
    pub pointer: String,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct PromoteCandidate {
    pub part: String,
    pub slug: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct Report {
    pub rows: usize,
    pub days: u32,
    pub demote: Vec<Row>,
    pub promote: Vec<PromoteCandidate>,
    pub applied: Vec<String>,
    pub dry_run: bool,
    pub backup: Option<String>,
}

#[derive(Debug, thiserror::Error)]
pub enum PromoError {
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    #[error("repo: {0}")]
    Repo(#[from] RepoError),
    #[error("row parse: {0}")]
    Parse(String),
}

/// Days since the Unix epoch for a YYYY-MM-DD date (civil calendar, no dependency). A date that is
/// not a real calendar day is refused, so 2026-02-31 cannot age into or out of a demotion window.
pub fn day_number(date: &str) -> Option<i64> {
    if !crate::repo::valid_date(date) {
        return None;
    }
    let y: i64 = date[0..4].parse().ok()?;
    let m: i64 = date[5..7].parse().ok()?;
    let d: i64 = date[8..10].parse().ok()?;
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    Some(era * 146097 + doe - 719468)
}

/// Today in the local time zone, as the day log and every other stamp use it (was UTC until 0.4.8,
/// which dated a demotion a day off near midnight).
pub fn today_local() -> String {
    crate::util::today_local()
}

fn detail_line_text(line: &str) -> &str {
    let text = line.strip_suffix('\n').unwrap_or(line);
    text.strip_suffix('\r').unwrap_or(text)
}

fn detail_heading(line: &str) -> Option<(usize, &str)> {
    let text = detail_line_text(line).trim_start();
    let hashes = text.chars().take_while(|c| *c == '#').count();
    if hashes == 0 || hashes > 6 || !text[hashes..].starts_with(' ') {
        return None;
    }
    Some((hashes, text[hashes..].trim()))
}

fn detail_cells(line: &str) -> Option<Vec<&str>> {
    let text = detail_line_text(line).trim();
    let text = text.strip_prefix('|')?.strip_suffix('|')?;
    Some(text.split('|').map(str::trim).collect())
}

fn valid_detail_slug(slug: &str) -> bool {
    !slug.is_empty()
        && slug
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

fn valid_detail_part(part: &str) -> bool {
    part.strip_suffix(".md").is_some_and(|stem| {
        !stem.is_empty()
            && !stem.contains("..")
            && stem
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    })
}

fn valid_detail_pointer(pointer: &str) -> bool {
    let pointer = pointer.trim_matches('`').trim();
    pointer.ends_with(".md")
        && !pointer.starts_with('/')
        && !pointer.contains('\\')
        && !pointer.contains("..")
}

fn separator_cell(cell: &str) -> bool {
    let cell = cell.strip_prefix(':').unwrap_or(cell);
    let cell = cell.strip_suffix(':').unwrap_or(cell);
    !cell.is_empty() && cell.chars().all(|c| c == '-')
}

fn detail_table_block(rows: &[(String, String)], nl: &str) -> String {
    let mut out = format!("| § | File |{nl}|---|---|{nl}");
    for (slug, pointer) in rows {
        out.push_str(&format!("| §{slug} | `{pointer}` |"));
        out.push_str(nl);
    }
    out
}

fn parse_row(line: &str, section: &str) -> Option<Row> {
    let rest = line.strip_prefix("- **")?;
    let mid = rest.find("** (")?;
    let text = rest[..mid].to_string();
    let after = &rest[mid + 4..];
    let close = after.find(')')?;
    let date = after[..close].to_string();
    day_number(&date)?;
    let tail = &after[close + 1..];
    let pstart = tail.find("`")?;
    let pend = tail[pstart + 1..].find('`')?;
    let pointer = tail[pstart + 1..pstart + 1 + pend].to_string();
    Some(Row {
        section: section.to_string(),
        text,
        date,
        pointer,
    })
}

pub fn parse_rows(body: &str) -> Vec<Row> {
    let mut section = String::new();
    let mut rows = Vec::new();
    for line in body.lines() {
        if let Some(heading) = line.strip_prefix("## ") {
            section = heading.trim().to_string();
            continue;
        }
        if let Some(row) = parse_row(line, &section) {
            rows.push(row);
        }
    }
    rows
}

fn protected(section: &str) -> bool {
    PROTECTED.iter().any(|p| section.starts_with(p))
}

pub struct Promoter {
    root: PathBuf,
}

impl Promoter {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    fn read(&self, rel: &str) -> Result<String, PromoError> {
        Ok(fs::read_to_string(self.root.join(rel))?)
    }

    pub fn report(&self, days: u32) -> Result<Report, PromoError> {
        let body = self.read("MEMORY.md")?;
        let rows = parse_rows(&body);
        // The "Detail sections — the long entries" table is an index too: a `| §slug | part |` row points at the
        // section as surely as a bullet row does, so it must suppress a promote candidate. Until 0.4.13 only bullet
        // rows counted, and the report called 11 of its 14 candidates "no row" while the table listed them.
        let table: Vec<(String, String)> = body
            .lines()
            .filter_map(|line| {
                let rest = line.trim_start().strip_prefix("| §")?;
                let mut parts = rest.split('|');
                let slug = parts.next()?.trim().to_string();
                let file = parts.next()?.trim().trim_matches('`').to_string();
                (!slug.is_empty() && !file.is_empty()).then_some((slug, file))
            })
            .collect();
        let today = day_number(&today_local()).unwrap_or(0);
        let demote: Vec<Row> = rows
            .iter()
            .filter(|r| !protected(&r.section))
            .filter(|r| r.pointer.starts_with("docs/memory-details/") && !r.pointer.contains(".."))
            .filter(|r| {
                // Outside the window: the same boundary active_in_logs uses for "inside it".
                day_number(&r.date)
                    .map(|d| today - d > days as i64)
                    .unwrap_or(false)
            })
            .cloned()
            .collect();
        let mut promote: Vec<PromoteCandidate> = Vec::new();
        if let Ok(entries) = fs::read_dir(self.root.join("docs/memory-details")) {
            for e in entries.flatten() {
                let path = e.path();
                let name = e.file_name().to_string_lossy().to_string();
                let Ok(text) = fs::read_to_string(&path) else {
                    continue;
                };
                for line in text.lines() {
                    let Some(slug) = line.strip_prefix("### §") else {
                        continue;
                    };
                    // A heading may carry a description after the slug (`### §slug — why it matters`). The table
                    // indexes the bare slug, and its words are the subject's: strip the description from both.
                    let full = slug.trim().to_string();
                    let slug = full.split(" — ").next().unwrap_or(&full).trim().to_string();
                    if !valid_detail_slug(&slug) {
                        continue;
                    }
                    if promote.iter().any(|p| p.part == name && p.slug == slug) {
                        continue;
                    }
                    let words: Vec<String> = slug
                        .split(['-', '_', ' '])
                        .filter(|w| w.len() >= 4)
                        .map(|w| w.to_lowercase())
                        .collect();
                    if words.len() < 2 {
                        continue;
                    }
                    let part_rel = format!("docs/memory-details/{name}");
                    let in_index = rows
                        .iter()
                        .any(|r| words.iter().all(|w| r.text.to_lowercase().contains(w)))
                        || table.iter().any(|(t, f)| *t == slug && *f == part_rel);
                    if in_index {
                        continue;
                    }
                    if self.active_in_logs(&words, days)? {
                        promote.push(PromoteCandidate {
                            part: name.clone(),
                            slug,
                        });
                    }
                }
            }
        }
        Ok(Report {
            rows: rows.len(),
            days,
            demote,
            promote,
            applied: vec![],
            dry_run: true,
            backup: None,
        })
    }

    fn active_in_logs(&self, words: &[String], days: u32) -> Result<bool, PromoError> {
        let today = day_number(&today_local()).unwrap_or(0);
        let dir = self.root.join("memory");
        let Ok(entries) = fs::read_dir(&dir) else {
            return Ok(false);
        };
        for e in entries.flatten() {
            let name = e.file_name().to_string_lossy().to_string();
            let Some(stem) = name.strip_suffix(".md") else {
                continue;
            };
            let Some(d) = day_number(stem) else { continue };
            if today - d > days as i64 {
                continue;
            }
            let text = fs::read_to_string(e.path())
                .unwrap_or_default()
                .to_lowercase();
            if words.iter().all(|w| text.contains(w)) {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Apply every candidate that can be written: missing detail rows are added to the index and
    /// quiet fact rows are moved into their parts. Returns the report, with the backup directory
    /// when anything was written.
    ///
    /// The detail table is checked before a backup or any write, so a shape this command does not
    /// recognise fails without touching anything. Nothing is deleted; one pristine backup per
    /// touched file is kept, and every error path restores all of them.
    pub fn apply(&self, days: u32, dry_run: bool) -> Result<Report, PromoError> {
        let mut report = self.report(days)?;
        report.dry_run = dry_run;
        if dry_run {
            return Ok(report);
        }
        let body = self.read("MEMORY.md")?;
        let (body, promoted) = self.add_detail_rows(&body, &report.promote)?;
        if report.demote.is_empty() && promoted.is_empty() {
            return Ok(report);
        }
        let (applied, backup) = self.apply_rows(&body, &report.demote, promoted)?;
        report.applied = applied;
        report.backup = Some(backup.display().to_string());
        Ok(report)
    }

    /// Add the missing `| §slug | part |` rows, preserving every other byte. A heading that exists
    /// in another shape, appears twice, or has anything but the two-column table fails without a write.
    fn add_detail_rows(
        &self,
        body: &str,
        promote: &[PromoteCandidate],
    ) -> Result<(String, Vec<String>), PromoError> {
        if promote.is_empty() {
            return Ok((body.to_string(), Vec::new()));
        }
        let nl = if body.contains("\r\n") { "\r\n" } else { "\n" };
        let lines: Vec<&str> = body.split_inclusive('\n').collect();
        let mut wanted: Vec<(String, String)> = Vec::new();
        for candidate in promote {
            if !valid_detail_part(&candidate.part) {
                return Err(PromoError::Parse(format!(
                    "detail table part name is not a plain .md file: {}",
                    candidate.part
                )));
            }
            if !valid_detail_slug(&candidate.slug) {
                return Err(PromoError::Parse(format!(
                    "detail table slug is not canonical: §{}",
                    candidate.slug
                )));
            }
            let pointer = format!("docs/memory-details/{}", candidate.part);
            if !wanted
                .iter()
                .any(|(slug, file)| *slug == candidate.slug && *file == pointer)
            {
                wanted.push((candidate.slug.clone(), pointer));
            }
        }

        let mut heading: Option<usize> = None;
        for (i, raw) in lines.iter().enumerate() {
            if let Some((_, text)) = detail_heading(raw) {
                if text.starts_with("Detail sections") {
                    if detail_line_text(raw).trim() != DETAIL_HEADING {
                        return Err(PromoError::Parse(format!(
                            "detail table heading has an unexpected shape: {}",
                            detail_line_text(raw).trim()
                        )));
                    }
                    if heading.replace(i).is_some() {
                        return Err(PromoError::Parse(
                            "detail table heading appears more than once in MEMORY.md".to_string(),
                        ));
                    }
                }
            }
        }

        let applied_for = |rows: &[(String, String)]| {
            rows.iter()
                .map(|(slug, pointer)| format!("MEMORY.md: indexed §{slug} at {pointer}"))
                .collect::<Vec<String>>()
        };

        let Some(h) = heading else {
            if lines.iter().any(|raw| {
                detail_cells(raw)
                    .is_some_and(|cells| cells.first().is_some_and(|cell| cell.starts_with('§')))
            }) {
                return Err(PromoError::Parse(
                    "detail table rows exist without the expected heading".to_string(),
                ));
            }
            let table = detail_table_block(&wanted, nl);
            let mut out = String::from(body);
            if !out.is_empty() {
                if !out.ends_with('\n') {
                    out.push_str(nl);
                }
                if !out.ends_with(&format!("{nl}{nl}")) {
                    out.push_str(nl);
                }
            }
            out.push_str(DETAIL_HEADING);
            out.push_str(nl);
            out.push_str(nl);
            out.push_str(&table);
            return Ok((out, applied_for(&wanted)));
        };

        let section_end = lines
            .iter()
            .enumerate()
            .skip(h + 1)
            .find(|(_, raw)| detail_heading(raw).is_some_and(|(level, _)| level <= 2))
            .map(|(i, _)| i)
            .unwrap_or(lines.len());
        let first = (h + 1..section_end).find(|&i| !detail_line_text(lines[i]).trim().is_empty());

        let Some(start) = first else {
            let table = detail_table_block(&wanted, nl);
            let mut out = String::new();
            for raw in lines.iter().take(h + 1) {
                out.push_str(raw);
            }
            if !out.ends_with('\n') {
                out.push_str(nl);
            }
            out.push_str(nl);
            out.push_str(&table);
            for raw in lines.iter().skip(h + 1) {
                out.push_str(raw);
            }
            return Ok((out, applied_for(&wanted)));
        };

        if !detail_line_text(lines[start]).trim_start().starts_with('|') {
            return Err(PromoError::Parse(
                "detail table is missing under its heading".to_string(),
            ));
        }
        let header = detail_cells(lines[start])
            .ok_or_else(|| PromoError::Parse("detail table header is malformed".to_string()))?;
        if header != ["§", "File"] {
            return Err(PromoError::Parse(format!(
                "detail table header is not the two-column | § | File | shape: {}",
                detail_line_text(lines[start]).trim()
            )));
        }
        let sep = start + 1;
        if sep >= section_end {
            return Err(PromoError::Parse(
                "detail table has no separator row".to_string(),
            ));
        }
        let sep_cells = detail_cells(lines[sep])
            .ok_or_else(|| PromoError::Parse("detail table separator is malformed".to_string()))?;
        if sep_cells.len() != 2 || !separator_cell(sep_cells[0]) || !separator_cell(sep_cells[1]) {
            return Err(PromoError::Parse(
                "detail table separator is malformed".to_string(),
            ));
        }
        let mut existing: Vec<(String, String)> = Vec::new();
        let mut after = sep + 1;
        while after < section_end && detail_line_text(lines[after]).trim_start().starts_with('|') {
            let cells = detail_cells(lines[after])
                .ok_or_else(|| PromoError::Parse("detail table row is malformed".to_string()))?;
            if cells.len() != 2 {
                return Err(PromoError::Parse(format!(
                    "detail table row does not have two columns: {}",
                    detail_line_text(lines[after]).trim()
                )));
            }
            let slug = cells[0].strip_prefix('§').ok_or_else(|| {
                PromoError::Parse(format!(
                    "detail table row's first cell is not a §slug: {}",
                    cells[0]
                ))
            })?;
            if !valid_detail_slug(slug) {
                return Err(PromoError::Parse(format!(
                    "detail table slug is not canonical: §{slug}"
                )));
            }
            let pointer = cells[1].trim_matches('`').trim();
            if !valid_detail_pointer(pointer) {
                return Err(PromoError::Parse(format!(
                    "detail table row's file is not a plain .md pointer: {pointer}"
                )));
            }
            existing.push((slug.to_string(), pointer.to_string()));
            after += 1;
        }
        for (i, raw) in lines.iter().enumerate().take(section_end).skip(h + 1) {
            if (i < start || i >= after) && detail_line_text(raw).trim_start().starts_with('|') {
                return Err(PromoError::Parse(
                    "detail section has more than one table".to_string(),
                ));
            }
        }

        let additions: Vec<(String, String)> = wanted
            .into_iter()
            .filter(|(slug, pointer)| {
                !existing
                    .iter()
                    .any(|(have_slug, have_pointer)| have_slug == slug && have_pointer == pointer)
            })
            .collect();
        if additions.is_empty() {
            return Ok((body.to_string(), Vec::new()));
        }

        let mut out = String::new();
        for (i, raw) in lines.iter().enumerate() {
            out.push_str(raw);
            if i + 1 == after {
                if !out.ends_with('\n') {
                    out.push_str(nl);
                }
                for (slug, pointer) in &additions {
                    out.push_str(&format!("| §{slug} | `{pointer}` |"));
                    out.push_str(nl);
                }
            }
        }
        Ok((out, applied_for(&additions)))
    }

    /// Add the prepared detail rows and move each demoted row into its part, removing each row's
    /// own line from the index. Every file is backed up once, before its first change, and
    /// **restored on every error path** — a drift that stops the loop must not leave half a move
    /// behind (v0.4.9).
    fn apply_rows(
        &self,
        initial_body: &str,
        demote: &[Row],
        promoted: Vec<String>,
    ) -> Result<(Vec<String>, PathBuf), PromoError> {
        // One save's worth of backups is useful; an unbounded pile is clutter (v0.4.9).
        crate::util::prune_backups(&self.root.join("memory/logs"), &["promotion-apply-"], 5);
        let stamp = format!(
            "promotion-apply-{}-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0),
            std::process::id()
        );
        let backup = self.root.join("memory/logs").join(&stamp);
        fs::create_dir_all(&backup)?;
        let memory_before = fs::read_to_string(self.root.join("MEMORY.md"))?;
        let mut body = initial_body.to_string();
        let today = today_local();
        let mut applied: Vec<String> = Vec::new();
        // rel -> (bytes read before staging, fully staged text). Nothing is written while parsing.
        let mut parts: std::collections::BTreeMap<String, (String, String)> =
            std::collections::BTreeMap::new();
        let staged = (|| -> Result<(), PromoError> {
            for row in demote {
                let part_rel = row.pointer.clone();
                let part_path = self.root.join(&part_rel);
                if !parts.contains_key(&part_rel) {
                    if !part_path.exists() {
                        continue;
                    }
                    let text = fs::read_to_string(&part_path)?;
                    parts.insert(part_rel.clone(), (text.clone(), text));
                }
                let part = &mut parts.get_mut(&part_rel).unwrap().1;
                if !part.contains(DEMOTED_HEADING) {
                    if !part.ends_with('\n') {
                        part.push('\n');
                    }
                    part.push_str(&format!("\n{DEMOTED_HEADING}\n\n{DEMOTED_PARAGRAPH}\n"));
                }
                let old_line = format!("- **{}** ({}) — `{}`", row.text, row.date, row.pointer);
                let moved = format!(
                    "- **{}** — demoted {today} from `MEMORY.md` (row dated {}); the fact lives here.",
                    row.text, row.date
                );
                part.push_str(&moved);
                part.push('\n');
                // Remove the row's own line, and nothing else.
                let mut out: Vec<&str> = Vec::new();
                let mut removed = false;
                for l in body.lines() {
                    if !removed && l == old_line {
                        removed = true;
                        continue;
                    }
                    out.push(l);
                }
                if !removed {
                    return Err(PromoError::Parse(format!(
                        "the row to move is not an exact line in MEMORY.md: {old_line}"
                    )));
                }
                body = out.join("\n");
                body.push('\n');
                applied.push(format!("{part_rel}: {moved}"));
            }
            Ok(())
        })();
        let mut backed: std::collections::HashSet<String> = std::collections::HashSet::new();
        backed.insert("MEMORY.md".to_string());
        backed.extend(parts.keys().cloned());
        let rels: Vec<String> = backed.into_iter().collect();
        let fail = |root: &std::path::Path, rels: &[String], status: &str, e: PromoError| {
            let _ = crate::audit::record(root, "promote-apply", status, rels);
            Err(e)
        };
        if let Err(e) = staged {
            return fail(&self.root, &rels, "rolled-back", e);
        }
        let prepared = (|| -> Result<(), PromoError> {
            fs::copy(self.root.join("MEMORY.md"), backup.join("MEMORY.md"))?;
            for rel in parts.keys() {
                let dst = backup.join(rel);
                if let Some(dir) = dst.parent() {
                    fs::create_dir_all(dir)?;
                }
                fs::copy(self.root.join(rel), dst)?;
            }
            Ok(())
        })();
        if let Err(e) = prepared {
            return fail(&self.root, &rels, "rolled-back", e);
        }
        let mut changes = Vec::new();
        for (rel, (before, after)) in &parts {
            changes.push(crate::txn::Change {
                path: self.root.join(rel),
                before: Some(before.as_bytes().to_vec()),
                after: Some(after.as_bytes().to_vec()),
            });
        }
        changes.push(crate::txn::Change {
            path: self.root.join("MEMORY.md"),
            before: Some(memory_before.into_bytes()),
            after: Some(body.into_bytes()),
        });
        let gate = || {
            crate::repo::Repo::new(&self.root)
                .check_workspace()
                .map_err(|e| e.to_string())
        };
        if let Err(e) = crate::txn::apply_at(&self.root, changes, gate) {
            return fail(
                &self.root,
                &rels,
                e.rollback_status(),
                PromoError::Repo(crate::repo::RepoError::Invalid(
                    e.operation_failure("checked write"),
                )),
            );
        }
        applied.extend(promoted);
        Ok((applied, backup))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn passing_checker(dir: &std::path::Path) {
        let scripts = dir.join("scripts");
        fs::create_dir_all(&scripts).unwrap();
        let path = scripts.join("check-memory-index.sh");
        fs::write(&path, "#!/usr/bin/env bash\nexit 0\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        }
    }

    fn fixture(tag: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("optimisemd-promo-{}-{tag}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("docs/memory-details")).unwrap();
        fs::create_dir_all(dir.join("memory")).unwrap();
        fs::write(
            dir.join("docs/memory-details/01.md"),
            "# Memory details — 01\n\n### §test-subject — a longer note\n\nLong form.\n",
        )
        .unwrap();
        fs::write(
            dir.join("memory/2026-11-13.md"),
            "# 2026-11-13\n\n- today's line\n",
        )
        .unwrap();
        fs::write(dir.join("MEMORY.md"), "# MEMORY.md\n\n## Read these first\n- **A protected row.** (2020-01-01) — `docs/memory-details/01.md`\n\n## Subject facts\n- **A quiet row.** (2020-01-01) — `docs/memory-details/01.md`\n- **A fresh row.** (2026-11-13) — `docs/memory-details/01.md`\n- **A runbook row.** (2020-01-01) — `docs/runbooks/memory.md`\n").unwrap();
        passing_checker(&dir);
        dir
    }

    fn activate_subject(dir: &std::path::Path) {
        let day = today_local();
        fs::write(
            dir.join(format!("memory/{day}.md")),
            format!("# {day}\n\n- test subject work today\n"),
        )
        .unwrap();
    }

    #[test]
    fn a_failed_apply_restores_the_parts_it_had_written() {
        let dir = fixture("applyfail");
        let before = fs::read_to_string(dir.join("docs/memory-details/01.md")).unwrap();
        // The second row is not an exact line in the index: the loop stops after the first write.
        let rows = vec![
            Row {
                section: "Subject facts".into(),
                text: "A quiet row.".into(),
                date: "2020-01-01".into(),
                pointer: "docs/memory-details/01.md".into(),
            },
            Row {
                section: "Subject facts".into(),
                text: "A row that is not a line".into(),
                date: "2020-01-01".into(),
                pointer: "docs/memory-details/01.md".into(),
            },
        ];
        let body = fs::read_to_string(dir.join("MEMORY.md")).unwrap();
        let out = Promoter::new(&dir).apply_rows(&body, &rows, Vec::new());
        assert!(out.is_err(), "a drifted row must fail the apply");
        // Nothing half-moved: the part is exactly as it was, and the rollback is audited.
        assert_eq!(
            fs::read_to_string(dir.join("docs/memory-details/01.md")).unwrap(),
            before,
            "the part must be restored, not left with a stray demoted line"
        );
        let log = fs::read_to_string(dir.join("memory/logs/repo-writes.log")).unwrap_or_default();
        assert!(
            log.contains("promote-apply rolled-back"),
            "the rollback must be audited: {log}"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_failed_checker_restores_every_promotion_target_and_leaves_no_pending_write() {
        let dir = fixture("apply-checker-fails");
        let rows = vec![Row {
            section: "Subject facts".into(),
            text: "A quiet row.".into(),
            date: "2020-01-01".into(),
            pointer: "docs/memory-details/01.md".into(),
        }];
        let body = fs::read_to_string(dir.join("MEMORY.md")).unwrap();
        let part = fs::read_to_string(dir.join("docs/memory-details/01.md")).unwrap();
        let checker = dir.join("scripts/check-memory-index.sh");
        fs::write(&checker, "#!/usr/bin/env bash\nexit 1\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&checker, fs::Permissions::from_mode(0o755)).unwrap();
        }
        let out = Promoter::new(&dir).apply_rows(&body, &rows, Vec::new());
        assert!(out.is_err(), "the failed check must refuse the promotion");
        assert_eq!(fs::read_to_string(dir.join("MEMORY.md")).unwrap(), body);
        assert_eq!(
            fs::read_to_string(dir.join("docs/memory-details/01.md")).unwrap(),
            part
        );
        assert!(!dir
            .join("memory/logs/.optimisemd-pending-txn.json")
            .exists());
        let log = fs::read_to_string(dir.join("memory/logs/repo-writes.log")).unwrap_or_default();
        assert!(log.contains("promote-apply rolled-back"), "{log}");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn pruning_keeps_the_newest_five_backups() {
        let dir = std::env::temp_dir().join(format!("optimisemd-prune-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        for i in 0..7u64 {
            let d = dir.join(format!("promotion-apply-{i}"));
            fs::create_dir_all(&d).unwrap();
            // Explicit mtimes: the ordering must not depend on how fast the loop runs.
            let f = fs::File::create(d.join("MEMORY.md")).unwrap();
            let when = std::time::SystemTime::now() - std::time::Duration::from_secs(100 - i * 10);
            f.set_modified(when).unwrap();
            drop(f);
        }
        let removed = crate::util::prune_backups(&dir, &["promotion-apply-"], 5);
        assert_eq!(removed, 2, "two oldest of seven must go");
        let left: Vec<String> = fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().to_string())
            .collect();
        assert!(
            left.contains(&"promotion-apply-6".to_string()),
            "newest kept"
        );
        assert!(
            !left.contains(&"promotion-apply-0".to_string()),
            "oldest pruned"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_detail_table_row_suppresses_the_promote_candidate() {
        let dir = fixture("promote-table");
        // The section's words are active in the window, so without a pointer it is a candidate.
        fs::write(
            dir.join("memory/2026-11-13.md"),
            "# 2026-11-13\n\n- test subject work today\n",
        )
        .unwrap();
        let r = Promoter::new(&dir).report(180).unwrap();
        assert_eq!(r.promote.len(), 1, "no row: {:?}", r.promote);
        assert_eq!(r.promote[0].slug, "test-subject");

        // The detail table is part of the index: its row is the pointer, so the candidate disappears.
        let mut body = fs::read_to_string(dir.join("MEMORY.md")).unwrap();
        body.push_str(
            "\n## Detail sections — the long entries\n\n| § | File |\n|---|---|\n| §test-subject | `docs/memory-details/01.md` |\n",
        );
        fs::write(dir.join("MEMORY.md"), body).unwrap();
        let r = Promoter::new(&dir).report(180).unwrap();
        assert!(
            r.promote.is_empty(),
            "table row is a pointer: {:?}",
            r.promote
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn only_the_quiet_detail_row_is_a_demote_candidate() {
        let dir = fixture("report");
        let r = Promoter::new(&dir).report(180).unwrap();
        assert_eq!(r.rows, 4);
        assert_eq!(r.demote.len(), 1);
        assert_eq!(r.demote[0].text, "A quiet row.");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn apply_moves_the_row_into_the_part_and_keeps_a_backup() {
        let dir = fixture("apply");
        let r = Promoter::new(&dir).apply(180, false).unwrap();
        assert_eq!(r.applied.len(), 1);
        let index = fs::read_to_string(dir.join("MEMORY.md")).unwrap();
        assert!(!index.contains("A quiet row."));
        assert!(index.contains("A protected row."));
        assert!(index.contains("A fresh row."));
        let part = fs::read_to_string(dir.join("docs/memory-details/01.md")).unwrap();
        assert!(part.contains(DEMOTED_HEADING));
        assert!(part.contains("demoted"));
        assert!(part.contains("A quiet row."));
        let backup = PathBuf::from(r.backup.unwrap());
        assert!(backup.join("MEMORY.md").exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn dry_run_writes_nothing() {
        let dir = fixture("dry");
        let before = fs::read_to_string(dir.join("MEMORY.md")).unwrap();
        let r = Promoter::new(&dir).apply(180, true).unwrap();
        assert!(r.dry_run);
        assert_eq!(fs::read_to_string(dir.join("MEMORY.md")).unwrap(), before);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn day_numbers_round_trip() {
        assert_eq!(day_number("1970-01-01"), Some(0));
        assert_eq!(
            day_number("1970-01-02").unwrap() - day_number("1970-01-01").unwrap(),
            1
        );
        assert_eq!(
            day_number("2024-03-01").unwrap() - day_number("2024-02-28").unwrap(),
            2
        ); // leap day
        assert_eq!(
            day_number("2023-03-01").unwrap() - day_number("2023-02-28").unwrap(),
            1
        );
        assert_eq!(day_number("2026-13-01"), None);
        assert_eq!(day_number("2026-02-31"), None);
        assert_eq!(day_number("2025-02-29"), None);
        assert!(day_number(&today_local()).is_some());
    }

    fn fixture_two(tag: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("optimisemd-promo-{}-{tag}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("docs/memory-details")).unwrap();
        fs::create_dir_all(dir.join("memory")).unwrap();
        fs::write(
            dir.join("docs/memory-details/01.md"),
            "# Memory details — 01\n\n### §test-subject — a longer note\n\nLong form.\n",
        )
        .unwrap();
        fs::write(
            dir.join("memory/2026-11-13.md"),
            "# 2026-11-13\n\n- today's line\n",
        )
        .unwrap();
        fs::write(
            dir.join("MEMORY.md"),
            "# MEMORY.md\n\n## Subject facts\n\
             - **A quiet row.** (2020-01-01) — `docs/memory-details/01.md`\n\
             - **A second quiet row that quotes A quiet row. inside.** (2020-01-01) — `docs/memory-details/01.md`\n\
             - **A fresh row.** (2026-11-13) — `docs/memory-details/01.md`\n\n\
             ## Notes\n\
             A quotation of the row above: - **A quiet row.** (2020-01-01) — `docs/memory-details/01.md`\n\n\
             \nA deliberate blank block ends here.\n",
        )
        .unwrap();
        passing_checker(&dir);
        dir
    }

    #[test]
    fn apply_backs_up_each_file_once_before_its_first_change() {
        let dir = fixture_two("backup");
        let pristine = fs::read_to_string(dir.join("docs/memory-details/01.md")).unwrap();
        let r = Promoter::new(&dir).apply(180, false).unwrap();
        let backup = PathBuf::from(r.backup.unwrap());
        // Both rows land in the same part; the backup must hold the part as it was BEFORE any move.
        let saved = fs::read_to_string(backup.join("docs/memory-details/01.md")).unwrap();
        assert_eq!(saved, pristine);
        let part = fs::read_to_string(dir.join("docs/memory-details/01.md")).unwrap();
        assert_eq!(part.matches("demoted").count(), 2);
        // The backup restores by relative path: the part lives where it lived.
        assert!(backup.join("MEMORY.md").exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn apply_removes_only_the_moved_row_lines() {
        let dir = fixture_two("lines");
        Promoter::new(&dir).apply(180, false).unwrap();
        let index = fs::read_to_string(dir.join("MEMORY.md")).unwrap();
        assert!(index.contains("A fresh row."), "{index}");
        assert!(
            !index.contains(
                "- **A quiet row.** (2020-01-01) — `docs/memory-details/01.md`\n- **A second"
            ),
            "{index}"
        );
        // The quotation in Notes is prose: it survives the move untouched.
        assert!(
            index.contains("A quotation of the row above: - **A quiet row.** (2020-01-01) — `docs/memory-details/01.md`"),
            "{index}"
        );
        // The deliberate blank block is not this command's business.
        assert!(
            index.contains("A fresh row.") && index.contains("\n\n\nA deliberate"),
            "{index}"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn apply_promotes_an_active_detail_section_into_the_detail_table() {
        let dir = fixture("promote-apply");
        activate_subject(&dir);
        let before = fs::read_to_string(dir.join("MEMORY.md")).unwrap();
        let report = Promoter::new(&dir).apply(100_000, false).unwrap();
        assert!(report.demote.is_empty(), "{:?}", report.demote);
        assert_eq!(report.promote.len(), 1);
        assert_eq!(report.applied.len(), 1, "{:?}", report.applied);
        assert!(
            report.applied[0].contains("§test-subject"),
            "{:?}",
            report.applied
        );
        let after = fs::read_to_string(dir.join("MEMORY.md")).unwrap();
        assert!(
            after.contains("## Detail sections — the long entries"),
            "{after}"
        );
        assert!(
            after.contains("| §test-subject | `docs/memory-details/01.md` |"),
            "{after}"
        );
        assert_eq!(after.matches("| §test-subject |").count(), 1);
        let backup = PathBuf::from(report.backup.expect("a promotion writes a backup"));
        assert_eq!(
            fs::read_to_string(backup.join("MEMORY.md")).unwrap(),
            before
        );
        let next = Promoter::new(&dir).report(100_000).unwrap();
        assert!(next.promote.is_empty(), "{:?}", next.promote);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn promote_dry_run_leaves_the_index_untouched() {
        let dir = fixture("promote-dry");
        activate_subject(&dir);
        let before = fs::read_to_string(dir.join("MEMORY.md")).unwrap();
        let report = Promoter::new(&dir).apply(100_000, true).unwrap();
        assert_eq!(report.promote.len(), 1);
        assert!(report.applied.is_empty(), "{:?}", report.applied);
        assert!(report.backup.is_none());
        assert_eq!(fs::read_to_string(dir.join("MEMORY.md")).unwrap(), before);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn second_apply_does_not_duplicate_the_promoted_detail_row() {
        let dir = fixture("promote-idempotent");
        activate_subject(&dir);
        let first = Promoter::new(&dir).apply(100_000, false).unwrap();
        assert_eq!(first.applied.len(), 1, "{:?}", first.applied);
        let second = Promoter::new(&dir).apply(100_000, false).unwrap();
        assert!(second.promote.is_empty(), "{:?}", second.promote);
        assert!(second.applied.is_empty(), "{:?}", second.applied);
        assert!(second.backup.is_none());
        let after = fs::read_to_string(dir.join("MEMORY.md")).unwrap();
        assert_eq!(after.matches("| §test-subject |").count(), 1);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn apply_promotes_into_an_existing_detail_table_without_reordering_it() {
        let dir = fixture("promote-existing-table");
        fs::write(
            dir.join("docs/memory-details/02.md"),
            "# Memory details — 02\n\n### §other-subject — a longer note\n\nLong form.\n",
        )
        .unwrap();
        let path = dir.join("MEMORY.md");
        let mut body = fs::read_to_string(&path).unwrap();
        body.push_str("\n## Detail sections — the long entries\n\n| § | File |\n|---|---|\n| §other-subject | `docs/memory-details/02.md` |\n");
        fs::write(&path, body).unwrap();
        activate_subject(&dir);
        let report = Promoter::new(&dir).apply(100_000, false).unwrap();
        assert_eq!(report.promote.len(), 1);
        assert_eq!(report.applied.len(), 1, "{:?}", report.applied);
        let after = fs::read_to_string(&path).unwrap();
        let other = after
            .find("| §other-subject | `docs/memory-details/02.md` |")
            .unwrap_or_else(|| panic!("{after}"));
        let promoted = after
            .find("| §test-subject | `docs/memory-details/01.md` |")
            .unwrap_or_else(|| panic!("{after}"));
        assert!(other < promoted, "{after}");
        assert_eq!(after.matches("| §other-subject |").count(), 1);
        assert_eq!(after.matches("| §test-subject |").count(), 1);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn duplicate_detail_headings_still_add_one_index_row() {
        let dir = fixture("promote-duplicate");
        let part = dir.join("docs/memory-details/01.md");
        let mut text = fs::read_to_string(&part).unwrap();
        text.push_str("\n### §test-subject — a second note\n\nAnother long form.\n");
        fs::write(&part, text).unwrap();
        activate_subject(&dir);
        let report = Promoter::new(&dir).report(100_000).unwrap();
        assert_eq!(report.promote.len(), 1, "{:?}", report.promote);
        let applied = Promoter::new(&dir).apply(100_000, false).unwrap();
        assert_eq!(applied.applied.len(), 1, "{:?}", applied.applied);
        let after = fs::read_to_string(dir.join("MEMORY.md")).unwrap();
        assert_eq!(after.matches("| §test-subject |").count(), 1);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn apply_refuses_a_malformed_detail_table_and_writes_nothing() {
        let dir = fixture("promote-malformed");
        let path = dir.join("MEMORY.md");
        let mut body = fs::read_to_string(&path).unwrap();
        body.push_str(
            "\n## Detail sections — the long entries\n\n| § | File | Note |\n|---|---|---|\n",
        );
        fs::write(&path, body.clone()).unwrap();
        activate_subject(&dir);
        let part_before = fs::read_to_string(dir.join("docs/memory-details/01.md")).unwrap();
        let err = Promoter::new(&dir).apply(100_000, false).unwrap_err();
        assert!(err.to_string().contains("detail table"), "{err}");
        assert_eq!(fs::read_to_string(&path).unwrap(), body);
        assert_eq!(
            fs::read_to_string(dir.join("docs/memory-details/01.md")).unwrap(),
            part_before
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn apply_refuses_a_repeated_detail_heading_and_writes_nothing() {
        let dir = fixture("promote-duplicate-heading");
        let path = dir.join("MEMORY.md");
        let mut body = fs::read_to_string(&path).unwrap();
        body.push_str(
            "\n## Detail sections — the long entries\n\n| § | File |\n|---|---|\n\n## Detail sections — the long entries\n\n| § | File |\n|---|---|\n",
        );
        fs::write(&path, &body).unwrap();
        activate_subject(&dir);
        let err = Promoter::new(&dir).apply(100_000, false).unwrap_err();
        assert!(err.to_string().contains("more than once"), "{err}");
        assert_eq!(fs::read_to_string(&path).unwrap(), body);
        assert!(
            !dir.join("memory/logs").exists(),
            "a refused table must not leave a backup"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn apply_refuses_a_detail_heading_in_another_shape_and_writes_nothing() {
        let dir = fixture("promote-wrong-heading");
        let path = dir.join("MEMORY.md");
        let mut body = fs::read_to_string(&path).unwrap();
        body.push_str("\n### Detail sections — the long entries\n\n| § | File |\n|---|---|\n");
        fs::write(&path, &body).unwrap();
        activate_subject(&dir);
        let err = Promoter::new(&dir).apply(100_000, false).unwrap_err();
        assert!(err.to_string().contains("unexpected shape"), "{err}");
        assert_eq!(fs::read_to_string(&path).unwrap(), body);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn apply_refuses_a_malformed_detail_table_without_its_heading_and_writes_nothing() {
        let dir = fixture("promote-headless-table");
        let path = dir.join("MEMORY.md");
        let mut body = fs::read_to_string(&path).unwrap();
        body.push_str(
            "\n| § | File | Note |\n|---|---|---|\n| §other | `docs/memory-details/02.md` | x |\n",
        );
        fs::write(&path, &body).unwrap();
        activate_subject(&dir);
        let err = Promoter::new(&dir).apply(100_000, false).unwrap_err();
        assert!(
            err.to_string().contains("without the expected heading"),
            "{err}"
        );
        assert_eq!(fs::read_to_string(&path).unwrap(), body);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn apply_backs_up_memory_once_when_demoting_and_promoting() {
        let dir = fixture("promote-mixed");
        let today = chrono::Local::now().date_naive();
        let old = (today - chrono::Duration::days(300)).format("%Y-%m-%d");
        let fresh = today.format("%Y-%m-%d");
        let before = format!(
            "# MEMORY.md\n\n## Read these first\n- **A protected row.** (2020-01-01) — `docs/memory-details/01.md`\n\n## Subject facts\n- **A quiet row.** ({old}) — `docs/memory-details/01.md`\n- **A fresh row.** ({fresh}) — `docs/memory-details/01.md`\n- **A runbook row.** (2020-01-01) — `docs/runbooks/memory.md`\n"
        );
        fs::write(dir.join("MEMORY.md"), &before).unwrap();
        activate_subject(&dir);
        let report = Promoter::new(&dir).apply(180, false).unwrap();
        assert_eq!(report.demote.len(), 1, "{:?}", report.demote);
        assert_eq!(report.promote.len(), 1);
        assert_eq!(report.applied.len(), 2, "{:?}", report.applied);
        let after = fs::read_to_string(dir.join("MEMORY.md")).unwrap();
        assert!(!after.contains("- **A quiet row.**"), "{after}");
        assert!(
            after.contains("| §test-subject | `docs/memory-details/01.md` |"),
            "{after}"
        );
        let backup = PathBuf::from(report.backup.expect("the apply writes a backup"));
        assert_eq!(
            fs::read_to_string(backup.join("MEMORY.md")).unwrap(),
            before
        );
        let _ = fs::remove_dir_all(&dir);
    }
}
