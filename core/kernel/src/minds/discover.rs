use std::path::PathBuf;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::store::MindKind;

use super::{ANTHROPIC_DEFAULT_BASE, GEMINI_DEFAULT_BASE, OPENAI_DEFAULT_BASE};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiscoveredMind {
    pub label: String,
    pub kind: MindKind,
    pub source: String,
    #[serde(default)]
    pub base_url: String,
    #[serde(default)]
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub env_var: String,
    #[serde(default)]
    pub models: Vec<String>,
}

/// Discovers local OpenAI-compatible servers, proven-safe CLI presets on PATH, and API keys
/// in environment variables. Strictly sorted alphabetically by label; no provider is favoured.
///
/// Only CLI presets proven to have shell, file, search, and MCP tools disabled with their exact
/// saved arguments are offered automatically (currently `claude`). Other tools (such as `codex`
/// or `agy`) can still be configured manually under "Command on this computer".
pub async fn discover_minds(client: &reqwest::Client) -> Vec<DiscoveredMind> {
    let mut found = Vec::new();

    let local_probes = [
        (
            "LM Studio (running on this computer)",
            "http://127.0.0.1:1234/v1",
        ),
        (
            "Ollama (running on this computer)",
            "http://127.0.0.1:11434/v1",
        ),
        (
            "llama.cpp (running on this computer)",
            "http://127.0.0.1:8080/v1",
        ),
        (
            "vLLM (running on this computer)",
            "http://127.0.0.1:8000/v1",
        ),
    ];

    let mut handles = Vec::new();
    for (label, url) in local_probes {
        let client_c = client.clone();
        let label_s = label.to_string();
        let url_s = url.to_string();
        handles.push(tokio::spawn(async move {
            let probe_url = format!("{url_s}/models");
            let resp = client_c
                .get(&probe_url)
                .timeout(Duration::from_millis(400))
                .send()
                .await
                .ok()?;
            if !resp.status().is_success() {
                return None;
            }
            let val: serde_json::Value = resp.json().await.ok()?;
            let mut models: Vec<String> = val
                .get("data")
                .and_then(|d| d.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|i| i.get("id").and_then(|s| s.as_str()).map(String::from))
                        .collect()
                })
                .unwrap_or_default();
            models.sort();
            Some(DiscoveredMind {
                label: label_s,
                kind: MindKind::Openai,
                source: "local".to_string(),
                base_url: url_s,
                command: String::new(),
                args: Vec::new(),
                env_var: String::new(),
                models,
            })
        }));
    }
    for h in handles {
        if let Ok(Some(item)) = h.await {
            found.push(item);
        }
    }

    // Proven-safe local assistant only (full path stored so `.cmd` shims on Windows work directly).
    if let Some(claude_path) = find_on_path("claude") {
        found.push(DiscoveredMind {
            label: "Claude (installed on this computer)".to_string(),
            kind: MindKind::Command,
            source: "command".to_string(),
            base_url: String::new(),
            command: claude_path.to_string_lossy().into_owned(),
            args: vec![
                "--print".to_string(),
                "--tools".to_string(),
                String::new(),
                "--strict-mcp-config".to_string(),
                "--setting-sources".to_string(),
                String::new(),
                "--disable-slash-commands".to_string(),
                "--output-format".to_string(),
                "stream-json".to_string(),
                "--include-partial-messages".to_string(),
                "--verbose".to_string(),
            ],
            env_var: String::new(),
            models: Vec::new(),
        });
    }

    let env_checks = [
        (
            "Anthropic (key saved on this computer)",
            MindKind::Anthropic,
            ANTHROPIC_DEFAULT_BASE,
            "ANTHROPIC_API_KEY",
        ),
        (
            "Google Gemini (key saved on this computer)",
            MindKind::Gemini,
            GEMINI_DEFAULT_BASE,
            "GEMINI_API_KEY",
        ),
        (
            "OpenAI (key saved on this computer)",
            MindKind::Openai,
            OPENAI_DEFAULT_BASE,
            "OPENAI_API_KEY",
        ),
        (
            "OpenRouter (key saved on this computer)",
            MindKind::Openai,
            "https://openrouter.ai/api/v1",
            "OPENROUTER_API_KEY",
        ),
    ];
    for (label, kind, base_url, var) in env_checks {
        if std::env::var(var).is_ok_and(|v| !v.trim().is_empty()) {
            found.push(DiscoveredMind {
                label: label.to_string(),
                kind,
                source: "env".to_string(),
                base_url: base_url.to_string(),
                command: String::new(),
                args: Vec::new(),
                env_var: var.to_string(),
                models: Vec::new(),
            });
        }
    }

    found.sort_by_key(|a| a.label.to_ascii_lowercase());
    found
}

pub fn find_on_path(bin: &str) -> Option<PathBuf> {
    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        #[cfg(windows)]
        {
            for ext in ["exe", "cmd", "bat"] {
                let with_ext = dir.join(format!("{bin}.{ext}"));
                if with_ext.is_file() {
                    return Some(with_ext);
                }
            }
        }
        let candidate = dir.join(bin);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}
