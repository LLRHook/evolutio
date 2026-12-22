use std::path::PathBuf;
use std::process::Stdio;
use std::time::Duration;

use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::security::random_hex;
use crate::store::{MindConfig, MindKind};

pub const ANTHROPIC_DEFAULT_BASE: &str = "https://api.anthropic.com";
pub const ANTHROPIC_VERSION: &str = "2023-06-01";
pub const GEMINI_DEFAULT_BASE: &str = "https://generativelanguage.googleapis.com";
pub const OPENAI_DEFAULT_BASE: &str = "https://api.openai.com/v1";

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

/// Streams text chunks from any of the four mind kinds, honouring cancellation.
pub async fn stream_mind(
    client: &reqwest::Client,
    cfg: &MindConfig,
    api_key: Option<&str>,
    req: &MindRequest,
    cancel: CancellationToken,
    tx: mpsc::Sender<String>,
) -> Result<(), String> {
    match cfg.kind {
        MindKind::Anthropic => stream_anthropic(client, cfg, api_key, req, cancel, tx).await,
        MindKind::Command => stream_command(cfg, req, cancel, tx).await,
        MindKind::Gemini => stream_gemini(client, cfg, api_key, req, cancel, tx).await,
        MindKind::Openai => stream_openai(client, cfg, api_key, req, cancel, tx).await,
    }
}

/// Lists models dynamically from a provider endpoint at runtime (never hardcoded).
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
                .map_err(|e| format!("Connection failed: {e}"))?;
            if !resp.status().is_success() {
                return Err(format!("Server returned HTTP {}.", resp.status().as_u16()));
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
                .map_err(|e| format!("Connection failed: {e}"))?;
            if !resp.status().is_success() {
                return Err(format!("Server returned HTTP {}.", resp.status().as_u16()));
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
                .map_err(|e| format!("Connection failed: {e}"))?;
            if !resp.status().is_success() {
                return Err(format!("Server returned HTTP {}.", resp.status().as_u16()));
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

/// Discovers local servers, CLI tools on PATH, and API keys in environment variables.
/// Results are strictly sorted alphabetically by label; no provider is favoured.
pub async fn discover_minds(client: &reqwest::Client) -> Vec<DiscoveredMind> {
    let mut found = Vec::new();

    // 1. Local OpenAI-compatible servers (probed concurrently with short timeout).
    let local_probes = [
        ("LM Studio (local)", "http://127.0.0.1:1234/v1"),
        ("Ollama (local)", "http://127.0.0.1:11434/v1"),
        ("llama.cpp (local)", "http://127.0.0.1:8080/v1"),
        ("vLLM (local)", "http://127.0.0.1:8000/v1"),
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

    // 2. Known CLI tools on PATH (with tool/file editing disabled where supported).
    let cli_presets: &[(&str, &str, &[&str])] = &[
        (
            "Claude CLI (command)",
            "claude",
            &["--print", "--tools", ""],
        ),
        (
            "Codex CLI (command)",
            "codex",
            &["exec", "--sandbox", "read-only"],
        ),
        ("Gemini CLI (command)", "gemini", &["-p", ""]),
    ];
    for (label, bin, args) in cli_presets {
        if find_on_path(bin).is_some() {
            found.push(DiscoveredMind {
                label: (*label).to_string(),
                kind: MindKind::Command,
                source: "command".to_string(),
                base_url: String::new(),
                command: (*bin).to_string(),
                args: args.iter().map(|s| (*s).to_string()).collect(),
                env_var: String::new(),
                models: Vec::new(),
            });
        }
    }

    // 3. Provider keys present in the environment (values are NEVER returned).
    let env_checks = [
        (
            "Anthropic (environment key)",
            MindKind::Anthropic,
            ANTHROPIC_DEFAULT_BASE,
            "ANTHROPIC_API_KEY",
        ),
        (
            "Gemini (environment key)",
            MindKind::Gemini,
            GEMINI_DEFAULT_BASE,
            "GEMINI_API_KEY",
        ),
        (
            "OpenAI (environment key)",
            MindKind::Openai,
            OPENAI_DEFAULT_BASE,
            "OPENAI_API_KEY",
        ),
        (
            "OpenRouter (environment key)",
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

fn find_on_path(bin: &str) -> Option<PathBuf> {
    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        let candidate = dir.join(bin);
        if candidate.is_file() {
            return Some(candidate);
        }
        #[cfg(windows)]
        {
            for ext in ["exe", "cmd", "bat"] {
                let with_ext = dir.join(format!("{bin}.{ext}"));
                if with_ext.is_file() {
                    return Some(with_ext);
                }
            }
        }
    }
    None
}

fn effective_base(configured: &str, default: &str) -> String {
    let trimmed = configured.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        default.to_string()
    } else {
        trimmed.to_string()
    }
}

async fn stream_openai(
    client: &reqwest::Client,
    cfg: &MindConfig,
    api_key: Option<&str>,
    req: &MindRequest,
    cancel: CancellationToken,
    tx: mpsc::Sender<String>,
) -> Result<(), String> {
    let base = effective_base(&cfg.base_url, OPENAI_DEFAULT_BASE);
    let url = if base.ends_with("/chat/completions") {
        base
    } else {
        format!("{base}/chat/completions")
    };

    let mut messages = Vec::with_capacity(req.messages.len() + 1);
    if !req.system.is_empty() {
        messages.push(serde_json::json!({"role": "system", "content": req.system}));
    }
    for m in &req.messages {
        let role = match m.role {
            MessageRole::User => "user",
            MessageRole::Assistant => "assistant",
        };
        messages.push(serde_json::json!({"role": role, "content": m.content}));
    }

    let body = serde_json::json!({
        "model": cfg.model,
        "messages": messages,
        "stream": true
    });

    let mut rb = client.post(&url).json(&body);
    if let Some(k) = api_key.filter(|k| !k.is_empty()) {
        rb = rb.bearer_auth(k);
    }

    let resp = tokio::select! {
        _ = cancel.cancelled() => return Err("Stopped.".to_string()),
        r = rb.send() => r.map_err(|e| format!("Mind connection failed: {e}"))?,
    };
    if !resp.status().is_success() {
        let code = resp.status().as_u16();
        let detail = resp.text().await.unwrap_or_default();
        return Err(format!(
            "Mind returned HTTP {code}: {}",
            sanitize_provider_error(&detail)
        ));
    }

    consume_sse_stream(
        resp,
        cancel,
        move |payload| {
            if payload == "[DONE]" {
                return Ok(SseAction::Stop);
            }
            let val: serde_json::Value = match serde_json::from_str(payload) {
                Ok(v) => v,
                Err(_) => return Ok(SseAction::Continue),
            };
            if let Some(text) = val
                .get("choices")
                .and_then(|c| c.get(0))
                .and_then(|c| c.get("delta"))
                .and_then(|d| d.get("content"))
                .and_then(|s| s.as_str())
                && !text.is_empty()
            {
                return Ok(SseAction::Emit(text.to_string()));
            }
            Ok(SseAction::Continue)
        },
        tx,
    )
    .await
}

async fn stream_anthropic(
    client: &reqwest::Client,
    cfg: &MindConfig,
    api_key: Option<&str>,
    req: &MindRequest,
    cancel: CancellationToken,
    tx: mpsc::Sender<String>,
) -> Result<(), String> {
    let base = effective_base(&cfg.base_url, ANTHROPIC_DEFAULT_BASE);
    let url = if base.ends_with("/v1/messages") {
        base
    } else if base.ends_with("/v1") {
        format!("{base}/messages")
    } else {
        format!("{base}/v1/messages")
    };

    let messages: Vec<_> = req
        .messages
        .iter()
        .map(|m| {
            let role = match m.role {
                MessageRole::User => "user",
                MessageRole::Assistant => "assistant",
            };
            serde_json::json!({"role": role, "content": m.content})
        })
        .collect();

    let mut body = serde_json::json!({
        "model": cfg.model,
        "max_tokens": 8192,
        "messages": messages,
        "stream": true
    });
    if !req.system.is_empty() {
        body["system"] = serde_json::Value::String(req.system.clone());
    }

    let mut rb = client
        .post(&url)
        .header("anthropic-version", ANTHROPIC_VERSION)
        .json(&body);
    if let Some(k) = api_key.filter(|k| !k.is_empty()) {
        rb = rb.header("x-api-key", k);
    }

    let resp = tokio::select! {
        _ = cancel.cancelled() => return Err("Stopped.".to_string()),
        r = rb.send() => r.map_err(|e| format!("Mind connection failed: {e}"))?,
    };
    if !resp.status().is_success() {
        let code = resp.status().as_u16();
        let detail = resp.text().await.unwrap_or_default();
        return Err(format!(
            "Mind returned HTTP {code}: {}",
            sanitize_provider_error(&detail)
        ));
    }

    consume_sse_stream(
        resp,
        cancel,
        move |payload| {
            let val: serde_json::Value = match serde_json::from_str(payload) {
                Ok(v) => v,
                Err(_) => return Ok(SseAction::Continue),
            };
            let event_type = val.get("type").and_then(|t| t.as_str()).unwrap_or("");
            match event_type {
                "content_block_delta" => {
                    if val
                        .get("delta")
                        .and_then(|d| d.get("type"))
                        .and_then(|t| t.as_str())
                        == Some("text_delta")
                        && let Some(text) = val
                            .get("delta")
                            .and_then(|d| d.get("text"))
                            .and_then(|s| s.as_str())
                        && !text.is_empty()
                    {
                        return Ok(SseAction::Emit(text.to_string()));
                    }
                    Ok(SseAction::Continue)
                }
                "message_stop" => Ok(SseAction::Stop),
                "error" => {
                    let msg = val
                        .get("error")
                        .and_then(|e| e.get("message"))
                        .and_then(|m| m.as_str())
                        .unwrap_or("Stream error from mind.");
                    Err(msg.to_string())
                }
                _ => Ok(SseAction::Continue),
            }
        },
        tx,
    )
    .await
}

async fn stream_gemini(
    client: &reqwest::Client,
    cfg: &MindConfig,
    api_key: Option<&str>,
    req: &MindRequest,
    cancel: CancellationToken,
    tx: mpsc::Sender<String>,
) -> Result<(), String> {
    let base = effective_base(&cfg.base_url, GEMINI_DEFAULT_BASE);
    let model = cfg.model.strip_prefix("models/").unwrap_or(&cfg.model);
    let url = if base.ends_with("/v1beta") {
        format!("{base}/models/{model}:streamGenerateContent?alt=sse")
    } else {
        format!("{base}/v1beta/models/{model}:streamGenerateContent?alt=sse")
    };

    let contents: Vec<_> = req
        .messages
        .iter()
        .map(|m| {
            let role = match m.role {
                MessageRole::User => "user",
                MessageRole::Assistant => "model",
            };
            serde_json::json!({
                "role": role,
                "parts": [{"text": m.content}]
            })
        })
        .collect();

    let mut body = serde_json::json!({
        "contents": contents
    });
    if !req.system.is_empty() {
        body["systemInstruction"] = serde_json::json!({
            "parts": [{"text": req.system}]
        });
    }

    let mut rb = client.post(&url).json(&body);
    if let Some(k) = api_key.filter(|k| !k.is_empty()) {
        rb = rb.header("x-goog-api-key", k);
    }

    let resp = tokio::select! {
        _ = cancel.cancelled() => return Err("Stopped.".to_string()),
        r = rb.send() => r.map_err(|e| format!("Mind connection failed: {e}"))?,
    };
    if !resp.status().is_success() {
        let code = resp.status().as_u16();
        let detail = resp.text().await.unwrap_or_default();
        return Err(format!(
            "Mind returned HTTP {code}: {}",
            sanitize_provider_error(&detail)
        ));
    }

    consume_sse_stream(
        resp,
        cancel,
        move |payload| {
            let val: serde_json::Value = match serde_json::from_str(payload) {
                Ok(v) => v,
                Err(_) => return Ok(SseAction::Continue),
            };
            let mut combined = String::new();
            if let Some(parts) = val
                .get("candidates")
                .and_then(|c| c.get(0))
                .and_then(|c| c.get("content"))
                .and_then(|c| c.get("parts"))
                .and_then(|p| p.as_array())
            {
                for part in parts {
                    if let Some(t) = part.get("text").and_then(|t| t.as_str()) {
                        combined.push_str(t);
                    }
                }
            }
            if !combined.is_empty() {
                Ok(SseAction::Emit(combined))
            } else {
                Ok(SseAction::Continue)
            }
        },
        tx,
    )
    .await
}

async fn stream_command(
    cfg: &MindConfig,
    req: &MindRequest,
    cancel: CancellationToken,
    tx: mpsc::Sender<String>,
) -> Result<(), String> {
    if cfg.command.trim().is_empty() {
        return Err("Command mind has no program configured.".to_string());
    }

    // Run in a fresh empty temporary folder, never through a shell.
    let tmp_dir = std::env::temp_dir().join(format!("evolutio-cmd-{}", random_hex(8)));
    std::fs::create_dir_all(&tmp_dir)
        .map_err(|e| format!("Failed creating command working folder: {e}"))?;

    let mut prompt = String::new();
    if !req.system.is_empty() {
        prompt.push_str(&req.system);
        prompt.push_str("\n\n");
    }
    for m in &req.messages {
        let label = match m.role {
            MessageRole::User => "USER",
            MessageRole::Assistant => "ASSISTANT",
        };
        prompt.push_str(&format!("--- {label} ---\n{}\n\n", m.content));
    }

    let mut cmd = tokio::process::Command::new(&cfg.command);
    cmd.args(&cfg.args)
        .current_dir(&tmp_dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);

    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            let _ = std::fs::remove_dir_all(&tmp_dir);
            return Err(format!("Failed starting command '{}': {e}", cfg.command));
        }
    };

    if let Some(mut stdin) = child.stdin.take() {
        let prompt_bytes = prompt.into_bytes();
        tokio::spawn(async move {
            let _ = stdin.write_all(&prompt_bytes).await;
            let _ = stdin.shutdown().await;
        });
    }

    let mut stdout = child
        .stdout
        .take()
        .ok_or_else(|| "Command stdout unavailable.".to_string())?;
    let stderr_handle = child.stderr.take().map(|mut err| {
        tokio::spawn(async move {
            let mut buf = Vec::new();
            let _ = err.read_to_end(&mut buf).await;
            String::from_utf8_lossy(&buf).into_owned()
        })
    });

    let timeout = Duration::from_secs(cfg.timeout_secs.max(5));
    let deadline = tokio::time::sleep(timeout);
    tokio::pin!(deadline);

    let mut buf = [0u8; 4096];
    let mut pending_utf8 = Vec::new();
    let result = loop {
        tokio::select! {
            _ = cancel.cancelled() => {
                let _ = child.kill().await;
                break Err("Stopped.".to_string());
            }
            _ = &mut deadline => {
                let _ = child.kill().await;
                break Err("Command mind timed out.".to_string());
            }
            read_res = stdout.read(&mut buf) => {
                match read_res {
                    Ok(0) => {
                        if !pending_utf8.is_empty() {
                            let s = String::from_utf8_lossy(&pending_utf8).into_owned();
                            let _ = tx.send(s).await;
                        }
                        let status = child.wait().await.map_err(|e| e.to_string());
                        break match status {
                            Ok(st) if st.success() => Ok(()),
                            Ok(st) => {
                                let err_text = match stderr_handle {
                                    Some(h) => h.await.unwrap_or_default(),
                                    None => String::new(),
                                };
                                Err(format!(
                                    "Command exited with status {}: {}",
                                    st.code().unwrap_or(-1),
                                    sanitize_provider_error(&err_text)
                                ))
                            }
                            Err(e) => Err(e),
                        };
                    }
                    Ok(n) => {
                        pending_utf8.extend_from_slice(&buf[..n]);
                        match std::str::from_utf8(&pending_utf8) {
                            Ok(valid) => {
                                let s = valid.to_string();
                                pending_utf8.clear();
                                if tx.send(s).await.is_err() {
                                    let _ = child.kill().await;
                                    break Ok(());
                                }
                            }
                            Err(e) => {
                                let valid_up_to = e.valid_up_to();
                                if valid_up_to > 0 {
                                    let s = std::str::from_utf8(&pending_utf8[..valid_up_to])
                                        .unwrap()
                                        .to_string();
                                    pending_utf8.drain(..valid_up_to);
                                    if tx.send(s).await.is_err() {
                                        let _ = child.kill().await;
                                        break Ok(());
                                    }
                                }
                            }
                        }
                    }
                    Err(e) => {
                        let _ = child.kill().await;
                        break Err(format!("Failed reading command output: {e}"));
                    }
                }
            }
        }
    };

    let _ = std::fs::remove_dir_all(&tmp_dir);
    result
}

enum SseAction {
    Continue,
    Emit(String),
    Stop,
}

async fn consume_sse_stream<F>(
    resp: reqwest::Response,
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

    loop {
        let next_chunk = tokio::select! {
            _ = cancel.cancelled() => return Err("Stopped.".to_string()),
            c = stream.next() => c,
        };

        let Some(chunk_res) = next_chunk else {
            if !data_lines.is_empty() {
                let payload = data_lines.join("\n");
                if let SseAction::Emit(text) = handle_data(&payload)? {
                    let _ = tx.send(text).await;
                }
            }
            return Ok(());
        };

        let chunk = chunk_res.map_err(|e| format!("Stream interrupted: {e}"))?;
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

fn sanitize_provider_error(raw: &str) -> String {
    let clean: String = raw.chars().take(240).collect();
    clean.trim().to_string()
}
