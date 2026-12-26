//! Bounded prompt context assembly for agent task execution.

use crate::prompts::{PromptOverrides, PromptVars};
use crate::roles::{role_card, system_prompt_for_vars_over};
use serde_json::Value;
use t3rnel_power_testing_core::*;
use t3rnel_power_testing_knowledge::{memory_digest, Experience, KnowledgePack};

pub struct AgentContext<'a> {
    pub role: AgentRole,
    pub task_kind: TaskKind,
    pub payload: &'a Value,
    pub packs: &'a [KnowledgePack],
    pub experiences: &'a [Experience],
    pub surface_summary: Option<String>,
    pub budget_note: Option<String>,
    pub history: Vec<String>,
    pub prompt_overrides: Option<PromptOverrides>,
}

impl<'a> AgentContext<'a> {
    pub fn messages(&self) -> (ChatMessagePair, Vec<t3rnel_power_testing_llm::ChatMessage>) {
        let system = system_prompt_for_vars_over(
            self.role,
            &self.prompt_vars(),
            self.prompt_overrides.as_ref(),
        );
        let user = self.user_prompt();
        (
            ChatMessagePair {
                system: system.clone(),
                user: user.clone(),
            },
            vec![
                t3rnel_power_testing_llm::ChatMessage::system(system),
                t3rnel_power_testing_llm::ChatMessage::user(user),
            ],
        )
    }

    /// Pull `{{placeholder}}` values out of the task payload where present so
    /// role prompts render with real run/persona/surface context.
    fn prompt_vars(&self) -> PromptVars {
        let mut v = PromptVars::from_payload(self.payload);
        if v.surface.is_none() {
            v.surface = self.surface_summary.clone();
        }
        if v.budget.is_none() {
            v.budget = self.budget_note.clone();
        }
        v
    }

    fn user_prompt(&self) -> String {
        let card = role_card(self.role);
        let mut out = String::new();
        out.push_str(&format!(
            "## Task\n\nKind: `{}`\n\n",
            self.task_kind.as_str()
        ));
        out.push_str(&format!(
            "Payload:\n```json\n{}\n```\n\n",
            pretty_json(self.payload)
        ));

        let digest = memory_digest(self.packs, self.experiences, self.task_kind.as_str(), 3000);
        if !digest.trim().is_empty() {
            out.push_str(&digest);
            out.push('\n');
        }
        if let Some(s) = &self.surface_summary {
            out.push_str(&format!("## Surface state\n\n{}\n\n", s));
        }
        if let Some(b) = &self.budget_note {
            out.push_str(&format!("## Budget\n\n{}\n\n", b));
        }
        if !self.history.is_empty() {
            out.push_str("## Prior context\n\n");
            for h in self.history.iter().rev().take(10).rev() {
                out.push_str(&format!("- {}\n", h));
            }
            out.push('\n');
        }
        out.push_str(&format!(
            "## Your tools\n\nYou may call: {}. When done, call `finish` with your result.\n",
            card.tools.join(", ")
        ));
        out
    }
}

pub struct ChatMessagePair {
    pub system: String,
    pub user: String,
}

fn pretty_json(v: &Value) -> String {
    serde_json::to_string_pretty(v).unwrap_or_else(|_| v.to_string())
}
