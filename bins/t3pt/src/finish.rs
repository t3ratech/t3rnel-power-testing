//! Waiting for a run to end, and what to say then: what was found and what to do next.

use crate::commands::Client;
use anyhow::{Context, Result};
use serde_json::Value;

const ENDED: [&str; 3] = ["gated", "stopped", "failed"];

pub fn ended(state: &str) -> bool {
    ENDED.contains(&state)
}

/// The state and findings of a run once it has ended.
pub async fn wait_for(c: &Client, run: &str) -> Result<(String, Vec<Value>)> {
    loop {
        let row = c.get(&format!("/api/v1/runs/{run}")).await?;
        let state = row["state"].as_str().or_else(|| row["run"]["state"].as_str()).context("the run has no state")?;
        if ended(state) {
            return Ok((state.to_string(), findings(c, run).await?));
        }
        tokio::time::sleep(std::time::Duration::from_secs(5)).await;
    }
}

pub async fn findings(c: &Client, run: &str) -> Result<Vec<Value>> {
    let v = c.get(&format!("/api/v1/runs/{run}/findings")).await?;
    Ok(v["findings"].as_array().context("the engine returned no findings list")?.clone())
}

/// The end of a run in words: the count by severity, the worst titles and the next steps.
pub fn closing_words(state: &str, project: &str, run: &str, findings: &[Value]) -> String {
    let severities = ["critical", "high", "medium", "low", "info"];
    let rank = |f: &Value| severities.iter().position(|s| f["severity"].as_str().is_some_and(|v| v.eq_ignore_ascii_case(s))).unwrap_or(severities.len());
    let mut out = format!("\nThe run ended: {state}.\n");
    if findings.is_empty() {
        out.push_str("No problem was recorded. That does not prove there is none: it covers only what this run reached.\n");
    } else {
        let counts: Vec<String> = severities
            .iter()
            .enumerate()
            .filter_map(|(i, s)| Some((findings.iter().filter(|f| rank(f) == i).count(), s)).filter(|(n, _)| *n > 0))
            .map(|(n, s)| format!("{n} {s}"))
            .collect();
        out.push_str(&format!("Found {} problem(s): {}.\n", findings.len(), counts.join(", ")));
        let mut worst: Vec<&Value> = findings.iter().collect();
        worst.sort_by_key(|f| rank(f));
        for f in worst.iter().take(5) {
            out.push_str(&format!("  - {}\n", f["title"].as_str().unwrap_or("(no title)")));
        }
    }
    out.push_str("\nNext:\n");
    if state == "failed" {
        out.push_str("  t3pt doctor                                   says what stopped the run\n");
    }
    out.push_str(&format!(
        "  t3pt report {run} --format html > report.html   the full report with evidence\n\
         \x20 t3pt findings list {project} --run-id {run}   each problem with how to see it again\n\
         \x20 t3pt surface create <project> <name> --base https://your.site   then test your own site\n\
         \x20 Test only sites you own or have permission to test.\n"
    ));
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_end_of_a_run_says_what_was_found_and_what_to_do_next() {
        let found = [json!({"severity": "low", "title": "Small thing"}), json!({"severity": "critical", "title": "Anyone can read orders"})];
        let text = closing_words("gated", "p1", "r1", &found);
        assert!(text.contains("Found 2 problem(s): 1 critical, 1 low."), "{text}");
        assert!(text.find("Anyone can read orders").unwrap() < text.find("Small thing").unwrap());
        assert!(text.contains("t3pt report r1") && text.contains("t3pt findings list p1 --run-id r1") && !text.contains("doctor"));
        let none = closing_words("failed", "p1", "r1", &[]);
        assert!(none.contains("does not prove there is none") && none.contains("t3pt doctor"));
        assert!(!text.to_lowercase().contains("price") && !text.to_lowercase().contains("plan"), "no sales talk in the public program");
    }

    #[test]
    fn only_a_finished_run_counts_as_ended() {
        assert!(["gated", "stopped", "failed"].iter().all(|s| ended(s)));
        assert!(!["draft", "preflight", "mapping", "running", "saturating", "paused"].iter().any(|s| ended(s)));
    }
}
