//! The hardening fixes, each through the built binary: the finder's query handling, the promotion dry-run's audit,
//! and the session reports agreeing on a long session.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

static NEXT: AtomicUsize = AtomicUsize::new(0);

/// The finder and the wrapper are shell scripts: a host with no POSIX shell cannot run them. Say so
/// out loud instead of compiling the test out — and fail when REQUIRE_SHELL=1 (CI sets it).
fn no_shell(what: &str) {
    if std::env::var("REQUIRE_SHELL").as_deref() == Ok("1") {
        panic!("{what} needs a POSIX shell and this host has none (REQUIRE_SHELL=1)");
    }
    eprintln!("SKIPPED {what}: no POSIX shell on this host (REQUIRE_SHELL=1 makes that a failure)");
}

fn temp(label: &str) -> PathBuf {
    let n = NEXT.fetch_add(1, Ordering::SeqCst);
    let dir = std::env::temp_dir().join(format!(
        "optimisemd-hard-{}-{label}-{n}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    // The binary canonicalises its root and drops Windows' \\?\ prefix; the fixture must spell the
    // workspace the same way.
    let abs = fs::canonicalize(&dir).unwrap();
    let s = abs.to_string_lossy().to_string();
    if let Some(rest) = s.strip_prefix(r"\\?\") {
        PathBuf::from(rest.to_string())
    } else {
        abs
    }
}

fn ws_key(root: &Path) -> String {
    // Same normalisation as the binary: Windows roots carry : and \, which are illegal in a folder name.
    format!(
        "--{}--",
        root.to_string_lossy()
            .trim_start_matches(['/', '\\'])
            .replace(['/', '\\', ':'], "-")
    )
}

fn run(root: &Path, home: &Path, args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_dsh-optimisemd"))
        .args(args)
        .current_dir(root)
        .env("DSH_HOME", home)
        .output()
        .unwrap()
}

fn store_at(home: &Path) -> optimisemd_core::Store {
    let path = home.join("dsh-optimisemd/memory.db");
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    optimisemd_core::Store::open(&path, Default::default()).unwrap()
}

// The finder stub is a bash script the binary executes directly: a unix contract.
#[test]
fn find_does_not_hijack_a_question_that_starts_with_index() {
    if !optimisemd_core::util::shell_available() {
        return no_shell("find running the finder stub");
    }
    let root = temp("find");
    let home = temp("find-home");
    for p in [
        "memory/logs/session-digest.md",
        "memory/logs/memento-export.md",
        "memory/logs/find-index.json",
    ] {
        fs::create_dir_all(root.join(p).parent().unwrap()).unwrap();
        fs::write(root.join(p), "stub\n").unwrap();
    }
    fs::create_dir_all(root.join("bin")).unwrap();
    let stub = root.join("bin/dsh-belfind");
    fs::write(
        &stub,
        "#!/usr/bin/env bash\nprintf '%s\\n' \"$@\" > \"$(dirname \"$0\")/finder-args.txt\"\n",
    )
    .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&stub, fs::Permissions::from_mode(0o755)).unwrap();
    }

    let out = run(
        &root,
        &home,
        &["find", "index", "of", "the", "memory", "store"],
    );
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let args = fs::read_to_string(root.join("bin/finder-args.txt")).unwrap();
    assert_eq!(
        args.lines().collect::<Vec<_>>(),
        vec!["find", "index", "of", "the", "memory", "store"],
        "a question beginning with 'index' must reach the finder unchanged"
    );

    // The bare `index` word is still the reindex shorthand.
    let out = run(&root, &home, &["find", "index"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let args = fs::read_to_string(root.join("bin/finder-args.txt")).unwrap();
    assert_eq!(args.lines().collect::<Vec<_>>(), vec!["index"]);
    let _ = fs::remove_dir_all(&root);
    let _ = fs::remove_dir_all(&home);
}

#[test]
fn promote_dry_run_writes_nothing_and_records_no_audit() {
    let root = temp("dryrun");
    let home = temp("dryrun-home");
    fs::create_dir_all(root.join("docs/memory-details")).unwrap();
    fs::create_dir_all(root.join("memory")).unwrap();
    fs::create_dir_all(root.join("scripts")).unwrap();
    fs::write(
        root.join("docs/memory-details/01.md"),
        "# Memory details — 01\n\n### §test-subject\n\nLong form.\n",
    )
    .unwrap();
    fs::write(
        root.join("memory/2026-11-13.md"),
        "# 2026-11-13\n\n- test subject line\n",
    )
    .unwrap();
    fs::write(
        root.join("MEMORY.md"),
        "# MEMORY.md\n\n## Subject facts\n- **A quiet row.** (2020-01-01) — `docs/memory-details/01.md`\n",
    )
    .unwrap();
    let gate = root.join("scripts/check-memory-index.sh");
    fs::write(&gate, "#!/usr/bin/env bash\necho 'indexes 1 · fact rows 1 · detail rows 0 · findings 0'\nexit 0\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&gate, fs::Permissions::from_mode(0o755)).unwrap();
    }

    let before = fs::read_to_string(root.join("MEMORY.md")).unwrap();
    let out = run(&root, &home, &["promote", "--apply", "--dry-run"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(fs::read_to_string(root.join("MEMORY.md")).unwrap(), before);
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("§test-subject"), "{stdout}");
    let log = root.join("memory/logs/repo-writes.log");
    if log.exists() {
        let text = fs::read_to_string(&log).unwrap();
        assert!(!text.contains("promote-apply"), "{text}");
    }
    let _ = fs::remove_dir_all(&root);
    let _ = fs::remove_dir_all(&home);
}

#[test]
fn promotion_commits_after_one_workspace_check() {
    if !optimisemd_core::util::shell_available() {
        return no_shell("promotion through the workspace checker");
    }
    let root = temp("promote-commit");
    let home = temp("promote-commit-home");
    fs::create_dir_all(root.join("docs/memory-details")).unwrap();
    fs::create_dir_all(root.join("memory")).unwrap();
    fs::create_dir_all(root.join("scripts")).unwrap();
    fs::write(
        root.join("docs/memory-details/01.md"),
        "# Memory details — 01\n\n### §test-subject — a longer note\n\nLong form.\n",
    )
    .unwrap();
    fs::write(
        root.join("MEMORY.md"),
        "# MEMORY.md\n\n## Subject facts\n- **A quiet row.** (2020-01-01) — `docs/memory-details/01.md`\n- **A fresh row.** (2099-11-13) — `docs/memory-details/01.md`\n",
    )
    .unwrap();
    // The first check accepts the committed contents. A second check (or a later external
    // editor) must not be able to undo that commit by restoring a stale backup.
    let seen = home.join("first-check-passed");
    let count = home.join("check-count");
    let gate = root.join("scripts/check-memory-index.sh");
    fs::write(
        &gate,
        format!(
            "#!/usr/bin/env bash\nif [ -e '{}' ]; then exit 1; fi\n: > '{}'\nprintf x >> '{}'\nexit 0\n",
            seen.display(),
            seen.display(),
            count.display()
        ),
    )
    .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&gate, fs::Permissions::from_mode(0o755)).unwrap();
    }
    let out = run(&root, &home, &["promote", "--apply", "--days", "180"]);
    assert!(
        out.status.success(),
        "the checked promotion must stand: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(fs::read_to_string(&count).unwrap(), "x", "one check only");
    let memory = fs::read_to_string(root.join("MEMORY.md")).unwrap();
    assert!(!memory.contains("A quiet row."), "{memory}");
    let log = fs::read_to_string(root.join("memory/logs/repo-writes.log")).unwrap_or_default();
    assert!(log.contains("promote-apply applied"), "{log}");
    let _ = fs::remove_dir_all(&root);
    let _ = fs::remove_dir_all(&home);
}

#[test]
fn the_reports_skip_transcripts_from_another_workspace() {
    let root = temp("contam");
    fs::create_dir_all(root.join("scripts")).unwrap();
    let checker = root.join("scripts/check-memory-index.sh");
    fs::write(&checker, "#!/usr/bin/env bash\nexit 0\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&checker, fs::Permissions::from_mode(0o755)).unwrap();
    }
    let home = temp("contam-home");
    fs::create_dir_all(root.join("docs")).unwrap();
    // Two roots can map to the same session folder name; a transcript that records its workspace
    // must not leak into another workspace's reports.
    let mine = format!(
        "{{\"type\":\"session\",\"id\":\"session-aaaaaaaa\",\"createdAt\":1794796632985,\"cwd\":\"{}\"}}\n\
         {{\"type\":\"request/header\"}}\n\
         {{\"type\":\"session/title\",\"data\":{{\"title\":\"Mine session\"}}}}\n",
        root.display()
    );
    let theirs = "{\"type\":\"session\",\"id\":\"session-bbbbbbbb\",\"createdAt\":1794796632985,\"cwd\":\"/somewhere-else\"}\n\
         {\"type\":\"request/header\"}\n\
         {\"type\":\"session/title\",\"data\":{\"title\":\"Theirs session\"}}\n"
        .to_string();
    let base = home.join("sessions").join(ws_key(&root));
    for (name, body) in [("session-mine", mine), ("session-theirs", theirs)] {
        fs::create_dir_all(base.join(name)).unwrap();
        fs::write(base.join(name).join("session.v4.jsonl"), body).unwrap();
    }

    let out = run(&root, &home, &["session-index"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let index = fs::read_to_string(root.join("docs/session-index.md")).unwrap();
    assert!(index.contains("Mine session"), "{index}");
    assert!(!index.contains("Theirs session"), "{index}");

    let out = run(&root, &home, &["session-digest"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let digest = fs::read_to_string(root.join("memory/logs/session-digest.md")).unwrap();
    assert!(digest.contains("Mine session"), "{digest}");
    assert!(!digest.contains("Theirs session"), "{digest}");
    let _ = fs::remove_dir_all(&root);
    let _ = fs::remove_dir_all(&home);
}

#[test]
fn the_reports_agree_on_a_session_whose_events_start_late() {
    let root = temp("parity");
    fs::create_dir_all(root.join("scripts")).unwrap();
    let checker = root.join("scripts/check-memory-index.sh");
    fs::write(&checker, "#!/usr/bin/env bash\nexit 0\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&checker, fs::Permissions::from_mode(0o755)).unwrap();
    }
    let home = temp("parity-home");
    fs::create_dir_all(root.join("docs")).unwrap();
    let mut body = String::new();
    // More than 200,000 characters of filler before the first recognised event.
    for i in 0..700 {
        body.push_str(&format!(
            "{{\"type\":\"filler\",\"text\":\"{i:04} {}\"}}\n",
            "x".repeat(320)
        ));
    }
    body.push_str("{\"createdAt\":1794796632985,\"type\":\"request/header\"}\n");
    body.push_str("{\"type\":\"session/title\",\"data\":{\"title\":\"Late title session\"}}\n");
    fs::create_dir_all(
        home.join("sessions")
            .join(ws_key(&root))
            .join("session-late"),
    )
    .unwrap();
    fs::write(
        home.join("sessions")
            .join(ws_key(&root))
            .join("session-late/session.v4.jsonl"),
        body,
    )
    .unwrap();

    let out = run(&root, &home, &["session-index"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let index = fs::read_to_string(root.join("docs/session-index.md")).unwrap();
    assert!(index.contains("Late title session"), "{index}");

    let out = run(&root, &home, &["session-digest"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let digest = fs::read_to_string(root.join("memory/logs/session-digest.md")).unwrap();
    assert!(digest.contains("Late title session"), "{digest}");
    let _ = fs::remove_dir_all(&root);
    let _ = fs::remove_dir_all(&home);
}

/// A root with the finder stub and (optionally) a code-map stub that either answers or misses.
/// Both stubs record their arguments, so a test can prove which one was asked.
fn find_fixture(label: &str, map: Option<&str>) -> (PathBuf, PathBuf) {
    let root = temp(label);
    let home = temp(&format!("{label}-home"));
    for p in [
        "memory/logs/session-digest.md",
        "memory/logs/memento-export.md",
        "memory/logs/find-index.json",
    ] {
        fs::create_dir_all(root.join(p).parent().unwrap()).unwrap();
        fs::write(root.join(p), "stub\n").unwrap();
    }
    fs::create_dir_all(root.join("bin")).unwrap();
    let stub = root.join("bin/dsh-belfind");
    fs::write(
        &stub,
        "#!/usr/bin/env bash\nprintf '%s\\n' \"$@\" > \"$(dirname \"$0\")/finder-args.txt\"\n",
    )
    .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&stub, fs::Permissions::from_mode(0o755)).unwrap();
    }
    if let Some(body) = map {
        fs::create_dir_all(root.join("scripts")).unwrap();
        let script = root.join("scripts/graphify.sh");
        fs::write(
            &script,
            format!(
                "#!/usr/bin/env bash\nprintf '%s\\n' \"$@\" > \"$(dirname \"$0\")/map-args.txt\"\n{body}"
            ),
        )
        .unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
        }
    }
    (root, home)
}

fn asker(root: &Path, name: &str) -> Option<String> {
    fs::read_to_string(root.join(name)).ok()
}

// The map answers a symbol question in a line; the text index is for prose. Ask the cheap one
// first, and only fall back when it genuinely cannot answer.
#[test]
fn find_asks_the_code_map_for_a_symbol_and_falls_back_when_it_misses() {
    if !optimisemd_core::util::shell_available() {
        return no_shell("find routing a symbol to the code map");
    }
    // The map knows the name: answer it, and never touch the text index.
    let (root, home) = find_fixture(
        "route-hit",
        Some("echo 'scripts/commit.sh:34  locked_paths() { :; }'\nexit 0\n"),
    );
    let out = run(&root, &home, &["find", "locked_paths"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let said = String::from_utf8_lossy(&out.stdout);
    assert!(said.contains("scripts/commit.sh:34"), "{said}");
    assert_eq!(
        asker(&root, "scripts/map-args.txt")
            .as_deref()
            .map(|a| a.lines().collect::<Vec<_>>()),
        Some(vec!["def", "locked_paths"]),
        "a bare symbol is a definition lookup"
    );
    assert!(
        asker(&root, "bin/finder-args.txt").is_none(),
        "an answered symbol must not also cost a text search"
    );
    let _ = fs::remove_dir_all(&root);
    let _ = fs::remove_dir_all(&home);

    // "who calls X" asks a different question; a refusal (exit 4) falls through to the text index.
    let (root, home) = find_fixture(
        "route-miss",
        Some("echo \"not found: no symbol matching '$2'\"\nexit 4\n"),
    );
    let out = run(&root, &home, &["find", "who", "calls", "locked_paths"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        asker(&root, "scripts/map-args.txt")
            .as_deref()
            .map(|a| a.lines().collect::<Vec<_>>()),
        Some(vec!["callers", "locked_paths"])
    );
    assert_eq!(
        asker(&root, "bin/finder-args.txt")
            .as_deref()
            .map(|a| a.lines().collect::<Vec<_>>()),
        Some(vec!["find", "who", "calls", "locked_paths"]),
        "a map miss must fall back to the text index, not fail"
    );
    let _ = fs::remove_dir_all(&root);
    let _ = fs::remove_dir_all(&home);

    // A question in plain words is a document question: the map is never asked.
    let (root, home) = find_fixture("route-prose", Some("echo 'should not be asked'\nexit 0\n"));
    let out = run(
        &root,
        &home,
        &["find", "what", "does", "the", "bas", "runbook", "say"],
    );
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        asker(&root, "scripts/map-args.txt").is_none(),
        "prose must not be sent to the code map"
    );
    assert_eq!(
        asker(&root, "bin/finder-args.txt")
            .as_deref()
            .map(|a| a.lines().collect::<Vec<_>>()),
        Some(vec!["find", "what", "does", "the", "bas", "runbook", "say"])
    );
    let _ = fs::remove_dir_all(&root);
    let _ = fs::remove_dir_all(&home);
}

// Each source can be asked alone. --docs keeps the graph out of the answer entirely; --code
// refuses rather than quietly answering from somewhere else.
#[test]
fn find_can_be_pinned_to_one_source() {
    if !optimisemd_core::util::shell_available() {
        return no_shell("find pinning to one source");
    }
    let (root, home) = find_fixture(
        "pin-docs",
        Some("echo 'scripts/commit.sh:34  locked_paths() { :; }'\nexit 0\n"),
    );
    let out = run(&root, &home, &["find", "--docs", "locked_paths"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        asker(&root, "scripts/map-args.txt").is_none(),
        "--docs must never ask the code map"
    );
    assert_eq!(
        asker(&root, "bin/finder-args.txt")
            .as_deref()
            .map(|a| a.lines().collect::<Vec<_>>()),
        Some(vec!["find", "locked_paths"])
    );
    let _ = fs::remove_dir_all(&root);
    let _ = fs::remove_dir_all(&home);

    // --code with a question: refused, and nothing is asked on the owner's behalf.
    let (root, home) = find_fixture(
        "pin-code-prose",
        Some("echo 'scripts/commit.sh:34  locked_paths() { :; }'\nexit 0\n"),
    );
    let out = run(
        &root,
        &home,
        &["find", "--code", "how", "do", "i", "finalise", "a", "bas"],
    );
    assert_eq!(out.status.code(), Some(4));
    assert!(asker(&root, "scripts/map-args.txt").is_none());
    assert!(asker(&root, "bin/finder-args.txt").is_none());
    let _ = fs::remove_dir_all(&root);
    let _ = fs::remove_dir_all(&home);

    // --code with a symbol the map does not know: refused, not silently searched as text.
    let (root, home) = find_fixture(
        "pin-code-miss",
        Some("echo \"not found: no symbol matching '$2'\"\nexit 4\n"),
    );
    let out = run(&root, &home, &["find", "--code", "NoSuchSymbolXyz"]);
    assert_eq!(out.status.code(), Some(4));
    assert!(asker(&root, "bin/finder-args.txt").is_none());
    let _ = fs::remove_dir_all(&root);
    let _ = fs::remove_dir_all(&home);
}

// The document map is an optional layer: nothing that reads memories may be stopped by a map that is
// missing, broken or refuses to run. A failed sync is a warning and a successful exit.
#[test]
fn graph_sync_never_fails_the_command_when_the_map_does() {
    if !optimisemd_core::util::shell_available() {
        return no_shell("graph sync surviving a broken map script");
    }
    let root = temp("sync-broken");
    let home = temp("sync-broken-home");
    fs::create_dir_all(root.join("scripts")).unwrap();
    let script = root.join("scripts/graphify.sh");
    fs::write(
        &script,
        "#!/bin/sh\necho 'notes sync: extraction failed' >&2\nexit 3\n",
    )
    .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
    }
    let out = run(&root, &home, &["graph-sync"]);
    assert!(
        out.status.success(),
        "a failed sync must not fail the command: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(said.contains("the map layer stopped (exit 3)"), "{said}");
    assert!(said.contains("memories are unaffected"), "{said}");
    let _ = fs::remove_dir_all(&root);
    let _ = fs::remove_dir_all(&home);

    // No wrapper at all (a fresh clone, a machine without the document layer): say so, exit 0.
    let root = temp("sync-absent");
    let home = temp("sync-absent-home");
    let out = run(&root, &home, &["graph-sync", "--all"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(said.contains("no scripts/graphify.sh here"), "{said}");
    let _ = fs::remove_dir_all(&root);
    let _ = fs::remove_dir_all(&home);
}

#[test]
fn tier0_add_defaults_to_the_workspace_that_runs_it() {
    let root = temp("tier0-add-ws");
    let home = temp("tier0-add-ws-home");
    let out = run(
        &root,
        &home,
        &[
            "tier0",
            "add",
            "--text",
            "a note from this workspace",
            "--source",
            "test",
        ],
    );
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let store = store_at(&home);
    let entries = store.list_entries().unwrap();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].workspace_key, root.to_string_lossy());
    assert!(store
        .snapshot(&root.to_string_lossy(), "")
        .unwrap()
        .contains("a note from this workspace"));
    let _ = fs::remove_dir_all(&root);
    let _ = fs::remove_dir_all(&home);
}

#[test]
fn tier0_merge_keeps_the_location_its_visible_notes_shared() {
    let root = temp("tier0-merge-location");
    let home = temp("tier0-merge-location-home");
    let ws = root.to_string_lossy().to_string();
    {
        let store = store_at(&home);
        store
            .add(
                "agent",
                "workspace",
                "alpha one",
                &[],
                "test",
                &ws,
                "preset",
                "",
            )
            .unwrap();
        store
            .add(
                "agent",
                "workspace",
                "alpha two",
                &[],
                "test",
                &ws,
                "preset",
                "",
            )
            .unwrap();
    }
    let out = run(
        &root,
        &home,
        &[
            "tier0",
            "merge",
            "--track",
            "agent",
            "--scope",
            "workspace",
            "--match",
            "alpha one",
            "--match",
            "alpha two",
            "--text",
            "combined alpha",
        ],
    );
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let store = store_at(&home);
    let entries = store.list_entries().unwrap();
    let merged = entries
        .iter()
        .find(|e| e.text == "combined alpha")
        .expect("the merged note exists");
    assert_eq!(merged.workspace_key, ws);
    assert_eq!(merged.agent_key, "preset");
    assert!(store
        .snapshot(&ws, "preset")
        .unwrap()
        .contains("combined alpha"));
    let _ = fs::remove_dir_all(&root);
    let _ = fs::remove_dir_all(&home);
}

#[test]
fn tier0_merge_refuses_mixed_locations_without_a_destination() {
    let root = temp("tier0-merge-mixed");
    let home = temp("tier0-merge-mixed-home");
    let ws_a = root.join("a").to_string_lossy().to_string();
    let ws_b = root.join("b").to_string_lossy().to_string();
    {
        let store = store_at(&home);
        store
            .add(
                "agent",
                "workspace",
                "unique one",
                &[],
                "test",
                &ws_a,
                "preset",
                "",
            )
            .unwrap();
        store
            .add(
                "agent",
                "workspace",
                "unique two",
                &[],
                "test",
                &ws_b,
                "preset",
                "",
            )
            .unwrap();
    }
    let out = run(
        &root,
        &home,
        &[
            "tier0",
            "merge",
            "--track",
            "agent",
            "--scope",
            "workspace",
            "--match",
            "unique one",
            "--match",
            "unique two",
            "--text",
            "combined",
        ],
    );
    assert!(
        !out.status.success(),
        "a merge across different workspaces must be refused"
    );
    let said = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(said.contains("workspace"), "{said}");
    let store = store_at(&home);
    let entries = store.list_entries().unwrap();
    assert_eq!(entries.len(), 2, "a refused merge changes nothing");
    assert!(!entries.iter().any(|e| e.text == "combined"));
    let _ = fs::remove_dir_all(&root);
    let _ = fs::remove_dir_all(&home);
}

#[test]
fn tier0_merge_honours_an_explicit_destination() {
    let root = temp("tier0-merge-destination");
    let home = temp("tier0-merge-destination-home");
    let ws_a = root.join("a").to_string_lossy().to_string();
    let ws_b = root.join("b").to_string_lossy().to_string();
    {
        let store = store_at(&home);
        store
            .add(
                "agent",
                "workspace",
                "target one",
                &[],
                "test",
                &ws_a,
                "preset",
                "",
            )
            .unwrap();
        store
            .add(
                "agent",
                "workspace",
                "target two",
                &[],
                "test",
                &ws_a,
                "preset",
                "",
            )
            .unwrap();
        store
            .add(
                "agent",
                "workspace",
                "target one other",
                &[],
                "test",
                &ws_b,
                "preset",
                "",
            )
            .unwrap();
        store
            .add(
                "agent",
                "workspace",
                "target two other",
                &[],
                "test",
                &ws_b,
                "preset",
                "",
            )
            .unwrap();
    }
    let out = run(
        &root,
        &home,
        &[
            "tier0",
            "merge",
            "--track",
            "agent",
            "--scope",
            "workspace",
            "--workspace",
            &ws_a,
            "--agent",
            "preset",
            "--match",
            "target one",
            "--match",
            "target two",
            "--text",
            "combined",
        ],
    );
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let store = store_at(&home);
    let entries = store.list_entries().unwrap();
    let merged = entries
        .iter()
        .find(|e| e.text == "combined")
        .expect("the merged note exists");
    assert_eq!(merged.workspace_key, ws_a);
    assert_eq!(merged.agent_key, "preset");
    assert!(entries.iter().any(|e| e.text == "target one other"));
    let _ = fs::remove_dir_all(&root);
    let _ = fs::remove_dir_all(&home);
}
