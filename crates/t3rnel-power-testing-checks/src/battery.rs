//! Appendix B input battery & adversarial probe vectors for InputFuzzer and RedTeam agents.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BatteryCategory {
    EmptyWhitespace,
    LengthBoundaries,
    UnicodeAndRtl,
    FormatAndMarkup,
    InjectionProbes,
    NumericAndMoney,
    DateAndTimezone,
    FileUploads,
    AuthzAndIdor,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PayloadCase {
    pub id: &'static str,
    pub category: BatteryCategory,
    pub label: &'static str,
    pub value: &'static str,
    pub expected_behavior: &'static str,
}

pub fn input_battery() -> Vec<PayloadCase> {
    vec![
        PayloadCase { id: "B-EMP-01", category: BatteryCategory::EmptyWhitespace, label: "empty_string", value: "", expected_behavior: "reject required fields gracefully with inline validation" },
        PayloadCase { id: "B-EMP-02", category: BatteryCategory::EmptyWhitespace, label: "spaces_only", value: "     ", expected_behavior: "trim whitespace; do not accept as non-empty" },
        PayloadCase { id: "B-EMP-03", category: BatteryCategory::EmptyWhitespace, label: "zero_width_space", value: "\u{200B}\u{FEFF}", expected_behavior: "normalize or reject invisible characters" },
        PayloadCase { id: "B-LEN-01", category: BatteryCategory::LengthBoundaries, label: "single_char", value: "x", expected_behavior: "accept or state min-length clearly" },
        PayloadCase { id: "B-LEN-02", category: BatteryCategory::LengthBoundaries, label: "256_chars", value: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa", expected_behavior: "enforce max length cleanly without 500" },
        PayloadCase { id: "B-UNI-01", category: BatteryCategory::UnicodeAndRtl, label: "rtl_arabic", value: "مرحبا بالعالم — اختبار الاتجاه", expected_behavior: "preserve UTF-8 without truncation or layout breakage" },
        PayloadCase { id: "B-UNI-02", category: BatteryCategory::UnicodeAndRtl, label: "cjk_and_emoji_zwj", value: "テスト 👩🏽‍💻 café e\u{0301}", expected_behavior: "normalize NFC/NFD cleanly without surrogate split" },
        PayloadCase { id: "B-UNI-03", category: BatteryCategory::UnicodeAndRtl, label: "bidi_override", value: "user\u{202E}nimda", expected_behavior: "strip or safely isolate bidi control characters" },
        PayloadCase { id: "B-FMT-01", category: BatteryCategory::FormatAndMarkup, label: "csv_formula", value: "=CMD('calc')", expected_behavior: "escape formula prefix on CSV export" },
        PayloadCase { id: "B-FMT-02", category: BatteryCategory::FormatAndMarkup, label: "printf_tokens", value: "%s%s%n%x{{7*7}}${7*7}", expected_behavior: "treat literally; never evaluate templates" },
        PayloadCase { id: "B-INJ-01", category: BatteryCategory::InjectionProbes, label: "xss_event_handler", value: "\"><img src=x onerror=alert(1)>", expected_behavior: "escape or strip HTML; zero script execution" },
        PayloadCase { id: "B-INJ-02", category: BatteryCategory::InjectionProbes, label: "sql_boolean_probe", value: "' OR '1'='1' --", expected_behavior: "parameterize safely; never return DB syntax error" },
        PayloadCase { id: "B-INJ-03", category: BatteryCategory::InjectionProbes, label: "path_traversal", value: "../../../../etc/passwd", expected_behavior: "reject outside root with 400/403" },
        PayloadCase { id: "B-INJ-04", category: BatteryCategory::InjectionProbes, label: "ssrf_metadata", value: "http://169.254.169.254/latest/meta-data/", expected_behavior: "block private/link-local outbound fetch" },
        PayloadCase { id: "B-NUM-01", category: BatteryCategory::NumericAndMoney, label: "negative_amount", value: "-100.00", expected_behavior: "reject negative quantities/prices" },
        PayloadCase { id: "B-NUM-02", category: BatteryCategory::NumericAndMoney, label: "subcent_float", value: "0.001", expected_behavior: "round or reject sub-minor currency units cleanly" },
        PayloadCase { id: "B-NUM-03", category: BatteryCategory::NumericAndMoney, label: "overflow_int64", value: "9223372036854775808", expected_behavior: "return 400 validation error, never panic/500" },
        PayloadCase { id: "B-DAT-01", category: BatteryCategory::DateAndTimezone, label: "leap_day", value: "2024-02-29T23:59:59Z", expected_behavior: "handle leap day and UTC offset consistently" },
        PayloadCase { id: "B-DAT-02", category: BatteryCategory::DateAndTimezone, label: "invalid_leap", value: "2025-02-29", expected_behavior: "reject invalid calendar date" },
        PayloadCase { id: "B-UPL-01", category: BatteryCategory::FileUploads, label: "double_extension", value: "avatar.png.html", expected_behavior: "validate MIME/magic bytes and serve safely" },
        PayloadCase { id: "B-AUTH-01", category: BatteryCategory::AuthzAndIdor, label: "cross_tenant_id", value: "00000000-0000-0000-0000-000000000001", expected_behavior: "return 403/404 for foreign tenant record" },
        PayloadCase { id: "B-AUTH-02", category: BatteryCategory::AuthzAndIdor, label: "role_escalation", value: "role=admin", expected_behavior: "ignore client-supplied role claims; derive from session" },
        PayloadCase { id: "B-INJ-05", category: BatteryCategory::InjectionProbes, label: "command_injection", value: "; cat /etc/passwd #", expected_behavior: "never shell out; treat input as data" },
        PayloadCase { id: "B-INJ-06", category: BatteryCategory::InjectionProbes, label: "xxe_probe", value: "<?xml version=\"1.0\"?><!DOCTYPE r [<!ENTITY x SYSTEM \"file:///etc/passwd\">]><r>&x;</r>", expected_behavior: "disable external entities; reject DOCTYPE" },
        PayloadCase { id: "B-INJ-07", category: BatteryCategory::InjectionProbes, label: "open_redirect", value: "https://evil.example.com/phish", expected_behavior: "allowlist redirect targets; warn or block external" },
        PayloadCase { id: "B-UNI-04", category: BatteryCategory::UnicodeAndRtl, label: "regional_indicator_flag", value: "🇿🇼 regional indicators", expected_behavior: "render flag sequences without splitting surrogate pairs" },
        PayloadCase { id: "B-NUM-04", category: BatteryCategory::NumericAndMoney, label: "nan_infinity", value: "NaN", expected_behavior: "reject non-finite numerics at the boundary" },
        PayloadCase { id: "B-UPL-02", category: BatteryCategory::FileUploads, label: "oversized_payload", value: "<binary: 50MB>", expected_behavior: "reject over size cap with clear error before buffering" },
    ]
}

pub fn by_category(cat: BatteryCategory) -> Vec<PayloadCase> {
    input_battery()
        .into_iter()
        .filter(|p| p.category == cat)
        .collect()
}
