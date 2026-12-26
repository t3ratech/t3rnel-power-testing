//! Markdown document parser producing sections, paragraph spans, and candidate claims.

use pulldown_cmark::{Options, Parser};
use serde::{Deserialize, Serialize};
use sha2::Digest;
use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DocKind {
    Spec,
    ApiDoc,
    Guide,
    Legal,
    Changelog,
    Research,
    Experience,
    Report,
    Knowledge,
    Journey,
    Other,
}

#[derive(Debug, Clone)]
pub struct MdDocument {
    pub title: String,
    pub kind: DocKind,
    pub front_matter: BTreeMap<String, serde_json::Value>,
    pub body_md: String,
    pub sections: Vec<MdSection>,
    pub sha512: String,
}

#[derive(Debug, Clone)]
pub struct MdSection {
    pub heading: String,
    pub level: u32,
    pub span_id: String,
    pub markdown: String,
    pub text: String,
    pub paragraphs: Vec<Span>,
}

#[derive(Debug, Clone)]
pub struct Span {
    pub span_id: String,
    pub text: String,
    pub range: (usize, usize),
}

pub fn parse_markdown(input: &str) -> MdDocument {
    let mut fm = BTreeMap::new();
    let mut body = input.to_string();
    if let Some(rest) = input.strip_prefix("---\n") {
        if let Some(end) = rest.find("\n---") {
            let yaml_text = &rest[..end];
            let after = &rest[end + 4..];
            let body_candidate = after.strip_prefix('\n').unwrap_or(after);
            if let Ok(serde_yaml::Value::Mapping(map)) = serde_yaml::from_str::<serde_yaml::Value>(yaml_text) {
                for (k, val) in map {
                    if let Some(key) = k.as_str() {
                        fm.insert(key.to_string(), jsonish_yaml(&val));
                    }
                }
                body = body_candidate.to_string();
            }
        }
    }

    let title = fm
        .get("title")
        .and_then(|v| v.as_str())
        .map(String::from)
        .or_else(|| extract_first_h1(&body))
        .unwrap_or_else(|| "untitled".into());
    let kind = fm
        .get("kind")
        .and_then(|v| v.as_str())
        .and_then(|k| serde_json::from_value::<DocKind>(serde_json::Value::String(k.into())).ok())
        .unwrap_or(DocKind::Other);

    let sections = split_sections(&body);
    let canonical = canonical_form(&title, &kind, &sections);
    let sha512 = hex::encode(sha2::Sha512::digest(canonical.as_bytes()));

    MdDocument {
        title,
        kind,
        front_matter: fm,
        body_md: body,
        sections,
        sha512,
    }
}

fn jsonish_yaml(v: &serde_yaml::Value) -> serde_json::Value {
    match v {
        serde_yaml::Value::Null => serde_json::Value::Null,
        serde_yaml::Value::Bool(b) => serde_json::Value::Bool(*b),
        serde_yaml::Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                serde_json::json!(i)
            } else {
                serde_json::json!(n.as_f64().unwrap_or(0.0))
            }
        }
        serde_yaml::Value::String(s) => serde_json::Value::String(s.clone()),
        serde_yaml::Value::Sequence(seq) => serde_json::Value::Array(seq.iter().map(jsonish_yaml).collect()),
        serde_yaml::Value::Mapping(map) => {
            let mut out = serde_json::Map::new();
            for (k, val) in map {
                if let Some(key) = k.as_str() {
                    out.insert(key.to_string(), jsonish_yaml(val));
                }
            }
            serde_json::Value::Object(out)
        }
        serde_yaml::Value::Tagged(tagged) => jsonish_yaml(&tagged.value),
    }
}

fn extract_first_h1(md: &str) -> Option<String> {
    for line in md.lines() {
        if let Some(rest) = line.strip_prefix("# ") {
            return Some(rest.trim().to_string());
        }
        if line.starts_with('#') {
            break;
        }
    }
    None
}

fn split_sections(md: &str) -> Vec<MdSection> {
    #[derive(Default)]
    struct Acc {
        heading: String,
        level: u32,
        lines: Vec<String>,
    }

    let mut sections: Vec<Acc> = vec![Acc::default()];
    for line in md.lines() {
        let trimmed = line.trim_start();
        let hashes = trimmed.chars().take_while(|c| *c == '#').count();
        if hashes > 0 && hashes <= 6 && trimmed[hashes..].starts_with(' ') {
            let cur = sections.last().unwrap();
            if !(cur.heading.is_empty() && cur.lines.is_empty()) {
                sections.push(Acc::default());
            }
            let cur = sections.last_mut().unwrap();
            cur.heading = trimmed[hashes..].trim().to_string();
            cur.level = hashes as u32;
            cur.lines.push(line.to_string());
        } else {
            sections.last_mut().unwrap().lines.push(line.to_string());
        }
    }

    sections
        .into_iter()
        .enumerate()
        .map(|(i, s)| {
            let markdown = s.lines.join("\n");
            let text = strip_markdown(&markdown);
            let span_id = format!("sec-{}", i);
            let paragraphs = split_paragraphs(&markdown);
            MdSection {
                span_id,
                heading: s.heading,
                level: s.level,
                markdown,
                text,
                paragraphs,
            }
        })
        .collect()
}

fn split_paragraphs(md: &str) -> Vec<Span> {
    let mut spans = Vec::new();
    let mut ord = 0usize;
    let mut buf = String::new();
    let mut buf_start = 0usize;
    let mut offset = 0usize;
    for line in md.lines() {
        let is_blank = line.trim().is_empty();
        if is_blank && !buf.is_empty() {
            let text = strip_markdown(&buf);
            if !text.is_empty() {
                spans.push(Span {
                    span_id: format!("p{}", ord),
                    text,
                    range: (buf_start, offset.saturating_sub(1)),
                });
                ord += 1;
            }
            buf.clear();
        } else if !is_blank {
            if buf.is_empty() {
                buf_start = offset;
            }
            buf.push_str(line);
            buf.push('\n');
        }
        offset += line.len() + 1;
    }
    if !buf.trim().is_empty() {
        let text = strip_markdown(&buf);
        if !text.is_empty() {
            spans.push(Span {
                span_id: format!("p{}", ord),
                text,
                range: (buf_start, offset),
            });
        }
    }
    spans
}

pub fn strip_markdown(md: &str) -> String {
    let arena = comrak::Arena::new();
    let root = comrak::parse_document(&arena, md, &comrak::Options::default());
    let mut out = String::new();
    collect_text(root, &mut out);
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn collect_text<'a>(node: &'a comrak::nodes::AstNode<'a>, out: &mut String) {
    use comrak::nodes::NodeValue;
    match &node.data.borrow().value {
        NodeValue::Text(t) => {
            out.push_str(t);
            out.push(' ');
        }
        NodeValue::Code(c) => {
            out.push_str(&c.literal);
            out.push(' ');
        }
        NodeValue::CodeBlock(cb) => {
            out.push_str(&cb.literal);
            out.push(' ');
        }
        NodeValue::SoftBreak | NodeValue::LineBreak => out.push(' '),
        _ => {}
    }
    for child in node.children() {
        collect_text(child, out);
    }
}

fn canonical_form(title: &str, kind: &DocKind, sections: &[MdSection]) -> String {
    let mut s = format!("{}|{:?}\n", title, kind);
    for sec in sections {
        s.push_str(&format!("## {}\n{}\n", sec.heading, sec.text));
    }
    s
}

pub fn render_html(md: &str) -> String {
    let parser = Parser::new_ext(md, Options::all());
    let mut out = String::new();
    pulldown_cmark::html::push_html(&mut out, parser);
    out
}

pub fn toc(doc: &MdDocument) -> Vec<(u32, String, String)> {
    doc.sections
        .iter()
        .filter(|s| s.level > 0)
        .map(|s| (s.level, s.heading.clone(), s.span_id.clone()))
        .collect()
}

#[cfg(test)]
mod doc_golden_tests {
    use super::*;

    #[test]
    fn parses_front_matter_sections_and_spans_deterministically() {
        let md = "---\ntitle: Auth Contract\nkind: spec\n---\n\n# Overview\n\nEvery admin endpoint must reject unauthenticated requests cleanly.\n\n## Sessions\n\nExpired tokens return HTTP 401 without stack traces. Rotation invalidates old refresh keys.\n";
        let doc = parse_markdown(md);
        assert_eq!(doc.title, "Auth Contract");
        assert_eq!(doc.kind, DocKind::Spec);
        assert!(doc.sections.len() >= 2);

        let toc_entries = toc(&doc);
        assert_eq!(toc_entries[0].1, "Overview");
        assert_eq!(toc_entries[1].1, "Sessions");

        let overview = doc.sections.iter().find(|s| s.heading == "Overview").unwrap();
        assert!(overview.paragraphs.iter().any(|p| p.text.contains("unauthenticated")));

        let doc_same = parse_markdown(md);
        assert_eq!(doc.sha512, doc_same.sha512);
        assert!(render_html("## Hello\n\nWorld").contains("<h2>Hello</h2>"));
    }
}
