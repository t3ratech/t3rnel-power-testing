//! Agent Card discovery metadata.

use serde::{Deserialize, Serialize};
use t3rnel_power_testing_core::AgentRole;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentCard {
    pub name: String,
    pub description: String,
    pub version: String,
    pub url: String,
    pub provider: Provider,
    #[serde(default)]
    pub capabilities: Capabilities,
    #[serde(default)]
    pub skills: Vec<Skill>,
    #[serde(default)]
    pub authentication: Authentication,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Provider {
    pub organization: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Capabilities {
    #[serde(default)]
    pub streaming: bool,
    #[serde(default)]
    pub push_notifications: bool,
    #[serde(default)]
    pub state_transition_history: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Skill {
    pub id: String,
    pub name: String,
    pub description: String,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub input_schema: serde_json::Value,
    #[serde(default)]
    pub roles: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Authentication {
    #[serde(default = "default_scheme")]
    pub schemes: Vec<String>,
}

impl Default for Authentication {
    fn default() -> Self {
        Self {
            schemes: default_scheme(),
        }
    }
}

fn default_scheme() -> Vec<String> {
    vec!["bearer".into()]
}

impl AgentCard {
    /// A card for an in-process role agent. A2A cards must advertise at least one
    /// skill, so a caller that names none gets the role itself as the skill.
    pub fn for_role(role: AgentRole, name: &str, description: &str, skills: Vec<Skill>) -> Self {
        let skills = if skills.is_empty() {
            vec![Skill {
                id: role.as_str().into(),
                name: name.into(),
                description: description.into(),
                tags: vec![role.as_str().into()],
                input_schema: serde_json::Value::Null,
                roles: vec![role.as_str().into()],
            }]
        } else {
            skills
        };
        Self {
            name: name.into(),
            description: description.into(),
            version: env!("CARGO_PKG_VERSION").into(),
            url: format!("in-process://{}", role.as_str()),
            provider: Provider {
                organization: "t3rnel".into(),
                url: Some("https://t3ratech.co.zw".into()),
            },
            capabilities: Capabilities {
                streaming: true,
                push_notifications: false,
                state_transition_history: true,
            },
            skills,
            authentication: Authentication { schemes: vec![] },
        }
    }
}
