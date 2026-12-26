    use super::*;

    #[test]
    fn a_name_and_steps_are_enough_to_save_a_journey() {
        let project = ProjectId::new();
        let surface = SurfaceId::new();
        let j = journey_from_args(
            &json!({"name": "buy", "project_id": "made-up", "steps": [
                {"kind": "ui", "surface": surface, "goal": "open a listing"},
                {"kind": "api", "method": "GET", "path": "/health"}
            ]}),
            project,
        )
        .expect("journey");
        assert_eq!(j.project_id, project);
        assert_eq!(j.steps[0].id, "steps-1");
        assert_eq!(j.steps[1].id, "steps-2");
    }

    #[test]
    fn a_step_without_a_kind_is_refused_with_what_a_step_needs() {
        let err = journey_from_args(&json!({"name": "x", "steps": [{"goal": "g"}]}), ProjectId::new())
            .expect_err("no kind");
        assert!(err.contains("kind") && err.contains("ui {surface, goal}"), "{err}");
    }
}

fn string_array(args: &Value, key: &str) -> Vec<String> {
    args.get(key)
        .and_then(|v| v.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str().map(String::from))
                .collect()
        })
        .unwrap_or_default()
}

fn norm(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ").to_ascii_lowercase()
}

/// The status a Judge verdict moves a finding to. A replay that could not run
/// (request failed, target unreachable, tool error) proves nothing either way: the
/// finding stays a candidate for one more replay, and a second inconclusive replay
/// marks it flaky. Only a replay that ran and did not show the defect rejects it.
pub(crate) fn verdict_status(
    reproduced: bool,
    inconclusive: bool,
    flake_kind: Option<&str>,
    prior_inconclusive: bool,
) -> FindingStatus {
    match flake_kind {
        Some("timeout" | "order-dependent" | "data-dependent") => FindingStatus::Flaky,
        _ if reproduced => FindingStatus::Reproduced,
        _ if inconclusive && prior_inconclusive => FindingStatus::Flaky,
        _ if inconclusive => FindingStatus::Candidate,
        _ => FindingStatus::Rejected,
    }
}

/// Why an `emit_finding` call is not a defect, if it is not: missing expected,
/// actual or steps, expected and actual being the same, a title that reports a pass, or one that reports
/// a test the agent could not run (a gap in the run, not a bug in the target).
pub(crate) fn finding_rejection(title: &str, expected: &str, actual: &str, repro: &[String]) -> Option<String> {
    if expected.is_empty() || actual.is_empty() {
        return Some(
            "emit_finding needs `expected` (what should happen, and why) and `actual` \
             (what the target did). Without both it is not a defect."
                .into(),
        );
    }
    if repro.iter().all(|step| step.trim().is_empty()) {
        return Some(
            "emit_finding needs `repro`: the steps you took, starting with the page, command or tool. \
             For a 404, the first step says which page, tool or document gives that address; \
             an address you guessed is not a defect when it does not exist."
                .into(),
        );
    }
    if norm(expected) == norm(actual) {
        return Some("expected and actual are the same: that is a passing check. Use `note`.".into());
    }
    let t = norm(title);
    let negated = ["missing", "not ", "no ", "without", "fail", "broken", "absent", "lack", "wrong", "incorrect", "invalid", "error", "leak", "expos", "bypass"]
        .iter()
        .any(|w| t.contains(w));
    let last = t.split_whitespace().last().unwrap_or("");
    let reports_pass = ["present", "verified", "passes", "passed", "compliant", "works", "found", "ok"]
        .contains(&last);
    let praises = t.split_whitespace().any(|w| {
        matches!(w, "proper" | "properly" | "correct" | "correctly" | "successful" | "successfully" | "consistent")
    });
    let a = norm(actual);
    let actual_is_expected = ["matches expected", "matches the expected", "as expected", "consistent with expected", "behaves as documented", "works as intended"]
        .iter()
        .any(|w| a.contains(w));
    if (reports_pass || praises || actual_is_expected) && !negated {
        return Some(format!(
            "\"{title}\" reports a check that passed. Findings are defects only; record passes with `note`."
        ));
    }
    if ["could not", "unable to", "not verified", "cannot be verified", "not tested", "incomplete", "not confirmed", "verification blocked", "check blocked"]
        .iter()
        .any(|w| t.contains(w))
    {
        return Some(format!(
            "\"{title}\" describes a test that was not done, which is a gap in this run, not a \
             defect in the target. Note it, then test it another way (browser, API, another persona)."
        ));
    }
    None
}

/// A document claim names the passage it comes from, and its quote is the document's own words:
/// the whole passage when the given quote is not in it.
fn document_source(document_id: DocumentId, passages: &HashMap<String, String>, item: &Value) -> Result<ClaimSource, String> {
    let span_id = item.get("span_id").and_then(Value::as_str).unwrap_or("").trim();
    let passage = passages
        .get(span_id)
        .ok_or_else(|| format!("`span_id` \"{span_id}\" is not a passage of this task"))?;
    let quote = item
        .get("quote")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|q| !q.is_empty() && passage.contains(q))
        .unwrap_or(passage);
    Ok(ClaimSource::Document { document_id, span_id: span_id.into(), quote: quote.into() })
}

/// One bounded, compact page of live claims for a model to read. A project can hold a
/// thousand claims; whole records for all of them do not fit in a prompt.
fn claim_page(claims: Vec<Claim>, surface: Option<SurfaceId>, offset: usize, limit: usize) -> Value {
    let live: Vec<Claim> = claims
        .into_iter()
        .filter(|c| !c.stale && surface.is_none_or(|s| c.surfaces.contains(&s)))
        .collect();
    let total = live.len();
    let page: Vec<Value> = live
        .into_iter()
        .skip(offset)
        .take(limit.clamp(1, 100))
        .map(|c| {
            let text: String = c.text.chars().take(240).collect();
            json!({"id": c.id, "text": text, "module": c.module, "surfaces": c.surfaces, "verdict": c.verdict})
        })
        .collect();
    let next = offset + page.len();
    json!({"total": total, "offset": offset, "next_offset": (next < total).then_some(next), "claims": page})
}

#[cfg(test)]
mod claim_page_tests {
    use super::*;

    #[test]
    fn a_document_claim_quotes_the_passage_it_names() {
        let doc = DocumentId::new();
        let passages = HashMap::from([("sec-1.p1".to_string(), "An expired code is refused with status 401.".to_string())]);
        let quote = |item: Value| match document_source(doc, &passages, &item)? {
            ClaimSource::Document { document_id, span_id, quote } if document_id == doc && span_id == "sec-1.p1" => Ok(quote),
            other => Err(format!("{other:?}")),
        };
        assert_eq!(quote(json!({"span_id": "sec-1.p1", "quote": "refused with status 401"})).unwrap(), "refused with status 401");
        assert_eq!(quote(json!({"span_id": "sec-1.p1", "quote": "invented"})).unwrap(), passages["sec-1.p1"]);
        assert!(quote(json!({"span_id": "sec-9.p1"})).unwrap_err().contains("sec-9.p1"));
        assert!(quote(json!({"text": "no passage"})).is_err());
    }

    fn claim(text: &str, stale: bool) -> Claim {
        let source: ClaimSource = serde_json::from_value(json!({"type": "observation", "observation_id": ObservationId::new(), "note": "seen"}))
            .expect("claim source");
        let mut c = Claim::new(ProjectId::new(), text.to_string(), source, None, Vec::new());
        c.stale = stale;
        c
    }

    #[test]
    fn claims_come_in_compact_pages_without_the_stale_ones() {
        let mut all: Vec<Claim> = (0..150).map(|i| claim(&format!("scenario {i} {}", "x".repeat(500)), false)).collect();
        all.push(claim("set aside", true));

        let first = claim_page(all.clone(), None, 0, 1000);
        assert_eq!(first["total"], 150);
        assert_eq!(first["claims"].as_array().unwrap().len(), 100, "a page is capped");
        assert_eq!(first["next_offset"], 100);
        assert!(first["claims"][0]["text"].as_str().unwrap().len() <= 240);

        let rest = claim_page(all, None, 100, 40);
        assert_eq!(rest["claims"].as_array().unwrap().len(), 40);
        assert_eq!(rest["next_offset"], 140);
    }
}

#[cfg(test)]
mod finding_rejection_tests {
    use super::*;

    fn rejection(title: &str, expected: &str, actual: &str) -> Option<String> {
        finding_rejection(title, expected, actual, &["Open /".to_string()])
    }

    #[test]
    fn a_finding_says_how_to_see_it() {
        let with = |steps: &[&str]| {
            let steps: Vec<String> = steps.iter().map(|s| s.to_string()).collect();
            finding_rejection("Order page answers 404", "the order", "404", &steps)
        };
        for none in [&[][..], &["", "  "][..]] {
            assert!(with(none).is_some_and(|why| why.contains("an address you guessed")));
        }
        assert!(with(&["Open /orders and select the first order"]).is_none());
    }

    #[test]
    fn a_replay_that_could_not_run_does_not_reject() {
        use FindingStatus::*;
        assert_eq!(verdict_status(false, true, None, false), Candidate);
        assert_eq!(verdict_status(false, true, None, true), Flaky);
        assert_eq!(verdict_status(false, false, None, false), Rejected);
        assert_eq!(verdict_status(false, false, None, true), Rejected);
        assert_eq!(verdict_status(true, true, None, true), Reproduced);
        assert_eq!(verdict_status(false, false, Some("timeout"), false), Flaky);
        assert_eq!(verdict_status(false, false, Some("pass"), false), Rejected);
    }

    #[test]
    fn passes_and_harness_gaps_are_refused() {
        let e = "a privacy policy link on every page";
        assert!(rejection("Privacy Policy present", e, "footer links to /privacy").is_some());
        assert!(rejection("Meta tags and Open Graph data present", e, "x").is_some());
        assert!(rejection("Open Graph image dimensions not verified", e, "x").is_some());
        assert!(rejection("Automated geometry and contrast checks incomplete", e, "x").is_some());
        assert!(rejection("Focus order visibility not confirmed", e, "x").is_some());
        assert!(rejection("Login endpoint rejects bad credentials with proper status", e, "401 Invalid credentials").is_some());
        assert!(rejection("Successful user registration returns JWT token", e, "200 with token").is_some());
        assert!(rejection("JSON envelope for unauthenticated calls", e, "Observed envelope matches expected format").is_some());
        // Praise words inside a real defect do not hide it.
        assert!(rejection("Successful login not possible after reset", e, "401").is_none());
        assert!(rejection("Inconsistent response envelope between success and error", e, "two shapes").is_none());
        assert!(rejection("Policy Content Verification Blocked", e, "x").is_some());
        // A defect that blocks users is still a defect.
        assert!(rejection("Checkout blocked by expired session", e, "x").is_none());
        assert!(rejection("Cookie banner", "shown once", "Shown   ONCE").is_some());
    }

    #[test]
    fn a_defect_needs_expected_and_actual() {
        assert!(rejection("Cookie Policy missing", "", "none").is_some());
        assert!(rejection("Cookie Policy missing", "a cookie policy", "").is_some());
    }

    #[test]
    fn real_defects_pass_including_negated_pass_words() {
        let ok = |t: &str| rejection(t, "x is shown", "x is not shown").is_none();
        assert!(ok("Cookie Policy missing"));
        assert!(ok("Duplicate canonical tags with mismatched hosts"));
        assert!(ok("Error envelope leaks internal stack traces"));
        assert!(ok("Terms of service link not present"));
        assert!(ok("No error feedback when login fails"));
        assert!(ok("Share button opens the wrong page on Facebook"));
    }
