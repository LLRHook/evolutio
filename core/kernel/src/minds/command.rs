use std::path::PathBuf;
use std::process::Stdio;
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::security::random_hex;
use crate::store::MindConfig;

use super::{MessageRole, MindRequest, StreamLimits, StreamOutcome, find_on_path};

pub(crate) async fn stream_command(
    cfg: &MindConfig,
    req: &MindRequest,
    limits: StreamLimits,
    cancel: CancellationToken,
    tx: mpsc::Sender<String>,
) -> Result<StreamOutcome, String> {
    if cfg.command.trim().is_empty() {
        return Err("Command mind has no program configured.".to_string());
    }

    // Resolve full path (including `.cmd`/`.bat`/`.exe` on Windows) so npm shims run cleanly.
    let program = resolve_command_program(&cfg.command);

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

    let mut cmd = tokio::process::Command::new(&program);
    cmd.args(&cfg.args)
        .current_dir(&tmp_dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);

    #[cfg(target_os = "windows")]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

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

    let effective_timeout = if cfg.timeout_secs > 0 {
        Duration::from_secs(cfg.timeout_secs.max(1))
            .min(limits.command_timeout.max(Duration::from_secs(1)))
    } else {
        limits.command_timeout.max(Duration::from_secs(1))
    };
    let deadline = tokio::time::sleep(effective_timeout);
    tokio::pin!(deadline);

    let mut buf = [0u8; 4096];
    let mut pending_utf8 = Vec::new();
    let mut total_bytes = 0usize;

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
            _ = tokio::time::sleep(limits.idle_timeout) => {
                let _ = child.kill().await;
                break Err("Command mind stopped producing output.".to_string());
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
                            Ok(st) if st.success() => Ok(StreamOutcome::Complete),
                            Ok(st) => {
                                let err_text = match stderr_handle {
                                    Some(h) => h.await.unwrap_or_default(),
                                    None => String::new(),
                                };
                                let clean: String = err_text.trim().chars().take(240).collect();
                                Err(format!(
                                    "Command exited with status {}: {clean}",
                                    st.code().unwrap_or(-1)
                                ))
                            }
                            Err(e) => Err(e),
                        };
                    }
                    Ok(n) => {
                        total_bytes += n;
                        if total_bytes > limits.max_reply_bytes {
                            let _ = child.kill().await;
                            break Err("Command reply exceeded the maximum size limit.".to_string());
                        }
                        pending_utf8.extend_from_slice(&buf[..n]);
                        match std::str::from_utf8(&pending_utf8) {
                            Ok(valid) => {
                                let s = valid.to_string();
                                pending_utf8.clear();
                                if tx.send(s).await.is_err() {
                                    let _ = child.kill().await;
                                    break Ok(StreamOutcome::Complete);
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
                                        break Ok(StreamOutcome::Complete);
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

fn resolve_command_program(raw: &str) -> PathBuf {
    let p = PathBuf::from(raw);
    if p.is_absolute() || raw.contains('/') || raw.contains('\\') {
        return p;
    }
    find_on_path(raw).unwrap_or(p)
}
