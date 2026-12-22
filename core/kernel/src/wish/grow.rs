use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use tokio::sync::{mpsc, oneshot};
use tokio_util::sync::CancellationToken;

use crate::AppState;
use crate::minds::{ChatMessage, MessageRole, MindRequest, StreamOutcome, stream_mind_with_limits};
use crate::protocol::{ProtocolEvent, ProtocolParser};
use crate::store::{MindConfig, touches_frame_or_bridge};
use crate::vendor::fetch_vendor_file;

use super::actions::{
    build_prompts, decode_data_url_portrait, exec_change, exec_find, exec_list, exec_read,
    exec_remove, exec_write,
};
use super::trial::{TrialFailure, run_trial};
use super::{MAX_TRIAL_RETRIES, QueuedWish};

pub(super) struct CandidateOutcome {
    pub candidate_id: String,
    pub title: String,
    pub summary: String,
    pub tree: BTreeMap<String, String>,
    pub portrait: Option<(Vec<u8>, &'static str)>,
    pub touches_frame: bool,
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn grow_candidate(
    state: Arc<AppState>,
    wish: QueuedWish,
    candidate_id: String,
    parent_tree: BTreeMap<String, String>,
    mind_cfg: MindConfig,
    api_key: Option<String>,
    max_rounds: u32,
    variant_note: Option<String>,
    cancel: CancellationToken,
) -> Result<CandidateOutcome, String> {
    let candidate_dir = {
        let store = state.store.lock().unwrap();
        store.create_candidate_from_current(&candidate_id)?
    };

    let (system_prompt, initial_user_prompt) =
        build_prompts(&state, &candidate_dir, &wish.text, variant_note.as_deref());

    let mut messages = vec![ChatMessage {
        role: MessageRole::User,
        content: initial_user_prompt,
    }];

    let mut trial_failures = 0usize;

    for round in 1..=max_rounds.max(1) {
        if cancel.is_cancelled() {
            return Err("Stopped.".to_string());
        }

        // Enforce unified hourly mind-call limit across everyone (B13).
        let stream_limits = {
            let lim = state
                .store
                .lock()
                .unwrap()
                .load_limits()
                .unwrap_or_default();
            let allowed = {
                let mut rl = state.rate_limits.lock().unwrap();
                rl.try_consume_mind_call(lim.mind_calls_per_hour)
            };
            if !allowed {
                return Err(format!(
                    "Reached the hourly limit of {} mind calls. You can change this limit in Keeper -> Limits.",
                    lim.mind_calls_per_hour
                ));
            }
            let mut sl = state.mind_limits;
            sl.command_timeout = Duration::from_secs(lim.command_timeout_secs.max(1))
                .min(state.mind_limits.command_timeout);
            sl
        };

        let req = MindRequest {
            system: system_prompt.clone(),
            messages: messages.clone(),
        };

        let (chunk_tx, mut chunk_rx) = mpsc::channel::<String>(64);
        let client_c = state.http_client.clone();
        let cfg_c = mind_cfg.clone();
        let key_c = api_key.clone();
        let cancel_c = cancel.clone();

        let stream_task = tokio::spawn(async move {
            stream_mind_with_limits(
                &client_c,
                &cfg_c,
                key_c.as_deref(),
                &req,
                stream_limits,
                cancel_c,
                chunk_tx,
            )
            .await
        });

        let mut parser = ProtocolParser::new();
        let mut raw_assistant = String::new();
        let mut collected_events = Vec::new();

        while let Some(chunk) = chunk_rx.recv().await {
            raw_assistant.push_str(&chunk);
            for ev in parser.feed_str(&chunk) {
                if let ProtocolEvent::Say(ref text) = ev {
                    state.emit(
                        "say",
                        serde_json::json!({
                            "wish": wish.id,
                            "candidate": candidate_id,
                            "text": text
                        }),
                    );
                }
                collected_events.push(ev);
            }
        }

        let stream_outcome = stream_task
            .await
            .map_err(|e| format!("mind task failed: {e}"))??;

        for ev in parser.finish() {
            if let ProtocolEvent::Say(ref text) = ev {
                state.emit(
                    "say",
                    serde_json::json!({
                        "wish": wish.id,
                        "candidate": candidate_id,
                        "text": text
                    }),
                );
            }
            collected_events.push(ev);
        }

        messages.push(ChatMessage {
            role: MessageRole::Assistant,
            content: raw_assistant,
        });

        let truncated_note = match stream_outcome {
            StreamOutcome::Complete => None,
            StreamOutcome::Truncated(msg) => Some(msg),
        };

        if collected_events.is_empty() {
            let msg = truncated_note.unwrap_or_else(|| {
                "No protocol tags were found in your reply. Use the tags in protocol.md, and end with <done title=\"...\">...</done>.".to_string()
            });
            messages.push(ChatMessage {
                role: MessageRole::User,
                content: msg,
            });
            continue;
        }

        let mut results = Vec::new();
        let mut any_action_failed = truncated_note.is_some();
        let mut done_claim: Option<(String, String)> = None;
        let mut saw_try = false;

        if let Some(note) = truncated_note {
            results.push(format!("<truncated> {note}"));
        }

        for ev in collected_events {
            if cancel.is_cancelled() {
                return Err("Stopped.".to_string());
            }
            match ev {
                ProtocolEvent::Say(_) => {}
                ProtocolEvent::List { path } => {
                    state.emit(
                        "action",
                        serde_json::json!({"wish": wish.id, "kind": "list", "path": path}),
                    );
                    let (msg, ok) = exec_list(&candidate_dir, &path);
                    if !ok {
                        any_action_failed = true;
                    }
                    results.push(msg);
                }
                ProtocolEvent::Read { path, lines } => {
                    state.emit(
                        "action",
                        serde_json::json!({"wish": wish.id, "kind": "read", "path": path}),
                    );
                    let (msg, ok) = exec_read(&candidate_dir, &path, lines);
                    if !ok {
                        any_action_failed = true;
                    }
                    results.push(msg);
                }
                ProtocolEvent::Find { text, path } => {
                    state.emit(
                        "action",
                        serde_json::json!({"wish": wish.id, "kind": "find", "path": path}),
                    );
                    let (msg, ok) = exec_find(&candidate_dir, &text, &path);
                    if !ok {
                        any_action_failed = true;
                    }
                    results.push(msg);
                }
                ProtocolEvent::Write { path, content } => {
                    state.emit(
                        "action",
                        serde_json::json!({"wish": wish.id, "kind": "write", "path": path}),
                    );
                    let (msg, ok) = exec_write(&candidate_dir, &path, &content);
                    if !ok {
                        any_action_failed = true;
                    }
                    results.push(msg);
                }
                ProtocolEvent::Change { path, old, new } => {
                    state.emit(
                        "action",
                        serde_json::json!({"wish": wish.id, "kind": "change", "path": path}),
                    );
                    let (msg, ok) = exec_change(&candidate_dir, &path, &old, &new);
                    if !ok {
                        any_action_failed = true;
                    }
                    results.push(msg);
                }
                ProtocolEvent::Remove { path } => {
                    state.emit(
                        "action",
                        serde_json::json!({"wish": wish.id, "kind": "remove", "path": path}),
                    );
                    let (msg, ok) = exec_remove(&candidate_dir, &path);
                    if !ok {
                        any_action_failed = true;
                    }
                    results.push(msg);
                }
                ProtocolEvent::Vendor {
                    package,
                    file,
                    as_path,
                } => {
                    state.emit(
                        "action",
                        serde_json::json!({"wish": wish.id, "kind": "vendor", "package": package}),
                    );
                    match fetch_vendor_file(
                        &state.http_client,
                        &state.vendor_mirror,
                        &candidate_dir,
                        &package,
                        &file,
                        &as_path,
                        cancel.clone(),
                        state.vendor_timeout,
                    )
                    .await
                    {
                        Ok(n) => results.push(format!(
                            "<vendor {package}/{file} -> {as_path}> ok ({n} bytes)"
                        )),
                        Err(e) => {
                            if cancel.is_cancelled() {
                                return Err("Stopped.".to_string());
                            }
                            any_action_failed = true;
                            results.push(format!("<vendor error> {e}"));
                        }
                    }
                }
                ProtocolEvent::Build => {
                    state.emit(
                        "action",
                        serde_json::json!({"wish": wish.id, "kind": "build"}),
                    );
                    any_action_failed = true;
                    results.push("<build> Rebuilding the core is not available yet.".to_string());
                }
                ProtocolEvent::Ask(question) => {
                    let (ans_tx, ans_rx) = oneshot::channel();
                    {
                        let mut coord = state.wish_coord.lock().await;
                        if let Some(a) = coord.active.as_mut() {
                            a.phase = "asking".to_string();
                            a.ask = Some(question.clone());
                        }
                        coord.ask_waiter = Some((wish.id.clone(), ans_tx));
                    }
                    state.emit(
                        "ask",
                        serde_json::json!({
                            "wish": wish.id,
                            "text": question
                        }),
                    );
                    let answer = tokio::select! {
                        _ = cancel.cancelled() => return Err("Stopped.".to_string()),
                        res = ans_rx => res.map_err(|_| "Stopped waiting for answer.".to_string())?,
                    };
                    results.push(format!("<answer>{answer}</answer>"));
                }
                ProtocolEvent::Try => {
                    saw_try = true;
                }
                ProtocolEvent::Done { title, summary } => {
                    done_claim = Some((title, summary));
                }
                ProtocolEvent::Error(err) => {
                    any_action_failed = true;
                    results.push(format!("<protocol error> {err}"));
                }
            }
        }

        // B1: If ANY action or tag failed in this reply, ignore <try/> and <done> and send results back!
        if any_action_failed {
            if done_claim.is_some() || saw_try {
                results.push(
                    "<note> One or more actions in your reply failed, so <done>/<try/> was ignored. Fix the errors above before finishing. </note>"
                        .to_string(),
                );
            }
        } else {
            if saw_try && done_claim.is_none() {
                let tree = {
                    let store = state.store.lock().unwrap();
                    store.snapshot_dir_to_tree(&candidate_dir)?
                };
                let check_frame = touches_frame_or_bridge(&parent_tree, &tree);
                match run_trial(&state, &wish.id, &candidate_id, check_frame, cancel.clone()).await
                {
                    Ok(rep) => {
                        results.push(format!(
                            "<try ok> Candidate ran cleanly ({} frames drawn).",
                            rep.frames
                        ));
                    }
                    Err(TrialFailure::Fatal(msg)) => return Err(msg),
                    Err(TrialFailure::Retryable(err)) => {
                        trial_failures += 1;
                        results.push(format!("<try failed> {err}"));
                        if trial_failures >= MAX_TRIAL_RETRIES {
                            return Err(format!("Trial failed {MAX_TRIAL_RETRIES} times: {err}"));
                        }
                    }
                }
            }

            if let Some((title, summary)) = done_claim {
                let tree = {
                    let store = state.store.lock().unwrap();
                    store.snapshot_dir_to_tree(&candidate_dir)?
                };
                let check_frame = touches_frame_or_bridge(&parent_tree, &tree);
                match run_trial(&state, &wish.id, &candidate_id, check_frame, cancel.clone()).await
                {
                    Ok(rep) => {
                        let portrait = rep.portrait.as_deref().and_then(decode_data_url_portrait);
                        return Ok(CandidateOutcome {
                            candidate_id,
                            title,
                            summary,
                            tree,
                            portrait,
                            touches_frame: check_frame,
                        });
                    }
                    Err(TrialFailure::Fatal(msg)) => return Err(msg),
                    Err(TrialFailure::Retryable(err)) => {
                        trial_failures += 1;
                        if trial_failures >= MAX_TRIAL_RETRIES {
                            return Err(format!("Trial failed {MAX_TRIAL_RETRIES} times: {err}"));
                        }
                        results.push(format!(
                            "<try failed> Your <done> candidate failed trial (attempt {trial_failures}/{MAX_TRIAL_RETRIES}): {err}\nFix the problem and finish with <done> again."
                        ));
                    }
                }
            }
        }

        if round == max_rounds {
            return Err(format!(
                "Reached the limit of {max_rounds} steps for one wish. You can raise this in Keeper -> Limits."
            ));
        }

        let feedback = if results.is_empty() {
            "Continue, and end with <done title=\"...\">...</done> when ready.".to_string()
        } else {
            results.join("\n\n")
        };
        messages.push(ChatMessage {
            role: MessageRole::User,
            content: feedback,
        });
    }

    Err("Wish ended without completing.".to_string())
}
