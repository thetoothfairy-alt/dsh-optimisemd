use optimisemd_core::baseline::measure;
use std::fs;
#[test]
fn baseline_is_stable_and_does_not_claim_prompt_telemetry_or_write() {
    let p = std::env::temp_dir().join(format!("optimisemd-baseline-{}", std::process::id()));
    let _ = fs::remove_dir_all(&p);
    fs::create_dir_all(&p).unwrap();
    fs::write(
        p.join("MEMORY.md"),
        "# Memory\n\n| Fact | Pointer |\n|---|---|\n| a | b |\n",
    )
    .unwrap();
    fs::write(p.join("page.md"), "hello").unwrap();
    let before: Vec<_> = fs::read_dir(&p)
        .unwrap()
        .flatten()
        .map(|e| e.file_name())
        .collect();
    let a = measure(&p);
    let b = measure(&p);
    assert_eq!(a, b);
    assert_eq!(a.prompt_tokens, None);
    assert_eq!(
        a.token_telemetry,
        "unavailable: prompt assembly happens outside optimisemd"
    );
    assert_eq!(a.memory_rows, 2);
    assert_eq!(a.memory_bytes, 49);
    assert_eq!(a.active_markdown_files, 2);
    let after: Vec<_> = fs::read_dir(&p)
        .unwrap()
        .flatten()
        .map(|e| e.file_name())
        .collect();
    assert_eq!(before, after);
    let _ = fs::remove_dir_all(&p);
}
