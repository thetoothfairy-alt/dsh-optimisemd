//! The shared check enforces generated counts, and a refusal rolls the measured block back.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

static NEXT: AtomicUsize = AtomicUsize::new(0);

fn fixture(label: &str) -> (PathBuf, PathBuf) {
    let n = NEXT.fetch_add(1, Ordering::SeqCst);
    let root = std::env::temp_dir().join(format!(
        "optimisemd-counts-gate-{}-{label}-{n}",
        std::process::id()
    ));
    let home = std::env::temp_dir().join(format!(
        "optimisemd-counts-gate-home-{}-{label}-{n}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&root);
    let _ = fs::remove_dir_all(&home);
    for p in ["docs/memory-details", "docs/runbooks", "memory", "scripts"] {
        fs::create_dir_all(root.join(p)).unwrap();
    }
    fs::create_dir_all(&home).unwrap();
    fs::write(root.join("MEMORY.md"), "# MEMORY.md\n\n## Subject facts\n- **A.** (2026-01-01) — `docs/memory-details/01-a.md`\n- **B.** (2026-01-02) — `docs/memory-details/01-a.md`\n- **C.** (2026-01-03) — `docs/memory-details/01-a.md`\n- **D.** (2026-01-04) — `docs/memory-details/02-b.md`\n").unwrap();
    fs::write(root.join("AGENTS.md"), "one\ntwo\n").unwrap();
    fs::write(
        root.join("docs/RULES.md"),
        "| R-1 | a |\n| R-2 | b |\nnot a rule\n",
    )
    .unwrap();
    fs::write(root.join("docs/memory-details/01-a.md"), "# part\n").unwrap();
    fs::write(root.join("docs/memory-details/02-b.md"), "# part\n").unwrap();
    fs::write(root.join("docs/runbooks/r1.md"), "# runbook\n").unwrap();
    fs::write(root.join("memory/2026-01-01.md"), "# day\n").unwrap();
    fs::write(root.join("memory/2026-01-02.md"), "# day\n").unwrap();
    fs::write(
        root.join("scripts/nightly-maintenance.sh"),
        "step \"a\" x\nadvisory_step \"b\" y\nnotstep \"c\"\n",
    )
    .unwrap();
    fs::write(
        root.join("docs/memory-process.md"),
        "# process\n\n<!-- measured:start — stale -->\nold measured block\n<!-- measured:end -->\n",
    )
    .unwrap();
    let checker = root.join("scripts/check-memory-index.sh");
    let binary = env!("CARGO_BIN_EXE_dsh-optimisemd");
    let allow = root.join("allow-test-gate");
    fs::write(&checker, format!("#!/usr/bin/env bash\n\"{binary}\" --root \"{0}\" check \"$@\"\nstatus=$?\nif [ \"$status\" -eq 0 ] && [ ! -f \"{1}\" ]; then echo 'test gate refusal' >&2; exit 1; fi\nexit \"$status\"\n", root.display(), allow.display())).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&checker, fs::Permissions::from_mode(0o755)).unwrap();
    }
    (root, home)
}

fn run(root: &Path, home: &Path, args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_dsh-optimisemd"))
        .args(args)
        .current_dir(root)
        .env("DSH_HOME", home)
        .output()
        .unwrap()
}

#[test]
fn a_refused_counts_write_restores_the_old_block_and_a_later_write_passes_the_shared_check() {
    let (root, home) = fixture("write");
    let doc = root.join("docs/memory-process.md");
    let old = fs::read_to_string(&doc).unwrap();
    let out = run(&root, &home, &["counts", "--write"]);
    assert!(!out.status.success(), "the test gate must refuse: {out:?}");
    assert_eq!(
        fs::read_to_string(&doc).unwrap(),
        old,
        "the old block is restored"
    );
    assert!(!root
        .join("memory/logs/.optimisemd-pending-txn.json")
        .exists());
    fs::write(root.join("allow-test-gate"), "allow\n").unwrap();
    let out = run(&root, &home, &["counts", "--write"]);
    assert!(out.status.success(), "counts write: {out:?}");
    assert_ne!(fs::read_to_string(&doc).unwrap(), old);
    let out = run(&root, &home, &["check"]);
    assert!(
        out.status.success(),
        "the real shared check accepts the new block: {out:?}"
    );
    let _ = fs::remove_dir_all(&root);
    let _ = fs::remove_dir_all(&home);
}
