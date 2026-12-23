use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use tokio::sync::{mpsc, oneshot};
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

use crate::AppState;
use crate::minds::{
    ChatMessage, MessageRole, MindError, MindEvent, MindRequest, StreamLimits, StreamOutcome,
    stream_mind_events,
};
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
                return Err(format!(
                    "Reached the hourly limit of {} mind calls. You can change this limit in Keeper -> Limits.",
                    lim.mind_calls_per_hour
                ));
            }
            let reply_timeout = Duration::from_secs(lim.command_timeout_secs.max(5));
            StreamLimits {
                idle_timeout: reply_timeout,
                command_timeout: reply_timeout,
                max_reply_bytes: state.mind_limits.max_reply_bytes,
            }
        };

        if round > 1 {
            emit_progress_say(
                &state,
                &wish.id,
                &candidate_id,
                "Thinking through the changes",
            );
        }

        let req = MindRequest {
            system: system_prompt.clone(),
            messages: messages.clone(),
        };

        let (stream_outcome, raw_assistant, collected_events) = run_round_with_network_retry(
            &state,
            &wish.id,
            &candidate_id,
            round,
            &mind_cfg,
            api_key.as_deref(),
            &req,
            stream_limits,
            cancel.clone(),
        )
        .await?;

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
                                return Err("Stopped.".to_string());
                            }
                            any_action_failed = true;
                            results.push(format!("<vendor error> {e}"));
                        }
                    }
                }
                ProtocolEvent::Build => {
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
                        res = ans_rx => res.map_err(|_| "Stopped.".to_string())?,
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
                            return Err(format!(
                                "The new version could not run cleanly after {MAX_TRIAL_RETRIES} tries, so your world was left untouched. Try a simpler wish."
                            ));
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
                            return Err(format!(
                                "The new version could not run cleanly after {MAX_TRIAL_RETRIES} tries, so your world was left untouched. Try a simpler wish."
                            ));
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

    Err(
        "The mind finished without making a change. Try asking again with a little more detail."
            .to_string(),
    )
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
            cancel.clone(),
        )
        .await
        {
            Ok(res) => return Ok(res),
            Err(err) if err.retryable_network && attempt == 0 && !cancel.is_cancelled() => {
                tracing::warn!(
                    wish = wish_id,
                    round,
                    "Mind stream hit a network fault; retrying once: {}",
                    err.message
                );
                emit_progress_say(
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
    let mut last_say_text = String::new();
    let mut last_mind_say_at: Option<Instant> = None;
    let round_start = Instant::now();
    let mut last_visible_activity = round_start;
    let pulse_interval = state.thinking_pulse_interval.max(Duration::from_millis(50));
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
                        // Honest sign of life when thinking signals arrive and nothing has been shown recently.
                        if last_visible_activity.elapsed() >= pulse_interval {
                            let label = thinking_status_label(round, round_start.elapsed());
                            if label != last_say_text {
                                emit_progress_say(state, wish_id, candidate_id, &label);
                                last_say_text = label;
                            }
                            emit_thinking_status(state, wish_id, round_start.elapsed());
                            last_visible_activity = Instant::now();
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
                                &mut last_say_text,
                                &mut last_mind_say_at,
                                &mut last_visible_activity,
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
                                    &mut last_say_text,
                                    last_mind_say_at,
                                    &mut last_visible_activity,
                                );
                            }
                        } else {
                            active_open_block = None;
                        }
                    }
                }
            }
            _ = pulse_tick.tick() => {
                if last_visible_activity.elapsed() >= pulse_interval {
                    let label = thinking_status_label(round, round_start.elapsed());
                    if label != last_say_text {
                        emit_progress_say(state, wish_id, candidate_id, &label);
                        last_say_text = label;
                    }
                    emit_thinking_status(state, wish_id, round_start.elapsed());
                    last_visible_activity = Instant::now();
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
            &mut last_say_text,
            &mut last_mind_say_at,
            &mut last_visible_activity,
        );
        collected_events.push(pev);
    }

    Ok((stream_outcome, raw_assistant, collected_events))
}

#[allow(clippy::too_many_arguments)]
fn handle_streamed_protocol_event(
    state: &Arc<AppState>,
    wish_id: &str,
    candidate_id: &str,
    pev: &ProtocolEvent,
    active_open_block: &mut Option<(&'static str, String)>,
    last_say_text: &mut String,
    last_mind_say_at: &mut Option<Instant>,
    last_visible_activity: &mut Instant,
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
                *last_say_text = text.clone();
                *last_mind_say_at = Some(Instant::now());
                *last_visible_activity = Instant::now();
            }
        }
        ProtocolEvent::List { path } => {
            announce_live_action(
                state,
                wish_id,
                candidate_id,
                "list",
                path,
                last_say_text,
                *last_mind_say_at,
                last_visible_activity,
            );
        }
        ProtocolEvent::Read { path, .. } => {
            announce_live_action(
                state,
                wish_id,
                candidate_id,
                "read",
                path,
                last_say_text,
                *last_mind_say_at,
                last_visible_activity,
            );
        }
        ProtocolEvent::Find { path, .. } => {
            announce_live_action(
                state,
                wish_id,
                candidate_id,
                "find",
                path,
                last_say_text,
                *last_mind_say_at,
                last_visible_activity,
            );
        }
        ProtocolEvent::Write { path, .. } => {
            // Only emit if we did not already announce it when `<write>` opened (e.g. single-line write).
            let already = active_open_block
                .as_ref()
                .is_some_and(|(k, p)| *k == "write" && p == path);
            if !already {
                announce_live_action(
                    state,
                    wish_id,
                    candidate_id,
                    "write",
                    path,
                    last_say_text,
                    *last_mind_say_at,
                    last_visible_activity,
                );
            }
            *active_open_block = None;
        }
        ProtocolEvent::Change { path, .. } => {
            let already = active_open_block
                .as_ref()
                .is_some_and(|(k, p)| *k == "change" && p == path);
            if !already {
                announce_live_action(
                    state,
                    wish_id,
                    candidate_id,
                    "change",
                    path,
                    last_say_text,
                    *last_mind_say_at,
                    last_visible_activity,
                );
            }
            *active_open_block = None;
        }
        ProtocolEvent::Remove { path } => {
            announce_live_action(
                state,
                wish_id,
                candidate_id,
                "remove",
                path,
                last_say_text,
                *last_mind_say_at,
                last_visible_activity,
            );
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
            maybe_emit_action_say(
                state,
                wish_id,
                candidate_id,
                summary,
                last_say_text,
                *last_mind_say_at,
                last_visible_activity,
            );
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
            maybe_emit_action_say(
                state,
                wish_id,
                candidate_id,
                summary,
                last_say_text,
                *last_mind_say_at,
                last_visible_activity,
            );
        }
        ProtocolEvent::Try
        | ProtocolEvent::Done { .. }
        | ProtocolEvent::Ask(_)
        | ProtocolEvent::Error(_) => {}
    }
}

#[allow(clippy::too_many_arguments)]
fn announce_live_action(
    state: &Arc<AppState>,
    wish_id: &str,
    candidate_id: &str,
    kind: &str,
    path: &str,
    last_say_text: &mut String,
    last_mind_say_at: Option<Instant>,
    last_visible_activity: &mut Instant,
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
    maybe_emit_action_say(
        state,
        wish_id,
        candidate_id,
        summary,
        last_say_text,
        last_mind_say_at,
        last_visible_activity,
    );
}

fn maybe_emit_action_say(
    state: &Arc<AppState>,
    wish_id: &str,
    candidate_id: &str,
    summary: &str,
    last_say_text: &mut String,
    last_mind_say_at: Option<Instant>,
    last_visible_activity: &mut Instant,
) {
    // Let the mind's own freshly spoken `<say>` breathe for a moment before replacing it with a generic label.
    let mind_just_spoke = last_mind_say_at.is_some_and(|t| t.elapsed() < Duration::from_secs(3));
    if !mind_just_spoke && last_say_text != summary {
        emit_progress_say(state, wish_id, candidate_id, summary);
        *last_say_text = summary.to_string();
    }
    *last_visible_activity = Instant::now();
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
