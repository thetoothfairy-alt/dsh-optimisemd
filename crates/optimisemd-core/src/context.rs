//! Read-only, successor-aware expansion of ranked finder sections.
use crate::lifecycle::Record;
use serde::{Deserialize, Serialize};
use std::path::{Component, Path};

#[derive(Debug, Deserialize, Serialize)]
pub struct Hit {
    pub score: f64,
    pub path: String,
    pub heading: String,
    pub line: usize,
    pub matched: String,
    pub snippet: String,
    #[serde(default)]
    pub date: Option<String>,
}
#[derive(Debug, Deserialize, Serialize)]
pub struct Response {
    pub query: String,
    pub results: Vec<Hit>,
}
#[derive(Debug, Serialize)]
pub struct ContextHit {
    pub score: f64,
    pub source_path: String,
    pub heading: String,
    pub matched: String,
    pub date: Option<String>,
    pub content: Option<String>,
    pub availability: &'static str,
    pub reason: Option<String>,
    pub status: Option<String>,
    pub chain: Vec<Record>,
    pub truncated: bool,
}
#[derive(Debug, Serialize)]
pub struct Answer {
    pub query: String,
    pub results: Vec<ContextHit>,
    pub unavailable: Vec<ContextHit>,
}

const LIMIT: usize = 6000;
fn safe(p: &str) -> bool {
    let p = Path::new(p);
    !p.is_absolute()
        && !p.to_string_lossy().contains('\\')
        && p.components().all(|c| matches!(c, Component::Normal(_)))
}
fn atx_heading(line: &str) -> Option<(usize, String)> {
    let indent = line.len() - line.trim_start_matches(' ').len();
    if indent > 3 {
        return None;
    }
    let rest = &line[indent..];
    let level = rest.chars().take_while(|c| *c == '#').count();
    if !(1..=6).contains(&level) {
        return None;
    }
    let after = &rest[level..];
    if !after.is_empty() && !after.starts_with([' ', '\t']) {
        return None;
    }
    Some((level, after.trim().to_string()))
}

/// A fence marker closes only a fence of the same character with at least its opening length.
fn fence_marker(line: &str) -> Option<(char, usize)> {
    let indent = line.len() - line.trim_start_matches(' ').len();
    if indent > 3 {
        return None;
    }
    let rest = &line[indent..];
    let ch = rest.chars().next()?;
    if ch != '`' && ch != '~' {
        return None;
    }
    let count = rest.chars().take_while(|c| *c == ch).count();
    (count >= 3).then_some((ch, count))
}

fn section(text: &str, heading: &str) -> Option<String> {
    let lines: Vec<&str> = text.lines().collect();
    let wanted = heading.trim().trim_start_matches('#').trim();
    let mut headings: Vec<Option<(usize, String)>> = Vec::with_capacity(lines.len());
    let mut fence: Option<(char, usize)> = None;
    for line in &lines {
        let marker = fence_marker(line);
        if let Some((ch, count)) = fence {
            headings.push(None);
            if let Some((close_ch, close_count)) = marker {
                if close_ch == ch && close_count >= count {
                    let indent = line.len() - line.trim_start_matches(' ').len();
                    if line[indent..]
                        .trim_end()
                        .chars()
                        .take_while(|c| *c == ch)
                        .count()
                        == line[indent..].trim_end().len()
                    {
                        fence = None;
                    }
                }
            }
        } else if let Some((ch, count)) = marker {
            if ch == '`' && line.split(ch).nth(1).is_some_and(|info| info.contains('`')) {
                headings.push(atx_heading(line));
            } else {
                headings.push(None);
                fence = Some((ch, count));
            }
        } else {
            headings.push(atx_heading(line));
        }
    }
    let start = headings
        .iter()
        .position(|h| h.as_ref().is_some_and(|(_, title)| title == wanted))?;
    let level = headings[start].as_ref().unwrap().0;
    let mut out = String::new();
    for (line, found) in lines.iter().zip(headings.iter()).skip(start) {
        if !out.is_empty() && found.as_ref().is_some_and(|(n, _)| *n <= level) {
            break;
        }
        out.push_str(line);
        out.push('\n');
    }
    Some(out)
}

fn miss(hit: Hit, code: &'static str, why: String) -> ContextHit {
    ContextHit {
        score: hit.score,
        source_path: hit.path,
        heading: hit.heading,
        matched: hit.matched,
        date: hit.date,
        content: None,
        availability: "unavailable",
        reason: Some(format!("{code}: {why}")),
        status: None,
        chain: vec![],
        truncated: false,
    }
}
pub fn expand(root: &Path, response: Response) -> Answer {
    let mut good = Vec::new();
    let mut bad = Vec::new();
    for hit in response.results {
        if !safe(&hit.path) {
            bad.push(miss(
                hit,
                "invalid-source",
                "finder returned a path outside the workspace".into(),
            ));
            continue;
        }
        let chain = match crate::lifecycle::resolution(root, &hit.path) {
            Ok(c) => c,
            Err(e) => {
                bad.push(miss(hit, "lifecycle", e));
                continue;
            }
        };
        // The resolved record decides what may be served. A marked-current successor has no
        // successor of its own, so serve that file. Retired content is not current knowledge.
        let (path, status) = match chain.last() {
            Some(record) if record.status == "retired" => {
                bad.push(miss(
                    hit,
                    "retired",
                    "the document is retired and does not resolve to current knowledge".into(),
                ));
                continue;
            }
            Some(record) if record.status == "current" => {
                (record.path.clone(), "current".to_string())
            }
            // A chain ending at an unmarked target resolves to current. If its named target
            // is missing, reading that path below reports the incomplete chain.
            Some(record) => (
                record.successor.clone().unwrap_or_else(|| hit.path.clone()),
                "current".to_string(),
            ),
            None => (hit.path.clone(), "current".to_string()),
        };
        let text = match crate::lifecycle::contained_text(root, &path) {
            Ok(text) => text,
            Err(_) => {
                bad.push(miss(hit, "missing-target", format!("cannot read {path}")));
                continue;
            }
        };
        let heading = hit.heading.clone();
        let Some(body) = section(&text, &heading) else {
            bad.push(miss(
                hit,
                "missing-section",
                format!("heading {heading:?} is absent from {path}"),
            ));
            continue;
        };
        let (content, truncated) = if body.len() > LIMIT {
            let mut end = LIMIT;
            while !body.is_char_boundary(end) {
                end -= 1;
            }
            (Some(body[..end].to_string()), true)
        } else {
            (Some(body), false)
        };
        good.push(ContextHit {
            score: hit.score,
            source_path: hit.path,
            heading: hit.heading,
            matched: hit.matched,
            date: hit.date,
            content,
            availability: "available",
            reason: None,
            status: Some(status),
            chain,
            truncated,
        });
    }
    Answer {
        query: response.query,
        results: good,
        unavailable: bad,
    }
}
