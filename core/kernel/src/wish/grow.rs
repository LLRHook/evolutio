use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use tokio::sync::{mpsc, oneshot};
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

use crate::core_rebuild::{
    CoreBuildArtifact, CoreBuildKind, PendingCoreBuild, PendingCoreBuildInfo,
    approval_baseline_core_tree, builtin_core_tree, classify_core_changes, core_subset,
    describe_core_permission_details, detect_build_capabilities, record_approved_core_tree,
    run_core_build_verified,
};
use crate::minds::{
    ChatMessage, MessageRole, MindError, MindEvent, MindRequest, StreamLimits, StreamOutcome,
    stream_mind_events,
};
use crate::protocol::{ProtocolEvent, ProtocolParser};
use crate::security::random_hex;
use crate::store::{MindConfig, plain_disk_error, touches_frame_or_bridge};
use crate::vendor::fetch_vendor_file;
use crate::{AppState, FailedAttempt};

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
    pub built_core_id: Option<String>,
}

pub(super) struct GrowFailure {
    pub message: String,
    pub resumable: Option<Box<FailedAttempt>>,
}

impl GrowFailure {
    fn non_resumable(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            resumable: None,
        }
    }
}

struct ProgressTracker {
    last_say_text: String,
    last_mind_say_at: Option<Instant>,
    last_visible_activity: Instant,
    auto_quiet: Duration,
}

impl ProgressTracker {
    fn new(auto_quiet: Duration) -> Self {
        Self {
            last_say_text: String::new(),
            last_mind_say_at: None,
            last_visible_activity: Instant::now(),
            auto_quiet: auto_quiet.max(Duration::from_millis(50)),
        }
    }

    fn can_replace_with_auto(&self) -> bool {
        self.last_mind_say_at
            .is_none_or(|t| t.elapsed() >= self.auto_quiet)
    }
}

fn build_resumable(
    state: &Arc<AppState>,
    candidate_dir: &std::path::Path,
    wish_text: &str,
    parent_life: &str,
    messages: &[ChatMessage],
    failure_reason: &str,
) -> Option<Box<FailedAttempt>> {
    if messages.len() <= 1 {
        return None;
    }
    let tree = {
        let store = state.store.lock().unwrap();
        store.snapshot_dir_to_tree(candidate_dir).ok()?
    };
    // Keep the initial prompt plus up to the last 12 turns so resume context stays concise.
    let kept_messages = if messages.len() <= 13 {
        messages.to_vec()
    } else {
        let mut out = Vec::with_capacity(13);
        out.push(messages[0].clone());
        out.extend_from_slice(&messages[messages.len() - 12..]);
        out
    };
    Some(Box::new(FailedAttempt {
        wish_text: wish_text.to_string(),
        parent_life: parent_life.to_string(),
        tree,
        messages: kept_messages,
        failure_reason: failure_reason.to_string(),
    }))
}

fn plain_trial_exhausted_message(technical_err: &str) -> String {
    let low = technical_err.to_ascii_lowercase();
    if low.contains("never drew")
        || low.contains("nothing visible")
        || low.contains("blank or uniform")
    {
        format!(
            "The new version could not run cleanly after {MAX_TRIAL_RETRIES} tries because nothing visible appeared on screen, so your world was left untouched. Click Try again to continue from where it left off."
        )
    } else {
        format!(
            "The new version could not run cleanly after {MAX_TRIAL_RETRIES} tries, so your world was left untouched. Click Try again to continue from where it left off."
        )
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn grow_candidate(
    state: Arc<AppState>,
    wish: QueuedWish,
    candidate_id: String,
    parent_id: String,
    parent_tree: BTreeMap<String, String>,
    mind_cfg: MindConfig,
    api_key: Option<String>,
    max_rounds: u32,
    variant_note: Option<String>,
    resume_attempt: Option<FailedAttempt>,
    cancel: CancellationToken,
) -> Result<CandidateOutcome, GrowFailure> {
    let (candidate_dir, parent_tree) = {
        let store = state.store.lock().unwrap();
        if let Some(ref attempt) = resume_attempt {
            let dir = store
                .candidate_dir(&candidate_id)
                .map_err(|e| GrowFailure::non_resumable(plain_disk_error(&e)))?;
            let _ = std::fs::remove_dir_all(&dir);
            store
                .materialize_tree_to_dir(&attempt.tree, &dir)
                .map_err(|e| GrowFailure::non_resumable(plain_disk_error(&e)))?;
            (dir, parent_tree)
        } else {
            let dir = store
                .create_candidate_from_current(&candidate_id)
                .map_err(|e| GrowFailure::non_resumable(plain_disk_error(&e)))?;
            let baseline = store
                .snapshot_dir_to_tree(&dir)
                .unwrap_or_else(|_| parent_tree.clone());
            (dir, baseline)
        }
    };

    let (system_prompt, initial_user_prompt) =
        build_prompts(&state, &candidate_dir, &wish.text, variant_note.as_deref());

    let mut messages = if let Some(attempt) = resume_attempt {
        let mut msgs = if attempt.messages.is_empty() {
            vec![ChatMessage {
                role: MessageRole::User,
                content: initial_user_prompt,
            }]
        } else {
            attempt.messages
        };
        msgs.push(ChatMessage {
            role: MessageRole::User,
            content: format!(
                "<resume> The player clicked Try again to continue this wish from your last attempt. All files you already edited are in place in the working folder. What stopped the last attempt: {}\nInspect what is already written if needed, keep what worked, fix the issue, and finish with <done title=\"...\">...</done>.",
                attempt.failure_reason
            ),
        });
        msgs
    } else {
        vec![ChatMessage {
            role: MessageRole::User,
            content: initial_user_prompt,
        }]
    };

    let mut trial_failures = 0usize;
    let mut env_slow_retries = 0usize;
    let mut built_core_id: Option<String> = None;
    let mut progress = ProgressTracker::new(state.thinking_pulse_interval);

    for round in 1..=max_rounds.max(1) {
        if cancel.is_cancelled() {
            return Err(GrowFailure::non_resumable("Stopped."));
        }

        // Enforce unified hourly mind-call limit across everyone (B13) and use the ONE time limit.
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
                let msg = format!(
                    "Reached the hourly limit of {} mind calls. You can change this limit in Keeper -> Limits.",
                    lim.mind_calls_per_hour
                );
                let res = build_resumable(
                    &state,
                    &candidate_dir,
                    &wish.text,
                    &parent_id,
                    &messages,
                    &msg,
                );
                return Err(GrowFailure {
                    message: msg,
                    resumable: res,
                });
            }
            let reply_timeout = Duration::from_secs(lim.command_timeout_secs.max(5));
            StreamLimits {
                idle_timeout: reply_timeout,
                command_timeout: reply_timeout,
                max_reply_bytes: state.mind_limits.max_reply_bytes,
            }
        };

        let req = MindRequest {
            system: system_prompt.clone(),
            messages: messages.clone(),
        };

        let (stream_outcome, raw_assistant, collected_events) = match run_round_with_network_retry(
            &state,
            &wish.id,
            &candidate_id,
            round,
            &mind_cfg,
            api_key.as_deref(),
            &req,
            stream_limits,
            &mut progress,
            cancel.clone(),
        )
        .await
        {
            Ok(v) => v,
            Err(err) => {
                let res = if err == "Stopped." {
                    None
                } else {
                    build_resumable(
                        &state,
                        &candidate_dir,
                        &wish.text,
                        &parent_id,
                        &messages,
                        &err,
                    )
                };
                return Err(GrowFailure {
                    message: err,
                    resumable: res,
                });
            }
        };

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
                return Err(GrowFailure::non_resumable("Stopped."));
            }
            match ev {
                ProtocolEvent::Say(_) => {}
                ProtocolEvent::List { path } => {
                    let (msg, ok) = exec_list(&candidate_dir, &path);
                    if !ok {
                        any_action_failed = true;
                    }
                    results.push(msg);
                }
                ProtocolEvent::Read { path, lines } => {
                    let (msg, ok) = exec_read(&candidate_dir, &path, lines);
                    if !ok {
                        any_action_failed = true;
                    }
                    results.push(msg);
                }
                ProtocolEvent::Find { text, path } => {
                    let (msg, ok) = exec_find(&candidate_dir, &text, &path);
                    if !ok {
                        any_action_failed = true;
                    }
                    results.push(msg);
                }
                ProtocolEvent::Write { path, content } => {
                    let (msg, ok) = exec_write(&candidate_dir, &path, &content);
                    if !ok {
                        any_action_failed = true;
                    }
                    results.push(msg);
                }
                ProtocolEvent::Change { path, old, new } => {
                    let (msg, ok) = exec_change(&candidate_dir, &path, &old, &new);
                    if !ok {
                        any_action_failed = true;
                    }
                    results.push(msg);
                }
                ProtocolEvent::Remove { path } => {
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
                                return Err(GrowFailure::non_resumable("Stopped."));
                            }
                            any_action_failed = true;
                            results.push(format!("<vendor error> {e}"));
                        }
                    }
                }
                ProtocolEvent::Build => {
                    let (cand_tree, data_dir, baseline_core, seed_core_files) = {
                        let store = state.store.lock().unwrap();
                        let cand = store
                            .snapshot_dir_to_tree(&candidate_dir)
                            .map_err(|e| GrowFailure::non_resumable(plain_disk_error(&e)))?;
                        let root = store.root().to_path_buf();
                        let cur_life = store
                            .get_life(&parent_id)
                            .unwrap_or_else(|| store.current_life())
                            .clone();
                        let baseline = approval_baseline_core_tree(&root, &cur_life);
                        // Walk to lineage root to detect any core files that originated from a shared seed.
                        let mut cursor = Some(cur_life.id.clone());
                        let mut seed_files = Vec::new();
                        let mut hops = 0usize;
                        while let Some(id) = cursor {
                            if hops > 10_000 {
                                break;
                            }
                            hops += 1;
                            let Some(l) = store.get_life(&id) else {
                                break;
                            };
                            if l.by == "seed" {
                                let builtin = builtin_core_tree();
                                for (k, sha) in &l.tree {
                                    if k.starts_with("core/") && builtin.get(k) != Some(sha) {
                                        seed_files.push(k.clone());
                                    }
                                }
                                break;
                            }
                            cursor = l.parent.clone();
                        }
                        (cand, root, baseline, seed_files)
                    };
                    match classify_core_changes(&baseline_core, &cand_tree) {
                        None => {
                            any_action_failed = true;
                            results.push(
                                "<build> No files under core/ have changed yet. Edit files under core/vita or core/kernel first."
                                    .to_string(),
                            );
                        }
                        Some((kind, files)) => {
                            let caps = detect_build_capabilities(&data_dir);
                            if kind == CoreBuildKind::Kernel && !caps.can_build_kernel {
                                any_action_failed = true;
                                results
                                    .push(format!("<build unavailable> {}", caps.player_summary));
                                continue;
                            }

                            // Finding 12: Queue concurrent core rebuild permission requests (e.g.
                            // Three versions) so an unanswered request is never overwritten or
                            // falsely treated as declined.
                            struct WaitingGuard(Arc<AppState>);
                            impl Drop for WaitingGuard {
                                fn drop(&mut self) {
                                    self.0.core_build_waiting.fetch_sub(1, Ordering::SeqCst);
                                }
                            }
                            state.core_build_waiting.fetch_add(1, Ordering::SeqCst);
                            let waiting_guard = WaitingGuard(state.clone());

                            let gate_guard = tokio::select! {
                                _ = cancel.cancelled() => {
                                    return Err(GrowFailure::non_resumable("Stopped."));
                                }
                                g = state.core_build_gate.lock() => g,
                            };

                            let expected_core_hashes = core_subset(&cand_tree);
                            let (summary, warnings) =
                                describe_core_permission_details(kind, &files, &seed_core_files);
                            let queued_count = state.core_build_waiting.load(Ordering::SeqCst);
                            let info = PendingCoreBuildInfo {
                                id: format!("build-{}", random_hex(5)),
                                wish: wish.id.clone(),
                                kind,
                                summary,
                                files: files.clone(),
                                warnings,
                                queued_count,
                            };
                            let (dec_tx, dec_rx) = oneshot::channel::<bool>();
                            {
                                let mut slot = state.pending_core_build.lock().await;
                                *slot = Some(PendingCoreBuild {
                                    info: info.clone(),
                                    decision_tx: dec_tx,
                                });
                            }
                            {
                                let mut coord = state.wish_coord.lock().await;
                                if let Some(a) = coord.active.as_mut() {
                                    a.phase = "awaiting-core-permission".to_string();
                                }
                            }
                            state.emit(
                                "status",
                                serde_json::json!({
                                    "wish": wish.id,
                                    "phase": "awaiting-core-permission",
                                    "coreBuild": info
                                }),
                            );
                            emit_urgent_say(
                                &state,
                                &wish.id,
                                &candidate_id,
                                "Waiting for your permission in Keeper -> Core to rebuild",
                            );

                            let allowed = tokio::select! {
                                _ = cancel.cancelled() => {
                                    let mut slot = state.pending_core_build.lock().await;
                                    if slot.as_ref().is_some_and(|p| p.info.id == info.id) {
                                        *slot = None;
                                    }
                                    return Err(GrowFailure::non_resumable("Stopped."));
                                }
                                res = dec_rx => res.unwrap_or(false),
                            };
                            {
                                let mut slot = state.pending_core_build.lock().await;
                                if slot.as_ref().is_some_and(|p| p.info.id == info.id) {
                                    *slot = None;
                                }
                            }
                            drop(gate_guard);
                            drop(waiting_guard);
                            if !allowed {
                                any_action_failed = true;
                                results.push(
                                    "<build declined> The player declined permission to rebuild the core."
                                        .to_string(),
                                );
                            } else {
                                let also_engine = files.iter().any(|p| p.starts_with("core/vita/"));
                                emit_progress_say(
                                    &state,
                                    &wish.id,
                                    &candidate_id,
                                    if kind == CoreBuildKind::Engine {
                                        "Rebuilding the simulation engine"
                                    } else {
                                        "Rebuilding the core"
                                    },
                                );
                                match run_core_build_verified(
                                    &data_dir,
                                    &candidate_dir,
                                    kind,
                                    also_engine,
                                    Some(&expected_core_hashes),
                                    cancel.clone(),
                                )
                                .await
                                {
                                    Ok(CoreBuildArtifact::EngineOnly) => {
                                        record_approved_core_tree(&data_dir, &cand_tree, None);
                                        results.push(
                                            "<build ok> Built the simulation engine (engine/vita.wasm). No restart needed — run <try/> or <done> to test it live."
                                                .to_string(),
                                        );
                                    }
                                    Ok(CoreBuildArtifact::Kernel { core_id }) => {
                                        record_approved_core_tree(
                                            &data_dir,
                                            &cand_tree,
                                            Some(&core_id),
                                        );
                                        built_core_id = Some(core_id);
                                        results.push(
                                            "<build ok> Rebuilt the core and passed --self-test. Finish with <done> to switch to it."
                                                .to_string(),
                                        );
                                    }
                                    Err(err) => {
                                        if cancel.is_cancelled() {
                                            return Err(GrowFailure::non_resumable("Stopped."));
                                        }
                                        any_action_failed = true;
                                        results.push(format!("<build error>\n{err}"));
                                    }
                                }
                            }
                        }
                    }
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
                        _ = cancel.cancelled() => return Err(GrowFailure::non_resumable("Stopped.")),
                        res = ans_rx => res.map_err(|_| GrowFailure::non_resumable("Stopped."))?,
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
                    store
                        .snapshot_dir_to_tree(&candidate_dir)
                        .map_err(|e| GrowFailure::non_resumable(plain_disk_error(&e)))?
                };
                let check_frame = touches_frame_or_bridge(&parent_tree, &tree);
                loop {
                    match run_trial(&state, &wish.id, &candidate_id, check_frame, cancel.clone())
                        .await
                    {
                        Ok(rep) => {
                            results.push(format!(
                                "<try ok> Candidate ran cleanly ({} frames drawn).",
                                rep.frames
                            ));
                            break;
                        }
                        Err(TrialFailure::Fatal(msg)) => {
                            return Err(GrowFailure::non_resumable(msg));
                        }
                        Err(TrialFailure::EnvironmentSlow(msg)) => {
                            if env_slow_retries == 0 && !cancel.is_cancelled() {
                                env_slow_retries += 1;
                                tokio::select! {
                                    _ = cancel.cancelled() => return Err(GrowFailure::non_resumable("Stopped.")),
                                    _ = tokio::time::sleep(Duration::from_millis(1500)) => {}
                                }
                                continue;
                            }
                            let player_msg = format!(
                                "{msg} Your world was left untouched. Click Try again to continue from where it left off."
                            );
                            let res = build_resumable(
                                &state,
                                &candidate_dir,
                                &wish.text,
                                &parent_id,
                                &messages,
                                &msg,
                            );
                            return Err(GrowFailure {
                                message: player_msg,
                                resumable: res,
                            });
                        }
                        Err(TrialFailure::Retryable(err)) => {
                            trial_failures += 1;
                            results.push(format!("<try failed> {err}"));
                            if trial_failures >= MAX_TRIAL_RETRIES {
                                record_diagnostic_failure(&state, &wish.id, &err);
                                let player_msg = plain_trial_exhausted_message(&err);
                                let res = build_resumable(
                                    &state,
                                    &candidate_dir,
                                    &wish.text,
                                    &parent_id,
                                    &messages,
                                    &err,
                                );
                                return Err(GrowFailure {
                                    message: player_msg,
                                    resumable: res,
                                });
                            }
                            break;
                        }
                    }
                }
            }

            if let Some((title, summary)) = done_claim {
                let tree = {
                    let store = state.store.lock().unwrap();
                    store
                        .snapshot_dir_to_tree(&candidate_dir)
                        .map_err(|e| GrowFailure::non_resumable(plain_disk_error(&e)))?
                };
                let check_frame = touches_frame_or_bridge(&parent_tree, &tree);
                loop {
                    match run_trial(&state, &wish.id, &candidate_id, check_frame, cancel.clone())
                        .await
                    {
                        Ok(rep) => {
                            let portrait =
                                rep.portrait.as_deref().and_then(decode_data_url_portrait);
                            return Ok(CandidateOutcome {
                                candidate_id,
                                title,
                                summary,
                                tree,
                                portrait,
                                touches_frame: check_frame,
                                built_core_id,
                            });
                        }
                        Err(TrialFailure::Fatal(msg)) => {
                            return Err(GrowFailure::non_resumable(msg));
                        }
                        Err(TrialFailure::EnvironmentSlow(msg)) => {
                            if env_slow_retries == 0 && !cancel.is_cancelled() {
                                env_slow_retries += 1;
                                tokio::select! {
                                    _ = cancel.cancelled() => return Err(GrowFailure::non_resumable("Stopped.")),
                                    _ = tokio::time::sleep(Duration::from_millis(1500)) => {}
                                }
                                continue;
                            }
                            let player_msg = format!(
                                "{msg} Your world was left untouched. Click Try again to continue from where it left off."
                            );
                            let res = build_resumable(
                                &state,
                                &candidate_dir,
                                &wish.text,
                                &parent_id,
                                &messages,
                                &msg,
                            );
                            return Err(GrowFailure {
                                message: player_msg,
                                resumable: res,
                            });
                        }
                        Err(TrialFailure::Retryable(err)) => {
                            trial_failures += 1;
                            if trial_failures >= MAX_TRIAL_RETRIES {
                                record_diagnostic_failure(&state, &wish.id, &err);
                                let player_msg = plain_trial_exhausted_message(&err);
                                let res = build_resumable(
                                    &state,
                                    &candidate_dir,
                                    &wish.text,
                                    &parent_id,
                                    &messages,
                                    &err,
                                );
                                return Err(GrowFailure {
                                    message: player_msg,
                                    resumable: res,
                                });
                            }
                            results.push(format!(
                                "<try failed> Your <done> candidate failed trial (attempt {trial_failures}/{MAX_TRIAL_RETRIES}): {err}\nFix the problem and finish with <done> again."
                            ));
                            break;
                        }
                    }
                }
            }
        }

        if round == max_rounds {
            let msg = format!(
                "Reached the limit of {max_rounds} steps for one wish, so your world was left untouched. Click Try again to continue from where it left off, or raise the limit in Keeper -> Limits."
            );
            let res = build_resumable(
                &state,
                &candidate_dir,
                &wish.text,
                &parent_id,
                &messages,
                &msg,
            );
            return Err(GrowFailure {
                message: msg,
                resumable: res,
            });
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

    let msg =
        "The mind finished without applying a change, so your world was left untouched. Click Try again to continue."
            .to_string();
    let res = build_resumable(
        &state,
        &candidate_dir,
        &wish.text,
        &parent_id,
        &messages,
        &msg,
    );
    Err(GrowFailure {
        message: msg,
        resumable: res,
    })
}

fn record_diagnostic_failure(state: &Arc<AppState>, wish_id: &str, technical_reason: &str) {
    tracing::warn!(
        wish = wish_id,
        reason = technical_reason,
        "Candidate failed trial after max retries"
    );
    let log_path = {
        let store = state.store.lock().unwrap();
        store.root().join("log").join("stillborn.log")
    };
    if let Some(parent) = log_path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&log_path)
    {
        use std::io::Write;
        let _ = writeln!(
            f,
            "{} wish={} reason={}",
            crate::store::now_iso8601(),
            wish_id,
            technical_reason.replace('\n', " ")
        );
    }
}

#[allow(clippy::too_many_arguments)]
async fn run_round_with_network_retry(
    state: &Arc<AppState>,
    wish_id: &str,
    candidate_id: &str,
    round: u32,
    mind_cfg: &MindConfig,
    api_key: Option<&str>,
    req: &MindRequest,
    stream_limits: StreamLimits,
    progress: &mut ProgressTracker,
    cancel: CancellationToken,
) -> Result<(StreamOutcome, String, Vec<ProtocolEvent>), String> {
    for attempt in 0..=1 {
        match stream_single_round(
            state,
            wish_id,
            candidate_id,
            round,
            mind_cfg,
            api_key,
            req,
            stream_limits,
            progress,
            cancel.clone(),
        )
        .await
        {
            Ok(res) => return Ok(res),
            Err(err) if err.retryable_network && attempt == 0 && !cancel.is_cancelled() => {
                // Count the automatic network retry against the hourly mind-call limit.
                let hourly_limit = {
                    let store = state.store.lock().unwrap();
                    store.load_limits().unwrap_or_default().mind_calls_per_hour
                };
                let retry_allowed = {
                    let mut rl = state.rate_limits.lock().unwrap();
                    rl.try_consume_mind_call(hourly_limit)
                };
                if !retry_allowed {
                    return Err(format!(
                        "Reached the hourly limit of {hourly_limit} mind calls. You can change this limit in Keeper -> Limits."
                    ));
                }
                tracing::warn!(
                    wish = wish_id,
                    round,
                    "Mind stream hit a network fault; retrying once: {}",
                    err.message
                );
                emit_urgent_say(
                    state,
                    wish_id,
                    candidate_id,
                    "Connection dropped; trying again",
                );
                tokio::select! {
                    _ = cancel.cancelled() => return Err("Stopped.".to_string()),
                    _ = tokio::time::sleep(Duration::from_millis(400)) => {}
                }
            }
            Err(err) => return Err(err.message),
        }
    }
    Err("Could not reach the AI service. Try again.".to_string())
}

#[allow(clippy::too_many_arguments)]
async fn stream_single_round(
    state: &Arc<AppState>,
    wish_id: &str,
    candidate_id: &str,
    round: u32,
    mind_cfg: &MindConfig,
    api_key: Option<&str>,
    req: &MindRequest,
    stream_limits: StreamLimits,
    progress: &mut ProgressTracker,
    cancel: CancellationToken,
) -> Result<(StreamOutcome, String, Vec<ProtocolEvent>), MindError> {
    let (ev_tx, mut ev_rx) = mpsc::channel::<MindEvent>(64);
    let client_c = state.http_client.clone();
    let cfg_c = mind_cfg.clone();
    let key_c = api_key.map(str::to_string);
    let req_c = req.clone();
    let cancel_c = cancel.clone();

    let stream_task = tokio::spawn(async move {
        stream_mind_events(
            &client_c,
            &cfg_c,
            key_c.as_deref(),
            &req_c,
            stream_limits,
            cancel_c,
            ev_tx,
        )
        .await
    });

    let mut parser = ProtocolParser::new();
    let mut raw_assistant = String::new();
    let mut collected_events = Vec::new();
    let mut active_open_block: Option<(&'static str, String)> = None;
    let round_start = Instant::now();
    let pulse_interval = progress.auto_quiet;
    let mut pulse_tick = tokio::time::interval_at(round_start + pulse_interval, pulse_interval);
    pulse_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);

    loop {
        tokio::select! {
            maybe_ev = ev_rx.recv() => {
                let Some(ev) = maybe_ev else {
                    break;
                };
                match ev {
                    MindEvent::Thinking => {
                        // Honest sign of life only when the mind has been silent for a good while (~20 s).
                        if progress.last_visible_activity.elapsed() >= pulse_interval {
                            if progress.can_replace_with_auto() {
                                let label = thinking_status_label(round, round_start.elapsed());
                                if label != progress.last_say_text {
                                    emit_progress_say(state, wish_id, candidate_id, &label);
                                    progress.last_say_text = label;
                                }
                            }
                            emit_thinking_status(state, wish_id, round_start.elapsed());
                            progress.last_visible_activity = Instant::now();
                        }
                    }
                    MindEvent::Text(chunk) => {
                        raw_assistant.push_str(&chunk);
                        for pev in parser.feed_str(&chunk) {
                            handle_streamed_protocol_event(
                                state,
                                wish_id,
                                candidate_id,
                                &pev,
                                &mut active_open_block,
                                progress,
                            );
                            collected_events.push(pev);
                        }
                        // Announce `<write path="...">` / `<change path="...">` the moment the opening tag arrives!
                        if let Some((kind, path)) = parser.active_block() {
                            let is_new = active_open_block
                                .as_ref()
                                .is_none_or(|(k, p)| *k != kind || p != path);
                            if is_new {
                                active_open_block = Some((kind, path.to_string()));
                                announce_live_action(
                                    state,
                                    wish_id,
                                    candidate_id,
                                    kind,
                                    path,
                                    progress,
                                );
                            }
                        } else {
                            active_open_block = None;
                        }
                    }
                }
            }
            _ = pulse_tick.tick() => {
                if progress.last_visible_activity.elapsed() >= pulse_interval {
                    if progress.can_replace_with_auto() {
                        let label = thinking_status_label(round, round_start.elapsed());
                        if label != progress.last_say_text {
                            emit_progress_say(state, wish_id, candidate_id, &label);
                            progress.last_say_text = label;
                        }
                    }
                    emit_thinking_status(state, wish_id, round_start.elapsed());
                    progress.last_visible_activity = Instant::now();
                }
            }
        }
    }

    let stream_outcome = stream_task.await.map_err(|_| {
        MindError::fatal("Something interrupted the mind while it was working. Try again.")
    })??;

    for pev in parser.finish() {
        handle_streamed_protocol_event(
            state,
            wish_id,
            candidate_id,
            &pev,
            &mut active_open_block,
            progress,
        );
        collected_events.push(pev);
    }

    Ok((stream_outcome, raw_assistant, collected_events))
}

fn handle_streamed_protocol_event(
    state: &Arc<AppState>,
    wish_id: &str,
    candidate_id: &str,
    pev: &ProtocolEvent,
    active_open_block: &mut Option<(&'static str, String)>,
    progress: &mut ProgressTracker,
) {
    match pev {
        ProtocolEvent::Say(text) => {
            if !text.trim().is_empty() {
                state.emit(
                    "say",
                    serde_json::json!({
                        "wish": wish_id,
                        "candidate": candidate_id,
                        "text": text
                    }),
                );
                progress.last_say_text = text.clone();
                progress.last_mind_say_at = Some(Instant::now());
                progress.last_visible_activity = Instant::now();
            }
        }
        ProtocolEvent::List { path } => {
            announce_live_action(state, wish_id, candidate_id, "list", path, progress);
        }
        ProtocolEvent::Read { path, .. } => {
            announce_live_action(state, wish_id, candidate_id, "read", path, progress);
        }
        ProtocolEvent::Find { path, .. } => {
            announce_live_action(state, wish_id, candidate_id, "find", path, progress);
        }
        ProtocolEvent::Write { path, .. } => {
            // Only emit if we did not already announce it when `<write>` opened (e.g. single-line write).
            let already = active_open_block
                .as_ref()
                .is_some_and(|(k, p)| *k == "write" && p == path);
            if !already {
                announce_live_action(state, wish_id, candidate_id, "write", path, progress);
            }
            *active_open_block = None;
        }
        ProtocolEvent::Change { path, .. } => {
            let already = active_open_block
                .as_ref()
                .is_some_and(|(k, p)| *k == "change" && p == path);
            if !already {
                announce_live_action(state, wish_id, candidate_id, "change", path, progress);
            }
            *active_open_block = None;
        }
        ProtocolEvent::Remove { path } => {
            announce_live_action(state, wish_id, candidate_id, "remove", path, progress);
        }
        ProtocolEvent::Vendor { package, .. } => {
            let summary = "Fetching a helper library";
            state.emit(
                "action",
                serde_json::json!({
                    "wish": wish_id,
                    "kind": "vendor",
                    "package": package,
                    "summary": summary
                }),
            );
            maybe_emit_action_say(state, wish_id, candidate_id, summary, progress);
        }
        ProtocolEvent::Build => {
            let summary = "Rebuilding the core";
            state.emit(
                "action",
                serde_json::json!({
                    "wish": wish_id,
                    "kind": "build",
                    "summary": summary
                }),
            );
            maybe_emit_action_say(state, wish_id, candidate_id, summary, progress);
        }
        ProtocolEvent::Try
        | ProtocolEvent::Done { .. }
        | ProtocolEvent::Ask(_)
        | ProtocolEvent::Error(_) => {}
    }
}

fn announce_live_action(
    state: &Arc<AppState>,
    wish_id: &str,
    candidate_id: &str,
    kind: &str,
    path: &str,
    progress: &mut ProgressTracker,
) {
    let summary = plain_action_summary(kind, path);
    state.emit(
        "action",
        serde_json::json!({
            "wish": wish_id,
            "kind": kind,
            "path": path,
            "summary": summary
        }),
    );
    maybe_emit_action_say(state, wish_id, candidate_id, summary, progress);
}

fn maybe_emit_action_say(
    state: &Arc<AppState>,
    wish_id: &str,
    candidate_id: &str,
    summary: &str,
    progress: &mut ProgressTracker,
) {
    // Keep the mind's own real sentence on screen until it has been silent for ~20 s.
    if progress.can_replace_with_auto() && progress.last_say_text != summary {
        emit_progress_say(state, wish_id, candidate_id, summary);
        progress.last_say_text = summary.to_string();
    }
    progress.last_visible_activity = Instant::now();
}

fn emit_urgent_say(state: &Arc<AppState>, wish_id: &str, candidate_id: &str, text: &str) {
    state.emit(
        "say",
        serde_json::json!({
            "wish": wish_id,
            "candidate": candidate_id,
            "text": text
        }),
    );
}

fn emit_progress_say(state: &Arc<AppState>, wish_id: &str, candidate_id: &str, text: &str) {
    state.emit(
        "say",
        serde_json::json!({
            "wish": wish_id,
            "candidate": candidate_id,
            "text": text,
            "auto": true
        }),
    );
}

fn emit_thinking_status(state: &Arc<AppState>, wish_id: &str, elapsed: Duration) {
    state.emit(
        "status",
        serde_json::json!({
            "wish": wish_id,
            "phase": "thinking",
            "elapsedSecs": elapsed.as_secs()
        }),
    );
}

fn thinking_status_label(round: u32, elapsed: Duration) -> String {
    let secs = elapsed.as_secs();
    if secs < 45 {
        if round == 1 {
            "Thinking through your wish".to_string()
        } else {
            "Planning the changes".to_string()
        }
    } else if secs < 90 {
        "Still thinking (about a minute so far)".to_string()
    } else {
        let mins = (secs + 30) / 60;
        format!("Still working on your wish ({mins} minutes so far)")
    }
}

/// Converts a file action into plain player-facing words with zero file names or code terms.
pub(crate) fn plain_action_summary(kind: &str, path: &str) -> &'static str {
    let is_read = matches!(kind, "read" | "list" | "find");
    if kind == "list" {
        return "Looking over the game";
    }
    if kind == "find" {
        return "Searching the game";
    }
    let p = path.trim_start_matches('/');
    if p == "game/laws.json" || p.starts_with("game/rules/") || p == "game/rules.js" {
        if is_read {
            "Reading the rules of life"
        } else {
            "Updating the rules of life"
        }
    } else if p.starts_with("game/shaders/")
        || p.starts_with("game/renderer")
        || p.starts_with("game/palette")
        || p.starts_with("game/body-geometry")
        || p.starts_with("game/effects")
        || p.starts_with("game/camera")
        || p.starts_with("game/first-light")
    {
        if is_read {
            "Looking at how the world is drawn"
        } else {
            "Updating how the world looks"
        }
    } else if p.starts_with("game/sound") {
        if is_read {
            "Checking the sound"
        } else {
            "Updating the sound"
        }
    } else if p.starts_with("game/input")
        || p.starts_with("game/hud")
        || p.starts_with("game/creature-info")
    {
        if is_read {
            "Looking at the controls"
        } else {
            "Updating the controls"
        }
    } else if p.starts_with("game/save") {
        if is_read {
            "Checking how the world saves"
        } else {
            "Updating how the world saves"
        }
    } else if p.starts_with("frame/") || p.starts_with("bridge/") {
        if is_read {
            "Reading the interface"
        } else {
            "Updating the interface"
        }
    } else if p.starts_with("memory/") {
        if is_read {
            "Reading your notes"
        } else {
            "Remembering what you like"
        }
    } else if p.starts_with("mind/") {
        if is_read {
            "Reading its own notes"
        } else {
            "Updating how it thinks"
        }
    } else if p.starts_with("core/vita/") {
        if is_read {
            "Reading the simulation engine"
        } else {
            "Updating the simulation engine"
        }
    } else if p.starts_with("core/") {
        if is_read {
            "Reading the core"
        } else {
            "Updating the core"
        }
    } else if is_read {
        "Reading the game"
    } else if kind == "remove" {
        "Tidying up old parts of the game"
    } else {
        "Writing changes to the game"
    }
}
