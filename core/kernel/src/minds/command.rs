use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::security::random_hex;
use crate::store::MindConfig;

use super::{
    MessageRole, MindError, MindEvent, MindRequest, StreamLimits, StreamOutcome, find_on_path,
};

/// RAII working directory for command minds: holds an exclusive sidecar lock file
/// (`evolutio-cmd-<id>.lock` beside the folder, keeping the working directory itself completely
/// empty) so startup cleanup of another Evolutio copy never deletes an active folder, and removes
/// both folder and lock file on every return or cancellation path.
struct CmdTempDir {
    path: PathBuf,
    lock_path: PathBuf,
    _lock: Option<std::fs::File>,
}

impl CmdTempDir {
    fn create() -> Result<Self, MindError> {
        let dir_name = format!("evolutio-cmd-{}", random_hex(8));
        let root = std::env::temp_dir();
        let path = root.join(&dir_name);
        let lock_path = root.join(format!("{dir_name}.lock"));
        std::fs::create_dir_all(&path).map_err(|_| {
            MindError::fatal("Could not prepare a clean working folder for the AI tool.")
        })?;
        let lock = std::fs::OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .truncate(false)
            .open(&lock_path)
            .ok()
            .inspect(|f| {
                let _ = f.try_lock();
            });
        Ok(Self {
            path,
            lock_path,
            _lock: lock,
        })
    }
}

impl Drop for CmdTempDir {
    fn drop(&mut self) {
        if let Some(f) = self._lock.take() {
            let _ = f.unlock();
        }
        let _ = std::fs::remove_dir_all(&self.path);
        let _ = std::fs::remove_file(&self.lock_path);
    }
}

pub(crate) async fn stream_command(
    cfg: &MindConfig,
    req: &MindRequest,
    limits: StreamLimits,
    cancel: CancellationToken,
    tx: mpsc::Sender<MindEvent>,
) -> Result<StreamOutcome, MindError> {
    if cfg.command.trim().is_empty() {
        return Err(MindError::fatal(
            "This AI tool has no program set. Open Keeper -> Minds to set it up again.",
        ));
    }

    // Resolve full path (including `.cmd`/`.bat`/`.exe` on Windows) so npm shims run cleanly.
    let program = resolve_command_program(&cfg.command);
    let is_claude = is_claude_program(&program, &cfg.command);
    let args = effective_command_args(is_claude, &cfg.args);
    let stream_json = uses_stream_json(&args);

    let tmp_dir_guard = CmdTempDir::create()?;
    let tmp_dir = &tmp_dir_guard.path;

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

    let mut cmd = tokio::process::Command::new(&program);
    cmd.args(&args)
        .current_dir(tmp_dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);

    // Strip nested Claude session variables when launching Claude so it runs cleanly.
    if is_claude {
        for (k, _) in std::env::vars() {
            if k == "CLAUDECODE" || k.starts_with("CLAUDE_CODE") {
                cmd.env_remove(&k);
            }
        }
    }

    #[cfg(target_os = "windows")]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(_) => {
            return Err(MindError::fatal(
                "Could not start the AI tool on this computer. Check that it is still installed in Keeper -> Minds.",
            ));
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
        .ok_or_else(|| MindError::fatal("Could not read the answer from the AI tool."))?;
    let stderr_handle = child.stderr.take().map(|mut err| {
        tokio::spawn(async move {
            let mut buf = Vec::new();
            let mut chunk = [0u8; 2048];
            while let Ok(n) = err.read(&mut chunk).await {
                if n == 0 || buf.len() > 8192 {
                    break;
                }
                buf.extend_from_slice(&chunk[..n]);
            }
            String::from_utf8_lossy(&buf).into_owned()
        })
    });

    // One time limit (never capped by any legacy per-mind timeout_secs):
    // silence limit resets whenever output or thinking arrives, bounded by an overall ceiling
    // so a thinking-only loop cannot run forever.
    let idle_limit = limits
        .idle_timeout
        .min(limits.command_timeout)
        .max(Duration::from_millis(50));
    let overall_limit = limits
        .idle_timeout
        .max(limits.command_timeout)
        .saturating_mul(3)
        .max(Duration::from_millis(150));
    let overall_deadline = tokio::time::Instant::now() + overall_limit;

    let mut buf = [0u8; 4096];
    let mut pending_utf8 = Vec::new();
    let mut line_buf = String::new();
    let mut total_bytes = 0usize;
    let mut emitted_text = false;
    let mut json_state = StreamJsonState::default();

    let result = loop {
        tokio::select! {
            _ = cancel.cancelled() => {
                let _ = child.kill().await;
                break Err(MindError::fatal("Stopped."));
            }
            _ = tokio::time::sleep_until(overall_deadline) => {
                let _ = child.kill().await;
                let msg = if emitted_text || json_state.saw_stream_text {
                    "The mind took too long to finish its reply. Try again, or raise the time limit in Keeper -> Limits."
                } else {
                    "The mind spent too long thinking without finishing. Try again, or raise the time limit in Keeper -> Limits."
                };
                break Err(MindError::fatal(msg));
            }
            _ = tokio::time::sleep(idle_limit) => {
                let _ = child.kill().await;
                break Err(MindError::fatal(
                    "The mind took too long to answer. Try again, or raise the time limit in Keeper -> Limits.",
                ));
            }
            read_res = stdout.read(&mut buf) => {
                match read_res {
                    Ok(0) => {
                        if !pending_utf8.is_empty() {
                            let s = String::from_utf8_lossy(&pending_utf8).into_owned();
                            if stream_json {
                                line_buf.push_str(&s);
                            } else {
                                let _ = tx.send(MindEvent::Text(s)).await;
                            }
                        }
                        if stream_json && !line_buf.trim().is_empty() {
                            let tail = std::mem::take(&mut line_buf);
                            if let Err(err) = handle_stream_json_line(&tail, &mut json_state, &tx).await {
                                let _ = child.kill().await;
                                break Err(err);
                            }
                        }
                        // Finding 11: Put child.wait() and stderr collection under the SAME timeout and cancel!
                        let wait_status = tokio::select! {
                            _ = cancel.cancelled() => {
                                let _ = child.kill().await;
                                break Err(MindError::fatal("Stopped."));
                            }
                            _ = tokio::time::sleep_until(overall_deadline) => {
                                let _ = child.kill().await;
                                break Err(MindError::fatal(
                                    "The mind took too long to finish. Try again, or raise the time limit in Keeper -> Limits.",
                                ));
                            }
                            _ = tokio::time::sleep(idle_limit) => {
                                let _ = child.kill().await;
                                break Err(MindError::fatal(
                                    "The mind took too long to answer. Try again, or raise the time limit in Keeper -> Limits.",
                                ));
                            }
                            st = child.wait() => st,
                        };
                        break match wait_status {
                            Ok(st) if st.success() => {
                                if json_state.truncated {
                                    Ok(StreamOutcome::Truncated(
                                        "Your reply hit the output length limit and was cut off. Make smaller changes per step."
                                            .to_string(),
                                    ))
                                } else {
                                    Ok(StreamOutcome::Complete)
                                }
                            }
                            Ok(st) => {
                                let err_text = match stderr_handle {
                                    Some(mut h) => {
                                        let err_wait = idle_limit.min(Duration::from_secs(2));
                                        tokio::select! {
                                            _ = cancel.cancelled() => {
                                                h.abort();
                                                String::new()
                                            }
                                            _ = tokio::time::sleep(err_wait) => {
                                                h.abort();
                                                String::new()
                                            }
                                            res = &mut h => res.unwrap_or_default(),
                                        }
                                    }
                                    None => String::new(),
                                };
                                Err(classify_command_exit(st.code(), &err_text, &json_state))
                            }
                            Err(_) => Err(MindError::fatal(
                                "The AI tool stopped unexpectedly. Try again or test it in Keeper -> Minds.",
                            )),
                        };
                    }
                    Ok(n) => {
                        total_bytes += n;
                        if total_bytes > limits.max_reply_bytes {
                            let _ = child.kill().await;
                            break Err(MindError::fatal(
                                "The mind's reply was too large (size limit). Try asking for a smaller change.",
                            ));
                        }
                        pending_utf8.extend_from_slice(&buf[..n]);
                        let valid_chunk = extract_valid_utf8(&mut pending_utf8);
                        if valid_chunk.is_empty() {
                            continue;
                        }

                        if stream_json {
                            line_buf.push_str(&valid_chunk);
                            let mut failed: Option<MindError> = None;
                            while let Some(nl) = line_buf.find('\n') {
                                let line: String = line_buf.drain(..=nl).collect();
                                if let Err(err) = handle_stream_json_line(&line, &mut json_state, &tx).await {
                                    failed = Some(err);
                                    break;
                                }
                            }
                            if let Some(err) = failed {
                                let _ = child.kill().await;
                                break Err(err);
                            }
                        } else {
                            let is_ws_only = valid_chunk.bytes().all(|b| b.is_ascii_whitespace());
                            if is_ws_only {
                                let _ = tx.try_send(MindEvent::Thinking);
                            } else {
                                emitted_text = true;
                            }
                            if tx.send(MindEvent::Text(valid_chunk)).await.is_err() {
                                let _ = child.kill().await;
                                break Ok(StreamOutcome::Complete);
                            }
                        }
                    }
                    Err(_) => {
                        let _ = child.kill().await;
                        break Err(MindError::network(
                            "Lost the connection to the AI tool before it finished. Try again.",
                        ));
                    }
                }
            }
        }
    };

    drop(tmp_dir_guard);
    result
}

#[derive(Default)]
struct StreamJsonState {
    saw_stream_text: bool,
    truncated: bool,
    last_error: Option<String>,
}

async fn handle_stream_json_line(
    raw_line: &str,
    state: &mut StreamJsonState,
    tx: &mpsc::Sender<MindEvent>,
) -> Result<(), MindError> {
    let trimmed = raw_line.trim();
    if trimmed.is_empty() {
        return Ok(());
    }
    let Ok(val) = serde_json::from_str::<serde_json::Value>(trimmed) else {
        let _ = tx.try_send(MindEvent::Thinking);
        return Ok(());
    };

    let kind = val.get("type").and_then(|t| t.as_str()).unwrap_or("");
    match kind {
        "stream_event" => {
            let Some(ev) = val.get("event") else {
                let _ = tx.try_send(MindEvent::Thinking);
                return Ok(());
            };
            let ev_type = ev.get("type").and_then(|t| t.as_str()).unwrap_or("");
            match ev_type {
                "content_block_delta" => {
                    let delta = ev.get("delta");
                    let delta_type = delta
                        .and_then(|d| d.get("type"))
                        .and_then(|t| t.as_str())
                        .unwrap_or("");
                    if delta_type == "text_delta" {
                        if let Some(text) =
                            delta.and_then(|d| d.get("text")).and_then(|s| s.as_str())
                            && !text.is_empty()
                        {
                            state.saw_stream_text = true;
                            let _ = tx.send(MindEvent::Text(text.to_string())).await;
                        }
                    } else {
                        let _ = tx.try_send(MindEvent::Thinking);
                    }
                }
                "message_delta" => {
                    if let Some(reason) = ev
                        .get("delta")
                        .and_then(|d| d.get("stop_reason"))
                        .and_then(|s| s.as_str())
                    {
                        match reason {
                            "max_tokens" => state.truncated = true,
                            "refusal" => {
                                return Err(MindError::fatal(
                                    "The AI chose not to make that change. Try phrasing your wish differently.",
                                ));
                            }
                            _ => {}
                        }
                    }
                    let _ = tx.try_send(MindEvent::Thinking);
                }
                "error" => {
                    let msg = ev
                        .get("error")
                        .and_then(|e| e.get("message"))
                        .and_then(|m| m.as_str())
                        .unwrap_or("The AI tool ran into an error while answering.");
                    let formatted = format!("The mind reported an error: {msg}");
                    state.last_error = Some(formatted.clone());
                    return Err(MindError::fatal(formatted));
                }
                _ => {
                    let _ = tx.try_send(MindEvent::Thinking);
                }
            }
        }
        "assistant" => {
            if !state.saw_stream_text
                && let Some(blocks) = val
                    .get("message")
                    .and_then(|m| m.get("content"))
                    .and_then(|c| c.as_array())
            {
                for b in blocks {
                    let btype = b.get("type").and_then(|t| t.as_str()).unwrap_or("");
                    if btype == "text" {
                        if let Some(text) = b.get("text").and_then(|t| t.as_str())
                            && !text.is_empty()
                        {
                            state.saw_stream_text = true;
                            let _ = tx.send(MindEvent::Text(text.to_string())).await;
                        }
                    } else if btype == "thinking" {
                        let _ = tx.try_send(MindEvent::Thinking);
                    }
                }
            } else {
                let _ = tx.try_send(MindEvent::Thinking);
            }
        }
        "result" => {
            if val.get("stop_reason").and_then(|s| s.as_str()) == Some("max_tokens") {
                state.truncated = true;
            }
            if val.get("is_error").and_then(|b| b.as_bool()) == Some(true) {
                let raw_err = val
                    .get("result")
                    .and_then(|r| r.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty());
                let msg = format_command_error_text(raw_err.unwrap_or(""));
                state.last_error = Some(msg.clone());
                let retryable = is_network_like_message(&msg);
                return Err(if retryable {
                    MindError::network(msg)
                } else {
                    MindError::fatal(msg)
                });
            }
            if !state.saw_stream_text
                && let Some(text) = val.get("result").and_then(|r| r.as_str())
                && !text.is_empty()
            {
                state.saw_stream_text = true;
                let _ = tx.send(MindEvent::Text(text.to_string())).await;
            }
        }
        _ => {
            let _ = tx.try_send(MindEvent::Thinking);
        }
    }
    Ok(())
}

fn classify_command_exit(
    _code: Option<i32>,
    stderr: &str,
    json_state: &StreamJsonState,
) -> MindError {
    if let Some(ref err) = json_state.last_error {
        return if is_network_like_message(err) {
            MindError::network(err.clone())
        } else {
            MindError::fatal(err.clone())
        };
    }
    let clean = stderr.trim();
    let msg = format_command_error_text(clean);
    if is_network_like_message(clean) {
        MindError::network(msg)
    } else {
        MindError::fatal(msg)
    }
}

fn format_command_error_text(raw: &str) -> String {
    let lower = raw.to_ascii_lowercase();
    if lower.contains("not logged in")
        || lower.contains("sign in")
        || lower.contains("login")
        || lower.contains("unauthorized")
        || lower.contains("authentication")
        || lower.contains("invalid api key")
    {
        return "The AI tool needs you to sign in first. Sign in to it on this computer, then try again."
            .to_string();
    }
    if lower.contains("rate limit") || lower.contains("429") || lower.contains("overloaded") {
        return "The AI service is busy right now. Wait a moment and try again.".to_string();
    }
    if is_network_like_message(raw) {
        return "The connection to the AI service dropped before it finished. Try again."
            .to_string();
    }
    let short: String = raw
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("")
        .chars()
        .take(200)
        .collect();
    if short.is_empty() {
        "The AI tool stopped unexpectedly. Open Keeper -> Minds to test the connection.".to_string()
    } else {
        format!("The AI tool stopped unexpectedly: {short}")
    }
}

fn is_network_like_message(raw: &str) -> bool {
    let lower = raw.to_ascii_lowercase();
    lower.contains("econnreset")
        || lower.contains("etimedout")
        || lower.contains("econnrefused")
        || lower.contains("enotfound")
        || lower.contains("network")
        || lower.contains("socket hang up")
        || lower.contains("connection reset")
        || lower.contains("connection closed")
        || lower.contains("fetch failed")
}

fn extract_valid_utf8(pending: &mut Vec<u8>) -> String {
    match std::str::from_utf8(pending) {
        Ok(valid) => {
            let s = valid.to_string();
            pending.clear();
            s
        }
        Err(e) => {
            let valid_up_to = e.valid_up_to();
            if valid_up_to > 0 {
                let s = std::str::from_utf8(&pending[..valid_up_to])
                    .unwrap()
                    .to_string();
                pending.drain(..valid_up_to);
                s
            } else if let Some(err_len) = e.error_len() {
                pending.drain(..err_len);
                "\u{FFFD}".to_string()
            } else {
                String::new()
            }
        }
    }
}

fn is_claude_program(resolved: &Path, raw: &str) -> bool {
    let check_stem = |p: &Path| {
        p.file_stem()
            .and_then(|s| s.to_str())
            .is_some_and(|stem| stem.eq_ignore_ascii_case("claude"))
    };
    check_stem(resolved) || check_stem(Path::new(raw))
}

fn effective_command_args(is_claude: bool, configured: &[String]) -> Vec<String> {
    let mut args = configured.to_vec();
    let has_output_format = args
        .iter()
        .any(|a| a == "--output-format" || a.starts_with("--output-format="));
    // Automatically upgrade previously saved Evolutio Claude presets to stream-json.
    if is_claude
        && !has_output_format
        && args.iter().any(|a| a == "--print")
        && args.iter().any(|a| a == "--strict-mcp-config")
    {
        args.extend([
            "--output-format".to_string(),
            "stream-json".to_string(),
            "--include-partial-messages".to_string(),
            "--verbose".to_string(),
        ]);
    }
    args
}

fn uses_stream_json(args: &[String]) -> bool {
    args.windows(2)
        .any(|w| w[0] == "--output-format" && w[1] == "stream-json")
        || args.iter().any(|a| a == "--output-format=stream-json")
}

fn resolve_command_program(raw: &str) -> PathBuf {
    let p = PathBuf::from(raw);
    if p.is_absolute() || raw.contains('/') || raw.contains('\\') {
        return p;
    }
    find_on_path(raw).unwrap_or(p)
}
