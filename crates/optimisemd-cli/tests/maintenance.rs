use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn fixture(name: &str) -> PathBuf {
    let p = std::env::temp_dir().join(format!("optimisemd-cli-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&p);
    fs::create_dir_all(p.join("docs")).unwrap();
    fs::create_dir_all(p.join("bin")).unwrap();
    p
}
fn run(root: &Path, args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_dsh-optimisemd"))
        .args(args)
        .current_dir(root)
        .env("DSH_HOME", root.join("home"))
        .output()
        .unwrap()
}
#[test]
fn baseline_docs_check_and_gated_revision_are_wired_to_the_cli() {
    let root = fixture("revise");
    let doc = root.join("docs/a.md");
    fs::write(&doc, "# A\n## Rule\nold wording\n").unwrap();
    let out = run(&root, &["baseline"]);
    assert!(out.status.success());
    let b: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(b["prompt_tokens"], serde_json::Value::Null);
    assert_eq!(b["memory_bytes"], 0);
    let out = run(&root, &["docs-check"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stdout)
    );
    fs::write(
        root.join("request.json"),
        r#"{"path":"docs/a.md","find":"old wording","replace":"new wording","reason":"clearer"}"#,
    )
    .unwrap();
    let out = run(&root, &["revise", "request.json"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(!root.join("memory/logs/revisions.jsonl").exists());
    assert!(fs::read_to_string(&doc).unwrap().contains("old wording"));
    let out = run(&root, &["revise", "request.json", "--apply"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let before = fs::read(&doc).unwrap();
    assert!(String::from_utf8(before).unwrap().contains("new wording"));
    // A second apply has no exact match and cannot append a misleading history record.
    let out = run(&root, &["revise", "request.json", "--apply"]);
    assert!(!out.status.success());
    let history = fs::read_to_string(root.join("memory/logs/revisions.jsonl")).unwrap();
    assert_eq!(history.lines().count(), 1);
    assert!(history.contains("old wording") && history.contains("clearer"));
    let _ = fs::remove_dir_all(&root);
}
#[cfg(unix)]
fn fake_finder(root: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let script = root.join("bin/dsh-belfind");
    fs::write(&script, "#!/bin/sh\nprintf '%s\\n' '{\"query\":\"q\",\"results\":[{\"score\":1,\"path\":\"docs/a.md\",\"heading\":\"Rule\",\"line\":1,\"matched\":\"q\",\"snippet\":\"q\"}]}'\n").unwrap();
    fs::set_permissions(script, fs::Permissions::from_mode(0o755)).unwrap();
}
#[cfg(unix)]
#[test]
fn context_is_opt_in_read_only_and_requires_an_existing_index() {
    let root = fixture("context");
    fake_finder(&root);
    fs::create_dir_all(root.join("memory/logs")).unwrap();
    let doc = root.join("docs/a.md");
    fs::write(&doc, "# A\n## Rule\nfull text\n").unwrap();
    let out = run(&root, &["find", "--context", "q"]);
    assert_eq!(out.status.code(), Some(2));
    let missing: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert!(missing["results"].as_array().unwrap().is_empty());
    assert!(missing["unavailable"][0]["reason"]
        .as_str()
        .unwrap()
        .contains("index-unavailable"));
    let index = root.join("memory/logs/find-index.json");
    fs::write(&index, "sentinel index").unwrap();
    let before_doc = fs::read(&doc).unwrap();
    let out = run(&root, &["find", "--context", "q"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let answer: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert!(answer["results"][0]["content"]
        .as_str()
        .unwrap()
        .contains("full text"));
    assert_eq!(fs::read(&index).unwrap(), b"sentinel index");
    assert_eq!(fs::read(&doc).unwrap(), before_doc);
    let out = run(&root, &["find", "--context", "--reindex", "q"]);
    assert!(!out.status.success());
    assert_eq!(fs::read(&index).unwrap(), b"sentinel index");
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn docs_check_reports_bad_lifecycle_metadata_and_ephemeral_findings() {
    let root = fixture("lifecycle");
    let game = root.join("docs/game.md");
    let before = b"# Game\n<!-- optimisemd: lifecycle status=superseded successor=docs/missing.md -->\nbody\n";
    fs::write(&game, before).unwrap();
    let out = run(&root, &["docs-check"]);
    assert_eq!(out.status.code(), Some(1));
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(
        text.contains("docs/game.md") && text.contains("lifecycle"),
        "{text}"
    );
    assert_eq!(fs::read(&game).unwrap(), before);
    fs::write(
        &game,
        "# Game\n<!-- optimisemd: lifecycle status=archived -->\nbody\n",
    )
    .unwrap();
    let out = run(&root, &["docs-check"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&out.stdout).contains("invalid status"));
    fs::write(&game, "# Game\n\nbody\n").unwrap();
    let out = run(&root, &["docs-check"]);
    assert!(out.status.success());
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn baseline_records_fixed_requests_and_exact_returned_content_without_writing() {
    let root = fixture("baseline-requests");
    fs::write(root.join("docs/a.md"), "# A\n## Rule\ncurrent rule\n").unwrap();
    let out = run(
        &root,
        &[
            "baseline",
            "--request",
            "current rule",
            "--request",
            "second request",
        ],
    );
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let report: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let captured = report["fixed_requests"].as_array().unwrap();
    assert_eq!(captured.len(), 2);
    assert_eq!(captured[0]["request"], "current rule");
    assert!(captured[0]["returned_sections"]
        .as_array()
        .unwrap()
        .is_empty());
    assert_eq!(captured[0]["unavailable"][0]["availability"], "unavailable");
    assert!(captured[0]["unavailable"][0]["reason"]
        .as_str()
        .unwrap()
        .contains("index-unavailable"));
    assert!(!root.join("memory/logs/find-index.json").exists());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let index = "unchanged index sentinel";
        fs::create_dir_all(root.join("memory/logs")).unwrap();
        fs::write(root.join("memory/logs/find-index.json"), index).unwrap();
        let args_log = root.join("finder-args.txt");
        let script = format!("#!/bin/sh\nprintf '%s\\n' \"$*\" >> '{}'\nprintf '%s\\n' '{{\"query\":\"current rule\",\"results\":[{{\"score\":1.0,\"path\":\"docs/a.md\",\"heading\":\"Rule\",\"line\":3,\"matched\":\"current rule\",\"snippet\":\"old snippet\"}}]}}'\n", args_log.display());
        fs::write(root.join("bin/dsh-belfind"), script).unwrap();
        fs::set_permissions(
            root.join("bin/dsh-belfind"),
            fs::Permissions::from_mode(0o755),
        )
        .unwrap();
        let out = run(
            &root,
            &[
                "baseline",
                "--request",
                "current rule",
                "--request",
                "second request",
            ],
        );
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let report: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        let captured = &report["fixed_requests"].as_array().unwrap()[0];
        assert_eq!(captured["returned_sections"][0]["snippet"], "old snippet");
        let content = captured["returned_context"][0]["content"].as_str().unwrap();
        assert!(
            content.contains("## Rule") && content.contains("current rule"),
            "{content}"
        );
        assert_eq!(captured["returned_context"][0]["availability"], "available");
        assert_eq!(captured["returned_context"][0]["source_path"], "docs/a.md");
        assert_eq!(captured["unavailable"].as_array().unwrap().len(), 0);
        assert_eq!(
            fs::read_to_string(root.join("memory/logs/find-index.json")).unwrap(),
            index
        );
        let invocations = fs::read_to_string(&args_log).unwrap();
        assert_eq!(invocations.lines().count(), 2);
        assert!(
            invocations
                .lines()
                .all(|a| a.starts_with("find --json ") && !a.contains("index")),
            "{invocations}"
        );
    }
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn a_revision_is_refused_when_another_active_document_has_a_finding() {
    let root = fixture("unrelated-finding");
    let target = root.join("docs/a.md");
    let original = "# A\nold wording\n";
    fs::write(&target, original).unwrap();
    fs::write(root.join("docs/b.md"), "# B\n[gone](absent.md)\n").unwrap();
    fs::write(
        root.join("request.json"),
        r#"{"path":"docs/a.md","find":"old wording","replace":"new wording","reason":"clearer"}"#,
    )
    .unwrap();
    let out = run(&root, &["revise", "request.json", "--apply"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("docs/b.md"),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(fs::read_to_string(&target).unwrap(), original);
    assert!(!root.join("memory/logs/revisions.jsonl").exists());
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn redirects_stay_inside_the_workspace_and_name_regular_files() {
    let root = fixture("redirect-boundaries");
    let outside = root.with_extension("redirect-outside");
    fs::create_dir_all(&outside).unwrap();
    fs::write(outside.join("external.md"), "# Outside\n").unwrap();
    fs::write(root.join("docs/real.md"), "# Real\n## Rule\ntext\n").unwrap();
    let absolute = outside.join("external.md");
    let escape = format!("../../{}", outside.file_name().unwrap().to_string_lossy());
    for bad in [
        "[x](missing.md) <!-- optimisemd: redirect: https://example.com -->".to_string(),
        format!(
            "[x](missing.md) <!-- optimisemd: redirect: {} -->",
            absolute.display()
        ),
        format!("[x](missing.md) <!-- optimisemd: redirect: {escape} -->"),
        "[x](missing.md) <!-- optimisemd: redirect: . -->".to_string(),
    ] {
        fs::write(root.join("docs/a.md"), format!("{bad}\n")).unwrap();
        let out = run(&root, &["docs-check"]);
        assert!(!out.status.success(), "redirect should be rejected: {bad}");
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(text.contains("redirect"), "{text}");
    }
    fs::write(
        root.join("docs/a.md"),
        "[x](missing.md) <!-- optimisemd: redirect: real.md -->\n",
    )
    .unwrap();
    assert!(run(&root, &["docs-check"]).status.success());
    fs::write(root.join("docs/a.md"), "[x](real.md?plain=1#rule)\n").unwrap();
    assert!(run(&root, &["docs-check"]).status.success());
    fs::write(
        root.join("docs/what#.md"),
        "# Named with a reserved delimiter\n",
    )
    .unwrap();
    fs::write(root.join("docs/a.md"), "[x](what%23.md)\n").unwrap();
    let out = run(&root, &["docs-check"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stdout)
    );
    fs::write(root.join("docs/a.md"), "[x](real.md%3Fplain=1)\n").unwrap();
    let out = run(&root, &["docs-check"]);
    assert!(!out.status.success());
    assert!(
        String::from_utf8_lossy(&out.stdout).contains("missing local target: real.md%3Fplain=1")
    );
    let _ = fs::remove_dir_all(outside);
}

#[cfg(unix)]
#[test]
fn a_redirect_through_a_symlink_to_an_outside_file_is_rejected() {
    use std::os::unix::fs::symlink;
    let root = fixture("redirect-symlink");
    let outside = root.with_extension("redirect-symlink-outside");
    fs::create_dir_all(&outside).unwrap();
    fs::write(outside.join("secret.md"), "# Outside\n").unwrap();
    symlink(outside.join("secret.md"), root.join("docs/alias.md")).unwrap();
    fs::write(
        root.join("docs/a.md"),
        "[x](missing.md) <!-- optimisemd: redirect: alias.md -->\n",
    )
    .unwrap();
    let out = run(&root, &["docs-check"]);
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stdout).contains("redirect"));
    let _ = fs::remove_dir_all(&root);
    let _ = fs::remove_dir_all(&outside);
}

#[cfg(unix)]
#[test]
fn memory_amend_and_move_cli_use_checked_writes_and_report_refusals() {
    use std::os::unix::fs::PermissionsExt;
    let root = fixture("maintain");
    fs::create_dir_all(root.join("memory/logs")).unwrap();
    fs::create_dir_all(root.join("scripts")).unwrap();
    let gate = root.join("scripts/check-memory-index.sh");
    fs::write(&gate, "#!/bin/sh\nexit 0\n").unwrap();
    fs::set_permissions(&gate, fs::Permissions::from_mode(0o755)).unwrap();
    let finder = root.join("bin/dsh-belfind");
    fs::write(&finder, "#!/bin/sh\nexit 0\n").unwrap();
    fs::set_permissions(&finder, fs::Permissions::from_mode(0o755)).unwrap();
    let row = "- **Old lookup.** (2026-01-01) — `docs/subject.md`";
    let memory = format!(
        "# Index\n\n## Read these first when something looks wrong\n\n## Subject facts\n{row}\n"
    );
    let owner = "# Subject\n\n## Notes\nOld wording.\nRemove this sentence.\n";
    fs::write(root.join("MEMORY.md"), &memory).unwrap();
    fs::write(root.join("docs/subject.md"), owner).unwrap();

    let out = run(
        &root,
        &[
            "memory-amend",
            "--owner",
            "docs/subject.md",
            "--old",
            "Old wording.",
            "--new-text",
            "New wording.",
        ],
    );
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        fs::read_to_string(root.join("docs/subject.md")).unwrap(),
        owner.replace("Old wording.", "New wording.")
    );
    let out = run(
        &root,
        &[
            "memory-amend",
            "--owner",
            "docs/subject.md",
            "--old",
            "Remove this sentence.",
            "--new-text",
            "",
        ],
    );
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        fs::read_to_string(root.join("docs/subject.md")).unwrap(),
        "# Subject\n\n## Notes\nNew wording.\n\n"
    );
    let out = run(
        &root,
        &[
            "memory-move",
            "--row",
            row,
            "--owner",
            "docs/subject.md",
            "--anchor",
            "Notes",
            "--text",
            "Dated finding.",
            "--date",
            "2026-12-20",
            "--provenance",
            "fixture",
        ],
    );
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        fs::read_to_string(root.join("MEMORY.md")).unwrap(),
        memory.replace(&(row.to_string() + "\n"), "")
    );
    assert!(fs::read_to_string(root.join("docs/subject.md"))
        .unwrap()
        .contains("- **2026-12-20** — Dated finding.\n  Source: fixture"));
    let after = fs::read_to_string(root.join("docs/subject.md")).unwrap();
    let out = run(
        &root,
        &[
            "memory-move",
            "--row",
            row,
            "--owner",
            "docs/subject.md",
            "--anchor",
            "Notes",
            "--text",
            "Again.",
            "--provenance",
            "fixture",
        ],
    );
    assert!(!out.status.success());
    assert_eq!(
        fs::read_to_string(root.join("docs/subject.md")).unwrap(),
        after
    );
    let _ = fs::remove_dir_all(&root);
}
