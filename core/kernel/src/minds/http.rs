use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::store::MindConfig;

use super::sse::{
    ANTHROPIC_DEFAULT_BASE, ANTHROPIC_MAX_TOKENS, ANTHROPIC_VERSION, GEMINI_DEFAULT_BASE,
    OPENAI_DEFAULT_BASE, SseAction, consume_sse_stream, effective_base, send_with_timeout,
};
use super::{MessageRole, MindError, MindEvent, MindRequest, StreamLimits, StreamOutcome};

pub(crate) async fn stream_openai(
    client: &reqwest::Client,
    cfg: &MindConfig,
    api_key: Option<&str>,
    req: &MindRequest,
    limits: StreamLimits,
    cancel: CancellationToken,
    tx: mpsc::Sender<MindEvent>,
) -> Result<StreamOutcome, MindError> {
    let base = effective_base(&cfg.base_url, OPENAI_DEFAULT_BASE);
    let url = if base.ends_with("/chat/completions") {
        base
    } else {
        format!("{base}/chat/completions")
    };

    // Unchanging system prompt first, followed by byte-identical turn history for automatic prefix caching.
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

    let resp = send_with_timeout(rb, limits.idle_timeout, &cancel).await?;

    let mut saw_end = false;
    let mut truncated = false;

    consume_sse_stream(
        resp,
        limits,
        cancel,
        |payload| {
            if payload == "[DONE]" {
                saw_end = true;
                return Ok(SseAction::Stop);
            }
            let val: serde_json::Value = match serde_json::from_str(payload) {
                Ok(v) => v,
                Err(_) => return Ok(SseAction::Continue),
            };
            if let Some(err_obj) = val.get("error") {
                let msg = err_obj
                    .get("message")
                    .and_then(|m| m.as_str())
                    .or_else(|| err_obj.as_str())
                    .unwrap_or("The AI service returned an error mid-reply.");
                return Err(MindError::fatal(format!(
                    "The mind reported an error: {msg}"
                )));
            }
            if let Some(choice) = val.get("choices").and_then(|c| c.get(0)) {
                let delta = choice.get("delta");
                if let Some(refusal) = delta
                    .and_then(|d| d.get("refusal"))
                    .and_then(|s| s.as_str())
                    && !refusal.is_empty()
                {
                    return Err(MindError::fatal(format!(
                        "The AI chose not to make that change: {refusal}"
                    )));
                }
                if let Some(reason) = choice.get("finish_reason").and_then(|r| r.as_str()) {
                    saw_end = true;
                    match reason {
                        "length" => truncated = true,
                        "content_filter" => {
                            return Err(MindError::fatal(
                                "The AI service blocked that reply under its content rules. Try phrasing your wish differently.",
                            ));
                        }
                        "error" => {
                            return Err(MindError::fatal(
                                "The AI service ran into an error while answering. Try again.",
                            ));
                        }
                        _ => {}
                    }
                }
                if let Some(text) = delta
                    .and_then(|d| d.get("content"))
                    .and_then(|s| s.as_str())
                    && !text.is_empty()
                {
                    return Ok(SseAction::Emit(text.to_string()));
                }
                // Reasoning deltas (OpenAI-compatible reasoning models, DeepSeek, OpenRouter, vLLM).
                let has_reasoning = delta
                    .and_then(|d| d.get("reasoning_content").or_else(|| d.get("reasoning")))
                    .and_then(|s| s.as_str())
                    .is_some_and(|s| !s.is_empty());
                if has_reasoning || delta.is_some() {
                    return Ok(SseAction::Thinking);
                }
            }
            Ok(SseAction::Continue)
        },
        tx,
    )
    .await?;

    if truncated {
        Ok(StreamOutcome::Truncated(
            "Your reply hit the output length limit and was cut off. Make smaller changes per step."
                .to_string(),
        ))
    } else if !saw_end {
        Err(MindError::network(
            "The AI service ended the reply early. Try again.",
        ))
    } else {
        Ok(StreamOutcome::Complete)
    }
}

pub(crate) async fn stream_anthropic(
    client: &reqwest::Client,
    cfg: &MindConfig,
    api_key: Option<&str>,
    req: &MindRequest,
    limits: StreamLimits,
    cancel: CancellationToken,
    tx: mpsc::Sender<MindEvent>,
) -> Result<StreamOutcome, MindError> {
    let base = effective_base(&cfg.base_url, ANTHROPIC_DEFAULT_BASE);
    let url = if base.ends_with("/v1/messages") {
        base
    } else if base.ends_with("/v1") {
        format!("{base}/messages")
    } else {
        format!("{base}/v1/messages")
    };

    // Place an Anthropic ephemeral cache marker on the last user message so multi-turn
    // wish prefixes are reused on subsequent rounds.
    let last_user_idx = req
        .messages
        .iter()
        .rposition(|m| m.role == MessageRole::User);

    let messages: Vec<_> = req
        .messages
        .iter()
        .enumerate()
        .map(|(idx, m)| {
            let role = match m.role {
                MessageRole::User => "user",
                MessageRole::Assistant => "assistant",
            };
            if Some(idx) == last_user_idx {
                serde_json::json!({
                    "role": role,
                    "content": [{
                        "type": "text",
                        "text": m.content,
                        "cache_control": { "type": "ephemeral" }
                    }]
                })
            } else {
                serde_json::json!({"role": role, "content": m.content})
            }
        })
        .collect();

    let mut body = serde_json::json!({
        "model": cfg.model,
        "max_tokens": ANTHROPIC_MAX_TOKENS,
        "messages": messages,
        "stream": true
    });
    if !req.system.is_empty() {
        body["system"] = serde_json::json!([{
            "type": "text",
            "text": req.system,
            "cache_control": { "type": "ephemeral" }
        }]);
    }

    let mut rb = client
        .post(&url)
        .header("anthropic-version", ANTHROPIC_VERSION)
        .json(&body);
    if let Some(k) = api_key.filter(|k| !k.is_empty()) {
        rb = rb.header("x-api-key", k);
    }

    let resp = send_with_timeout(rb, limits.idle_timeout, &cancel).await?;

    let mut saw_stop = false;
    let mut truncated = false;

    consume_sse_stream(
        resp,
        limits,
        cancel,
        |payload| {
            let val: serde_json::Value = match serde_json::from_str(payload) {
                Ok(v) => v,
                Err(_) => return Ok(SseAction::Continue),
            };
            let event_type = val.get("type").and_then(|t| t.as_str()).unwrap_or("");
            match event_type {
                "content_block_delta" => {
                    let delta_type = val
                        .get("delta")
                        .and_then(|d| d.get("type"))
                        .and_then(|t| t.as_str())
                        .unwrap_or("");
                    if delta_type == "text_delta" {
                        if let Some(text) = val
                            .get("delta")
                            .and_then(|d| d.get("text"))
                            .and_then(|s| s.as_str())
                            && !text.is_empty()
                        {
                            return Ok(SseAction::Emit(text.to_string()));
                        }
                        Ok(SseAction::Continue)
                    } else {
                        // thinking_delta / signature_delta / other active deltas.
                        Ok(SseAction::Thinking)
                    }
                }
                "ping" | "message_start" | "content_block_start" | "content_block_stop" => {
                    Ok(SseAction::Thinking)
                }
                "message_delta" => {
                    if let Some(reason) = val
                        .get("delta")
                        .and_then(|d| d.get("stop_reason"))
                        .and_then(|s| s.as_str())
                    {
                        match reason {
                            "max_tokens" => truncated = true,
                            "refusal" => {
                                return Err(MindError::fatal(
                                    "The AI chose not to make that change. Try phrasing your wish differently.",
                                ));
                            }
                            _ => {}
                        }
                    }
                    Ok(SseAction::Thinking)
                }
                "message_stop" => {
                    saw_stop = true;
                    Ok(SseAction::Stop)
                }
                "error" => {
                    let msg = val
                        .get("error")
                        .and_then(|e| e.get("message"))
                        .and_then(|m| m.as_str())
                        .unwrap_or("The AI service ran into an error while answering.");
                    Err(MindError::fatal(format!(
                        "The mind reported an error: {msg}"
                    )))
                }
                _ => Ok(SseAction::Continue),
            }
        },
        tx,
    )
    .await?;

    if truncated {
        Ok(StreamOutcome::Truncated(
            "Your reply hit the output token limit and was cut off. Make smaller changes per step."
                .to_string(),
        ))
    } else if !saw_stop {
        Err(MindError::network(
            "The AI service ended the reply early. Try again.",
        ))
    } else {
        Ok(StreamOutcome::Complete)
    }
}

pub(crate) async fn stream_gemini(
    client: &reqwest::Client,
    cfg: &MindConfig,
    api_key: Option<&str>,
    req: &MindRequest,
    limits: StreamLimits,
    cancel: CancellationToken,
    tx: mpsc::Sender<MindEvent>,
) -> Result<StreamOutcome, MindError> {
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

    let mut body = serde_json::json!({ "contents": contents });
    if !req.system.is_empty() {
        body["systemInstruction"] = serde_json::json!({
            "parts": [{"text": req.system}]
        });
    }

    let mut rb = client.post(&url).json(&body);
    if let Some(k) = api_key.filter(|k| !k.is_empty()) {
        rb = rb.header("x-goog-api-key", k);
    }

    let resp = send_with_timeout(rb, limits.idle_timeout, &cancel).await?;

    let mut saw_finish = false;
    let mut truncated = false;

    consume_sse_stream(
        resp,
        limits,
        cancel,
        |payload| {
            let val: serde_json::Value = match serde_json::from_str(payload) {
                Ok(v) => v,
                Err(_) => return Ok(SseAction::Continue),
            };
            if let Some(err_obj) = val.get("error") {
                let msg = err_obj
                    .get("message")
                    .and_then(|m| m.as_str())
                    .unwrap_or("The AI service returned an error mid-reply.");
                return Err(MindError::fatal(format!(
                    "The mind reported an error: {msg}"
                )));
            }
            if let Some(block) = val
                .get("promptFeedback")
                .and_then(|p| p.get("blockReason"))
                .and_then(|b| b.as_str())
                && !block.is_empty()
                && block != "BLOCK_REASON_UNSPECIFIED"
            {
                return Err(MindError::fatal(format!(
                    "The AI service blocked that wish ({block}). Try phrasing it differently."
                )));
            }
            let mut combined = String::new();
            let mut saw_thought = false;
            if let Some(cand) = val.get("candidates").and_then(|c| c.get(0)) {
                if let Some(parts) = cand
                    .get("content")
                    .and_then(|c| c.get("parts"))
                    .and_then(|p| p.as_array())
                {
                    for part in parts {
                        if part.get("thought").and_then(|b| b.as_bool()) == Some(true) {
                            saw_thought = true;
                            continue;
                        }
                        if let Some(t) = part.get("text").and_then(|t| t.as_str()) {
                            combined.push_str(t);
                        }
                    }
                }
                if let Some(reason) = cand.get("finishReason").and_then(|r| r.as_str())
                    && !reason.is_empty()
                    && reason != "FINISH_REASON_UNSPECIFIED"
                {
                    saw_finish = true;
                    match reason {
                        "MAX_TOKENS" => truncated = true,
                        "SAFETY" | "RECITATION" | "BLOCKLIST" | "PROHIBITED_CONTENT" | "SPII" => {
                            return Err(MindError::fatal(format!(
                                "The AI service blocked that reply ({reason}). Try phrasing your wish differently."
                            )));
                        }
                        _ => {}
                    }
                }
            }
            if !combined.is_empty() {
                Ok(SseAction::Emit(combined))
            } else if saw_thought {
                Ok(SseAction::Thinking)
            } else {
                Ok(SseAction::Continue)
            }
        },
        tx,
    )
    .await?;

    if truncated {
        Ok(StreamOutcome::Truncated(
            "Your reply hit the output token limit and was cut off. Make smaller changes per step."
                .to_string(),
        ))
    } else if !saw_finish {
        Err(MindError::network(
            "The AI service ended the reply early. Try again.",
        ))
    } else {
        Ok(StreamOutcome::Complete)
    }
}
