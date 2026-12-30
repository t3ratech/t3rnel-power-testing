//! Text from a page is somebody else's: it is cut, stripped of characters that hide or reorder text, and never
//! interpreted.

use regex::Regex;
use sha2::{Digest, Sha256};
use std::sync::OnceLock;

/// Characters that show nothing or change the order of what is shown.
fn is_trick(c: char) -> bool {
    matches!(c,
        '\u{00ad}' | '\u{061c}' | '\u{180e}' | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}'
        | '\u{2060}'..='\u{2069}' | '\u{feff}' | '\u{fff9}'..='\u{fffb}' | '\u{e0000}'..='\u{e007f}')
}

/// One line of plain text.
pub fn clean(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut space = false;
    for c in s.chars() {
        if is_trick(c) {
            continue;
        }
        if c.is_whitespace() || c.is_control() {
            space = !out.is_empty();
            continue;
        }
        if space {
            out.push(' ');
            space = false;
        }
        out.push(c);
    }
    out
}

/// Plain text that keeps its line breaks and the spaces that indent a line.
pub fn clean_block(s: &str) -> String {
    s.chars()
        .filter(|c| !is_trick(*c))
        .map(|c| match c {
            '\n' => '\n',
            c if c.is_control() => ' ',
            c => c,
        })
        .collect()
}

/// At most `max` characters, counted the way JavaScript counts them, with "…" where something was cut.
pub fn cap(s: &str, max: usize) -> String {
    if s.encode_utf16().count() <= max {
        return s.to_string();
    }
    let mut used = 1;
    let mut out = String::new();
    for c in s.chars() {
        used += c.len_utf16();
        if used > max {
            break;
        }
        out.push(c);
    }
    out.push('…');
    out
}

/// A page's text in quotation marks, short enough for a sentence.
pub fn quoted(s: &str, max: usize) -> String {
    format!("“{}”", cap(&clean(s), max))
}

/// HTML of at most `max` characters. Long attribute values are shortened first, so that the reader still sees
/// which attributes there are.
pub fn shorten_html(html: &str, max: usize) -> String {
    let one_line = clean(html);
    if one_line.encode_utf16().count() <= max {
        return one_line;
    }
    static LONG_VALUE: OnceLock<Regex> = OnceLock::new();
    let long = LONG_VALUE.get_or_init(|| Regex::new(r#"="([^"]{40})[^"]{12,}""#).unwrap());
    cap(&long.replace_all(&one_line, "=\"$1…\""), max)
}

/// The opening tag with one more attribute: `<img src="a">` becomes `<img src="a" alt="…">`.
pub fn with_attribute(open_tag: &str, attribute: &str) -> String {
    let body = open_tag.trim_end().trim_end_matches('>').trim_end_matches('/').trim_end();
    format!("{body} {attribute}>")
}

pub fn size(bytes: u64) -> String {
    match bytes {
        0..=999 => format!("{bytes} bytes"),
        1_000..=999_499 => format!("{} KB", (bytes + 500) / 1000),
        _ => format!("{:.1} MB", bytes as f64 / 1e6),
    }
}

pub fn seconds(ms: f64) -> String {
    format!("{:.1} seconds", ms / 1000.0)
}

pub fn plural(n: usize, one: &str, many: &str) -> String {
    if n == 1 {
        format!("1 {one}")
    } else {
        format!("{n} {many}")
    }
}

/// Keys whose owner loses something when a stranger has them. Keys that are made to be public (a Google Maps
/// browser key, a Stripe `pk_` key, a Supabase anonymous token) are not in this list.
struct KeyPattern {
    name: &'static str,
    regex: Regex,
    /// How much of the start only says what kind of key it is.
    shown: usize,
}

fn key_patterns() -> &'static [KeyPattern] {
    static PATTERNS: OnceLock<Vec<KeyPattern>> = OnceLock::new();
    PATTERNS.get_or_init(|| {
        [
            ("Stripe secret key", r"\b[sr]k_live_[A-Za-z0-9]{16,}", 8),
            ("private key", r"-----BEGIN (?:[A-Z]+ )?PRIVATE KEY-----[A-Za-z0-9+/=\s\\]{60,}", 27),
            ("GitHub token", r"\bgh[pousr]_[A-Za-z0-9]{36,}", 4),
            ("GitHub token", r"\bgithub_pat_[A-Za-z0-9_]{40,}", 11),
            ("GitLab token", r"\bglpat-[A-Za-z0-9_\-]{20,}", 6),
            ("Slack token", r"\bxox[abprs]-[A-Za-z0-9\-]{20,}", 5),
            ("AWS access key", r"\b(?:AKIA|ASIA)[0-9A-Z]{16}\b", 4),
            ("SendGrid key", r"\bSG\.[A-Za-z0-9_\-]{20,}\.[A-Za-z0-9_\-]{30,}", 3),
            ("Anthropic key", r"\bsk-ant-[A-Za-z0-9_\-]{30,}", 7),
            ("OpenAI key", r"\bsk-(?:proj-|svcacct-)?[A-Za-z0-9_\-]{16,}T3BlbkFJ[A-Za-z0-9_\-]{16,}", 3),
            ("Shopify token", r"\bshp(?:at|ca|pa|ss)_[a-fA-F0-9]{32}\b", 6),
            ("npm token", r"\bnpm_[A-Za-z0-9]{36}\b", 4),
            ("Hugging Face token", r"\bhf_[A-Za-z0-9]{34}\b", 3),
        ]
        .into_iter()
        .map(|(name, p, shown)| KeyPattern { name, regex: Regex::new(p).unwrap(), shown })
        .collect()
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyHit {
    pub name: &'static str,
    /// The start that names the kind of key, and the length. Never the value.
    pub masked: String,
    /// Tells two keys apart without keeping either.
    pub fingerprint: String,
    pub line: usize,
}

fn mask(pattern: &KeyPattern, value: &str) -> String {
    let start: String = value.chars().take(pattern.shown).collect();
    format!("{start}•••••••• ({} characters)", value.chars().count())
}

/// A sample from a manual (`sk_live_xxxxxxxxxxxxxxxx`, `AKIAIOSFODNN7EXAMPLE`) is not a key.
fn is_sample(pattern: &KeyPattern, value: &str) -> bool {
    let body: String = value.chars().skip(pattern.shown).collect();
    let lower = body.to_lowercase();
    let mut kinds: Vec<char> = body.chars().filter(|c| c.is_alphanumeric()).collect();
    kinds.sort_unstable();
    kinds.dedup();
    let words = ["example", "xxxx", "your", "1234567890", "placeholder", "redacted"];
    kinds.len() < 8 || words.iter().any(|w| lower.contains(w))
}

pub fn find_keys(source: &str) -> Vec<KeyHit> {
    let mut hits: Vec<KeyHit> = Vec::new();
    for pattern in key_patterns() {
        for m in pattern.regex.find_iter(source) {
            if is_sample(pattern, m.as_str()) {
                continue;
            }
            let fingerprint = hex::encode(&Sha256::digest(m.as_str().as_bytes())[..6]);
            if !hits.iter().any(|h| h.fingerprint == fingerprint) {
                let line = source[..m.start()].matches('\n').count() + 1;
                hits.push(KeyHit { name: pattern.name, masked: mask(pattern, m.as_str()), fingerprint, line });
            }
        }
    }
    hits
}

/// The same text with anything key-like masked, samples too: this is the net under everything that leaves.
pub fn mask_secrets(s: &str) -> String {
    let mut out = s.to_string();
    for pattern in key_patterns() {
        if pattern.regex.is_match(&out) {
            out = pattern.regex.replace_all(&out, |c: &regex::Captures| mask(pattern, &c[0])).into_owned();
        }
    }
    out
}

/// Tells one home page from another: SHA-256 over the letters of its title and visible text. Numbers, dates and
/// punctuation are left out, so the same page gives the same answer tomorrow. None when there is too little text.
pub fn fingerprint(title: &str, visible: &str) -> Option<String> {
    if clean(visible).chars().count() < 200 {
        return None;
    }
    let letters: String = format!("{title} {visible}")
        .to_lowercase()
        .chars()
        .map(|c| if c.is_alphabetic() { c } else { ' ' })
        .collect();
    let words: Vec<&str> = letters.split_whitespace().collect();
    Some(hex::encode(Sha256::digest(words.join(" ").as_bytes())))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hidden_and_reordering_characters_are_removed() {
        assert_eq!(clean("  a\u{202e}b\u{200b}c \n\t d\u{7}e "), "abc d e");
        assert_eq!(clean_block("a\r\n  b\u{2066}c"), "a \n  bc");
    }

    #[test]
    fn a_cut_counts_like_javascript() {
        assert_eq!(cap("hello", 5), "hello");
        assert_eq!(cap("hello!", 5), "hell…");
        assert!(cap(&"😀".repeat(10), 7).encode_utf16().count() <= 7);
    }

    #[test]
    fn long_attributes_are_shortened_before_the_tag_is_cut() {
        let html = format!("<img src=\"data:image/png;base64,{}\" class=\"hero\" id=\"top\">", "A".repeat(900));
        let short = shorten_html(&html, 300);
        assert!(short.len() < 140 && short.ends_with("class=\"hero\" id=\"top\">"), "{short}");
    }

    #[test]
    fn an_attribute_is_added_inside_the_tag() {
        assert_eq!(with_attribute("<img src=\"a\"/>", "alt=\"x\""), "<img src=\"a\" alt=\"x\">");
        assert_eq!(
            with_attribute("<button class=\"b\">", "aria-label=\"x\""),
            "<button class=\"b\" aria-label=\"x\">"
        );
    }

    #[test]
    fn real_looking_keys_are_found_and_never_shown() {
        let value = format!("sk_live_{}", "4eC39HqLyjWDarjtT1zdp7dc");
        let hits = find_keys(&format!("var a='{value}'; var b='{value}';"));
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].name, "Stripe secret key");
        assert_eq!(hits[0].masked, "sk_live_•••••••• (32 characters)");
        assert!(!mask_secrets(&format!("x {value} y")).contains("4eC39"));
    }

    #[test]
    fn public_keys_and_samples_are_not_findings() {
        for s in [
            concat!("pk_", "live_4eC39HqLyjWDarjtT1zdp7dc"),
            concat!("AIza", "SyA1b2C3d4E5f6G7h8I9j0K1l2M3n4O5p6Q"),
            concat!("sk_", "live_xxxxxxxxxxxxxxxxxxxxxxxx"),
            "AKIAIOSFODNN7EXAMPLE",
            "ghp_000000000000000000000000000000000000",
            "-----BEGIN PRIVATE KEY----- goes here",
        ] {
            assert!(find_keys(s).is_empty(), "{s}");
        }
    }

    #[test]
    fn a_fingerprint_ignores_dates_and_spacing_and_needs_enough_text() {
        let body = "We bake bread and cakes for weddings and parties in Harare. ".repeat(5);
        let a = fingerprint("Our Bakery", &format!("{body} 30 December 2026, 14:05"));
        let b = fingerprint("our bakery", &format!("{}  30 December 2026, 15:10", body.replace(' ', "  ")));
        assert_eq!(a, b);
        assert_eq!(a.unwrap().len(), 64);
        assert_ne!(fingerprint("Another shop", &body), fingerprint("Our Bakery", &body));
        assert_eq!(fingerprint("Our Bakery", "Coming soon"), None);
    }
}
