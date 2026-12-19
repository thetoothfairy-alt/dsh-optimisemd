use optimisemd_core::context::{expand, Response};
use std::fs;
use std::path::PathBuf;

fn fixture(name: &str) -> PathBuf {
    let p = std::env::temp_dir().join(format!("optimisemd-context-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&p);
    fs::create_dir_all(p.join("docs")).unwrap();
    p
}
fn response(path: &str, heading: &str) -> Response {
    Response {
        query: "q".into(),
        results: vec![optimisemd_core::context::Hit {
            score: 1.0,
            path: path.into(),
            heading: heading.into(),
            line: 1,
            matched: "q".into(),
            snippet: "old snippet".into(),
            date: None,
        }],
    }
}
#[test]
fn current_section_expands_without_crossing_a_sibling_heading() {
    let root = fixture("section");
    let path = root.join("docs/a.md");
    fs::write(
        &path,
        "# A\n\n## Rule\nbody here\n### Detail\nmore\n## Next\nsecret next section\n",
    )
    .unwrap();
    let answer = expand(&root, response("docs/a.md", "Rule"));
    assert!(answer.unavailable.is_empty());
    let hit = &answer.results[0];
    let content = hit.content.as_deref().unwrap();
    assert!(
        content.contains("body here")
            && content.contains("### Detail")
            && !content.contains("secret next section")
    );
    assert_eq!(hit.status.as_deref(), Some("current"));
    assert!(hit.chain.is_empty());
    assert!(!hit.truncated);
    let _ = fs::remove_dir_all(&root);
}
#[test]
fn superseded_source_returns_the_successor_section_and_chain() {
    let root = fixture("successor");
    fs::write(root.join("docs/a.md"), "<!-- optimisemd: lifecycle status=superseded successor=docs/b.md -->\n# A\n## Rule\nold wording\n").unwrap();
    fs::write(root.join("docs/b.md"), "# B\n## Rule\nnew wording\n").unwrap();
    let answer = expand(&root, response("docs/a.md", "Rule"));
    let hit = &answer.results[0];
    assert!(hit.content.as_deref().unwrap().contains("new wording"));
    assert_eq!(hit.source_path, "docs/a.md");
    assert_eq!(hit.chain.len(), 1);
    assert_eq!(hit.chain[0].successor.as_deref(), Some("docs/b.md"));
    assert_eq!(hit.availability, "available");
    let _ = fs::remove_dir_all(&root);
}
#[test]
fn missing_target_and_missing_section_are_explicitly_unavailable() {
    let root = fixture("missing");
    fs::write(root.join("docs/a.md"), "<!-- optimisemd: lifecycle status=superseded successor=docs/gone.md -->\n# A\n## Rule\nold\n").unwrap();
    let answer = expand(&root, response("docs/a.md", "Rule"));
    assert!(answer.results.is_empty());
    assert!(answer.unavailable[0].content.is_none());
    assert!(answer.unavailable[0]
        .reason
        .as_deref()
        .unwrap()
        .contains("successor"));
    let answer = expand(&root, response("../outside.md", "Rule"));
    assert!(answer.unavailable[0]
        .reason
        .as_deref()
        .unwrap()
        .contains("invalid-source"));
    let _ = fs::remove_dir_all(&root);
}
#[test]
fn a_marked_current_successor_is_served_instead_of_the_superseded_source() {
    let root = fixture("marked-current");
    fs::create_dir_all(root.join("docs")).unwrap();
    fs::write(root.join("docs/a.md"), "# A\n<!-- optimisemd: lifecycle status=superseded successor=docs/b.md -->\n## Rule\nOLD SUPERSEDED WORDING\n").unwrap();
    fs::write(
        root.join("docs/b.md"),
        "# B\n<!-- optimisemd: lifecycle status=current -->\n## Rule\nCURRENT WORDING\n",
    )
    .unwrap();
    let answer = expand(&root, response("docs/a.md", "Rule"));
    assert_eq!(answer.results.len(), 1);
    let hit = &answer.results[0];
    assert_eq!(hit.availability, "available");
    assert_eq!(hit.status.as_deref(), Some("current"));
    assert!(hit.content.as_deref().unwrap().contains("CURRENT WORDING"));
    assert!(!hit.content.as_deref().unwrap().contains("OLD SUPERSEDED"));
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn a_retired_source_is_not_returned_as_current_content() {
    let root = fixture("retired-source");
    fs::create_dir_all(root.join("docs")).unwrap();
    fs::write(
        root.join("docs/a.md"),
        "# A\n<!-- optimisemd: lifecycle status=retired -->\n## Rule\nRETIRED WORDING\n",
    )
    .unwrap();
    let answer = expand(&root, response("docs/a.md", "Rule"));
    assert!(answer.results.is_empty());
    let hit = &answer.unavailable[0];
    assert!(hit.content.is_none());
    assert!(hit.reason.as_deref().unwrap().contains("retired"));
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn section_expansion_honours_markdown_headings_and_fences() {
    let root = fixture("headings");
    let path = root.join("docs/a.md");
    fs::write(&path, "# Top\n```text\n# Fake\n```\n#NotAHeading\n   # Real\nbody here\n### Detail\nmore\n# Next\noutside\n").unwrap();
    for heading in ["Fake", "NotAHeading"] {
        let answer = expand(&root, response("docs/a.md", heading));
        assert!(!answer.unavailable.is_empty(), "{heading} is not a heading");
    }
    let answer = expand(&root, response("docs/a.md", "Real"));
    assert!(answer.unavailable.is_empty());
    let content = answer.results[0].content.as_deref().unwrap();
    assert!(content.contains("body here"));
    assert!(content.contains("### Detail"));
    assert!(!content.contains("Fake"));
    assert!(!content.contains("outside"));
    let _ = fs::remove_dir_all(&root);
}

#[cfg(unix)]
#[test]
fn context_never_serves_content_through_a_symlink() {
    use std::os::unix::fs::symlink;
    let root = fixture("symlink");
    let outside = root.with_extension("outside");
    fs::create_dir_all(&outside).unwrap();
    fs::write(outside.join("secret.md"), "# Rule\nOUTSIDE CONTENT\n").unwrap();
    symlink(outside.join("secret.md"), root.join("docs/link.md")).unwrap();
    let answer = expand(&root, response("docs/link.md", "Rule"));
    assert!(answer.results.is_empty());
    assert_eq!(answer.unavailable.len(), 1);
    let rendered = serde_json::to_string(&answer).unwrap();
    assert!(!rendered.contains("OUTSIDE CONTENT"));
    let _ = fs::remove_dir_all(&root);
    let _ = fs::remove_dir_all(&outside);
}
