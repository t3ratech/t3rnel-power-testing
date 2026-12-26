//! What an agent did to and saw of the system under test, and whether that bears out a pass.
//!
//! A model may call a scenario verified although its main step failed or was never taken. So a
//! pass has to name calls recorded in the same task, and the engine reads their results itself.

use crate::tools::names;
use serde_json::Value;
use t3rnel_power_testing_core::SurfaceKind;

/// One recorded call to the system under test.
#[derive(Debug, Clone, Default)]
pub(crate) struct Evidence {
    pub tool: String,
    /// The HTTP method of a `fetch_url`.
    pub method: String,
    pub url: String,
    /// The body a `fetch_url` sent.
    pub sent: String,
    pub status: u64,
    /// The call did what it says: the page took the action, or the service accepted the request.
    pub ok: bool,
    /// The agent changed something on a page.
    acted: bool,
    /// The result shows the page or answer as it is after the call.
    saw: bool,
}

fn is_ui_action(tool: &str) -> bool {
    matches!(
        tool,
        names::CLICK | names::FILL | names::TYPE | names::SELECT | names::PRESS | names::VAULT_LOGIN
    )
}

impl Evidence {
    /// The record of a call that ran, or None for a tool that does not touch the system.
    pub(crate) fn of(tool: &str, args: &Value, out: &Value) -> Option<Self> {
        if !super::looks_at_target(tool) && !is_ui_action(tool) && tool != names::SCROLL {
            return None;
        }
        let text = |v: &Value| match v {
            Value::Null => String::new(),
            Value::String(s) => s.clone(),
            other => other.to_string(),
        };
        let mut e = Evidence {
            tool: tool.into(),
            url: text(&args["url"]),
            ok: out["ok"].as_bool().unwrap_or(true),
            ..Default::default()
        };
        if tool == names::FETCH_URL {
            e.method = args["method"].as_str().unwrap_or("GET").trim().to_ascii_uppercase();
            e.sent = text(&args["body"]);
            e.status = out["status"].as_u64().unwrap_or_default();
            e.ok = (200..400).contains(&e.status) && !reports_failure(&e.sent, &text(&out["body"]));
            e.saw = true;
            return Some(e);
        }
        let script = args["script"].as_str().unwrap_or_default();
        e.acted = e.ok
            && (is_ui_action(tool)
                || ["click(", "submit(", "dispatchevent(", "fetch("]
                    .iter()
                    .any(|w| script.to_ascii_lowercase().contains(w)));
        e.saw = e.ok
            && (out["snapshot"].is_object()
                || (super::looks_at_target(tool) && !(tool == names::EVALUATE && e.acted)));
        Some(e)
    }

    /// The call in one line, for the task's record and the scenario's.
    pub(crate) fn line(&self) -> String {
        let failed = if self.ok { "" } else { " (failed)" };
        if self.tool == names::FETCH_URL {
            return format!("{} {} -> {}{failed}", self.method, self.url, self.status);
        }
        let space = if self.url.is_empty() { "" } else { " " };
        format!("{}{space}{}{failed}", self.tool, self.url)
    }

    fn is_write(&self) -> bool {
        !self.method.is_empty() && !matches!(self.method.as_str(), "GET" | "HEAD" | "OPTIONS")
    }

    fn path(&self) -> &str {
        let rest = self.url.split_once("://").map_or(self.url.as_str(), |(_, r)| r);
        let path = rest.find('/').map_or("", |i| &rest[i..]);
        path.split(['?', '#']).next().unwrap_or_default().trim_end_matches('/')
    }

    fn is_sign_in(&self) -> bool {
        matches!(
            self.path().rsplit('/').next().unwrap_or_default(),
            "login" | "signin" | "sign-in" | "token" | "refresh"
        )
    }
}

/// Whether a 2xx answer says in its body that the call failed.
fn reports_failure(sent: &str, body: &str) -> bool {
    let head: String = body.chars().filter(|c| !c.is_whitespace()).take(4000).collect();
    let envelope: String = head.chars().take(200).collect();
    envelope.contains(r#""success":false"#)
        || (sent.contains("jsonrpc")
            && (head.contains(r#""error":{"#) || head.contains(r#""isError":true"#)))
}

/// Words with which a tester says that the promised thing was not seen.
const NOT_SEEN: &[&str] = &[
    "attempted to", "further testing", "not tested", "untested", "i cannot", "i could not",
    "i was unable", "would be", "would have", "i will mark", "not visible in the current", "no obvious",
];

/// Words that say a list had nothing in it.
const NOTHING_THERE: &[&str] = &["no data", "show 0", "list is empty", "empty list", "empty state"];

/// Words with which a scenario promises that something is refused or goes wrong.
const REFUSAL: &[&str] = &[
    "not", "no", "never", "without", "cannot", "nothing", "error", "reject", "refus", "deny",
    "denied", "forbid", "prevent", "block", "fail", "invalid", "unauthor", "disallow",
];

/// Words that may announce a refusal; with one of them a refused write is no contradiction.
const MAY_REFUSE: &[&str] = &[
    "validation", "required", "must", "limit", "prompt", "warning", "message", "graceful", "sign-in",
    "login", "ask", "expired", "conflict",
];

const CHANGES: &[&str] = &[
    "creates", "updates", "deletes", "removes", "adds", "saves", "stores", "records", "sends",
    "delivers", "publishes", "submits", "registers", "books", "cancels", "pays", "charges", "credits",
    "refunds", "transfers", "uploads", "revokes", "marks", "assigns", "approves", "activates", "sets",
    "resets", "generates", "places", "persists", "subscribes", "clears",
];

const CHANGED: &[&str] = &[
    "created", "updated", "deleted", "removed", "added", "saved", "stored", "recorded", "sent",
    "delivered", "published", "submitted", "registered", "booked", "cancelled", "canceled", "paid",
    "charged", "credited", "refunded", "transferred", "uploaded", "changed", "revoked", "marked",
    "assigned", "approved", "activated", "reset", "generated", "placed", "persisted", "subscribed",
    "cleared", "posted",
];

/// Who does the changing when a clause does not start with the verb.
const SUBJECTS: &[&str] =
    &["server", "system", "app", "api", "it", "platform", "page", "service", "successfully", "also"];

fn words(text: &str) -> Vec<&str> {
    text.split(|c: char| !c.is_alphanumeric() && c != '_' && c != '-').filter(|w| !w.is_empty()).collect()
}

/// Whether a word is, or for the longer entries starts with, one of `list`.
fn has_any(text: &str, list: &[&str]) -> bool {
    words(text).iter().any(|w| list.iter().any(|l| w == l || (l.len() > 3 && w.starts_with(*l))))
}

/// The status codes a text names.
fn named_statuses(text: &str) -> Vec<u64> {
    const CODES: &[u64] =
        &[200, 201, 202, 204, 301, 302, 304, 400, 401, 402, 403, 404, 405, 409, 410, 413, 415, 422, 429, 500, 503];
    words(text).iter().filter_map(|w| w.parse().ok()).filter(|n| CODES.contains(n)).collect()
}

/// Whether what a scenario expects is that something was made, changed or sent.
fn promises_change(expected: &str) -> bool {
    expected.replace(" and ", ",").replace(" but ", ",").split([',', ';']).any(|clause| {
        if has_any(clause, REFUSAL) {
            return false;
        }
        let w = words(clause);
        w.iter().enumerate().any(|(i, word)| {
            let before = &w[..i];
            let active = CHANGES.contains(word) && before.last().is_none_or(|b| SUBJECTS.contains(b));
            let passive = CHANGED.contains(word)
                && before.iter().rev().take(2).any(|b| matches!(*b, "is" | "are" | "gets" | "successfully"))
                && !before.iter().any(|b| matches!(*b, "that" | "which" | "who"));
            active || passive
        })
    })
}

/// The tools that can carry out a step a scenario names, or None for a word that names no step.
fn tools_for_step(word: &str) -> Option<&'static [&'static str]> {
    const ANY: &[&str] =
        &[names::CLICK, names::FILL, names::TYPE, names::SELECT, names::PRESS, names::EVALUATE];
    Some(match word {
        "click" | "clicks" | "clicking" | "tapping" | "pressing" | "submitting" => {
            &[names::CLICK, names::PRESS, names::EVALUATE]
        }
        "selecting" | "choosing" | "picking" => &[names::SELECT, names::CLICK, names::EVALUATE],
        "entering" | "typing" | "filling" => &[names::FILL, names::TYPE, names::EVALUATE],
        "searching" | "filtering" | "sorting" | "toggling" | "adding" | "removing" | "saving"
        | "deleting" | "editing" => ANY,
        _ => return None,
    })
}

/// Steps that a sign-in from the vault takes by itself.
const SIGN_IN_STEPS: &[&str] = &["entering", "typing", "filling", "submitting", "clicking", "pressing"];

/// The first of `steps` that `calls` do not show in this order, or that nobody looked at after.
/// Without steps, any action counts as one.
fn missing_step(steps: &[(&str, &[&str])], calls: &[Evidence]) -> Option<String> {
    let looked_after = |i: usize| calls[i..].iter().any(|c| c.saw);
    // Signing in types, ticks and clicks in one call.
    if let Some(i) = calls.iter().rposition(|c| c.acted && c.tool == names::VAULT_LOGIN) {
        if steps.iter().all(|(w, _)| SIGN_IN_STEPS.contains(w)) && looked_after(i) {
            return None;
        }
    }
    let mut at = match steps {
        [] => calls.iter().rposition(|c| c.acted).map_or(0, |i| i + 1),
        _ => 0,
    };
    for (word, tools) in steps {
        match calls[at..].iter().position(|c| c.acted && tools.contains(&c.tool.as_str())) {
            Some(i) => at += i + 1,
            // An address with the search in it is a way to search.
            None if matches!(*word, "searching" | "filtering" | "sorting")
                && calls.iter().any(|c| c.saw && c.tool == names::NAV && c.url.contains('?')) => {}
            None => return Some(format!("no call shows the step \"{word}\"")),
        }
    }
    (!looked_after(at.saturating_sub(1))).then(|| "nothing was looked at after the last step".into())
}

/// `/api/v1/items/7` shows `items/{id}`.
fn path_shows(path: &str, wanted: &str) -> bool {
    let path: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
    let wanted = wanted.split('?').next().unwrap_or_default();
    let wanted: Vec<&str> = wanted.split('/').filter(|s| !s.is_empty()).collect();
    path.len() >= wanted.len()
        && path[path.len() - wanted.len()..]
            .iter()
            .zip(&wanted)
            .all(|(p, w)| w.starts_with('{') || w.starts_with(':') || p.eq_ignore_ascii_case(w))
}

/// The scenario a pass is claimed for.
pub(crate) struct Scenario<'a> {
    pub text: &'a str,
    /// Kind and address of the surface it is about, when known.
    pub surface: Option<(&'a SurfaceKind, &'a str)>,
}

/// Why the named calls went somewhere else than the server or the path the scenario is about.
fn wrong_place(scenario: &Scenario, given: &str, named: &[&Evidence]) -> Option<String> {
    if let Some((SurfaceKind::Mcp, base)) = scenario.surface {
        let base = base.trim_end_matches('/');
        let tool = given
            .split_once(" calling ")
            .and_then(|(_, rest)| rest.split_whitespace().next())
            .map(|t| t.trim_matches(|c: char| !c.is_alphanumeric()))
            .filter(|t| !matches!(*t, "" | "the" | "a" | "an" | "any" | "tools" | "with"));
        let asked = named.iter().any(|e| {
            e.url.split('?').next().unwrap_or_default().trim_end_matches('/') == base
                && tool.is_none_or(|t| e.sent.to_lowercase().contains(t))
        });
        if !asked {
            let what = tool.map(|t| format!(" for `{t}`")).unwrap_or_default();
            return Some(format!("the scenario is about the MCP server at {base}, and none of the calls you name asked it{what}"));
        }
    }
    if matches!(scenario.surface, Some((SurfaceKind::ApiRest, _))) {
        let place = given.split_once(" on ").and_then(|(_, r)| r.split_once(':')).map(|(p, _)| p.trim());
        if let Some(place) = place.filter(|p| p.contains('/') && !p.contains(' ')) {
            if !named.iter().any(|e| path_shows(e.path(), place)) {
                return Some(format!("none of the calls you name went to `{place}`"));
            }
        }
    }
    None
}

/// Why `cited` (indexes into `log`) and `reason` do not bear out a pass, if they do not.
pub(crate) fn objection(
    scenario: &Scenario,
    reason: &str,
    log: &[Evidence],
    cited: &[usize],
) -> Option<String> {
    let (Some(first), Some(last)) = (cited.iter().min(), cited.iter().max()) else {
        return Some(
            "name in `evidence` the calls of this task that show the expected result; every result \
             of a call to the system has its number in `evidence`"
                .into(),
        );
    };
    let (text, said) = (scenario.text.to_lowercase(), reason.to_lowercase());
    if let Some(w) = NOT_SEEN.iter().find(|w| said.contains(**w)) {
        return Some(format!("your reason says \"{w}\", so the expected result was not seen"));
    }
    let named: Vec<&Evidence> = cited.iter().map(|i| &log[*i]).collect();
    // "when <action>, then <expected>"; a sentence from a document may have neither half.
    let (given, expected) = match text.split_once(" then ") {
        Some((given, expected)) if given.contains("when ") => (given, Some(expected)),
        _ => (text.as_str(), None),
    };
    let kind = scenario.surface.map(|(k, _)| k);

    if has_any(given, &["filter", "search", "sort"])
        && !has_any(&text, &["empty", "no", "nothing"])
        && NOTHING_THERE.iter().any(|w| said.contains(w))
    {
        return Some("a list with nothing in it does not show that it is filtered".into());
    }

    if let Some(why) = wrong_place(scenario, given, &named) {
        return Some(why);
    }

    // Steps on a page: described is not done.
    let over_http = matches!(kind, Some(SurfaceKind::ApiRest | SurfaceKind::ApiGraphql | SurfaceKind::Mcp));
    let when = given.split_once("when ").map_or("", |(_, w)| w);
    let steps: Vec<_> = words(when).into_iter().filter_map(|w| Some((w, tools_for_step(w)?))).collect();
    let (span, acted) = (&log[*first..=*last], named.iter().any(|e| e.acted));
    if expected.is_some() && !over_http && !steps.is_empty() {
        if let Some(why) = missing_step(&steps, span) {
            return Some(format!("{why}; carry the steps out and look at the result"));
        }
    }

    let codes = named_statuses(expected.unwrap_or_default());
    if !codes.is_empty()
        && over_http
        && !named.iter().any(|e| codes.contains(&e.status))
    {
        return Some(format!("the scenario expects HTTP {codes:?}, and no call you name got it"));
    }
    // Signing in is a step on the way, unless it is what the scenario is about.
    let signs_in = words(when).into_iter().chain(words(expected.unwrap_or_default())).any(|w| {
        matches!(w, "sign" | "signing" | "signs" | "signed" | "log" | "logging" | "logs" | "login" | "token" | "session")
    });
    let writes: Vec<&&Evidence> =
        named.iter().filter(|e| e.is_write() && (signs_in || !e.is_sign_in())).collect();
    let written = writes.iter().any(|e| e.ok);
    let refused = writes.last().map(|e| format!(" ({})", e.line())).unwrap_or_default();
    if expected.is_some_and(promises_change) && !words(when).contains(&"get") {
        let done_on_page = acted && missing_step(&[], span).is_none();
        if !written && !done_on_page {
            return Some(format!(
                "the scenario promises a change, and no call you name made it{refused}. If something \
                 stands in the way, such as a limit of the account, record `not_yet_tested` and say what"
            ));
        }
        return None;
    }
    let goal = expected.unwrap_or(&text);
    if !writes.is_empty()
        && !written
        && !acted
        && codes.is_empty()
        && !has_any(goal, REFUSAL)
        && !has_any(goal, MAY_REFUSE)
    {
        return Some(format!("the request was refused{refused}, and the scenario does not expect that"));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const API: &str = "https://shop.example/api/v1";
    const MCP: &str = "https://shop.example/mcp";

    fn fetch(method: &str, path: &str, body: Value, status: u64, answer: &str) -> Evidence {
        let args = json!({"url": format!("https://shop.example{path}"), "method": method, "body": body});
        Evidence::of(names::FETCH_URL, &args, &json!({"status": status, "body": answer})).unwrap()
    }

    /// An action the page took; the tester's browser answers with the page as it is afterwards.
    fn ui(tool: &str) -> Evidence {
        Evidence::of(tool, &json!({"ref": "e1"}), &json!({"ok": true, "snapshot": {"elements": []}})).unwrap()
    }

    fn judge(kind: SurfaceKind, base: &str, text: &str, reason: &str, log: &[Evidence]) -> Option<String> {
        let all: Vec<usize> = (0..log.len()).collect();
        objection(&Scenario { text, surface: Some((&kind, base)) }, reason, log, &all)
    }
    fn api(text: &str, reason: &str, log: &[Evidence]) -> Option<String> {
        judge(SurfaceKind::ApiRest, API, text, reason, log)
    }
    fn web(text: &str, reason: &str, log: &[Evidence]) -> Option<String> {
        judge(SurfaceKind::WebPublic, "https://shop.example/", text, reason, log)
    }

    const POST_LISTING: &str = "As authenticated user on content/items: when posting a listing, then \
        creates listing successfully with validation for required fields";

    /// The case this check was written for: a login that worked, then a 402 and a 400.
    #[test]
    fn a_listing_that_was_never_created_is_not_verified() {
        let mut log = vec![
            fetch("POST", "/api/v1/auth/login", json!({"email": "x"}), 200, r#"{"token":"t"}"#),
            fetch("POST", "/api/v1/content/items", json!({"title": "Test"}), 402, r#"{"success":false,"status":402}"#),
            fetch("POST", "/api/v1/content/items", json!({}), 400, r#"{"success":false,"message":"Missing type"}"#),
        ];
        let why = api(POST_LISTING, "returned 400 and 402, so creation operates successfully", &log).unwrap();
        assert!(why.contains("promises a change") && why.contains("-> 400"), "{why}");
        let own_words = "Authenticated user successfully posted a listing (or attempted to)";
        assert!(api(POST_LISTING, own_words, &log).unwrap().contains("attempted to"));

        log.push(fetch("POST", "/api/v1/content/items", json!({"title": "Test"}), 201, r#"{"success":true,"data":{"id":7}}"#));
        assert_eq!(api(POST_LISTING, "201 with id 7; an empty body gave 400", &log), None);
    }

    #[test]
    fn a_refused_write_does_not_show_what_it_was_to_do() {
        let otp = "As anonymous visitor on auth/otp/request: when requesting OTP, then sends one-time code over WhatsApp";
        let conflict = [fetch("POST", "/api/v1/auth/otp/request", json!({}), 409, r#"{"success":false}"#)];
        assert!(api(otp, "409; the channel is WhatsApp", &conflict).unwrap().contains("-> 409"));
        let reset = "As anonymous visitor on auth/reset-password: when resetting password with token, then updates account password";
        let invalid = [fetch("POST", "/api/v1/auth/reset-password", json!({"token": "x"}), 400, "")];
        assert!(api(reset, "the endpoint exists", &invalid).is_some());
        let opens = "As authenticated user on chat/direct/{other}: when starting direct chat, then opens direct conversation with user";
        let denied = [fetch("POST", "/api/v1/chat/direct/23", json!({}), 403, "")];
        assert!(api(opens, "answered", &denied).unwrap().contains("refused"));
        // An answer that says 200 and reports the failure in its body is a failure.
        let hidden = [fetch("POST", "/api/v1/auth/reset-password", json!({}), 200, r#"{"success": false}"#)];
        assert!(api(reset, "200", &hidden).is_some());
    }

    #[test]
    fn a_promised_refusal_is_verified_by_the_refusal() {
        let post = |status| [fetch("POST", "/api/v1/content/items", json!({}), status, r#"{"success":false}"#)];
        for text in [
            "As anonymous on /api/v1/content/items: when POST, then receive 401 Unauthorized.",
            "As anonymous on content/items: when posting a listing, then the request is rejected and no listing is created",
            "As anonymous on content/items: when posting a listing, then a sign-in prompt is returned",
            "As customer on content/items: when the title is empty, then a validation error is returned",
            "As customer on content/items: when posting without a title, then returns an error and does not create the listing",
        ] {
            assert_eq!(api(text, "refused as expected", &post(401)), None, "{text}");
        }
        let named = "As anonymous on /api/v1/content/items: when POST, then receive 401 Unauthorized.";
        assert!(api(named, "refused", &post(404)).unwrap().contains("401"));
    }

    #[test]
    fn a_step_on_a_page_has_to_be_taken_and_looked_at() {
        let text = "As anonymous on Home: when selecting a Category from the dropdown and clicking Search, \
                    then results are filtered by that category";
        let look = ui(names::SNAPSHOT);
        assert!(web(text, "the dropdown has the options", std::slice::from_ref(&look)).unwrap().contains("selecting"));
        let only_selected = [ui(names::CLICK), ui(names::SELECT), look.clone()];
        assert!(web(text, "shown", &only_selected).unwrap().contains("clicking"));
        assert_eq!(web(text, "only jobs are listed", &[ui(names::SELECT), ui(names::CLICK)]), None);

        let blind = Evidence::of(names::CLICK, &json!({}), &json!({"ok": true})).unwrap();
        let link = "As anonymous on Home: when clicking All Classifieds, then the classifieds listing page loads";
        assert!(web(link, "it loads", std::slice::from_ref(&blind)).unwrap().contains("looked at"));
        assert_eq!(web(link, "it loads", &[blind, look]), None);
        let refused = Evidence::of(names::CLICK, &json!({}), &json!({"ok": false})).unwrap();
        assert!(web(link, "it loads", &[refused]).is_some());

        // An attribute in the source is not the behaviour.
        let price = "As anonymous on classifieds: when entering invalid price boundary values, then validation prevents submission";
        assert!(web(price, "min is 0", &[fetch("GET", "/classifieds", Value::Null, 200, "<input min=0>")]).is_some());
        // Signing in is one call, and a word typed into the address is a search.
        let login = Evidence::of(names::VAULT_LOGIN, &json!({"entry": "p"}), &json!({"ok": true})).unwrap();
        let sign_in = "As provider on login page: when entering valid credentials, then the dashboard shows";
        assert!(web(sign_in, "it shows", std::slice::from_ref(&login)).is_some());
        assert_eq!(web(sign_in, "it shows", &[login, ui(names::SNAPSHOT)]), None);
        let nav = Evidence::of(names::NAV, &json!({"url": "https://shop.example/services?q=zz"}), &json!({"ok": true}));
        let words = "As anonymous on services: when filtering with a word, then matching results show";
        assert_eq!(web(words, "2 of 9", &[nav.unwrap()]), None);
        // Steps between the first and the last call named count too.
        let log = [ui(names::FILL), ui(names::PRESS), ui(names::SNAPSHOT)];
        let search = "As anonymous on Home: when typing a word and clicking Search, then matching items show";
        let scenario = Scenario { text: search, surface: Some((&SurfaceKind::WebPublic, "")) };
        assert_eq!(objection(&scenario, "3 plumbers", &log, &[0, 2]), None);
    }

    #[test]
    fn a_pass_needs_calls_of_its_own_place() {
        let text = "As signed-in user on MCP server: when calling revoke_api_key without a JWT, then the server returns an authentication error";
        let mcp = |log: &[Evidence]| judge(SurfaceKind::Mcp, MCP, text, "refused", log);
        assert!(mcp(&[]).unwrap().contains("`evidence`"));
        let rest = fetch("DELETE", "/api/v1/mcp/api_keys/123", Value::Null, 401, "");
        assert!(mcp(&[rest]).unwrap().contains("revoke_api_key"));
        let call = |tool: &str| {
            let body = json!({"jsonrpc": "2.0", "method": "tools/call", "params": {"name": tool}});
            fetch("POST", "/mcp", body, 200, r#"{"jsonrpc":"2.0","error":{"code":-32001}}"#)
        };
        assert!(mcp(&[call("list_items")]).is_some());
        assert_eq!(mcp(&[call("revoke_api_key")]), None);
        let lists = "As anonymous on MCP server: when calling list_items, then the server returns listings";
        assert!(judge(SurfaceKind::Mcp, MCP, lists, "seen", &[call("list_items")]).is_some());

        let facets = "As anonymous visitor on content/items/facets: when fetching facets, then returns counts";
        let get = |path| [fetch("GET", path, Value::Null, 200, "{}")];
        assert!(api(facets, "seen", &get("/api/v1/content/items")).unwrap().contains("content/items/facets"));
        assert_eq!(api(facets, "seen", &get("/api/v1/content/items/facets?type=SHOP")), None);
    }

    #[test]
    fn a_reason_that_admits_the_test_is_missing_is_no_pass() {
        let log = [ui(names::FILL), ui(names::PRESS)];
        for reason in [
            "No error paths were triggered. Further testing is required.",
            "I will mark this as verified based on the category filtering.",
            "The results would be filtered accordingly.",
        ] {
            assert!(web("Every error path shows a friendly message", reason, &log).is_some(), "{reason}");
        }
        let filter = "As admin on Services: when searching services, then results filter";
        assert!(web(filter, "all counts show 0, so the list is empty", &log).unwrap().contains("nothing in it"));
        assert_eq!(web(filter, "2 of 9 rows are left, both plumbers", &log), None);
        let empty = "As admin on Services: when searching a word that is nowhere, then an empty state shows";
        assert_eq!(web(empty, "the empty state shows", &log), None);
    }

    #[test]
    fn what_was_done_is_told_from_what_is_shown() {
        for yes in [
            "creates listing successfully", "the server creates a booking", "the password is changed",
            "a password reset email token is sent", "shows a notice and the item is deleted",
            "records structured telemetry event successfully",
        ] {
            assert!(promises_change(yes), "{yes}");
        }
        for no in [
            "returns listings with featured priority", "shows orders sorted by created date",
            "the records are listed", "no listing is created", "the server does not record consent",
            "validation prevents submission or handles gracefully", "only items that are created by the user show",
        ] {
            assert!(!promises_change(no), "{no}");
        }
    }
}
