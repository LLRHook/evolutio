use std::time::Duration;

use futures_util::StreamExt;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::store::MindKind;

use super::{
    MindError, MindEvent, StreamLimits, format_network_error, format_provider_error,
    is_transient_http_status,
};

pub const ANTHROPIC_DEFAULT_BASE: &str = "https://api.anthropic.com";
pub const ANTHROPIC_VERSION: &str = "2023-06-01";
pub const ANTHROPIC_MAX_TOKENS: u32 = 64_000;
pub const GEMINI_DEFAULT_BASE: &str = "https://generativelanguage.googleapis.com";
pub const OPENAI_DEFAULT_BASE: &str = "https://api.openai.com/v1";

pub async fn list_models(
    client: &reqwest::Client,
    kind: MindKind,
    base_url: &str,
    api_key: Option<&str>,
) -> Result<Vec<String>, String> {
    match kind {
        MindKind::Command => Ok(Vec::new()),
        MindKind::Openai => {
            let base = effective_base(base_url, OPENAI_DEFAULT_BASE);
            let url = format!("{base}/models");
            let mut rb = client.get(&url).timeout(Duration::from_secs(10));
            if let Some(k) = api_key.filter(|k| !k.is_empty()) {
                rb = rb.bearer_auth(k);
            }
            let resp = rb.send().await.map_err(|e| format_network_error(&e))?;
            if !resp.status().is_success() {
                let code = resp.status().as_u16();
                let body = resp.text().await.unwrap_or_default();
                return Err(format_provider_error(code, &body));
            }
            let val: serde_json::Value = resp
                .json()
                .await
                .map_err(|_| "The AI service returned an unreadable model list.".to_string())?;
            let mut models: Vec<String> = val
                .get("data")
                .and_then(|d| d.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|item| {
                            item.get("id").and_then(|id| id.as_str()).map(String::from)
                        })
                        .collect()
                })
                .unwrap_or_default();
            models.sort();
            models.dedup();
            Ok(models)
        }
        MindKind::Anthropic => {
            let base = effective_base(base_url, ANTHROPIC_DEFAULT_BASE);
            let url = if base.ends_with("/v1") {
                format!("{base}/models")
            } else {
                format!("{base}/v1/models")
            };
            let mut rb = client
                .get(&url)
                .header("anthropic-version", ANTHROPIC_VERSION)
                .timeout(Duration::from_secs(10));
            if let Some(k) = api_key.filter(|k| !k.is_empty()) {
                rb = rb.header("x-api-key", k);
            }
            let resp = rb.send().await.map_err(|e| format_network_error(&e))?;
            if !resp.status().is_success() {
                let code = resp.status().as_u16();
                let body = resp.text().await.unwrap_or_default();
                return Err(format_provider_error(code, &body));
            }
            let val: serde_json::Value = resp
                .json()
                .await
                .map_err(|_| "The AI service returned an unreadable model list.".to_string())?;
            let mut models: Vec<String> = val
                .get("data")
                .and_then(|d| d.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|item| {
                            item.get("id").and_then(|id| id.as_str()).map(String::from)
                        })
                        .collect()
                })
                .unwrap_or_default();
            models.sort();
            models.dedup();
            Ok(models)
        }
        MindKind::Gemini => {
            let base = effective_base(base_url, GEMINI_DEFAULT_BASE);
            let url = if base.ends_with("/v1beta") {
                format!("{base}/models")
            } else {
                format!("{base}/v1beta/models")
            };
            let mut rb = client.get(&url).timeout(Duration::from_secs(10));
            if let Some(k) = api_key.filter(|k| !k.is_empty()) {
                rb = rb.header("x-goog-api-key", k);
            }
            let resp = rb.send().await.map_err(|e| format_network_error(&e))?;
            if !resp.status().is_success() {
                let code = resp.status().as_u16();
                let body = resp.text().await.unwrap_or_default();
                return Err(format_provider_error(code, &body));
            }
            let val: serde_json::Value = resp
                .json()
                .await
                .map_err(|_| "The AI service returned an unreadable model list.".to_string())?;
            let mut models: Vec<String> = val
                .get("models")
                .and_then(|d| d.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter(|item| {
                            item.get("supportedGenerationMethods")
                                .and_then(|m| m.as_array())
                                .map(|methods| {
                                    methods
                                        .iter()
                                        .any(|v| v.as_str() == Some("generateContent"))
                                })
                                .unwrap_or(true)
                        })
                        .filter_map(|item| item.get("name").and_then(|n| n.as_str()))
                        .map(|n| n.strip_prefix("models/").unwrap_or(n).to_string())
                        .collect()
                })
                .unwrap_or_default();
            models.sort();
            models.dedup();
            Ok(models)
        }
    }
}

pub(crate) async fn send_with_timeout(
    rb: reqwest::RequestBuilder,
    wait_limit: Duration,
    cancel: &CancellationToken,
) -> Result<reqwest::Response, MindError> {
    let resp = tokio::select! {
        _ = cancel.cancelled() => return Err(MindError::fatal("Stopped.")),
        _ = tokio::time::sleep(wait_limit) => {
            return Err(MindError::fatal(
                "The mind took too long to answer. Try again, or raise the time limit in Keeper -> Limits.",
            ));
        }
        r = rb.send() => r.map_err(|e| MindError::network(format_network_error(&e)))?,
    };
    if !resp.status().is_success() {
        let code = resp.status().as_u16();
        let detail = resp.text().await.unwrap_or_default();
        let msg = format_provider_error(code, &detail);
        return if is_transient_http_status(code) {
            Err(MindError::network(msg))
        } else {
            Err(MindError::fatal(msg))
        };
    }
    Ok(resp)
}

pub(crate) enum SseAction {
    Continue,
    Thinking,
    Emit(String),
    Stop,
}

pub(crate) async fn consume_sse_stream<F>(
    resp: reqwest::Response,
    limits: StreamLimits,
    cancel: CancellationToken,
    mut handle_data: F,
    tx: mpsc::Sender<MindEvent>,
) -> Result<(), MindError>
where
    F: FnMut(&str) -> Result<SseAction, MindError>,
{
    let mut stream = resp.bytes_stream();
    let mut buf = Vec::<u8>::new();
    let mut data_lines = Vec::<String>::new();
    let mut emitted_bytes = 0usize;
    let overall_limit = limits
        .idle_timeout
        .max(limits.command_timeout)
        .saturating_mul(3)
        .max(Duration::from_millis(150));
    let overall_deadline = tokio::time::Instant::now() + overall_limit;

    loop {
        let next_chunk = tokio::select! {
            _ = cancel.cancelled() => return Err(MindError::fatal("Stopped.")),
            _ = tokio::time::sleep_until(overall_deadline) => {
                let msg = if emitted_bytes > 0 {
                    "The mind took too long to finish its reply. Try again, or raise the time limit in Keeper -> Limits."
                } else {
                    "The mind spent too long thinking without finishing. Try again, or raise the time limit in Keeper -> Limits."
                };
                return Err(MindError::fatal(msg));
            }
            _ = tokio::time::sleep(limits.idle_timeout) => {
                return Err(MindError::fatal(
                    "The mind stopped responding before finishing. Try again, or raise the time limit in Keeper -> Limits.",
                ));
            }
            c = stream.next() => c,
        };

        let Some(chunk_res) = next_chunk else {
            // Flush any trailing unterminated line without a final '\n'.
            if !buf.is_empty() {
                let line = String::from_utf8_lossy(&buf);
                let line = line.trim_end_matches(['\r', '\n']);
                if let Some(rest) = line.strip_prefix("data:") {
                    let trimmed = rest.strip_prefix(' ').unwrap_or(rest);
                    data_lines.push(trimmed.to_string());
                }
                buf.clear();
            }
            if !data_lines.is_empty() {
                let payload = data_lines.join("\n");
                match handle_data(&payload)? {
                    SseAction::Emit(text) => {
                        emitted_bytes += text.len();
                        if emitted_bytes > limits.max_reply_bytes {
                            return Err(MindError::fatal(
                                "The mind's reply was too large (size limit). Try asking for a smaller change.",
                            ));
                        }
                        let _ = tx.send(MindEvent::Text(text)).await;
                    }
                    SseAction::Thinking => {
                        let _ = tx.try_send(MindEvent::Thinking);
                    }
                    SseAction::Continue | SseAction::Stop => {}
                }
            }
            return Ok(());
        };

        let chunk = chunk_res.map_err(|_| {
            MindError::network(
                "The connection to the AI service dropped before the reply finished. Try again.",
            )
        })?;
        if buf.len() + chunk.len() > limits.max_reply_bytes + 1024 * 1024 {
            return Err(MindError::fatal(
                "The mind's reply was too large (size limit). Try asking for a smaller change.",
            ));
        }
        buf.extend_from_slice(&chunk);

        while let Some(nl) = buf.iter().position(|&b| b == b'\n') {
            let line_bytes: Vec<u8> = buf.drain(..=nl).collect();
            let line = String::from_utf8_lossy(&line_bytes);
            let line = line.trim_end_matches(['\r', '\n']);

            if line.is_empty() {
                if !data_lines.is_empty() {
                    let payload = std::mem::take(&mut data_lines).join("\n");
                    match handle_data(&payload)? {
                        SseAction::Continue => {}
                        SseAction::Thinking => {
                            let _ = tx.try_send(MindEvent::Thinking);
                        }
                        SseAction::Emit(text) => {
                            emitted_bytes += text.len();
                            if emitted_bytes > limits.max_reply_bytes {
                                return Err(MindError::fatal(
                                    "The mind's reply was too large (size limit). Try asking for a smaller change.",
                                ));
                            }
                            if tx.send(MindEvent::Text(text)).await.is_err() {
                                return Ok(());
                            }
                        }
                        SseAction::Stop => return Ok(()),
                    }
                }
            } else if line.starts_with(':') {
                // SSE keep-alive comment (e.g. `: keep-alive` or `: OPENROUTER PROCESSING`).
                let _ = tx.try_send(MindEvent::Thinking);
            } else if let Some(rest) = line.strip_prefix("data:") {
                let trimmed = rest.strip_prefix(' ').unwrap_or(rest);
                data_lines.push(trimmed.to_string());
            }
        }
    }
}

pub(crate) fn effective_base(configured: &str, default: &str) -> String {
    let trimmed = configured.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        default.to_string()
    } else {
        trimmed.to_string()
    }
}
