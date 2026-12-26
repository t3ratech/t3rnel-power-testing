//! Saturation detection for exploration exhaustion.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default)]
pub struct SaturationInput {
    pub new_states_this_cycle: usize,
    pub cycles_since_new_state: u32,
    pub untested_claims: usize,
    pub findings_this_cycle: usize,
    pub findings_last_cycle: usize,
    pub budget_fraction: f32,
    pub cycles_run: u32,
    pub max_cycles: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SaturationVerdict {
    pub saturated: bool,
    pub reasons: Vec<String>,
    pub next_phase: &'static str,
}

/// Evaluates whether the run has reached exploration saturation.
pub fn evaluate(input: &SaturationInput) -> SaturationVerdict {
    let mut reasons = Vec::new();
    let mut saturated = false;

    if input.cycles_run >= input.max_cycles {
        reasons.push(format!("max cycles {} reached", input.max_cycles));
        saturated = true;
    }
    if input.budget_fraction >= 0.95 {
        reasons.push("budget 95% consumed".into());
        saturated = true;
    }

    if input.untested_claims == 0 && input.new_states_this_cycle == 0 {
        reasons.push("all claims tested and no new states".into());
        saturated = true;
    }
    if input.cycles_since_new_state >= 3 && input.untested_claims == 0 {
        reasons.push(format!("no new states for {} cycles", input.cycles_since_new_state));
        saturated = true;
    }
    if input.cycles_since_new_state >= 3
        && input.findings_this_cycle == 0
        && input.findings_last_cycle == 0
        && input.untested_claims <= 2
    {
        reasons.push("diminishing returns: flat findings and near-complete claims".into());
        saturated = true;
    }

    let next_phase = if saturated { "gate" } else { "running" };
    SaturationVerdict {
        saturated,
        reasons,
        next_phase,
    }
}
