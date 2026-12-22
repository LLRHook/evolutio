use std::time::Duration;

use futures_util::StreamExt;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::store::MindKind;

use super::{StreamLimits, format_provider_error};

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
            let resp = rb
                .send()
                .await
                .map_err(|e| format!("Could not reach the server: {e}"))?;
            if !resp.status().is_success() {
                let code = resp.status().as_u16();
                let body = resp.text().await.unwrap_or_default();
                return Err(format_provider_error(code, &body));
            }
            let val: serde_json::Value = resp.json().await.map_err(|e| e.to_string())?;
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
            let resp = rb
                .send()
                .await
                .map_err(|e| format!("Could not reach the server: {e}"))?;
            if !resp.status().is_success() {
                let code = resp.status().as_u16();
                let body = resp.text().await.unwrap_or_default();
                return Err(format_provider_error(code, &body));
            }
            let val: serde_json::Value = resp.json().await.map_err(|e| e.to_string())?;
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
            let resp = rb
                .send()
                .await
                .map_err(|e| format!("Could not reach the server: {e}"))?;
            if !resp.status().is_success() {
                let code = resp.status().as_u16();
                let body = resp.text().await.unwrap_or_default();
                return Err(format_provider_error(code, &body));
            }
            let val: serde_json::Value = resp.json().await.map_err(|e| e.to_string())?;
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
    idle_timeout: Duration,
    cancel: &CancellationToken,
) -> Result<reqwest::Response, String> {
    let resp = tokio::select! {
        _ = cancel.cancelled() => return Err("Stopped.".to_string()),
        _ = tokio::time::sleep(idle_timeout) => {
            return Err("The mind did not answer before the idle timeout.".to_string());
        }
        r = rb.send() => r.map_err(|e| format!("Could not reach the mind: {e}"))?,
    };
    if !resp.status().is_success() {
        let code = resp.status().as_u16();
        let detail = resp.text().await.unwrap_or_default();
        return Err(format_provider_error(code, &detail));
    }
    Ok(resp)
}

pub(crate) enum SseAction {
    Continue,
    Emit(String),
    Stop,
}

pub(crate) async fn consume_sse_stream<F>(
    resp: reqwest::Response,
    limits: StreamLimits,
    cancel: CancellationToken,
    mut handle_data: F,
    tx: mpsc::Sender<String>,
) -> Result<(), String>
where
    F: FnMut(&str) -> Result<SseAction, String>,
{
    let mut stream = resp.bytes_stream();
    let mut buf = Vec::<u8>::new();
    let mut data_lines = Vec::<String>::new();
    let mut emitted_bytes = 0usize;

    loop {
        let next_chunk = tokio::select! {
            _ = cancel.cancelled() => return Err("Stopped.".to_string()),
            _ = tokio::time::sleep(limits.idle_timeout) => {
                return Err("The mind stopped sending data before finishing.".to_string());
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
                            return Err(
                                "The mind reply exceeded the maximum size limit.".to_string()
                            );
                        }
                        let _ = tx.send(text).await;
                    }
                    SseAction::Continue | SseAction::Stop => {}
                }
            }
            return Ok(());
        };

        let chunk = chunk_res.map_err(|e| format!("Stream interrupted: {e}"))?;
        if buf.len() + chunk.len() > limits.max_reply_bytes + 1024 * 1024 {
            return Err("The mind reply exceeded the maximum size limit.".to_string());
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
                        SseAction::Emit(text) => {
                            emitted_bytes += text.len();
                            if emitted_bytes > limits.max_reply_bytes {
                                return Err(
                                    "The mind reply exceeded the maximum size limit.".to_string()
                                );
                            }
                            if tx.send(text).await.is_err() {
                                return Ok(());
                            }
                        }
                        SseAction::Stop => return Ok(()),
                    }
                }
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
