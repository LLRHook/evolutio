mod command;
mod discover;
mod http;
mod sse;

use std::fmt;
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

pub const DEFAULT_REPLY_TIMEOUT: Duration = Duration::from_secs(600);
pub const DEFAULT_IDLE_TIMEOUT: Duration = DEFAULT_REPLY_TIMEOUT;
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
            command_timeout: DEFAULT_REPLY_TIMEOUT,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MindEvent {
    /// Reply text streamed from the mind.
    Text(String),
    /// Honest sign of life while the mind is thinking (reasoning deltas, keep-alive comments, pings).
    Thinking,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MindError {
    pub message: String,
    pub retryable_network: bool,
}

impl MindError {
    pub fn fatal(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            retryable_network: false,
        }
    }

    pub fn network(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            retryable_network: true,
        }
    }
}

impl fmt::Display for MindError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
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

/// Streams text chunks from any of the four mind kinds, honouring cancellation, timeouts,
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
    let (ev_tx, mut ev_rx) = mpsc::channel::<MindEvent>(64);
    let forward = tokio::spawn(async move {
        while let Some(ev) = ev_rx.recv().await {
            if let MindEvent::Text(text) = ev
                && tx.send(text).await.is_err()
            {
                break;
            }
        }
    });
    let res = stream_mind_events(client, cfg, api_key, req, limits, cancel, ev_tx)
        .await
        .map_err(|e| e.message);
    let _ = forward.await;
    res
}

/// Streams both reply text and thinking/activity events from any of the four mind kinds.
pub async fn stream_mind_events(
    client: &reqwest::Client,
    cfg: &MindConfig,
    api_key: Option<&str>,
    req: &MindRequest,
    limits: StreamLimits,
    cancel: CancellationToken,
    tx: mpsc::Sender<MindEvent>,
) -> Result<StreamOutcome, MindError> {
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
            "The AI service did not accept your access key. Open Keeper -> Minds to check it."
                .to_string()
        }
        402 => "Your AI account does not have enough credit left for this request.".to_string(),
        404 => {
            "That AI model or address could not be found. Check your selection in Keeper -> Minds."
                .to_string()
        }
        429 => "The AI service is busy right now. Wait a moment and try again.".to_string(),
        301 | 302 | 303 | 307 | 308 => {
            "The AI service redirected elsewhere. Check the connection in Keeper -> Minds."
                .to_string()
        }
        500..=599 => {
            "The AI service had a temporary problem. Wait a moment and try again.".to_string()
        }
        _ => {
            let clean: String = raw.trim().chars().take(180).collect();
            if clean.is_empty() || clean.starts_with('{') || clean.starts_with('<') {
                format!("The AI service could not answer right now (status {status}).")
            } else {
                format!("The AI service reported an error: {clean}")
            }
        }
    }
}

/// Formats a transport/network error as a plain sentence the player can act on.
pub(crate) fn format_network_error(err: &reqwest::Error) -> String {
    if err.is_connect() {
        "Could not reach the AI service. Check that it is running or check your internet connection."
            .to_string()
    } else if err.is_timeout() {
        "The AI service took too long to answer. Try again, or raise the time limit in Keeper -> Limits."
            .to_string()
    } else {
        "Could not reach the AI service because the network connection failed. Try again."
            .to_string()
    }
}

pub(crate) fn is_transient_http_status(status: u16) -> bool {
    matches!(status, 408 | 502 | 503 | 504)
}
