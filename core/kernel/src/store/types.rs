use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Fate {
    Born,
    Sibling,
    Stillborn,
    Kept,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Life {
    pub id: String,
    pub parent: Option<String>,
    pub wish: String,
    pub title: String,
    pub note: String,
    pub by: String,
    pub at: String,
    pub tree: BTreeMap<String, String>,
    pub fate: Fate,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub litter: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LifeSummary {
    pub id: String,
    pub parent: Option<String>,
    pub wish: String,
    pub title: String,
    pub note: String,
    pub by: String,
    pub at: String,
    pub fate: Fate,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub litter: Option<String>,
}

impl From<&Life> for LifeSummary {
    fn from(l: &Life) -> Self {
        Self {
            id: l.id.clone(),
            parent: l.parent.clone(),
            wish: l.wish.clone(),
            title: l.title.clone(),
            note: l.note.clone(),
            by: l.by.clone(),
            at: l.at.clone(),
            fate: l.fate,
            litter: l.litter.clone(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MindKind {
    Anthropic,
    Command,
    Gemini,
    Openai,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MindConfig {
    pub id: String,
    pub name: String,
    pub kind: MindKind,
    #[serde(default)]
    pub base_url: String,
    #[serde(default)]
    pub model: String,
    #[serde(default)]
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
    /// Legacy per-mind timeout field kept only so older `minds.json` files still load.
    /// Ignored at runtime: the single time limit in `limits.json` governs every mind.
    #[serde(default, skip_serializing)]
    pub timeout_secs: u64,
}

fn default_reply_timeout_secs() -> u64 {
    600
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct MindsFile {
    pub active: Option<String>,
    pub minds: Vec<MindConfig>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Limits {
    #[serde(default = "default_mind_calls_per_hour")]
    pub mind_calls_per_hour: u32,
    #[serde(default = "default_rounds_per_wish")]
    pub rounds_per_wish: u32,
    #[serde(default = "default_ask_per_hour")]
    pub ask_per_hour: u32,
    #[serde(default = "default_ask_max_chars")]
    pub ask_max_chars: usize,
    #[serde(default = "default_reply_timeout_secs", alias = "reply_timeout_secs")]
    pub command_timeout_secs: u64,
}

fn default_mind_calls_per_hour() -> u32 {
    200
}
fn default_rounds_per_wish() -> u32 {
    24
}
fn default_ask_per_hour() -> u32 {
    60
}
fn default_ask_max_chars() -> usize {
    8000
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            mind_calls_per_hour: default_mind_calls_per_hour(),
            rounds_per_wish: default_rounds_per_wish(),
            ask_per_hour: default_ask_per_hour(),
            ask_max_chars: default_ask_max_chars(),
            command_timeout_secs: default_reply_timeout_secs(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PendingWatchdog {
    pub new_life: String,
    pub previous_life: String,
}
