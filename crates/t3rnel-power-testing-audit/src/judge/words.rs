//! Text that was meant for the programmer and reached the visitor.

use crate::facts::Page;
use regex::Regex;
use std::sync::OnceLock;

struct Patterns {
    /// The value alone, or in a place where a value belongs.
    value: Regex,
    placeholder: Regex,
}

fn patterns() -> &'static Patterns {
    static P: OnceLock<Patterns> = OnceLock::new();
    P.get_or_init(|| Patterns {
        value: Regex::new(
            r"(?x)
            ^(?:undefined|NaN|null)$
            | ^(?i:hello|hi|hey|welcome|dear|by|from|to|for|total|price|name|date|posted\s(?:by|on))[\s,:]+(?:back[\s,]+)?(?:undefined|NaN|null)\b[!.,]?$
            | [$€£¥₹]\s?(?:undefined|NaN|null)\b
            | \b(?:undefined|NaN)\s?(?:%|USD|EUR|ZAR|ZWG|items?\b|results?\b|years?\sago|days?\sago|min\b)
            | \bundefined\s+undefined\b
            | \bInvalid\sDate\b.*\bNaN\b",
        )
        .unwrap(),
        placeholder: Regex::new(r"\{\{\s*[A-Za-z_$][\w.$\[\]]*(?:\s*\|\s*\w+)*\s*\}\}|\$\{[A-Za-z_][\w.]*\}|<%=?\s*[\w.@]+\s*%>").unwrap(),
    })
}

/// What kind of leftover this visible text is, or None. Pages that write about programming are left alone where the
/// same characters are ordinary there.
pub fn leftover(text: &str, page: &Page) -> Option<&'static str> {
    let t = text.trim();
    if t.contains("[object Object]") && t.chars().count() < 200 && page.code == 0 {
        return Some("[object Object]");
    }
    let p = patterns();
    if page.code == 0 && p.value.is_match(t) {
        return Some(match () {
            () if t.contains("undefined") => "undefined",
            () if t.contains("NaN") => "NaN",
            () => "null",
        });
    }
    if page.code == 0 && p.placeholder.is_match(t) {
        return Some("a template placeholder");
    }
    let about_fillers = format!("{} {}", page.title, page.h1).to_lowercase();
    let says_so = ["lorem", "ipsum", "placeholder", "template", "typography", "demo"].iter().any(|w| about_fillers.contains(w));
    if t.to_lowercase().contains("lorem ipsum dolor") && !says_so {
        return Some("Lorem ipsum");
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn judged(text: &str) -> Option<&'static str> {
        leftover(text, &Page::default())
    }

    #[test]
    fn values_that_leaked_are_found() {
        for (text, what) in [
            ("undefined", "undefined"), ("NaN", "NaN"), ("Welcome back, undefined!", "undefined"), ("$NaN", "NaN"),
            ("Price: undefined", "undefined"), ("NaN%", "NaN"), ("undefined undefined", "undefined"),
            ("[object Object]", "[object Object]"), ("Hi {{ user.name }}", "a template placeholder"),
            ("Order ${orderId} is ready", "a template placeholder"), ("Lorem ipsum dolor sit amet, consectetur", "Lorem ipsum"),
        ] {
            assert_eq!(judged(text), Some(what), "{text}");
        }
    }

    #[test]
    fn ordinary_sentences_are_not() {
        for text in [
            "The behaviour is undefined when the list is empty.", "Our terms leave this undefined.", "Nan's kitchen", "NaNoWriMo 2026",
            "A null result is still a result", "null and void", "We love {curly} brackets", "Costs ${20}", "The phrase lorem ipsum is old",
        ] {
            assert_eq!(judged(text), None, "{text}");
        }
    }

    #[test]
    fn pages_about_code_and_about_fillers_are_left_alone() {
        let code = Page { code: 3, ..Page::default() };
        assert_eq!(leftover("{{ name }}", &code), None);
        assert_eq!(leftover("undefined", &code), None);
        let filler = Page { title: "Lorem Ipsum generator".into(), ..Page::default() };
        assert_eq!(leftover("Lorem ipsum dolor sit amet", &filler), None);
    }
}
