//! A small compare-checked write set shared by guarded memory saves and guarded revisions.
//! Nothing is sent to disk until every expected "before" value still matches. A failed write or
//! gate restores only files that still contain this transaction's bytes; it never overwrites a
//! concurrent editor's work.

use std::collections::hash_map::DefaultHasher;
use std::fmt;
use std::fs;
use std::fs::OpenOptions;
use std::hash::{Hash, Hasher};
use std::io;
use std::path::{Component, Path, PathBuf};

const JOURNAL: &str = "memory/logs/.optimisemd-pending-txn.json";

#[derive(serde::Serialize, serde::Deserialize)]
struct Journal {
    version: u8,
    committed: bool,
    changes: Vec<JournalChange>,
}

#[derive(serde::Serialize, serde::Deserialize)]
struct JournalChange {
    rel: String,
    before: Option<Vec<u8>>,
    after: Option<Vec<u8>>,
}

#[derive(Debug)]
pub struct Change {
    pub path: PathBuf,
    pub before: Option<Vec<u8>>,
    pub after: Option<Vec<u8>>,
}

impl Change {
    pub fn put(root: &Path, rel: &str, after: Vec<u8>) -> io::Result<Self> {
        let path = root.join(rel);
        let before = match fs::read(&path) {
            Ok(b) => Some(b),
            Err(e) if e.kind() == io::ErrorKind::NotFound => None,
            Err(e) => return Err(e),
        };
        Ok(Self {
            path,
            before,
            after: Some(after),
        })
    }
}

#[derive(Debug)]
pub enum Error {
    Conflict(String),
    Io(io::Error),
    Gate(String),
    Rollback(String),
}
impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Conflict(s) => write!(f, "write refused: {s}"),
            Self::Io(e) => write!(f, "write failed: {e}"),
            Self::Gate(s) => write!(f, "{s}"),
            Self::Rollback(s) => write!(f, "rollback incomplete: {s}"),
        }
    }
}
impl Error {
    /// Audit outcomes distinguish a completed rollback from a file that was left in place.
    pub fn rollback_status(&self) -> &'static str {
        if matches!(self, Self::Rollback(_)) {
            "rollback-incomplete"
        } else {
            "rolled-back"
        }
    }

    /// Report the outcome without claiming a completed rollback when files may still remain.
    pub fn operation_failure(&self, operation: &str) -> String {
        if matches!(self, Self::Rollback(_)) {
            format!("{operation} failed: {self}")
        } else {
            format!("{operation} rolled back: {self}")
        }
    }
}
impl std::error::Error for Error {}
impl From<io::Error> for Error {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}

fn restore(change: &Change) -> Result<(), String> {
    let current = match fs::read(&change.path) {
        Ok(bytes) => Some(bytes),
        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
        Err(e) => {
            return Err(format!(
                "cannot verify {} during rollback: {e}",
                change.path.display()
            ))
        }
    };
    if current != change.after {
        return Err(format!(
            "{} changed after it was written",
            change.path.display()
        ));
    }
    match &change.before {
        Some(bytes) => {
            crate::util::write_atomic_bytes(&change.path, bytes).map_err(|e| e.to_string())
        }
        None => match fs::remove_file(&change.path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e.to_string()),
        },
    }
}

fn rollback(applied: &[Change], cause: Error) -> Error {
    let mut conflicts = Vec::new();
    for change in applied.iter().rev() {
        if let Err(e) = restore(change) {
            conflicts.push(e);
        }
    }
    if conflicts.is_empty() {
        cause
    } else {
        Error::Rollback(format!("{cause}; {}", conflicts.join("; ")))
    }
}

/// Apply a set of file replacements and creations as one gated unit.
pub fn apply<F>(changes: Vec<Change>, gate: F) -> Result<(), Error>
where
    F: FnOnce() -> Result<(), String>,
{
    let mut root = changes
        .first()
        .and_then(|c| c.path.parent())
        .unwrap_or(Path::new("."))
        .to_path_buf();
    while !changes.iter().all(|c| c.path.starts_with(&root)) {
        if !root.pop() {
            return Err(Error::Conflict("write paths have no common root".into()));
        }
    }
    apply_at(&root, changes, gate)
}

fn journal_path(root: &Path) -> PathBuf {
    root.join(JOURNAL)
}

fn write_journal(root: &Path, journal: &Journal) -> Result<(), Error> {
    let text = serde_json::to_string(journal).map_err(|e| Error::Io(io::Error::other(e)))?;
    crate::util::write_atomic(&journal_path(root), &text).map_err(Error::Io)
}

fn clear_journal(root: &Path) -> Result<(), Error> {
    match fs::remove_file(journal_path(root)) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(Error::Io(e)),
    }
}

fn relative(root: &Path, path: &Path) -> Result<String, Error> {
    let rel = path
        .strip_prefix(root)
        .map_err(|_| Error::Conflict(format!("{} is outside the write root", path.display())))?;
    if rel.components().any(|c| !matches!(c, Component::Normal(_))) || rel.as_os_str().is_empty() {
        return Err(Error::Conflict(format!(
            "unsafe write path: {}",
            path.display()
        )));
    }
    Ok(rel.to_string_lossy().replace('\\', "/"))
}

/// Finish any interrupted transaction before preparing another write. Files changed again since
/// the interrupted write are reported and left alone; nothing is overwritten.
pub fn recover(root: &Path) -> Result<(), Error> {
    let path = journal_path(root);
    let raw = match fs::read(&path) {
        Ok(b) => b,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(Error::Io(e)),
    };
    let journal: Journal = serde_json::from_slice(&raw)
        .map_err(|_| Error::Rollback("recovery record is unreadable; refusing to write".into()))?;
    if journal.version != 1 {
        return Err(Error::Rollback(
            "recovery record has an unknown version".into(),
        ));
    }
    if journal.committed {
        return clear_journal(root);
    }
    let mut checked = Vec::new();
    for c in &journal.changes {
        let rel = Path::new(&c.rel);
        if rel.components().next().is_none()
            || rel.components().any(|x| !matches!(x, Component::Normal(_)))
        {
            return Err(Error::Rollback(
                "recovery record contains an unsafe path".into(),
            ));
        }
        let p = root.join(rel);
        if let Err(reason) = contained_write_path(root, &p) {
            return Err(Error::Rollback(format!(
                "recovery record points outside the workspace: {reason}"
            )));
        }
        checked.push((p, c.before.clone(), c.after.clone()));
    }
    // Check every file before touching any of them. Restore then compares again immediately
    // before replacement: a file another writer changed in between must be preserved and keeps
    // the record. Files already restored by a partially completed recovery need no work.
    let mut actions = Vec::new();
    for (p, before, after) in checked {
        let now = match fs::read(&p) {
            Ok(b) => Some(b),
            Err(e) if e.kind() == io::ErrorKind::NotFound => None,
            Err(e) => return Err(Error::Io(e)),
        };
        if now == before {
            continue;
        }
        if now != after {
            return Err(Error::Rollback(format!("interrupted write recovery conflict at {}; file changed again and was left untouched", p.display())));
        }
        actions.push(Change {
            path: p,
            before,
            after,
        });
    }
    for change in &actions {
        restore(change).map_err(|e| {
            Error::Rollback(format!(
                "interrupted write recovery conflict at {}: {e}; file changed again and was left untouched",
                change.path.display()
            ))
        })?;
    }
    clear_journal(root)
}

/// Serialize checked writers in separate processes. The operating system releases this exclusive
/// file lock when the process exits, including an abrupt exit; the empty lock file may remain.
fn acquire_write_lock(root: &Path) -> Result<fs::File, Error> {
    let canonical = fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    let mut hasher = DefaultHasher::new();
    canonical.hash(&mut hasher);
    let dir = std::env::temp_dir().join("optimisemd-write-locks");
    fs::create_dir_all(&dir)?;
    let path = dir.join(format!("{:016x}.lock", hasher.finish()));
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)?;
    file.lock()?;
    Ok(file)
}

/// Roll back a failed operation and discard the pending record only after rollback succeeded.
/// With a conflict the record stays so the untouched file and the incomplete rollback remain
/// visible to the next operation rather than being silently forgotten.
fn rollback_and_clear(root: &Path, applied: &[Change], cause: Error) -> Error {
    let err = rollback(applied, cause);
    if !matches!(err, Error::Rollback(_)) {
        let _ = clear_journal(root);
    }
    err
}

/// A journal path must stay under the workspace even when a parent was replaced by a symlink.
/// The target itself may be absent; its existing parent must resolve inside the workspace.
fn contained_write_path(root: &Path, path: &Path) -> Result<(), Error> {
    relative(root, path)?;
    let root = fs::canonicalize(root).map_err(Error::Io)?;
    let mut parent = path
        .parent()
        .ok_or_else(|| Error::Conflict("write path has no parent".into()))?;
    // New log directories do not exist yet. Resolve the nearest existing ancestor instead;
    // this still catches every existing symlinked component before the writer creates children.
    loop {
        match fs::canonicalize(parent) {
            Ok(resolved) => {
                if resolved.starts_with(&root) {
                    break;
                }
                return Err(Error::Conflict(format!(
                    "{} leaves the workspace; refusing to write it",
                    path.display()
                )));
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                parent = parent.parent().ok_or(Error::Io(e))?
            }
            Err(e) => return Err(Error::Io(e)),
        }
    }
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_symlink() => Err(Error::Conflict(format!(
            "{} is a symbolic link; refusing to write through it",
            path.display()
        ))),
        Ok(meta) if !meta.is_file() => Err(Error::Conflict(format!(
            "{} is not a regular file",
            path.display()
        ))),
        Ok(_) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(Error::Io(e)),
    }
}

/// Apply within an explicit workspace root so an interrupted write can be found on the next run.
pub fn apply_at<F>(root: &Path, changes: Vec<Change>, gate: F) -> Result<(), Error>
where
    F: FnOnce() -> Result<(), String>,
{
    let _lock = acquire_write_lock(root)?;
    recover(root)?;
    for (i, c) in changes.iter().enumerate() {
        if changes[..i].iter().any(|p| p.path == c.path) {
            return Err(Error::Conflict(format!(
                "path appears twice: {}",
                c.path.display()
            )));
        }
        if c.after.is_none() {
            return Err(Error::Gate(format!(
                "deletions are not supported: {}",
                c.path.display()
            )));
        }
        if let Err(reason) = contained_write_path(root, &c.path) {
            return Err(match reason {
                Error::Io(e) => Error::Io(e),
                other => Error::Conflict(other.to_string()),
            });
        }
        let now = match fs::read(&c.path) {
            Ok(bytes) => Some(bytes),
            Err(e) if e.kind() == io::ErrorKind::NotFound => None,
            Err(e) => return Err(Error::Io(e)),
        };
        if now != c.before {
            return Err(Error::Conflict(format!(
                "{} changed while preparing the write",
                c.path.display()
            )));
        }
    }
    let entries = changes
        .iter()
        .map(|c| {
            Ok(JournalChange {
                rel: relative(root, &c.path)?,
                before: c.before.clone(),
                after: c.after.clone(),
            })
        })
        .collect::<Result<Vec<_>, Error>>()?;
    write_journal(
        root,
        &Journal {
            version: 1,
            committed: false,
            changes: entries,
        },
    )?;
    let mut applied = Vec::new();
    for change in &changes {
        let Some(bytes) = &change.after else {
            unreachable!("deletions refused before writing")
        };
        if let Err(e) = crate::util::write_atomic_bytes(&change.path, bytes) {
            return Err(rollback_and_clear(root, &applied, Error::Io(e)));
        }
        applied.push(Change {
            path: change.path.clone(),
            before: change.before.clone(),
            after: change.after.clone(),
        });
    }
    match gate() {
        Ok(()) => {
            let committed = Journal {
                version: 1,
                committed: true,
                changes: Vec::new(),
            };
            if let Err(e) = write_journal(root, &committed) {
                return Err(rollback_and_clear(
                    root,
                    &applied,
                    Error::Gate(format!("transaction commit failed: {e}")),
                ));
            }
            // The committed record is the durable commit point. A failure to delete this bookkeeping
            // file is safe: the next operation sees `committed` and only removes it.
            clear_journal(root)
        }
        Err(e) => Err(rollback_and_clear(root, &applied, Error::Gate(e))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn dir(tag: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!("optimisemd-txn-{}-{tag}", std::process::id()));
        let _ = fs::remove_dir_all(&p);
        fs::create_dir_all(&p).unwrap();
        p
    }
    #[test]
    fn failed_gate_restores_content_and_removes_creations() {
        let d = dir("rollback");
        fs::write(d.join("old"), "before").unwrap();
        let changes = vec![
            Change::put(&d, "old", b"after".to_vec()).unwrap(),
            Change::put(&d, "new", b"created".to_vec()).unwrap(),
        ];
        assert!(matches!(
            apply(changes, || Err("gate said no".into())),
            Err(Error::Gate(_))
        ));
        assert_eq!(fs::read_to_string(d.join("old")).unwrap(), "before");
        assert!(!d.join("new").exists());
        let _ = fs::remove_dir_all(&d);
    }
    #[test]
    fn stale_baseline_refuses_before_writing_any_file() {
        let d = dir("conflict");
        fs::write(d.join("a"), "newer").unwrap();
        let mut c = Change::put(&d, "a", b"mine".to_vec()).unwrap();
        c.before = Some(b"older".to_vec());
        assert!(matches!(apply(vec![c], || Ok(())), Err(Error::Conflict(_))));
        assert_eq!(fs::read_to_string(d.join("a")).unwrap(), "newer");
        let _ = fs::remove_dir_all(&d);
    }
    #[test]
    fn next_write_restores_files_left_by_an_interrupted_transaction() {
        let d = dir("recover");
        fs::write(d.join("old"), "interrupted").unwrap();
        fs::write(d.join("new"), "created").unwrap();
        write_journal(
            &d,
            &Journal {
                version: 1,
                committed: false,
                changes: vec![
                    JournalChange {
                        rel: "old".into(),
                        before: Some(b"original".to_vec()),
                        after: Some(b"interrupted".to_vec()),
                    },
                    JournalChange {
                        rel: "new".into(),
                        before: None,
                        after: Some(b"created".to_vec()),
                    },
                ],
            },
        )
        .unwrap();
        let ch = Change::put(&d, "other", b"next".to_vec()).unwrap();
        apply_at(&d, vec![ch], || Ok(())).unwrap();
        assert_eq!(fs::read_to_string(d.join("old")).unwrap(), "original");
        assert!(!d.join("new").exists());
        assert_eq!(fs::read_to_string(d.join("other")).unwrap(), "next");
        assert!(!journal_path(&d).exists());
        let _ = fs::remove_dir_all(&d);
    }
    #[cfg(unix)]
    #[test]
    fn recovery_refuses_symlinked_targets_and_parents_before_writing() {
        use std::os::unix::fs::symlink;
        for parent_link in [false, true] {
            let d = dir(if parent_link {
                "recover-parent-link"
            } else {
                "recover-target-link"
            });
            let outside = d.with_extension("outside");
            let _ = fs::remove_dir_all(&outside);
            fs::create_dir_all(&outside).unwrap();
            fs::write(outside.join("a"), "external").unwrap();
            let rel = if parent_link {
                symlink(&outside, d.join("docs")).unwrap();
                "docs/a"
            } else {
                symlink(outside.join("a"), d.join("a")).unwrap();
                "a"
            };
            write_journal(
                &d,
                &Journal {
                    version: 1,
                    committed: false,
                    changes: vec![JournalChange {
                        rel: rel.into(),
                        before: Some(b"before".to_vec()),
                        after: Some(b"after".to_vec()),
                    }],
                },
            )
            .unwrap();
            assert!(matches!(recover(&d), Err(Error::Rollback(_))));
            assert_eq!(fs::read_to_string(outside.join("a")).unwrap(), "external");
            assert!(journal_path(&d).exists());
            let _ = fs::remove_dir_all(&d);
            let _ = fs::remove_dir_all(&outside);
        }
    }

    #[test]
    fn recovery_leaves_a_concurrently_edited_file_and_keeps_the_record() {
        let d = dir("recover-conflict");
        fs::write(d.join("old"), "edited again").unwrap();
        write_journal(
            &d,
            &Journal {
                version: 1,
                committed: false,
                changes: vec![JournalChange {
                    rel: "old".into(),
                    before: Some(b"original".to_vec()),
                    after: Some(b"interrupted".to_vec()),
                }],
            },
        )
        .unwrap();
        let ch = Change::put(&d, "other", b"next".to_vec()).unwrap();
        assert!(matches!(
            apply_at(&d, vec![ch], || Ok(())),
            Err(Error::Rollback(_))
        ));
        assert_eq!(fs::read_to_string(d.join("old")).unwrap(), "edited again");
        assert!(!d.join("other").exists());
        assert!(journal_path(&d).exists());
        let _ = fs::remove_dir_all(&d);
    }
    #[test]
    fn committed_record_is_cleaned_without_undoing_the_write() {
        let d = dir("recover-committed");
        fs::write(d.join("a"), "committed").unwrap();
        write_journal(
            &d,
            &Journal {
                version: 1,
                committed: true,
                changes: Vec::new(),
            },
        )
        .unwrap();
        recover(&d).unwrap();
        assert_eq!(fs::read_to_string(d.join("a")).unwrap(), "committed");
        assert!(!journal_path(&d).exists());
        let _ = fs::remove_dir_all(&d);
    }
    #[test]
    fn an_unwritable_initial_record_changes_no_target() {
        let d = dir("journal-fail");
        fs::write(d.join("a"), "before").unwrap();
        let changes = vec![Change::put(&d, "a", b"after".to_vec()).unwrap()];
        crate::util::fail_next_write();
        assert!(matches!(
            apply_at(&d, changes, || Ok(())),
            Err(Error::Io(_))
        ));
        assert_eq!(fs::read_to_string(d.join("a")).unwrap(), "before");
        assert!(!journal_path(&d).exists());
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn a_failed_commit_record_rolls_back_instead_of_leaving_pending_content() {
        let d = dir("commit-fail");
        fs::write(d.join("a"), "before").unwrap();
        let changes = vec![Change::put(&d, "a", b"after".to_vec()).unwrap()];
        let out = apply_at(&d, changes, || {
            crate::util::fail_next_write();
            Ok(())
        });
        assert!(matches!(out, Err(Error::Gate(_))));
        assert_eq!(fs::read_to_string(d.join("a")).unwrap(), "before");
        assert!(!journal_path(&d).exists());
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn malformed_and_unknown_records_refuse_writes() {
        for (tag, body) in [
            ("malformed", b"{not json".as_slice()),
            (
                "unknown",
                br#"{"version":99,"committed":true,"changes":[]}"#.as_slice(),
            ),
        ] {
            let d = dir(tag);
            fs::create_dir_all(d.join("memory/logs")).unwrap();
            fs::write(journal_path(&d), body).unwrap();
            let changes = vec![Change::put(&d, "a", b"after".to_vec()).unwrap()];
            assert!(apply_at(&d, changes, || Ok(())).is_err());
            assert!(!d.join("a").exists());
            assert_eq!(fs::read(journal_path(&d)).unwrap(), body);
            let _ = fs::remove_dir_all(&d);
        }
    }

    #[test]
    fn recovery_refuses_unsafe_paths_before_touching_files() {
        for (tag, rel) in [
            ("absolute", "/tmp/outside-txn"),
            ("traversal", "../outside-txn"),
            ("empty", ""),
        ] {
            let d = dir(tag);
            fs::write(d.join("keep"), "untouched").unwrap();
            write_journal(
                &d,
                &Journal {
                    version: 1,
                    committed: false,
                    changes: vec![JournalChange {
                        rel: rel.into(),
                        before: Some(b"before".to_vec()),
                        after: Some(b"after".to_vec()),
                    }],
                },
            )
            .unwrap();
            assert!(recover(&d).is_err());
            assert_eq!(fs::read_to_string(d.join("keep")).unwrap(), "untouched");
            assert!(journal_path(&d).exists());
            let _ = fs::remove_dir_all(&d);
        }
    }

    #[test]
    fn recovery_restores_raw_bytes() {
        let d = dir("bytes");
        let before = vec![0, 255, 128, 10, 0];
        fs::write(d.join("a"), b"changed").unwrap();
        write_journal(
            &d,
            &Journal {
                version: 1,
                committed: false,
                changes: vec![JournalChange {
                    rel: "a".into(),
                    before: Some(before.clone()),
                    after: Some(b"changed".to_vec()),
                }],
            },
        )
        .unwrap();
        recover(&d).unwrap();
        assert_eq!(fs::read(d.join("a")).unwrap(), before);
        assert!(!journal_path(&d).exists());
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn recovery_restores_the_original_bytes_of_both_files() {
        let d = dir("partial");
        fs::write(d.join("a"), "before a").unwrap();
        fs::write(d.join("b"), "after b").unwrap();
        write_journal(
            &d,
            &Journal {
                version: 1,
                committed: false,
                changes: vec![
                    JournalChange {
                        rel: "a".into(),
                        before: Some(b"before a".to_vec()),
                        after: Some(b"after a".to_vec()),
                    },
                    JournalChange {
                        rel: "b".into(),
                        before: Some(b"before b".to_vec()),
                        after: Some(b"after b".to_vec()),
                    },
                ],
            },
        )
        .unwrap();
        recover(&d).unwrap();
        assert_eq!(fs::read_to_string(d.join("a")).unwrap(), "before a");
        assert_eq!(fs::read_to_string(d.join("b")).unwrap(), "before b");
        assert!(!journal_path(&d).exists());
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn a_hard_process_exit_leaves_recoverable_state_for_the_next_operation() {
        let d = dir("crash");
        fs::write(d.join("a"), "before a").unwrap();
        let exe = std::env::current_exe().unwrap();
        let status = std::process::Command::new(exe)
            .args(["--exact", "txn::tests::abrupt_exit_helper", "--nocapture"])
            .env("OPTIMISEMD_TXN_CRASH_DIR", &d)
            .status()
            .unwrap();
        assert!(!status.success(), "the helper must actually die abruptly");
        assert_eq!(fs::read_to_string(d.join("a")).unwrap(), "after a");
        assert_eq!(fs::read_to_string(d.join("created")).unwrap(), "created");
        assert!(journal_path(&d).exists());
        let changes = vec![Change::put(&d, "next", b"next".to_vec()).unwrap()];
        apply_at(&d, changes, || Ok(())).unwrap();
        assert_eq!(fs::read_to_string(d.join("a")).unwrap(), "before a");
        assert!(!d.join("created").exists());
        assert_eq!(fs::read_to_string(d.join("next")).unwrap(), "next");
        assert!(!journal_path(&d).exists());
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn a_crash_between_target_writes_is_recovered_on_the_next_operation() {
        let d = dir("crash-between");
        fs::write(d.join("a"), "before a").unwrap();
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "txn::tests::abrupt_exit_helper", "--nocapture"])
            .env("OPTIMISEMD_TXN_CRASH_DIR", &d)
            .env("OPTIMISEMD_TXN_CRASH_AFTER_WRITES", "2")
            .status()
            .unwrap();
        assert!(!status.success(), "the helper must die mid-transaction");
        assert_eq!(fs::read_to_string(d.join("a")).unwrap(), "after a");
        assert!(
            !d.join("created").exists(),
            "the second target was not written yet"
        );
        assert!(journal_path(&d).exists());
        let changes = vec![Change::put(&d, "next", b"next".to_vec()).unwrap()];
        apply_at(&d, changes, || Ok(())).unwrap();
        assert_eq!(fs::read_to_string(d.join("a")).unwrap(), "before a");
        assert!(!d.join("created").exists());
        assert_eq!(fs::read_to_string(d.join("next")).unwrap(), "next");
        assert!(!journal_path(&d).exists());
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn abrupt_exit_helper() {
        let Some(d) = std::env::var_os("OPTIMISEMD_TXN_CRASH_DIR") else {
            return;
        };
        let d = PathBuf::from(d);
        if let Some(n) = std::env::var("OPTIMISEMD_TXN_CRASH_AFTER_WRITES")
            .ok()
            .and_then(|n| n.parse().ok())
        {
            crate::util::abort_after_atomic_writes(n);
        }
        let changes = vec![
            Change::put(&d, "a", b"after a".to_vec()).unwrap(),
            Change::put(&d, "created", b"created".to_vec()).unwrap(),
        ];
        let _ = apply_at(&d, changes, || std::process::abort());
        unreachable!();
    }

    #[test]
    fn a_checked_write_waits_for_another_process_holding_the_lock() {
        let d = dir("lock-wait");
        let ready = d.join("ready");
        let release = d.join("release");
        let mut child = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "txn::tests::lock_holder_helper", "--nocapture"])
            .env("OPTIMISEMD_TXN_LOCK_DIR", &d)
            .spawn()
            .unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while !ready.exists() {
            assert!(
                std::time::Instant::now() < deadline,
                "the lock-holder did not start"
            );
            let _ = child.try_wait();
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let (started_tx, started_rx) = std::sync::mpsc::channel();
        let (finished_tx, finished_rx) = std::sync::mpsc::channel();
        let root = d.clone();
        let attempt = std::thread::spawn(move || {
            started_tx.send(()).unwrap();
            let result = apply_at(
                &root,
                vec![Change::put(&root, "a", b"after parent".to_vec()).unwrap()],
                || Ok(()),
            );
            finished_tx.send(()).unwrap();
            result
        });
        started_rx.recv().unwrap();
        std::thread::sleep(std::time::Duration::from_millis(200));
        let waited = finished_rx.try_recv().is_err();
        fs::write(&release, "release").unwrap();
        assert!(child.wait().unwrap().success(), "the lock-holder failed");
        assert!(attempt.join().unwrap().is_ok(), "the waiting write failed");
        assert!(waited, "the second write did not wait for the lock");
        assert_eq!(fs::read_to_string(d.join("a")).unwrap(), "after parent");
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn lock_holder_helper() {
        let Some(d) = std::env::var_os("OPTIMISEMD_TXN_LOCK_DIR") else {
            return;
        };
        let d = PathBuf::from(d);
        let release = d.join("release");
        apply_at(
            &d,
            vec![Change::put(&d, "a", b"after child".to_vec()).unwrap()],
            || {
                fs::write(d.join("ready"), "ready").unwrap();
                let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
                while !release.exists() {
                    if std::time::Instant::now() >= deadline {
                        return Err("timed out waiting for the test to release the lock".into());
                    }
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
                Ok(())
            },
        )
        .unwrap();
    }

    #[test]
    fn rollback_keeps_a_file_changed_after_the_write() {
        let d = dir("guard");
        fs::write(d.join("a"), "before").unwrap();
        let changes = vec![Change::put(&d, "a", b"mine".to_vec()).unwrap()];
        let out = apply(changes, || {
            fs::write(d.join("a"), "theirs").unwrap();
            Err("no".into())
        });
        assert!(matches!(out, Err(Error::Rollback(_))));
        assert_eq!(fs::read_to_string(d.join("a")).unwrap(), "theirs");
        let _ = fs::remove_dir_all(&d);
    }
}
