//! The four report commands, run as a session runs them: the built binary, a workspace, and a fixture DSH_HOME.
//!
//! These exist because the report commands had no test at all, and the 0.4.0 port emptied the session index for three
//! nights while every helper stayed green. Each test below goes through `main` — including the root canonicalisation —
//! so deleting that call fails a test instead of silently emptying the index.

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
    let dir =
        std::env::temp_dir().join(format!("optimisemd-it-{}-{label}-{n}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("scripts")).unwrap();
    let checker = dir.join("scripts/check-memory-index.sh");
    fs::write(&checker, "#!/usr/bin/env bash\nexit 0\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&checker, fs::Permissions::from_mode(0o755)).unwrap();
    }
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

fn transcript(dir: &Path, body: &str) {
    fs::create_dir_all(dir).unwrap();
    fs::write(dir.join("session.v4.jsonl"), body).unwrap();
}

fn git(root: &Path, args: &[&str]) {
    let out = Command::new("git")
        .args(["-c", "user.name=test", "-c", "user.email=test@example.com"])
        .args(args)
        .current_dir(root)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {:?}: {}",
        args,
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn session_index_finds_this_workspace_from_the_default_root() {
    let root = temp("index");
    fs::create_dir_all(root.join("docs")).unwrap();
    let home = temp("index-home");
    transcript(
        &home
            .join("sessions")
            .join(ws_key(&root))
            .join("session-abc"),
        "{\"createdAt\":1794796632985,\"type\":\"request/header\"}\n\
         {\"type\":\"session/title\",\"data\":{\"title\":\"The provider title\"}}\n",
    );
    let out = run(&root, &home, &["session-index"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let report = fs::read_to_string(root.join("docs/session-index.md")).unwrap();
    assert!(report.contains("The provider title"), "{report}");
    assert!(report.contains("**1 sessions**"), "{report}");
}

#[test]
fn session_index_refuses_to_write_an_empty_index() {
    let root = temp("index-empty");
    fs::create_dir_all(root.join("docs")).unwrap();
    let home = temp("index-empty-home");
    let out = run(&root, &home, &["session-index"]);
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("no sessions"));
    assert!(!root.join("docs/session-index.md").exists());
}

#[test]
fn digest_is_workspace_scoped_and_reads_the_archive() {
    let root = temp("digest");
    let home = temp("digest-home");
    let ws = ws_key(&root);
    let live = "{\"type\":\"session/title\",\"data\":{\"title\":\"Live title\"}}\n\
                {\"type\":\"user/message\",\"data\":{\"content\":[{\"type\":\"text\",\
                \"text\":\"How do I send a file in an email with the rig, plainly\"}]}}\n";
    transcript(&home.join("sessions").join(&ws).join("session-live"), live);
    transcript(
        &home.join("sessions-archive").join(&ws).join("session-arch"),
        "{\"type\":\"session/title\",\"data\":{\"title\":\"Archived title\"}}\n\
         {\"type\":\"user/message\",\"data\":{\"content\":[{\"type\":\"text\",\
         \"text\":\"An archived question about the drawing redraw\"}]}}\n",
    );
    transcript(
        &home
            .join("sessions")
            .join("--other--")
            .join("session-other"),
        "{\"type\":\"session/title\",\"data\":{\"title\":\"Other workspace\"}}\n",
    );
    let out = run(&root, &home, &["session-digest"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let digest = fs::read_to_string(root.join("memory/logs/session-digest.md")).unwrap();
    assert!(digest.contains("Live title"), "{digest}");
    assert!(digest.contains("Archived title"), "{digest}");
    assert!(!digest.contains("Other workspace"), "{digest}");
}

#[test]
fn digest_cuts_the_question_before_the_runtime_reminder() {
    let root = temp("digest-noise");
    let home = temp("digest-noise-home");
    let ws = ws_key(&root);
    transcript(
        &home.join("sessions").join(&ws).join("session-noise"),
        "{\"type\":\"user/message\",\"data\":{\"content\":[{\"type\":\"text\",\
         \"text\":\"Do the thing with the widget\\n\\nTime sampled while preparing turn 1, step 1: 2026-11-16\"}]}}\n",
    );
    let out = run(&root, &home, &["session-digest"]);
    assert!(out.status.success());
    let digest = fs::read_to_string(root.join("memory/logs/session-digest.md")).unwrap();
    assert!(digest.contains("Do the thing with the widget"), "{digest}");
    assert!(!digest.contains("Time sampled"), "{digest}");
}

#[test]
fn digest_skips_harness_notice_messages() {
    let root = temp("digest-notice");
    let home = temp("digest-notice-home");
    let ws = ws_key(&root);
    transcript(
        &home.join("sessions").join(&ws).join("session-notice"),
        "{\"type\":\"session/title\",\"data\":{\"title\":\"A real session\"}}\n\
         {\"type\":\"user/message\",\"data\":{\"source\":{\"kind\":\"dsh-doublecheck\",\"form\":\"notice\"},\
         \"content\":[{\"type\":\"text\",\"text\":\"Red/green discipline: no failing test is on record\"}]}}\n\
         {\"type\":\"user/message\",\"data\":{\"content\":[{\"type\":\"text\",\
         \"text\":\"A real question about the widget and the email rig\"}]}}\n",
    );
    let out = run(&root, &home, &["session-digest"]);
    assert!(out.status.success());
    let digest = fs::read_to_string(root.join("memory/logs/session-digest.md")).unwrap();
    assert!(digest.contains("A real question"), "{digest}");
    assert!(!digest.contains("Red/green discipline"), "{digest}");
}

#[test]
fn session_index_skips_a_malformed_transcript_beside_a_good_one() {
    let root = temp("index-malformed");
    fs::create_dir_all(root.join("docs")).unwrap();
    let home = temp("index-malformed-home");
    let ws = ws_key(&root);
    transcript(
        &home.join("sessions").join(&ws).join("session-bad"),
        "this is not a transcript at all\n",
    );
    transcript(
        &home.join("sessions").join(&ws).join("session-good"),
        "{\"createdAt\":1794796632985,\"type\":\"request/header\"}\n\
         {\"type\":\"session/title\",\"data\":{\"title\":\"The good title\"}}\n",
    );
    let out = run(&root, &home, &["session-index"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let report = fs::read_to_string(root.join("docs/session-index.md")).unwrap();
    assert!(report.contains("**1 sessions**"), "{report}");
    assert!(report.contains("The good title"), "{report}");
}

#[test]
fn digest_includes_a_session_with_no_question_or_title() {
    let root = temp("digest-notitle");
    let home = temp("digest-notitle-home");
    let ws = ws_key(&root);
    transcript(
        &home
            .join("sessions")
            .join(&ws)
            .join("2222bbbb-3333-4444-5555-666666666666"),
        "{\"createdAt\":1794796632985,\"type\":\"request/header\"}\n",
    );
    let out = run(&root, &home, &["session-digest"]);
    assert!(out.status.success());
    let digest = fs::read_to_string(root.join("memory/logs/session-digest.md")).unwrap();
    assert!(digest.contains("2222bbbb"), "{digest}");
}

#[test]
fn digest_skips_a_plugin_notice() {
    let root = temp("digest-plugin");
    let home = temp("digest-plugin-home");
    let ws = ws_key(&root);
    transcript(
        &home.join("sessions").join(&ws).join("session-plugin"),
        "{\"type\":\"session/title\",\"data\":{\"title\":\"A real session\"}}\n\
         {\"type\":\"user/message\",\"data\":{\"source\":{\"kind\":\"plugin\"},\
         \"content\":[{\"type\":\"text\",\"text\":\"The approval policy changed from \\\"ask\\\" to \\\"never\\\"\"}]}}\n\
         {\"type\":\"user/message\",\"data\":{\"content\":[{\"type\":\"text\",\
         \"text\":\"A real question about the approval policy and the rig\"}]}}\n",
    );
    let out = run(&root, &home, &["session-digest"]);
    assert!(out.status.success());
    let digest = fs::read_to_string(root.join("memory/logs/session-digest.md")).unwrap();
    assert!(
        digest.contains("A real question about the approval"),
        "{digest}"
    );
    assert!(!digest.contains("The approval policy changed"), "{digest}");
}

#[test]
fn slim_measures_characters_in_a_fixture_workspace() {
    let root = temp("slim");
    fs::create_dir_all(root.join("docs")).unwrap();
    fs::create_dir_all(root.join("scripts")).unwrap();
    fs::write(
        root.join("scripts/check-context-files.sh"),
        "#!/usr/bin/env bash\nBUDGETS_BLOCK=$(cat <<'BUDGETS'\n('AGENTS.md', 150, 20000)\nBUDGETS\n)\n",
    )
    .unwrap();
    git(&root, &["init", "-q"]);
    fs::write(root.join("AGENTS.md"), "a—b\n").unwrap();
    git(&root, &["add", "-A"]);
    git(&root, &["commit", "-q", "-m", "base"]);
    fs::write(root.join("AGENTS.md"), "a—bc\n").unwrap();
    let home = temp("slim-home");
    let out = run(&root, &home, &["slim"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("cut in place"), "{stdout}");
    let report = fs::read_to_string(root.join("docs/md-slimming-report.md")).unwrap();
    assert!(report.contains("AGENTS.md"), "{report}");
    assert!(report.contains("cut in place"), "{report}");
}

#[test]
fn slim_expands_wildcard_budgets_and_fails_an_over_budget_part() {
    let root = temp("slim-families");
    fs::create_dir_all(root.join("docs/lessons")).unwrap();
    fs::create_dir_all(root.join("docs/hard-won")).unwrap();
    fs::write(
        root.join("scripts/check-context-files.sh"),
        "#!/usr/bin/env bash\nBUDGETS_BLOCK=$(cat <<'BUDGETS'\n('docs/change-process.md', 250, 20000),\n('docs/lessons/*.md', 250, 20),\n('docs/hard-won/*.md', 60, 30),\n('docs/hard-won/02-sealed.md', 60, 60),\nBUDGETS\n)\n",
    )
    .unwrap();
    fs::write(root.join("docs/lessons/01-a.md"), "lesson one\n").unwrap();
    fs::write(root.join("docs/lessons/02-b.md"), "lesson two\n").unwrap();
    fs::write(root.join("docs/hard-won/01-a.md"), "trap one\n").unwrap();
    fs::write(
        root.join("docs/hard-won/02-sealed.md"),
        "sealed history that exceeds the family cap\n",
    )
    .unwrap();
    git(&root, &["init", "-q"]);
    git(&root, &["add", "-A"]);
    git(&root, &["commit", "-q", "-m", "base"]);
    let home = temp("slim-families-home");
    let out = run(&root, &home, &["slim"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("4 files measured"), "{stdout}");
    let report = fs::read_to_string(root.join("docs/md-slimming-report.md")).unwrap();
    for file in [
        "docs/lessons/01-a.md",
        "docs/lessons/02-b.md",
        "docs/hard-won/01-a.md",
        "docs/hard-won/02-sealed.md",
    ] {
        assert!(
            report.contains(&format!("`{file}`")),
            "{file} missing from report:\n{report}"
        );
    }
    assert!(!report.contains("`docs/lessons/*.md`"), "{report}");
    let lesson = report
        .lines()
        .find(|line| line.contains("`docs/lessons/01-a.md`"))
        .unwrap();
    assert!(lesson.contains("| 20 | 55% |"), "{lesson}");
    let hard_won = report
        .lines()
        .find(|line| line.contains("`docs/hard-won/01-a.md`"))
        .unwrap();
    assert!(hard_won.contains("| 30 | 30% |"), "{hard_won}");
    let sealed = report
        .lines()
        .find(|line| line.contains("`docs/hard-won/02-sealed.md`"))
        .unwrap();
    assert!(
        sealed.contains("| 60 | 71% |"),
        "the explicit row should win over the family cap: {sealed}"
    );

    fs::write(
        root.join("docs/lessons/01-a.md"),
        "lesson one is now over the twenty character cap\n",
    )
    .unwrap();
    let out = run(&root, &home, &["slim"]);
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(!out.status.success(), "{stdout}");
    assert!(stdout.contains("1 over budget"), "{stdout}");
    assert!(
        stdout.contains("over budget: docs/lessons/01-a.md"),
        "{stdout}"
    );
    let report = fs::read_to_string(root.join("docs/md-slimming-report.md")).unwrap();
    let lesson = report
        .lines()
        .find(|line| line.contains("`docs/lessons/01-a.md`"))
        .unwrap();
    assert!(lesson.contains("**over**"), "{lesson}");
}

#[test]
fn digest_reads_a_spliced_question_and_drops_a_spliced_notice() {
    let root = temp("digest-spliced");
    let home = temp("digest-spliced-home");
    let ws = ws_key(&root);
    transcript(
        &home.join("sessions").join(&ws).join("session-spliced"),
        "{\"type\":\"agent/inbox/spliced\",\"data\":{\"inserted\":[\
         {\"content\":[{\"type\":\"text\",\"text\":\"A spliced question about telegram messages and the builder\"}],\
         \"source\":{\"kind\":\"agent\",\"form\":\"question\"}},\
         {\"content\":[{\"type\":\"text\",\"text\":\"Red/green discipline: no failing test is on record\"}],\
         \"source\":{\"kind\":\"dsh-doublecheck\",\"form\":\"notice\"}}]}}\n",
    );
    let out = run(&root, &home, &["session-digest"]);
    assert!(out.status.success());
    let digest = fs::read_to_string(root.join("memory/logs/session-digest.md")).unwrap();
    assert!(
        digest.contains("A spliced question about telegram"),
        "{digest}"
    );
    assert!(!digest.contains("Red/green discipline"), "{digest}");
}

#[test]
fn session_index_skips_a_json_transcript_with_no_session_event() {
    let root = temp("index-junk");
    fs::create_dir_all(root.join("docs")).unwrap();
    let home = temp("index-junk-home");
    let ws = ws_key(&root);
    transcript(
        &home.join("sessions").join(&ws).join("session-junk"),
        "{\"type\":\"garbage\"}\n",
    );
    transcript(
        &home.join("sessions").join(&ws).join("session-good"),
        "{\"createdAt\":1794796632985,\"type\":\"request/header\"}\n\
         {\"type\":\"session/title\",\"data\":{\"title\":\"The good title\"}}\n",
    );
    let out = run(&root, &home, &["session-index"]);
    assert!(out.status.success());
    let report = fs::read_to_string(root.join("docs/session-index.md")).unwrap();
    assert!(report.contains("**1 sessions**"), "{report}");
    assert!(!report.contains("(untitled)"), "{report}");
}

#[test]
fn log_index_refuses_a_missing_memory_directory() {
    let root = temp("log-missing");
    fs::create_dir_all(root.join("docs")).unwrap();
    let home = temp("log-missing-home");
    let out = run(&root, &home, &["log-index"]);
    assert!(!out.status.success());
    assert!(!root.join("docs/memory-log-index.md").exists());
}

#[test]
fn session_commits_refuses_when_git_cannot_read_the_repository() {
    let root = temp("commits-norepo");
    fs::create_dir_all(root.join("docs")).unwrap();
    fs::write(
        root.join("docs/session-index.md"),
        "| # | Started | Session | Parent | Title | Size | Lines |\n\
         |---|---|---|---|---|---|---|\n\
         | 1 | 2026-11-16 10:00 | `abcdef12` |  | A title | 1 KB | 1 |\n",
    )
    .unwrap();
    let home = temp("commits-norepo-home");
    let out = run(&root, &home, &["session-commits"]);
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("git log failed"));
    assert!(!root.join("docs/session-commits.md").exists());
}

#[test]
fn session_commits_counts_unjoined_commits_when_there_are_no_trailers() {
    let root = temp("commits-unjoined");
    fs::create_dir_all(root.join("docs")).unwrap();
    fs::write(
        root.join("docs/session-index.md"),
        "| # | Started | Session | Parent | Title | Size | Lines |\n\
         |---|---|---|---|---|---|---|\n\
         | 1 | 2026-11-16 10:00 | `abcdef12` |  | A title | 1 KB | 1 |\n",
    )
    .unwrap();
    git(&root, &["init", "-q"]);
    fs::write(root.join("a.txt"), "a").unwrap();
    git(&root, &["add", "a.txt"]);
    git(&root, &["commit", "-q", "-m", "work without a session"]);
    let home = temp("commits-unjoined-home");
    let out = run(&root, &home, &["session-commits", "--days", "30"]);
    assert!(out.status.success());
    let report = fs::read_to_string(root.join("docs/session-commits.md")).unwrap();
    assert!(report.contains("1 unjoined"), "{report}");
    assert!(report.contains("0 sessions joined"), "{report}");
}

#[test]
fn digest_rows_carry_the_id_from_a_plain_session_folder() {
    let root = temp("digest-id");
    let home = temp("digest-id-home");
    let ws = ws_key(&root);
    transcript(
        &home
            .join("sessions")
            .join(&ws)
            .join("1111aaaa-2222-3333-4444-555555555555"),
        "{\"type\":\"session/title\",\"data\":{\"title\":\"Plain folder title\"}}\n\
         {\"type\":\"user/message\",\"data\":{\"content\":[{\"type\":\"text\",\
         \"text\":\"A question about the plain folder session id\"}]}}\n",
    );
    let out = run(&root, &home, &["session-digest"]);
    assert!(out.status.success());
    let digest = fs::read_to_string(root.join("memory/logs/session-digest.md")).unwrap();
    assert!(digest.contains("1111aaaa"), "{digest}");
}

#[test]
fn session_commits_labels_a_joined_session_missing_from_the_index() {
    let root = temp("commits-missing");
    fs::create_dir_all(root.join("docs")).unwrap();
    fs::write(
        root.join("docs/session-index.md"),
        "| # | Started | Session | Parent | Title | Size | Lines |\n\
         |---|---|---|---|---|---|---|\n\
         | 1 | 2026-11-16 10:00 | `deadbeef` |  | Another session | 1 KB | 1 |\n",
    )
    .unwrap();
    git(&root, &["init", "-q"]);
    fs::write(root.join("a.txt"), "a").unwrap();
    git(&root, &["add", "a.txt"]);
    git(
        &root,
        &[
            "commit",
            "-q",
            "-m",
            "First work\n\nDsh-Session: abcdef12-3456",
        ],
    );
    let home = temp("commits-missing-home");
    let out = run(&root, &home, &["session-commits", "--days", "30"]);
    assert!(out.status.success());
    let report = fs::read_to_string(root.join("docs/session-commits.md")).unwrap();
    assert!(report.contains("(not in the index)"), "{report}");
}

// chmod 000 has no Windows meaning: this refusal is a unix contract.
#[cfg(unix)]
#[test]
fn log_index_refuses_an_unreadable_day_file() {
    use std::os::unix::fs::PermissionsExt;
    let root = temp("log-unreadable");
    fs::create_dir_all(root.join("docs")).unwrap();
    fs::create_dir_all(root.join("memory")).unwrap();
    let day = root.join("memory/2026-01-01.md");
    fs::write(&day, "# 2026-01-01\n\n## A topic\n").unwrap();
    fs::set_permissions(&day, fs::Permissions::from_mode(0o000)).unwrap();
    let home = temp("log-unreadable-home");
    let out = run(&root, &home, &["log-index"]);
    let _ = fs::set_permissions(&day, fs::Permissions::from_mode(0o644));
    assert!(!out.status.success());
    assert!(!root.join("docs/memory-log-index.md").exists());
}

#[test]
fn tier0_history_without_a_store_exits_two() {
    let root = temp("tier0-nostore");
    let home = temp("tier0-nostore-home");
    let out = run(&root, &home, &["tier0", "history"]);
    assert_eq!(out.status.code(), Some(2));
}

#[test]
fn session_index_check_never_writes_and_fails_on_an_empty_index() {
    let root = temp("index-check");
    fs::create_dir_all(root.join("docs")).unwrap();
    let home = temp("index-check-home");
    let out = run(&root, &home, &["session-index", "--check"]);
    assert!(!out.status.success());
    assert!(!root.join("docs/session-index.md").exists());
}

#[test]
fn digest_refuses_an_empty_digest_when_a_transcript_exists() {
    let root = temp("digest-empty");
    let home = temp("digest-empty-home");
    let ws = ws_key(&root);
    transcript(
        &home.join("sessions").join(&ws).join("session-garbage"),
        "not json at all\n",
    );
    let out = run(&root, &home, &["session-digest"]);
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("refusing"));
    assert!(!root.join("memory/logs/session-digest.md").exists());
}

#[test]
fn session_commits_uses_iso_dates_and_labels_machine_commits() {
    let root = temp("commits");
    fs::create_dir_all(root.join("docs")).unwrap();
    fs::write(
        root.join("docs/session-index.md"),
        "| # | Started | Session | Parent | Title | Size | Lines |\n\
         |---|---|---|---|---|---|---|\n\
         | 1 | 2026-11-16 10:00 | `abcdef12` |  | The session title | 1 KB | 1 |\n",
    )
    .unwrap();
    git(&root, &["init", "-q"]);
    fs::write(root.join("a.txt"), "a").unwrap();
    git(&root, &["add", "a.txt"]);
    git(
        &root,
        &[
            "commit",
            "-q",
            "-m",
            "First work\n\nDsh-Session: abcdef12-3456",
        ],
    );
    fs::write(root.join("b.txt"), "b").unwrap();
    git(&root, &["add", "b.txt"]);
    git(
        &root,
        &["commit", "-q", "-m", "Auto backup 2026-11-16 03:00"],
    );
    let home = temp("commits-home");
    let out = run(&root, &home, &["session-commits", "--days", "30"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let report = fs::read_to_string(root.join("docs/session-commits.md")).unwrap();
    assert!(report.contains("The session title"), "{report}");
    assert!(report.contains("1 machine"), "{report}");
    assert!(report.contains("0 unjoined"), "{report}");
    let row = report
        .lines()
        .find(|l| l.contains("The session title"))
        .unwrap();
    assert!(
        row.split('|').nth(4).unwrap().trim().starts_with("20"),
        "the joined date is not ISO: {row}"
    );
}

#[test]
fn session_commits_refuses_an_index_with_no_titles() {
    let root = temp("commits-empty");
    fs::create_dir_all(root.join("docs")).unwrap();
    git(&root, &["init", "-q"]);
    fs::write(root.join("a.txt"), "a").unwrap();
    git(&root, &["add", "a.txt"]);
    git(&root, &["commit", "-q", "-m", "work with no session"]);
    let home = temp("commits-empty-home");
    let out = run(&root, &home, &["session-commits", "--days", "30"]);
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("no titles"));
    assert!(!root.join("docs/session-commits.md").exists());
}

#[test]
fn the_daily_log_index_lists_the_day_and_its_topics() {
    let root = temp("logs");
    fs::create_dir_all(root.join("docs")).unwrap();
    fs::create_dir_all(root.join("memory")).unwrap();
    fs::write(
        root.join("memory/2026-01-01.md"),
        "# 2026-01-01\n\n## A topic worth indexing\n",
    )
    .unwrap();
    let home = temp("logs-home");
    let out = run(&root, &home, &["log-index"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let report = fs::read_to_string(root.join("docs/memory-log-index.md")).unwrap();
    assert!(report.contains("2026-01-01"), "{report}");
    assert!(report.contains("A topic worth indexing"), "{report}");
}

#[test]
fn check_selftest_proves_the_unparseable_row_finding() {
    let root = temp("selftest");
    let home = temp("selftest-home");
    let out = run(&root, &home, &["check", "--selftest"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(String::from_utf8_lossy(&out.stdout).contains("selftest PASS"));
}

#[test]
fn find_runs_the_finder_and_reindexes() {
    if !optimisemd_core::util::shell_available() {
        return no_shell("find running the finder stub");
    }
    let root = temp("find");
    let home = temp("find-home");
    std::fs::create_dir_all(root.join("bin")).unwrap();
    let stub = root.join("bin/dsh-belfind");
    std::fs::write(&stub, "#!/usr/bin/env bash\nprintf 'stub %s\\n' \"$*\"\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&stub, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    std::fs::create_dir_all(root.join("memory/logs")).unwrap();
    for f in ["session-digest.md", "memento-export.md", "find-index.json"] {
        std::fs::write(root.join("memory/logs").join(f), "").unwrap();
    }
    let out = run(&root, &home, &["find", "hello", "world"]);
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.contains("stub find hello world"), "{text}");
    let out = run(&root, &home, &["find", "--reindex"]);
    assert!(String::from_utf8_lossy(&out.stdout).contains("stub index"));
}

// A finder that is only a script (no executable bit on unix, no runnable type on Windows) is run
// through a shell: the direct spawn fails and the fallback must still answer (CI caught this on
// Windows, where a script finder could not be spawned at all).
#[test]
fn find_runs_a_finder_that_is_only_a_script() {
    if !optimisemd_core::util::shell_available() {
        return no_shell("find running a script-only finder");
    }
    let root = temp("find-script-only");
    let home = temp("find-script-only-home");
    std::fs::create_dir_all(root.join("bin")).unwrap();
    // Deliberately no chmod: on unix this is not executable, on Windows it is not runnable.
    std::fs::write(
        root.join("bin/dsh-belfind"),
        "#!/usr/bin/env bash\nprintf 'stub %s\\n' \"$*\"\n",
    )
    .unwrap();
    std::fs::create_dir_all(root.join("memory/logs")).unwrap();
    for f in ["session-digest.md", "memento-export.md", "find-index.json"] {
        std::fs::write(root.join("memory/logs").join(f), "").unwrap();
    }
    let out = run(&root, &home, &["find", "hello", "world"]);
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.contains("stub find hello world"), "{text}");
}

// When no shell can run the finder, the refresh cannot happen: the save must still land, but the
// warning must say the index was not refreshed. A silent skip is how a stale index goes unnoticed.
// Unix-only: on Windows the finder is looked for in fixed Git locations, so the no-shell state
// cannot be produced there (the message itself is not platform-specific).
// A finder that exists, runs and fails leaves the index just as stale as one that cannot start,
// so it must be reported too (v0.4.12: before this, only a spawn error said anything).
#[test]
fn a_finder_that_fails_says_the_index_was_not_refreshed() {
    if !optimisemd_core::util::shell_available() {
        return no_shell("a failing finder");
    }
    let root = temp("refresh-finder-fails");
    let home = temp("refresh-finder-fails-home");
    std::fs::create_dir_all(root.join("bin")).unwrap();
    let finder = root.join("bin/dsh-belfind");
    std::fs::write(&finder, "#!/bin/sh\nexit 3\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&finder, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let out = run(
        &root,
        &home,
        &["tier0", "add", "--text", "hello from a failing finder"],
    );
    assert!(
        out.status.success(),
        "the save itself must still land: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        err.contains("search index was not refreshed") && err.contains("exited with"),
        "a finder that fails must say the index was not refreshed: {err:?}"
    );
}

#[test]
#[cfg(unix)]
fn a_refresh_with_no_shell_says_the_index_was_not_refreshed() {
    let root = temp("refresh-no-shell");
    let home = temp("refresh-no-shell-home");
    std::fs::create_dir_all(root.join("bin")).unwrap();
    // A script only a shell could run, and the shell probe is starved by an empty PATH below.
    std::fs::write(root.join("bin/dsh-belfind"), "#!/bin/sh\nexit 0\n").unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_dsh-optimisemd"))
        .args(["tier0", "add", "--text", "hello with no shell"])
        .current_dir(&root)
        .env("DSH_HOME", &home)
        .env("PATH", home.join("empty-path"))
        .env_remove("SHELL")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "the save itself must still land: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        err.contains("search index was not refreshed"),
        "the skipped refresh must say so: {err:?}"
    );
}

// Every store write refreshes the finder's index. A script-only finder must be refreshed through
// the shell too, and a refresh that cannot run must say so instead of leaving the index stale
// silently (the direct spawn cost exactly that on Windows: error 193, swallowed).
#[test]
fn a_tier0_write_refreshes_through_a_script_only_finder() {
    if !optimisemd_core::util::shell_available() {
        return no_shell("a tier0 write refreshing a script-only finder");
    }
    let root = temp("refresh-script-only");
    let home = temp("refresh-script-only-home");
    std::fs::create_dir_all(root.join("bin")).unwrap();
    // No chmod: on unix this is not executable, on Windows it is not runnable.
    std::fs::write(
        root.join("bin/dsh-belfind"),
        "#!/usr/bin/env bash\nprintf 'ran %s\\n' \"$*\" > \"$(dirname \"$0\")/refresh-ran.txt\"\n",
    )
    .unwrap();
    let out = run(
        &root,
        &home,
        &["tier0", "add", "--text", "hello from the refresh test"],
    );
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let ran = std::fs::read_to_string(root.join("bin/refresh-ran.txt")).unwrap_or_default();
    assert!(
        ran.contains("ran index"),
        "the finder was not refreshed through the shell: {ran:?}"
    );
}

#[test]
fn find_refuses_without_the_finder_binary() {
    let root = temp("find-bare");
    let home = temp("find-bare-home");
    let out = run(&root, &home, &["find", "x"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&out.stderr).contains("no dsh-belfind"));
}

// The historical-name dispatch runs through a symlink, a bash stub and exec permissions: a unix contract. The whole
// test is gated, not just its assertions, so Windows compiles it out instead of counting a vacuous pass (the fifth
// such test, named — the 0.4.12 record counts four and leaves this one unnamed).
#[cfg(unix)]
#[test]
fn the_historical_wrapper_names_dispatch() {
    if !optimisemd_core::util::shell_available() {
        return no_shell("the historical wrapper dispatch");
    }
    let root = temp("alias");
    #[cfg(unix)]
    let home = temp("alias-home");
    std::fs::create_dir_all(root.join("bin")).unwrap();
    let stub = root.join("bin/dsh-belfind");
    std::fs::write(&stub, "#!/usr/bin/env bash\nprintf 'stub %s\\n' \"$*\"\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&stub, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::create_dir_all(root.join("memory/logs")).unwrap();
        for f in ["session-digest.md", "memento-export.md", "find-index.json"] {
            std::fs::write(root.join("memory/logs").join(f), "").unwrap();
        }
        let link = root.join("find.sh");
        std::os::unix::fs::symlink(env!("CARGO_BIN_EXE_dsh-optimisemd"), &link).unwrap();
        let out = std::process::Command::new(&link)
            .arg("hello")
            .current_dir(&root)
            .env("DSH_HOME", &home)
            .output()
            .unwrap();
        assert!(out.status.success());
        assert!(String::from_utf8_lossy(&out.stdout).contains("stub find hello"));
    }
}

#[test]
fn session_commits_marks_a_relay_trailer_as_legacy_without_a_missing_title() {
    let root = temp("commits-relay");
    fs::create_dir_all(root.join("docs")).unwrap();
    fs::write(
        root.join("docs/session-index.md"),
        "| # | Started | Session | Parent | Title | Size | Lines |\n\
         |---|---|---|---|---|---|---|\n\
         | 1 | 2026-11-16 10:00 | `abcdef12` |  | A title | 1 KB | 1 |\n",
    )
    .unwrap();
    git(&root, &["init", "-q"]);
    fs::write(root.join("a.txt"), "a").unwrap();
    git(&root, &["add", "a.txt"]);
    git(
        &root,
        &[
            "commit",
            "-q",
            "-m",
            "work from the relay",
            "-m",
            "Dsh-Session: dsh-im-9",
        ],
    );
    let home = temp("commits-relay-home");
    let out = run(&root, &home, &["session-commits", "--days", "30"]);
    assert!(out.status.success());
    let report = fs::read_to_string(root.join("docs/session-commits.md")).unwrap();
    assert!(
        report.contains("legacy session — no transcript"),
        "{report}"
    );
    assert!(
        !report.contains("no title in docs/session-index.md"),
        "{report}"
    );
}

#[test]
fn session_commits_still_counts_a_harness_session_missing_from_the_index() {
    let root = temp("commits-hexmissing");
    fs::create_dir_all(root.join("docs")).unwrap();
    fs::write(
        root.join("docs/session-index.md"),
        "| # | Started | Session | Parent | Title | Size | Lines |\n\
         |---|---|---|---|---|---|---|\n\
         | 1 | 2026-11-16 10:00 | `abcdef12` |  | A title | 1 KB | 1 |\n",
    )
    .unwrap();
    git(&root, &["init", "-q"]);
    fs::write(root.join("a.txt"), "a").unwrap();
    git(&root, &["add", "a.txt"]);
    git(
        &root,
        &[
            "commit",
            "-q",
            "-m",
            "work from a session the index has not seen",
            "-m",
            "Dsh-Session: 9f9f9f9f",
        ],
    );
    let home = temp("commits-hexmissing-home");
    let out = run(&root, &home, &["session-commits", "--days", "30"]);
    assert!(out.status.success());
    let report = fs::read_to_string(root.join("docs/session-commits.md")).unwrap();
    assert!(
        report.contains("no title in docs/session-index.md"),
        "{report}"
    );
}

#[test]
fn digest_keeps_a_newline_in_a_title_from_injecting_a_row() {
    let root = temp("digest-title-newline");
    fs::create_dir_all(root.join("docs")).unwrap();
    let home = temp("digest-title-newline-home");
    transcript(
        &home
            .join("sessions")
            .join(ws_key(&root))
            .join("session-abc"),
        "{\"createdAt\":1794796632985,\"type\":\"request/header\"}\n\
         {\"type\":\"session/title\",\"data\":{\"title\":\"A title\\n- **fake row\"}}\n",
    );
    let out = run(&root, &home, &["session-digest"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let digest = fs::read_to_string(root.join("memory/logs/session-digest.md")).unwrap();
    let rows = digest.lines().filter(|l| l.starts_with("- **")).count();
    assert_eq!(rows, 1, "a newline in a title must not add a row: {digest}");
    assert!(digest.contains("A title - **fake row"), "{digest}");
    assert!(
        !digest.lines().any(|l| l.starts_with("- **fake row")),
        "{digest}"
    );
}

#[test]
fn digest_dates_do_not_depend_on_a_date_command() {
    let root = temp("digest-no-date");
    fs::create_dir_all(root.join("docs")).unwrap();
    let home = temp("digest-no-date-home");
    transcript(
        &home
            .join("sessions")
            .join(ws_key(&root))
            .join("session-abc"),
        "{\"createdAt\":1794796632985,\"type\":\"request/header\"}\n\
         {\"type\":\"session/title\",\"data\":{\"title\":\"A dated session\"}}\n",
    );
    let empty_path = temp("digest-empty-path");
    // The mandatory checker needs bash; no other command (including date) is on PATH.
    #[cfg(unix)]
    std::os::unix::fs::symlink("/bin/bash", empty_path.join("bash")).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_dsh-optimisemd"))
        .args(["session-digest"])
        .current_dir(&root)
        .env("DSH_HOME", &home)
        .env("PATH", &empty_path)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let digest = fs::read_to_string(root.join("memory/logs/session-digest.md")).unwrap();
    let when = optimisemd_core::local_datetime(1794796632);
    assert!(
        digest.contains(&when),
        "the digest must date the row as {when:?}: {digest}"
    );
}

#[test]
fn a_script_only_finder_answers_find_context_and_baseline() {
    if !optimisemd_core::util::shell_available() {
        return no_shell("script-only finder in context and baseline");
    }
    let root = temp("finder-script-modes");
    let home = temp("finder-script-modes-home");
    std::fs::create_dir_all(root.join("bin")).unwrap();
    std::fs::create_dir_all(root.join("docs")).unwrap();
    std::fs::create_dir_all(root.join("memory/logs")).unwrap();
    std::fs::write(
        root.join("docs/guide.md"),
        "# Guide\n## Rule\nA useful rule.\n",
    )
    .unwrap();
    std::fs::write(root.join("memory/logs/find-index.json"), "{}").unwrap();
    let finder = root.join("bin/dsh-belfind");
    std::fs::write(
        &finder,
        "#!/usr/bin/env bash\nif [ \"$1\" = find ] && [ \"$2\" = --json ]; then printf '%s' '{\"query\":\"useful\",\"results\":[{\"score\":1,\"path\":\"docs/guide.md\",\"heading\":\"Rule\",\"line\":2,\"matched\":\"A useful rule.\",\"snippet\":\"A useful rule.\"}]}'; else printf 'indexed\\n'; fi\n",
    )
    .unwrap();
    let out = run(&root, &home, &["find", "--context", "useful"]);
    assert!(
        out.status.success(),
        "context: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let context: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert!(context["results"][0]["content"]
        .as_str()
        .unwrap()
        .contains("A useful rule."));
    assert_eq!(context["unavailable"].as_array().unwrap().len(), 0);
    let out = run(&root, &home, &["baseline", "--request", "useful"]);
    assert!(
        out.status.success(),
        "baseline: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let baseline: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert!(
        baseline["fixed_requests"][0]["returned_context"][0]["content"]
            .as_str()
            .unwrap()
            .contains("A useful rule.")
    );
    assert_eq!(
        baseline["fixed_requests"][0]["unavailable"]
            .as_array()
            .unwrap()
            .len(),
        0
    );
}
