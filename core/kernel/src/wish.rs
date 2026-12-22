use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use base64::Engine;
use serde::{Deserialize, Serialize};
use tokio::sync::{mpsc, oneshot};
use tokio_util::sync::CancellationToken;

use crate::AppState;
use crate::minds::{ChatMessage, MessageRole, MindRequest, stream_mind};
use crate::paths::{normalize_genome_path, resolve_under_root_no_symlinks};
use crate::protocol::{ProtocolEvent, ProtocolParser};
use crate::security::random_hex;
use crate::store::{
    Fate, Life, MindConfig, atomic_write, now_epoch_ms, now_iso8601, touches_frame_or_bridge,
};
use crate::vendor::fetch_vendor_file;

const MAX_TRIAL_RETRIES: usize = 4;
const MAX_READ_BYTES: usize = 64 * 1024;
const MAX_FIND_HITS: usize = 50;

#[derive(Debug, Clone, Serialize)]
pub struct ActiveWishInfo {
    pub id: String,
    pub text: String,
    pub litter: u8,
    pub phase: String,
}

#[derive(Debug, Clone)]
pub struct QueuedWish {
    pub id: String,
    pub text: String,
    pub litter: u8,
}

pub enum WishCommand {
    StartNext,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ProbeReport {
    #[serde(rename = "trialId")]
    pub trial_id: String,
    pub candidate: String,
    pub kind: String,
    pub ok: bool,
    #[serde(default)]
    pub errors: Vec<String>,
    #[serde(default)]
    pub frames: u32,
    #[serde(default)]
    pub portrait: Option<String>,
}

struct CandidateOutcome {
    candidate_id: String,
    title: String,
    summary: String,
    tree: BTreeMap<String, String>,
    portrait: Option<(Vec<u8>, &'static str)>,
    touches_frame: bool,
}

pub fn spawn_wish_loop(
    state: Arc<AppState>,
    mut rx: mpsc::UnboundedReceiver<WishCommand>,
    shutdown: CancellationToken,
) {
    tokio::spawn(async move {
        loop {
            tokio::select! {
                _ = shutdown.cancelled() => break,
                cmd = rx.recv() => {
                    if cmd.is_none() {
                        break;
                    }
                    while let Some(next_wish) = take_next_queued(&state).await {
                        run_wish(state.clone(), next_wish).await;
                    }
                }
            }
        }
    });
}

async fn take_next_queued(state: &Arc<AppState>) -> Option<QueuedWish> {
    let mut coord = state.wish_coord.lock().await;
    if coord.active.is_some() {
        return None;
    }
    let next = coord.queue.pop_front()?;
    coord.active = Some(ActiveWishInfo {
        id: next.id.clone(),
        text: next.text.clone(),
        litter: next.litter,
        phase: "thinking".to_string(),
    });
    coord.cancel = Some(CancellationToken::new());
    Some(next)
}

pub async fn enqueue_wish(state: &Arc<AppState>, text: String, litter: u8) -> String {
    let id = format!("wish-{}", random_hex(6));
    let litter = if litter >= 3 { 3 } else { 1 };
    {
        let mut coord = state.wish_coord.lock().await;
        coord.queue.push_back(QueuedWish {
            id: id.clone(),
            text,
            litter,
        });
    }
    let _ = state.wish_tx.send(WishCommand::StartNext);
    id
}

pub async fn stop_wish(state: &Arc<AppState>, wish_id: &str) -> bool {
    let mut coord = state.wish_coord.lock().await;
    if coord
        .active
        .as_ref()
        .is_some_and(|w| w.id == wish_id || wish_id.is_empty())
    {
        if let Some(cancel) = coord.cancel.as_ref() {
            cancel.cancel();
        }
        coord.ask_waiter = None;
        coord.choose_waiter = None;
        return true;
    }
    let before = coord.queue.len();
    coord.queue.retain(|q| q.id != wish_id);
    coord.queue.len() != before
}

pub async fn answer_wish(state: &Arc<AppState>, wish_id: &str, text: String) -> Result<(), String> {
    let mut coord = state.wish_coord.lock().await;
    let matches = coord
        .ask_waiter
        .as_ref()
        .is_some_and(|(id, _)| id == wish_id || wish_id.is_empty());
    if !matches {
        return Err("No pending question for this wish.".to_string());
    }
    if let Some((_, tx)) = coord.ask_waiter.take() {
        let _ = tx.send(text);
    }
    Ok(())
}

pub async fn choose_litter(
    state: &Arc<AppState>,
    wish_id: &str,
    choice: String,
) -> Result<(), String> {
    let mut coord = state.wish_coord.lock().await;
    let matches = coord
        .choose_waiter
        .as_ref()
        .is_some_and(|(id, _)| id == wish_id || wish_id.is_empty());
    if !matches {
        return Err("No litter waiting for a choice.".to_string());
    }
    if let Some((_, tx)) = coord.choose_waiter.take() {
        let _ = tx.send(choice);
    }
    Ok(())
}

pub async fn deliver_probe_report(state: &Arc<AppState>, report: ProbeReport) {
    let mut coord = state.wish_coord.lock().await;
    if let Some(tx) = coord.probe_waiters.remove(&report.trial_id) {
        let _ = tx.send(report);
    }
}

pub async fn notify_save_completed(state: &Arc<AppState>) {
    let mut coord = state.wish_coord.lock().await;
    if let Some(tx) = coord.save_waiter.take() {
        let _ = tx.send(());
    }
}

async fn run_wish(state: Arc<AppState>, wish: QueuedWish) {
    let cancel = {
        let coord = state.wish_coord.lock().await;
        coord.cancel.clone().unwrap_or_default()
    };

    let Some((mind_cfg, api_key)) = state.active_mind() else {
        state.emit(
            "failed",
            serde_json::json!({
                "wish": wish.id,
                "reason": "No mind is connected yet. Open Minds in the keeper to connect one."
            }),
        );
        clear_active_wish(&state).await;
        return;
    };

    if !state.is_frame_connected() {
        state.emit(
            "failed",
            serde_json::json!({
                "wish": wish.id,
                "reason": "No game window is connected to try this change."
            }),
        );
        clear_active_wish(&state).await;
        return;
    }

    let (parent_id, parent_tree, limits) = {
        let store = state.store.lock().unwrap();
        (
            store.current_life_id().to_string(),
            store.current_life().tree.clone(),
            store.load_limits().unwrap_or_default(),
        )
    };

    state.emit(
        "status",
        serde_json::json!({
            "wish": wish.id,
            "phase": "thinking",
            "text": wish.text,
            "litter": wish.litter
        }),
    );

    let count = wish.litter as usize;
    let mut survivors: Vec<CandidateOutcome> = Vec::new();
    let mut last_error = String::new();

    for idx in 0..count {
        if cancel.is_cancelled() {
            last_error = "Wish stopped.".to_string();
            break;
        }
        let candidate_id = format!("cand-{}-{}", random_hex(5), idx + 1);
        let variant_note = if count > 1 {
            Some(format!(
                "You are growing variant {} of {count} for a litter. Give this variant its own distinct character.",
                idx + 1
            ))
        } else {
            None
        };

        match grow_candidate(
            &state,
            &wish,
            &candidate_id,
            &parent_id,
            &parent_tree,
            &mind_cfg,
            api_key.as_deref(),
            limits.rounds_per_wish,
            variant_note.as_deref(),
            cancel.clone(),
        )
        .await
        {
            Ok(outcome) => survivors.push(outcome),
            Err(err) => {
                last_error = err.clone();
                // Record stillborn life for diagnosis (unless user stopped it).
                if !cancel.is_cancelled() {
                    record_stillborn(
                        &state,
                        &wish,
                        &candidate_id,
                        &parent_id,
                        &mind_cfg.name,
                        &err,
                    );
                }
                let store = state.store.lock().unwrap();
                store.remove_candidate(&candidate_id);
            }
        }
    }

    if cancel.is_cancelled() {
        for s in &survivors {
            let store = state.store.lock().unwrap();
            store.remove_candidate(&s.candidate_id);
        }
        state.emit(
            "failed",
            serde_json::json!({
                "wish": wish.id,
                "reason": "Stopped."
            }),
        );
        clear_active_wish(&state).await;
        return;
    }

    if survivors.is_empty() {
        state.emit(
            "failed",
            serde_json::json!({
                "wish": wish.id,
                "reason": if last_error.is_empty() {
                    "Could not grow a working version for this wish.".to_string()
                } else {
                    last_error
                }
            }),
        );
        clear_active_wish(&state).await;
        return;
    }

    if count == 1 {
        let winner = survivors.remove(0);
        birth_candidate(
            &state,
            &wish,
            winner,
            Vec::new(),
            &parent_id,
            &mind_cfg.name,
            None,
        )
        .await;
        clear_active_wish(&state).await;
        return;
    }

    // Litter: wait for player to choose one of the surviving candidates.
    {
        let mut coord = state.wish_coord.lock().await;
        if let Some(a) = coord.active.as_mut() {
            a.phase = "choosing".to_string();
        }
    }

    let (choose_tx, choose_rx) = oneshot::channel();
    {
        let mut coord = state.wish_coord.lock().await;
        coord.choose_waiter = Some((wish.id.clone(), choose_tx));
    }

    let candidate_views: Vec<_> = survivors
        .iter()
        .map(|s| {
            serde_json::json!({
                "id": s.candidate_id,
                "title": s.title,
                "note": s.summary,
                "url": format!("/at/{}/game/", s.candidate_id),
            })
        })
        .collect();

    state.emit(
        "litter",
        serde_json::json!({
            "wish": wish.id,
            "candidates": candidate_views
        }),
    );

    let chosen_id = tokio::select! {
        _ = cancel.cancelled() => None,
        res = choose_rx => res.ok(),
    };

    let Some(chosen_id) = chosen_id else {
        for s in &survivors {
            let store = state.store.lock().unwrap();
            store.remove_candidate(&s.candidate_id);
        }
        state.emit(
            "failed",
            serde_json::json!({
                "wish": wish.id,
                "reason": "Stopped before choosing from the litter."
            }),
        );
        clear_active_wish(&state).await;
        return;
    };

    let winner_pos = survivors
        .iter()
        .position(|s| s.candidate_id == chosen_id)
        .unwrap_or(0);
    let winner = survivors.remove(winner_pos);
    let litter_tag = Some(wish.id.clone());

    birth_candidate(
        &state,
        &wish,
        winner,
        survivors,
        &parent_id,
        &mind_cfg.name,
        litter_tag,
    )
    .await;
    clear_active_wish(&state).await;
}

#[allow(clippy::too_many_arguments)]
async fn grow_candidate(
    state: &Arc<AppState>,
    wish: &QueuedWish,
    candidate_id: &str,
    _parent_id: &str,
    parent_tree: &BTreeMap<String, String>,
    mind_cfg: &MindConfig,
    api_key: Option<&str>,
    max_rounds: u32,
    variant_note: Option<&str>,
    cancel: CancellationToken,
) -> Result<CandidateOutcome, String> {
    let candidate_dir = {
        let store = state.store.lock().unwrap();
        store.create_candidate_from_current(candidate_id)?
    };

    let (system_prompt, initial_user_prompt) =
        build_prompts(state, &candidate_dir, &wish.text, variant_note);

    let mut messages = vec![ChatMessage {
        role: MessageRole::User,
        content: initial_user_prompt,
    }];

    let mut trial_failures = 0usize;

    for round in 1..=max_rounds.max(1) {
        if cancel.is_cancelled() {
            return Err("Stopped.".to_string());
        }

        let req = MindRequest {
            system: system_prompt.clone(),
            messages: messages.clone(),
        };

        let (chunk_tx, mut chunk_rx) = mpsc::channel::<String>(64);
        let client_c = state.http_client.clone();
        let cfg_c = mind_cfg.clone();
        let key_c = api_key.map(String::from);
        let cancel_c = cancel.clone();

        let stream_task = tokio::spawn(async move {
            stream_mind(
                &client_c,
                &cfg_c,
                key_c.as_deref(),
                &req,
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

        let stream_res = stream_task
            .await
            .map_err(|e| format!("mind task failed: {e}"))?;
        stream_res?;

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

        if collected_events.is_empty() {
            messages.push(ChatMessage {
                role: MessageRole::User,
                content: "No protocol tags were found in your reply. Use the tags in protocol.md, and end with <done title=\"...\">...</done>.".to_string(),
            });
            continue;
        }

        let mut results = Vec::new();
        let mut done_claim: Option<(String, String)> = None;

        for ev in collected_events {
            if cancel.is_cancelled() {
                return Err("Stopped.".to_string());
            }
            match ev {
                ProtocolEvent::Say(_) => {
                    // Already emitted live while streaming.
                }
                ProtocolEvent::List { path } => {
                    state.emit(
                        "action",
                        serde_json::json!({"wish": wish.id, "kind": "list", "path": path}),
                    );
                    results.push(exec_list(&candidate_dir, &path));
                }
                ProtocolEvent::Read { path, lines } => {
                    state.emit(
                        "action",
                        serde_json::json!({"wish": wish.id, "kind": "read", "path": path}),
                    );
                    results.push(exec_read(&candidate_dir, &path, lines));
                }
                ProtocolEvent::Find { text, path } => {
                    state.emit(
                        "action",
                        serde_json::json!({"wish": wish.id, "kind": "find", "path": path}),
                    );
                    results.push(exec_find(&candidate_dir, &text, &path));
                }
                ProtocolEvent::Write { path, content } => {
                    state.emit(
                        "action",
                        serde_json::json!({"wish": wish.id, "kind": "write", "path": path}),
                    );
                    results.push(exec_write(&candidate_dir, &path, &content));
                }
                ProtocolEvent::Change { path, old, new } => {
                    state.emit(
                        "action",
                        serde_json::json!({"wish": wish.id, "kind": "change", "path": path}),
                    );
                    results.push(exec_change(&candidate_dir, &path, &old, &new));
                }
                ProtocolEvent::Remove { path } => {
                    state.emit(
                        "action",
                        serde_json::json!({"wish": wish.id, "kind": "remove", "path": path}),
                    );
                    results.push(exec_remove(&candidate_dir, &path));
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
                    )
                    .await
                    {
                        Ok(n) => results.push(format!(
                            "<vendor {package}/{file} -> {as_path}> ok ({n} bytes)"
                        )),
                        Err(e) => results.push(format!("<vendor error> {e}")),
                    }
                }
                ProtocolEvent::Build => {
                    state.emit(
                        "action",
                        serde_json::json!({"wish": wish.id, "kind": "build"}),
                    );
                    results.push("<build> Rebuilding the core is not available yet.".to_string());
                }
                ProtocolEvent::Ask(question) => {
                    let (ans_tx, ans_rx) = oneshot::channel();
                    {
                        let mut coord = state.wish_coord.lock().await;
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
                    let tree = {
                        let store = state.store.lock().unwrap();
                        store.snapshot_dir_to_tree(&candidate_dir)?
                    };
                    let check_frame = touches_frame_or_bridge(parent_tree, &tree);
                    match run_trial(state, &wish.id, candidate_id, check_frame, cancel.clone())
                        .await
                    {
                        Ok(rep) => {
                            results.push(format!(
                                "<try ok> Candidate ran cleanly ({} frames drawn).",
                                rep.frames
                            ));
                        }
                        Err(err) => {
                            trial_failures += 1;
                            results.push(format!("<try failed> {err}"));
                            if trial_failures >= MAX_TRIAL_RETRIES {
                                return Err(format!(
                                    "Trial failed {MAX_TRIAL_RETRIES} times: {err}"
                                ));
                            }
                        }
                    }
                }
                ProtocolEvent::Done { title, summary } => {
                    done_claim = Some((title, summary));
                }
                ProtocolEvent::Error(err) => {
                    results.push(format!("<protocol error> {err}"));
                }
            }
        }

        if let Some((title, summary)) = done_claim {
            let tree = {
                let store = state.store.lock().unwrap();
                store.snapshot_dir_to_tree(&candidate_dir)?
            };
            let check_frame = touches_frame_or_bridge(parent_tree, &tree);
            match run_trial(state, &wish.id, candidate_id, check_frame, cancel.clone()).await {
                Ok(rep) => {
                    let portrait = rep.portrait.as_deref().and_then(decode_data_url_portrait);
                    return Ok(CandidateOutcome {
                        candidate_id: candidate_id.to_string(),
                        title,
                        summary,
                        tree,
                        portrait,
                        touches_frame: check_frame,
                    });
                }
                Err(err) => {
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

        if round == max_rounds {
            return Err(format!(
                "Reached the limit of {max_rounds} rounds for one wish."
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

async fn run_trial(
    state: &Arc<AppState>,
    wish_id: &str,
    candidate_id: &str,
    check_frame: bool,
    cancel: CancellationToken,
) -> Result<ProbeReport, String> {
    if !state.is_frame_connected() {
        return Err("No game window is connected to try this change.".to_string());
    }

    let game_rep = run_single_probe(state, wish_id, candidate_id, "game", cancel.clone()).await?;
    if !game_rep.ok {
        let msg = if game_rep.errors.is_empty() {
            format!(
                "Game drew {} frames without passing trial.",
                game_rep.frames
            )
        } else {
            format!("Game errors: {}", game_rep.errors.join("; "))
        };
        return Err(msg);
    }

    if check_frame {
        let frame_rep = run_single_probe(state, wish_id, candidate_id, "frame", cancel).await?;
        if !frame_rep.ok {
            let msg = if frame_rep.errors.is_empty() {
                format!(
                    "Frame drew {} frames without passing trial.",
                    frame_rep.frames
                )
            } else {
                format!("Frame errors: {}", frame_rep.errors.join("; "))
            };
            return Err(msg);
        }
    }

    Ok(game_rep)
}

async fn run_single_probe(
    state: &Arc<AppState>,
    wish_id: &str,
    candidate_id: &str,
    kind: &str,
    cancel: CancellationToken,
) -> Result<ProbeReport, String> {
    let trial_id = format!("trial-{}", random_hex(6));
    let (tx, rx) = oneshot::channel();
    {
        let mut coord = state.wish_coord.lock().await;
        coord.probe_waiters.insert(trial_id.clone(), tx);
    }

    let url = format!("/at/{candidate_id}/{kind}/?trialId={trial_id}");
    state.emit(
        "trial",
        serde_json::json!({
            "wish": wish_id,
            "candidate": candidate_id,
            "kind": kind,
            "trialId": trial_id,
            "url": url
        }),
    );

    let res = tokio::select! {
        _ = cancel.cancelled() => Err("Stopped.".to_string()),
        _ = tokio::time::sleep(state.trial_timeout) => {
            Err(format!("Trial timed out waiting for {kind} probe report."))
        }
        r = rx => r.map_err(|_| "Trial probe channel closed.".to_string()),
    };

    if res.is_err() {
        let mut coord = state.wish_coord.lock().await;
        coord.probe_waiters.remove(&trial_id);
    }
    res
}

async fn birth_candidate(
    state: &Arc<AppState>,
    wish: &QueuedWish,
    winner: CandidateOutcome,
    siblings: Vec<CandidateOutcome>,
    parent_id: &str,
    mind_name: &str,
    litter_tag: Option<String>,
) {
    // Ask the running game to save before switching to the new life.
    request_pre_birth_save(state).await;

    let new_life_id = format!("life-{}", random_hex(6));
    let mut sibling_ids = Vec::new();

    {
        let mut store = state.store.lock().unwrap();
        for sib in &siblings {
            let sib_id = format!("life-{}", random_hex(6));
            let sib_life = Life {
                id: sib_id.clone(),
                parent: Some(parent_id.to_string()),
                wish: wish.text.clone(),
                title: sib.title.clone(),
                note: sib.summary.clone(),
                by: mind_name.to_string(),
                at: now_iso8601(),
                tree: sib.tree.clone(),
                fate: Fate::Sibling,
                litter: litter_tag.clone(),
            };
            if store.append_life(sib_life).is_ok() {
                if let Some((ref bytes, ext)) = sib.portrait {
                    let _ = store.save_portrait(&sib_id, bytes, ext);
                }
                sibling_ids.push(sib_id);
            }
            store.remove_candidate(&sib.candidate_id);
        }

        let born_life = Life {
            id: new_life_id.clone(),
            parent: Some(parent_id.to_string()),
            wish: wish.text.clone(),
            title: winner.title.clone(),
            note: winner.summary.clone(),
            by: mind_name.to_string(),
            at: now_iso8601(),
            tree: winner.tree.clone(),
            fate: Fate::Born,
            litter: litter_tag,
        };
        if let Err(e) = store.append_life(born_life) {
            state.emit(
                "failed",
                serde_json::json!({"wish": wish.id, "reason": format!("Failed recording life: {e}")}),
            );
            return;
        }
        if let Some((ref bytes, ext)) = winner.portrait {
            let _ = store.save_portrait(&new_life_id, bytes, ext);
        }
        if let Err(e) = store.set_current_life(&new_life_id, true) {
            state.emit(
                "failed",
                serde_json::json!({"wish": wish.id, "reason": format!("Failed activating life: {e}")}),
            );
            return;
        }
        store.remove_candidate(&winner.candidate_id);
    }

    if winner.touches_frame {
        arm_frame_watchdog(state.clone(), new_life_id.clone(), parent_id.to_string());
    }

    state.emit(
        "born",
        serde_json::json!({
            "wish": wish.id,
            "life": new_life_id,
            "title": winner.title,
            "note": winner.summary,
            "reloadFrame": winner.touches_frame,
            "siblings": sibling_ids
        }),
    );
}

async fn request_pre_birth_save(state: &Arc<AppState>) {
    let (tx, rx) = oneshot::channel();
    {
        let mut coord = state.wish_coord.lock().await;
        coord.save_waiter = Some(tx);
    }
    state.emit(
        "status",
        serde_json::json!({
            "phase": "saving",
            "saveRequest": true
        }),
    );
    let _ = tokio::time::timeout(Duration::from_millis(1200), rx).await;
    let mut coord = state.wish_coord.lock().await;
    coord.save_waiter = None;
}

fn arm_frame_watchdog(state: Arc<AppState>, new_life_id: String, previous_life_id: String) {
    let token = CancellationToken::new();
    {
        let mut health = state.frame_health.lock().unwrap();
        if let Some(old) = health.watchdog_cancel.take() {
            old.cancel();
        }
        health.watchdog_life = Some(new_life_id.clone());
        health.watchdog_birth_ms = now_epoch_ms();
        health.watchdog_cancel = Some(token.clone());
    }

    let timeout = state.watchdog_timeout;
    tokio::spawn(async move {
        tokio::select! {
            _ = token.cancelled() => {}
            _ = tokio::time::sleep(timeout) => {
                // Roll back to previous life if still on new_life_id.
                let rolled_back = {
                    let mut store = state.store.lock().unwrap();
                    if store.current_life_id() == new_life_id {
                        store.set_current_life(&previous_life_id, true).is_ok()
                    } else {
                        false
                    }
                };
                {
                    let mut health = state.frame_health.lock().unwrap();
                    if health.watchdog_life.as_deref() == Some(new_life_id.as_str()) {
                        health.watchdog_life = None;
                        health.watchdog_cancel = None;
                    }
                }
                if rolled_back {
                    tracing::warn!(
                        "Frame watchdog rolled back from {new_life_id} to {previous_life_id}"
                    );
                    state.emit(
                        "returned",
                        serde_json::json!({
                            "life": previous_life_id,
                            "from": new_life_id,
                            "reloadFrame": true,
                            "reason": "The updated interface did not respond within 8 seconds, so Evolutio returned to the previous version."
                        }),
                    );
                }
            }
        }
    });
}

fn record_stillborn(
    state: &Arc<AppState>,
    wish: &QueuedWish,
    candidate_id: &str,
    parent_id: &str,
    mind_name: &str,
    reason: &str,
) {
    let mut store = state.store.lock().unwrap();
    let tree = store
        .candidate_dir(candidate_id)
        .ok()
        .and_then(|d| store.snapshot_dir_to_tree(&d).ok())
        .unwrap_or_else(|| store.current_life().tree.clone());
    let life_id = format!("life-{}", random_hex(6));
    let life = Life {
        id: life_id.clone(),
        parent: Some(parent_id.to_string()),
        wish: wish.text.clone(),
        title: "Stillborn".to_string(),
        note: reason.to_string(),
        by: mind_name.to_string(),
        at: now_iso8601(),
        tree,
        fate: Fate::Stillborn,
        litter: None,
    };
    let _ = store.append_life(life);
    drop(store);
    state.emit(
        "stillborn",
        serde_json::json!({
            "wish": wish.id,
            "life": life_id,
            "reason": reason
        }),
    );
}

async fn clear_active_wish(state: &Arc<AppState>) {
    let mut coord = state.wish_coord.lock().await;
    coord.active = None;
    coord.cancel = None;
    coord.ask_waiter = None;
    coord.choose_waiter = None;
}

impl AppState {
    /// Handles a debounced hand edit in `<data>/genome/`.
    pub async fn handle_hand_edit(self: &Arc<Self>) {
        // Snapshot the current working copy and compare against current life tree.
        let (parent_id, parent_tree, edited_tree, candidate_id) = {
            let store = self.store.lock().unwrap();
            let cur = store.current_life().clone();
            let genome_dir = store.genome_dir();
            let Ok(new_tree) = store.snapshot_dir_to_tree(&genome_dir) else {
                return;
            };
            if new_tree == cur.tree {
                return;
            }
            let cand_id = format!("hand-{}", random_hex(5));
            let cand_dir = match store.candidate_dir(&cand_id) {
                Ok(d) => d,
                Err(_) => return,
            };
            if store.materialize_tree_to_dir(&new_tree, &cand_dir).is_err() {
                return;
            }
            (cur.id, cur.tree, new_tree, cand_id)
        };

        let check_frame = touches_frame_or_bridge(&parent_tree, &edited_tree);
        let trial_res = run_trial(
            self,
            "hand",
            &candidate_id,
            check_frame,
            CancellationToken::new(),
        )
        .await;

        {
            let store = self.store.lock().unwrap();
            store.remove_candidate(&candidate_id);
        }

        match trial_res {
            Ok(rep) => {
                request_pre_birth_save(self).await;
                let life_id = format!("life-{}", random_hex(6));
                let portrait = rep.portrait.as_deref().and_then(decode_data_url_portrait);
                let ok = {
                    let mut store = self.store.lock().unwrap();
                    let life = Life {
                        id: life_id.clone(),
                        parent: Some(parent_id.clone()),
                        wish: String::new(),
                        title: "Hand edit".to_string(),
                        note: "Edited directly in the genome folder.".to_string(),
                        by: "hand".to_string(),
                        at: now_iso8601(),
                        tree: edited_tree,
                        fate: Fate::Born,
                        litter: None,
                    };
                    let appended = store.append_life(life).is_ok();
                    if appended {
                        if let Some((ref bytes, ext)) = portrait {
                            let _ = store.save_portrait(&life_id, bytes, ext);
                        }
                        // Do not overwrite user's genome/ files; just move current pointer.
                        store.set_current_life(&life_id, false).is_ok()
                    } else {
                        false
                    }
                };
                if ok {
                    if check_frame {
                        arm_frame_watchdog(self.clone(), life_id.clone(), parent_id);
                    }
                    self.emit(
                        "hand",
                        serde_json::json!({
                            "ok": true,
                            "life": life_id,
                            "reloadFrame": check_frame
                        }),
                    );
                }
            }
            Err(reason) => {
                // Leave the person's files untouched; keep current life running and report why.
                self.emit(
                    "hand",
                    serde_json::json!({
                        "ok": false,
                        "reason": reason
                    }),
                );
            }
        }
    }
}

fn build_prompts(
    state: &Arc<AppState>,
    candidate_dir: &Path,
    wish_text: &str,
    variant_note: Option<&str>,
) -> (String, String) {
    let mut system = String::new();
    for name in ["self.md", "craft.md", "protocol.md", "world.md"] {
        let p = candidate_dir.join("mind").join(name);
        if let Ok(content) = fs::read_to_string(&p) {
            if !system.is_empty() {
                system.push_str("\n\n");
            }
            system.push_str(&content);
        }
    }
    if system.is_empty() {
        system.push_str("You evolve the Evolutio game using the line-oriented tag protocol.");
    }

    let mut user = String::new();
    if let Ok(player_mem) = fs::read_to_string(candidate_dir.join("memory/player.md")) {
        let trimmed = player_mem.trim();
        if !trimmed.is_empty() {
            user.push_str("## Player memory\n");
            user.push_str(trimmed);
            user.push_str("\n\n");
        }
    }

    let files = list_files_sorted(candidate_dir, "");
    user.push_str("## Genome files\n");
    for f in files.iter().take(120) {
        if !f.starts_with("core/") {
            user.push_str("- ");
            user.push_str(f);
            user.push('\n');
        }
    }
    user.push('\n');

    if let Ok(laws) = fs::read_to_string(candidate_dir.join("game/laws.json")) {
        let laws_trim: String = laws.chars().take(4000).collect();
        user.push_str("## Current game/laws.json\n```json\n");
        user.push_str(&laws_trim);
        user.push_str("\n```\n\n");
    }

    let recent_lives: Vec<String> = {
        let store = state.store.lock().unwrap();
        store
            .all_lives()
            .iter()
            .filter(|l| l.fate == Fate::Born)
            .rev()
            .take(8)
            .map(|l| format!("- {} ({}): {} — {}", l.id, l.by, l.title, l.note))
            .collect()
    };
    if !recent_lives.is_empty() {
        user.push_str("## Recent lineage\n");
        for line in recent_lives.into_iter().rev() {
            user.push_str(&line);
            user.push('\n');
        }
        user.push('\n');
    }

    if let Some(note) = variant_note {
        user.push_str("## Litter note\n");
        user.push_str(note);
        user.push_str("\n\n");
    }

    user.push_str("## Wish\n");
    user.push_str(wish_text);
    user.push('\n');

    (system, user)
}

fn list_files_sorted(root: &Path, subpath: &str) -> Vec<String> {
    let mut out = Vec::new();
    let base = if subpath.is_empty() {
        root.to_path_buf()
    } else {
        match resolve_under_root_no_symlinks(root, subpath) {
            Ok(p) => p,
            Err(_) => return out,
        }
    };
    walk_rel(root, &base, &mut out);
    out.sort();
    out
}

fn walk_rel(root: &Path, dir: &Path, out: &mut Vec<String>) {
    let Ok(rd) = fs::read_dir(dir) else {
        return;
    };
    for entry in rd.flatten() {
        let path = entry.path();
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.file_type().is_symlink() {
            continue;
        }
        if meta.is_dir() {
            walk_rel(root, &path, out);
        } else if meta.is_file()
            && let Ok(rel) = path.strip_prefix(root)
        {
            out.push(rel.to_string_lossy().replace('\\', "/"));
        }
    }
}

fn exec_list(root: &Path, path: &str) -> String {
    let norm = match normalize_genome_path(path, true) {
        Ok(p) => p,
        Err(e) => return format!("<list error> {e}"),
    };
    let files = list_files_sorted(root, &norm);
    if files.is_empty() {
        format!("<list path=\"{norm}\"> (empty)")
    } else {
        format!("<list path=\"{norm}\">\n{}", files.join("\n"))
    }
}

fn exec_read(root: &Path, path: &str, lines: Option<(usize, usize)>) -> String {
    let norm = match normalize_genome_path(path, false) {
        Ok(p) => p,
        Err(e) => return format!("<read error> {e}"),
    };
    let full = match resolve_under_root_no_symlinks(root, &norm) {
        Ok(p) => p,
        Err(e) => return format!("<read error> {e}"),
    };
    let bytes = match fs::read(&full) {
        Ok(b) => b,
        Err(e) => return format!("<read error path=\"{norm}\"> {e}"),
    };
    let text = String::from_utf8_lossy(&bytes);
    let all_lines: Vec<&str> = text.lines().collect();
    let total = all_lines.len();

    if let Some((start, end)) = lines {
        let s = start.saturating_sub(1).min(total);
        let e = end.min(total);
        let slice = &all_lines[s..e];
        let mut out = String::new();
        for (idx, line) in slice.iter().enumerate() {
            if out.len() + line.len() > MAX_READ_BYTES {
                out.push_str("\n... (truncated at size limit; request a smaller line range)");
                break;
            }
            out.push_str(&format!("{}: {line}\n", s + idx + 1));
        }
        format!("<read path=\"{norm}\" lines=\"{start}-{e}\" total_lines=\"{total}\">\n{out}")
    } else if text.len() > MAX_READ_BYTES {
        let mut out = String::new();
        let mut shown = 0usize;
        for (idx, line) in all_lines.iter().enumerate() {
            if out.len() + line.len() > MAX_READ_BYTES {
                break;
            }
            out.push_str(&format!("{}: {line}\n", idx + 1));
            shown = idx + 1;
        }
        format!(
            "<read path=\"{norm}\" lines=\"1-{shown}\" total_lines=\"{total}\" truncated=\"true\">\n{out}Use <read path=\"{norm}\" lines=\"{}-...\"/> for more.",
            shown + 1
        )
    } else {
        format!("<read path=\"{norm}\" total_lines=\"{total}\">\n{text}")
    }
}

fn exec_find(root: &Path, needle: &str, path: &str) -> String {
    let norm = match normalize_genome_path(path, true) {
        Ok(p) => p,
        Err(e) => return format!("<find error> {e}"),
    };
    let files = list_files_sorted(root, &norm);
    let mut hits = Vec::new();
    for rel in files {
        if hits.len() >= MAX_FIND_HITS {
            break;
        }
        let Ok(full) = resolve_under_root_no_symlinks(root, &rel) else {
            continue;
        };
        let Ok(bytes) = fs::read(&full) else {
            continue;
        };
        let Ok(text) = std::str::from_utf8(&bytes) else {
            continue;
        };
        for (idx, line) in text.lines().enumerate() {
            if line.contains(needle) {
                let snippet: String = line.trim().chars().take(160).collect();
                hits.push(format!("{rel}:{}: {snippet}", idx + 1));
                if hits.len() >= MAX_FIND_HITS {
                    break;
                }
            }
        }
    }
    if hits.is_empty() {
        format!("<find text=\"{needle}\" path=\"{norm}\"> no matches")
    } else {
        format!(
            "<find text=\"{needle}\" path=\"{norm}\">\n{}",
            hits.join("\n")
        )
    }
}

fn exec_write(root: &Path, path: &str, content: &str) -> String {
    let norm = match normalize_genome_path(path, false) {
        Ok(p) => p,
        Err(e) => return format!("<write error> {e}"),
    };
    let full = match resolve_under_root_no_symlinks(root, &norm) {
        Ok(p) => p,
        Err(e) => return format!("<write error> {e}"),
    };
    match atomic_write(&full, content.as_bytes()) {
        Ok(()) => format!("<write path=\"{norm}\"> ok ({} bytes)", content.len()),
        Err(e) => format!("<write error path=\"{norm}\"> {e}"),
    }
}

fn exec_change(root: &Path, path: &str, old: &str, new: &str) -> String {
    let norm = match normalize_genome_path(path, false) {
        Ok(p) => p,
        Err(e) => return format!("<change error> {e}"),
    };
    let full = match resolve_under_root_no_symlinks(root, &norm) {
        Ok(p) => p,
        Err(e) => return format!("<change error> {e}"),
    };
    let existing = match fs::read_to_string(&full) {
        Ok(s) => s,
        Err(e) => return format!("<change error path=\"{norm}\"> {e}"),
    };
    if old.is_empty() {
        return format!("<change error path=\"{norm}\"> <old> block must not be empty.");
    }
    let count = existing.matches(old).count();
    if count == 0 {
        return format!(
            "<change error path=\"{norm}\"> <old> text was not found. Read the file to check exact lines."
        );
    }
    if count > 1 {
        return format!(
            "<change error path=\"{norm}\"> <old> text matched {count} times; include more surrounding lines so it matches once."
        );
    }
    let updated = existing.replacen(old, new, 1);
    match atomic_write(&full, updated.as_bytes()) {
        Ok(()) => format!("<change path=\"{norm}\"> ok"),
        Err(e) => format!("<change error path=\"{norm}\"> {e}"),
    }
}

fn exec_remove(root: &Path, path: &str) -> String {
    let norm = match normalize_genome_path(path, false) {
        Ok(p) => p,
        Err(e) => return format!("<remove error> {e}"),
    };
    let full = match resolve_under_root_no_symlinks(root, &norm) {
        Ok(p) => p,
        Err(e) => return format!("<remove error> {e}"),
    };
    match fs::remove_file(&full) {
        Ok(()) => format!("<remove path=\"{norm}\"> ok"),
        Err(e) => format!("<remove error path=\"{norm}\"> {e}"),
    }
}

fn decode_data_url_portrait(data_url: &str) -> Option<(Vec<u8>, &'static str)> {
    let (ext, b64) = if let Some(rest) = data_url.strip_prefix("data:image/webp;base64,") {
        ("webp", rest)
    } else {
        let rest = data_url.strip_prefix("data:image/png;base64,")?;
        ("png", rest)
    };
    if b64.len() > 2 * 1024 * 1024 {
        return None;
    }
    let bytes = base64::engine::general_purpose::STANDARD.decode(b64).ok()?;
    Some((bytes, ext))
}
