//! What is kept of a page: its headings, landmarks and a compressed copy.

use t3rnel_power_testing_gateway::{Element, PageHead, Snapshot};

fn escape_html(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

pub fn extract_headings_and_landmarks(snap: &Snapshot) -> (Vec<String>, Vec<String>) {
    let mut headings = Vec::new();
    let mut landmarks = Vec::new();
    for el in &snap.elements {
        let role_low = el.role.as_deref().unwrap_or("").to_ascii_lowercase();
        let kind_low = el.kind.to_ascii_lowercase();
        if role_low == "heading" || matches!(kind_low.as_str(), "h1" | "h2" | "h3" | "heading") {
            let label = el.name.trim();
            if !label.is_empty() && headings.len() < 12 {
                headings.push(label.to_string());
            }
        }
        if matches!(
            role_low.as_str(),
            "main" | "navigation" | "banner" | "contentinfo" | "complementary" | "search"
        ) && !landmarks.contains(&role_low)
        {
            landmarks.push(role_low);
        }
    }
    if headings.is_empty() && !snap.title.trim().is_empty() {
        headings.push(snap.title.trim().to_string());
    }
    if let Some(a11y) = &snap.a11y_tree {
        let low = a11y.to_ascii_lowercase();
        for lm in ["main", "navigation", "banner"] {
            if low.contains(lm) && !landmarks.iter().any(|l| l == lm) {
                landmarks.push(lm.into());
            }
        }
    }
    (headings, landmarks)
}

pub fn synthesize_dom_artefact(snap: &Snapshot) -> String {
    let title = snap.title.trim();
    let mut out = match &snap.head {
        Some(head) => format!(
            "<!DOCTYPE html><html lang=\"{}\"><head><meta charset=\"utf-8\">{}",
            escape_html(&head.lang),
            head_tags(head)
        ),
        // Nobody read the head, so the checks that judge it must be able to tell.
        None => "<!DOCTYPE html><html data-head=\"unseen\"><head><meta charset=\"utf-8\">".to_string(),
    };
    out.push_str(&format!(
        "<title>{}</title></head><body><main role=\"main\">",
        escape_html(if title.is_empty() { "Untitled" } else { title })
    ));
    // The title stands in for a heading only when the driver reported none.
    let has_heading = snap.elements.iter().any(|e| e.role.as_deref() == Some("heading"));
    if !has_heading && !title.is_empty() {
        out.push_str(&format!("<h1>{}</h1>", escape_html(title)));
    }
    out.extend(snap.elements.iter().map(element_html));
    if !snap.text_digest.trim().is_empty() {
        let digest: String = snap.text_digest.chars().take(8000).collect();
        out.push_str(&format!("<section>{}</section>", escape_html(&digest)));
    }
    out.push_str("</main></body></html>");
    out
}

fn head_tags(head: &PageHead) -> String {
    let meta = |key: &str, name: &str, content: &Option<String>| {
        content
            .as_deref()
            .map(|c| format!("<meta {key}=\"{name}\" content=\"{}\">", escape_html(c)))
            .unwrap_or_default()
    };
    let canonical = head
        .canonical
        .as_deref()
        .map(|href| format!("<link rel=\"canonical\" href=\"{}\">", escape_html(href)))
        .unwrap_or_default();
    [
        meta("name", "description", &head.description),
        meta("property", "og:title", &head.og_title),
        meta("property", "og:description", &head.og_description),
        canonical,
    ]
    .concat()
}

fn element_html(el: &Element) -> String {
    let role = el.role.as_deref().unwrap_or("").to_ascii_lowercase();
    let kind = el.kind.to_ascii_lowercase();
    let name = escape_html(el.name.trim());
    let named = |attribute: &str| if name.is_empty() { String::new() } else { format!(" {attribute}=\"{name}\"") };
    if role == "heading" || matches!(kind.as_str(), "h1" | "h2" | "h3" | "heading") {
        let tag = if kind == "h2" { "h2" } else { "h1" };
        format!("<{tag}>{name}</{tag}>")
    } else if role == "text" {
        format!("<p>{name}</p>")
    } else if role == "status" {
        format!("<p role=\"status\">{name}</p>")
    } else if kind == "a" || role == "link" || el.href.is_some() {
        // A driver that reports no address has not seen an empty one.
        let href = el.href.as_deref().map(|h| format!(" href=\"{}\"", escape_html(h))).unwrap_or_default();
        format!("<a{href}>{name}</a>")
    } else if matches!(kind.as_str(), "input" | "textarea" | "select")
        || matches!(role.as_str(), "textbox" | "searchbox" | "combobox")
    {
        let placeholder =
            el.placeholder.as_deref().map(|p| format!(" placeholder=\"{}\"", escape_html(p))).unwrap_or_default();
        let kind = el.input_type.as_deref().map(|t| format!(" type=\"{}\"", escape_html(t))).unwrap_or_default();
        format!("<input{kind}{}{placeholder}>", named("aria-label"))
    } else if kind == "button" || role == "button" {
        format!("<button{}>{name}</button>", named("aria-label"))
    } else if kind == "img" || role == "img" {
        format!("<img src=\"{}\"{}>", escape_html(el.href.as_deref().unwrap_or("/img.png")), named("alt"))
    } else {
        String::new()
    }
}
