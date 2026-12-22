mod command;
mod discover;
mod http;
mod sse;

use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::store::{MindConfig, MindKind};

pub use self::discover::{DiscoveredMind, discover_minds, find_on_path};
pub use self::sse::{
    ANTHROPIC_DEFAULT_BASE, ANTHROPIC_VERSION, GEMINI_DEFAULT_BASE, OPENAI_DEFAULT_BASE,
    list_models,
};

pub const DEFAULT_IDLE_TIMEOUT: Duration = Duration::from_secs(60);
pub const DEFAULT_MAX_REPLY_BYTES: usize = 4 * 1024 * 1024; // 4 MiB

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatMessage {
    pub role: MessageRole,
    pub content: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MessageRole {
    User,
    Assistant,
}

#[derive(Debug, Clone)]
pub struct MindRequest {
    pub system: String,
    pub messages: Vec<ChatMessage>,
}

#[derive(Debug, Clone, Copy)]
pub struct StreamLimits {
    pub idle_timeout: Duration,
    pub max_reply_bytes: usize,
    pub command_timeout: Duration,
}

impl Default for StreamLimits {
    fn default() -> Self {
        Self {
            idle_timeout: DEFAULT_IDLE_TIMEOUT,
            max_reply_bytes: DEFAULT_MAX_REPLY_BYTES,
            command_timeout: Duration::from_secs(120),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StreamOutcome {
    Complete,
    /// The provider hit its output token limit; partial trailing actions must not be applied.
    Truncated(String),
}

/// Builds an HTTP client strictly configured for mind calls (no automatic redirects so API keys
/// can never be forwarded to a different host).
pub fn build_mind_http_client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .user_agent(format!("Evolutio/{}", env!("CARGO_PKG_VERSION")))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|e| format!("mind http client init failed: {e}"))
}

/// Streams text chunks from any of the four mind kinds, honouring cancellation, idle timeouts,
/// and reply size caps.
pub async fn stream_mind(
    client: &reqwest::Client,
    cfg: &MindConfig,
    api_key: Option<&str>,
    req: &MindRequest,
    cancel: CancellationToken,
    tx: mpsc::Sender<String>,
) -> Result<StreamOutcome, String> {
    stream_mind_with_limits(
        client,
        cfg,
        api_key,
        req,
        StreamLimits::default(),
        cancel,
        tx,
    )
    .await
}

pub async fn stream_mind_with_limits(
    client: &reqwest::Client,
    cfg: &MindConfig,
    api_key: Option<&str>,
    req: &MindRequest,
    limits: StreamLimits,
    cancel: CancellationToken,
    tx: mpsc::Sender<String>,
) -> Result<StreamOutcome, String> {
    match cfg.kind {
        MindKind::Anthropic => {
            http::stream_anthropic(client, cfg, api_key, req, limits, cancel, tx).await
        }
        MindKind::Command => command::stream_command(cfg, req, limits, cancel, tx).await,
        MindKind::Gemini => {
            http::stream_gemini(client, cfg, api_key, req, limits, cancel, tx).await
        }
        MindKind::Openai => {
            http::stream_openai(client, cfg, api_key, req, limits, cancel, tx).await
        }
    }
}

/// Extracts a plain human-readable sentence from a provider error response instead of raw JSON.
pub(crate) fn format_provider_error(status: u16, raw: &str) -> String {
    if let Ok(val) = serde_json::from_str::<serde_json::Value>(raw) {
        let msg = val
            .get("error")
            .and_then(|e| {
                if let Some(s) = e.as_str() {
                    Some(s)
                } else {
                    e.get("message").and_then(|m| m.as_str())
                }
            })
            .or_else(|| val.get("message").and_then(|m| m.as_str()))
            .or_else(|| val.get("detail").and_then(|m| m.as_str()));
        if let Some(clean) = msg.map(str::trim).filter(|s| !s.is_empty()) {
            let short: String = clean.chars().take(240).collect();
            return format!("The mind reported an error: {short}");
        }
    }
    match status {
        401 | 403 => {
            "The mind rejected the access key. Check your key in Keeper -> Minds.".to_string()
        }
        402 => "The mind provider reported insufficient credits.".to_string(),
        429 => "The mind provider is rate-limiting requests right now. Try again shortly."
            .to_string(),
        301 | 302 | 303 | 307 | 308 => {
            "The mind address redirected to another location; update the server address in Keeper -> Minds."
                .to_string()
        }
        500..=599 => format!("The mind service returned a server error (HTTP {status})."),
        _ => {
            let clean: String = raw.trim().chars().take(180).collect();
            if clean.is_empty() || clean.starts_with('{') || clean.starts_with('<') {
                format!("The mind service returned HTTP {status}.")
            } else {
                format!("The mind service returned HTTP {status}: {clean}")
            }
        }
    }
}
