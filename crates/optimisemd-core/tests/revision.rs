use optimisemd_core::revision::{apply, dry_run, plan, Request};
use std::fs;
use std::path::PathBuf;

fn fixture(tag: &str) -> PathBuf {
    let p = std::env::temp_dir().join(format!("optimisemd-revision-{}-{tag}", std::process::id()));
    let _ = fs::remove_dir_all(&p);
    fs::create_dir_all(p.join("docs")).unwrap();
    fs::write(
        p.join("docs/guide.md"),
        "# Guide\n\nLast reviewed 2025-01-02. Old wording.\n",
    )
    .unwrap();
    p
}
fn req(file: &str) -> Request {
    Request {
        path: file.into(),
        find: "Old wording.".into(),
        replace: "New wording.".into(),
        reason: "Owner confirmed correction".into(),
        evidence: vec!["owner message 2026-09-17".into()],
        date: Some("2026-09-17".into()),
        successor: None,
    }
}

#[test]
fn dry_run_does_not_write_and_ambiguous_wording_refuses() {
    let p = fixture("dry");
    let before = fs::read(p.join("docs/guide.md")).unwrap();
    let plan = dry_run(&p, &req("docs/guide.md")).unwrap();
    assert_eq!(plan.target, "docs/guide.md");
    assert_eq!(fs::read(p.join("docs/guide.md")).unwrap(), before);
    assert!(!p.join("memory/logs/revisions.jsonl").exists());
    let mut r = req("docs/guide.md");
    r.find = "guide".into();
    r.replace = "x".into();
    assert!(apply(&p, &r, |_| Ok(()))
        .unwrap_err()
        .contains("must occur exactly once"));
    assert_eq!(fs::read(p.join("docs/guide.md")).unwrap(), before);
    let _ = fs::remove_dir_all(&p);
}

#[test]
fn apply_preserves_old_wording_and_date_and_records_success_support() {
    let p = fixture("apply");
    let r = req("docs/guide.md");
    let plan = apply(&p, &r, |_| Ok(())).unwrap();
    let now = fs::read_to_string(p.join("docs/guide.md")).unwrap();
    assert!(now.contains("Last reviewed 2025-01-02. New wording."));
    assert!(!now.contains("Old wording."));
    let log = fs::read_to_string(p.join("memory/logs/revisions.jsonl")).unwrap();
    let row: serde_json::Value = serde_json::from_str(log.lines().next().unwrap()).unwrap();
    assert_eq!(row["old_wording"], "Old wording.");
    assert_eq!(row["new_wording"], "New wording.");
    assert_eq!(row["reason"], "Owner confirmed correction");
    assert_eq!(row["evidence"][0], "owner message 2026-09-17");
    assert_eq!(row["preserved_old_wording"], true);
    assert_eq!(row["at"], "2026-09-17");
    assert_eq!(plan.revision.id, row["id"].as_str().unwrap());
    let _ = fs::remove_dir_all(&p);
}

#[test]
fn failed_gate_removes_history_for_a_first_revision_and_restores_document() {
    let p = fixture("gate");
    let before = fs::read(p.join("docs/guide.md")).unwrap();
    let out = apply(&p, &req("docs/guide.md"), |_| {
        Err("validator refused".into())
    });
    assert!(out.unwrap_err().contains("validator refused"));
    assert_eq!(fs::read(p.join("docs/guide.md")).unwrap(), before);
    assert!(!p.join("memory/logs/revisions.jsonl").exists());
    let _ = fs::remove_dir_all(&p);
}

#[test]
fn a_second_revision_appends_history_and_a_failed_one_keeps_previous_history() {
    let p = fixture("second");
    apply(&p, &req("docs/guide.md"), |_| Ok(())).unwrap();
    let first = fs::read(p.join("memory/logs/revisions.jsonl")).unwrap();
    let mut r = req("docs/guide.md");
    r.find = "New wording.".into();
    r.replace = "Revised again.".into();
    r.reason = "Second correction".into();
    let out = apply(&p, &r, |_| Err("no".into())).unwrap_err();
    assert!(out.contains("no"));
    assert_eq!(
        fs::read(p.join("memory/logs/revisions.jsonl")).unwrap(),
        first
    );
    assert!(fs::read_to_string(p.join("docs/guide.md"))
        .unwrap()
        .contains("New wording."));
    apply(&p, &r, |_| Ok(())).unwrap();
    assert_eq!(
        fs::read_to_string(p.join("memory/logs/revisions.jsonl"))
            .unwrap()
            .lines()
            .count(),
        2
    );
    let _ = fs::remove_dir_all(&p);
}

#[test]
fn successor_revision_requires_a_matching_current_marker_and_records_it() {
    let p = fixture("successor");
    fs::write(
        p.join("docs/new.md"),
        "# New guidance\n\nThe replacement guidance.\n",
    )
    .unwrap();
    let mut r = req("docs/guide.md");
    r.find = "# Guide\n\nLast reviewed 2025-01-02. Old wording.".into();
    r.replace = "# Guide\n<!-- optimisemd: lifecycle status=superseded successor=docs/new.md date=2026-09-17 -->\n\nLast reviewed 2025-01-02. New wording.".into();
    r.successor = Some("docs/new.md".into());
    let plan = dry_run(&p, &r).unwrap();
    assert_eq!(plan.revision.successor.as_deref(), Some("docs/new.md"));
    assert!(!p.join("memory/logs/revisions.jsonl").exists());
    let done = apply(&p, &r, |_| Ok(())).unwrap();
    assert_eq!(done.revision.successor.as_deref(), Some("docs/new.md"));
    let row: serde_json::Value = serde_json::from_str(
        fs::read_to_string(p.join("memory/logs/revisions.jsonl"))
            .unwrap()
            .lines()
            .next()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(row["successor"], "docs/new.md");
    let mut again = r.clone();
    again.find = "Last reviewed 2025-01-02. New wording.".into();
    again.replace = "Last reviewed 2025-01-02. Edited wording.".into();
    again.successor = None;
    assert!(apply(&p, &again, |_| Ok(()))
        .unwrap_err()
        .contains("only active documents"));
    let _ = fs::remove_dir_all(&p);
}

#[test]
fn ambiguous_successors_empty_retired_and_missing_targets_are_refused_without_writes() {
    let p = fixture("bad-successors");
    fs::write(
        p.join("docs/old.md"),
        "# Old\n<!-- optimisemd: lifecycle status=retired -->\nOld wording.\n",
    )
    .unwrap();
    fs::write(p.join("docs/unmarked.md"), "# Unmarked\n\nOld wording.\n").unwrap();
    let before = fs::read(p.join("docs/guide.md")).unwrap();
    let marker =
        "# Guide\n<!-- optimisemd: lifecycle status=superseded successor=docs/{target} -->\n\nNew.";
    for target in ["missing.md", "old.md", "self.md"] {
        let mut r = req("docs/guide.md");
        r.find = "# Guide\n\nLast reviewed 2025-01-02. Old wording.".into();
        r.replace = marker.replace(
            "{target}",
            if target == "self.md" {
                "guide.md"
            } else {
                target
            },
        ) + "\n\nLast reviewed 2025-01-02.";
        r.successor = Some(format!("docs/{target}"));
        let got = apply(&p, &r, |_| Ok(())).unwrap_err();
        assert!(!got.is_empty(), "{target}");
        assert_eq!(fs::read(p.join("docs/guide.md")).unwrap(), before);
    }
    let mut valid = req("docs/guide.md");
    valid.find = "# Guide\n\nLast reviewed 2025-01-02. Old wording.".into();
    valid.replace = marker.replace("{target}", "unmarked.md") + "\n\nLast reviewed 2025-01-02.";
    valid.successor = Some("docs/unmarked.md".into());
    assert!(apply(&p, &valid, |_| Ok(())).is_ok());
    assert!(fs::read_to_string(p.join("docs/guide.md"))
        .unwrap()
        .contains("successor=docs/unmarked.md"));
    fs::write(p.join("docs/guide.md"), &before).unwrap();
    fs::remove_file(p.join("memory/logs/revisions.jsonl")).unwrap();
    let mut r = req("docs/guide.md");
    // Valid marker text but a mismatched or non-superseded request must not write.
    let mut r2 = req("docs/guide.md");
    r2.find = "# Guide\n\nLast reviewed 2025-01-02. Old wording.".into();
    r2.replace =
        "# Guide\n<!-- optimisemd: lifecycle status=current -->\n\nLast reviewed 2025-01-02. New."
            .into();
    r2.successor = Some("docs/unmarked.md".into());
    assert!(plan(&p, &r2)
        .unwrap_err()
        .contains("leaves the document current"));
    r.find = "# Guide\n\nLast reviewed 2025-01-02. Old wording.".into();
    r.replace =
        "# Guide\n<!-- optimisemd: lifecycle status=retired -->\n\nLast reviewed 2025-01-02. New."
            .into();
    r.successor = None;
    assert!(plan(&p, &r).unwrap_err().contains("cannot retire"));
    assert!(!p.join("memory/logs/revisions.jsonl").exists());
    let _ = fs::remove_dir_all(&p);
}

#[test]
fn damaged_history_refuses_before_a_document_is_changed() {
    let p = fixture("history");
    fs::create_dir_all(p.join("memory/logs")).unwrap();
    fs::write(
        p.join("memory/logs/revisions.jsonl"),
        "{\"id\":\"one\"}\nnot-json\n",
    )
    .unwrap();
    let before = fs::read(p.join("docs/guide.md")).unwrap();
    assert!(apply(&p, &req("docs/guide.md"), |_| Ok(()))
        .unwrap_err()
        .contains("not valid JSON"));
    assert_eq!(fs::read(p.join("docs/guide.md")).unwrap(), before);
    fs::write(p.join("memory/logs/revisions.jsonl"), [255, 0]).unwrap();
    assert!(apply(&p, &req("docs/guide.md"), |_| Ok(())).is_err());
    assert_eq!(fs::read(p.join("docs/guide.md")).unwrap(), before);
    let _ = fs::remove_dir_all(&p);
}

#[test]
fn existing_history_is_preserved_when_the_gate_refuses_and_invalid_history_blocks_first() {
    let p = fixture("history-preserved");
    let first = apply(&p, &req("docs/guide.md"), |_| Ok(())).unwrap();
    let history_path = p.join("memory/logs/revisions.jsonl");
    let history_before = fs::read(&history_path).unwrap();
    let mut r = req("docs/guide.md");
    r.find = "New wording.".into();
    r.replace = "Another wording.".into();
    let before = fs::read(p.join("docs/guide.md")).unwrap();
    assert!(apply(&p, &r, |_| Err("gate refused".into()))
        .unwrap_err()
        .contains("gate refused"));
    assert_eq!(fs::read(p.join("docs/guide.md")).unwrap(), before);
    assert_eq!(fs::read(&history_path).unwrap(), history_before);
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&history_before[..history_before.len() - 1])
            .unwrap()["id"],
        first.revision.id
    );
    let _ = fs::remove_dir_all(&p);
}

#[test]
fn a_gate_that_competes_with_rollback_does_not_erase_the_other_edit() {
    let p = fixture("concurrent");
    let target = p.join("docs/guide.md");
    let history = p.join("memory/logs/revisions.jsonl");
    let before_target = fs::read(&target).unwrap();
    let result = apply(&p, &req("docs/guide.md"), |root| {
        fs::write(root.join("docs/guide.md"), "another editor's target\n").unwrap();
        fs::write(
            root.join("memory/logs/revisions.jsonl"),
            "another editor's history\n",
        )
        .unwrap();
        Err("validation refused".into())
    });
    let error = result.unwrap_err();
    assert!(error.contains("rollback incomplete"), "{error}");
    assert_eq!(
        fs::read_to_string(&target).unwrap(),
        "another editor's target\n"
    );
    assert_eq!(
        fs::read_to_string(&history).unwrap(),
        "another editor's history\n"
    );
    assert_ne!(before_target, fs::read(&target).unwrap());
    let _ = fs::remove_dir_all(&p);
}

#[test]
fn an_invalid_active_lifecycle_cannot_be_hidden_from_the_library_gate() {
    // The CLI passes the unified docs check. This guards the library-level lifecycle check used as
    // a second barrier for the revised target even when a caller supplies a permissive gate.
    let p = fixture("lifecycle-gate");
    let mut r = req("docs/guide.md");
    r.replace = "New wording.\n<!-- optimisemd: lifecycle status=retired -->".into();
    let before = fs::read(p.join("docs/guide.md")).unwrap();
    assert!(apply(&p, &r, |_| Ok(())).is_err());
    assert_eq!(fs::read(p.join("docs/guide.md")).unwrap(), before);
    assert!(!p.join("memory/logs/revisions.jsonl").exists());
    let _ = fs::remove_dir_all(&p);
}

#[cfg(unix)]
#[test]
fn revisions_refuse_symlinks_instead_of_reading_or_writing_outside() {
    use std::os::unix::fs::symlink;
    let root = fixture("symlinks");
    let outside = root.with_extension("escape");
    fs::create_dir_all(&outside).unwrap();
    fs::write(outside.join("doc.md"), "# Outside\nOld wording.\n").unwrap();
    symlink(&outside, root.join("docs/escape")).unwrap();
    symlink(outside.join("doc.md"), root.join("docs/linked.md")).unwrap();
    for rel in ["docs/escape/doc.md", "docs/linked.md"] {
        let error = dry_run(&root, &req(rel)).unwrap_err();
        assert!(error.contains("symbolic link"), "{error}");
        assert!(apply(&root, &req(rel), |_| Ok(())).is_err());
    }
    assert!(fs::read_to_string(outside.join("doc.md"))
        .unwrap()
        .contains("Old wording."));
    assert!(!root.join("memory/logs/revisions.jsonl").exists());
    let _ = fs::remove_dir_all(&root);
    let _ = fs::remove_dir_all(&outside);
}

#[test]
fn archived_and_retired_documents_are_not_revisable() {
    let root = fixture("membership");
    fs::create_dir_all(root.join("docs/archive")).unwrap();
    fs::write(root.join("docs/archive/old.md"), "# Old\nOld wording.\n").unwrap();
    fs::write(
        root.join("docs/retired.md"),
        "# Retired\nOld wording.\n<!-- optimisemd: lifecycle status=retired -->\n",
    )
    .unwrap();
    for rel in [
        "docs/archive/old.md",
        "docs/retired.md",
        "docs/not-listed.md",
    ] {
        assert!(dry_run(&root, &req(rel)).is_err(), "{rel}");
    }
    assert!(!root.join("memory/logs/revisions.jsonl").exists());
    let _ = fs::remove_dir_all(&root);
}
