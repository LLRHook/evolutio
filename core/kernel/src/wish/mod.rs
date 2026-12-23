mod actions;
mod birth;
mod grow;
pub mod trial;

use std::sync::Arc;
use std::time::Duration;

use serde::Serialize;
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinSet;
use tokio_util::sync::CancellationToken;

use crate::AppState;
use crate::security::random_hex;

pub use self::birth::arm_frame_watchdog;
use self::birth::{birth_candidate, record_stillborn};
use self::grow::{CandidateOutcome, grow_candidate};
pub use self::trial::{ProbeReport, TrialFailure, deliver_probe_report, run_trial};

const MAX_TRIAL_RETRIES: usize = 4;

#[derive(Debug, Clone, Serialize)]
pub struct LitterCandidateView {
    pub id: String,
    pub title: String,
    pub note: String,
    pub url: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct ActiveWishInfo {
    pub id: String,
    pub text: String,
    pub litter: u8,
    pub phase: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ask: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub candidates: Vec<LitterCandidateView>,
}

#[derive(Debug, Clone)]
pub struct QueuedWish {
    pub id: String,
    pub text: String,
    pub litter: u8,
    pub continue_last: bool,
}

pub enum WishCommand {
    StartNext,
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
        ask: None,
        candidates: Vec::new(),
    });
    coord.cancel = Some(CancellationToken::new());
    Some(next)
}

pub async fn enqueue_wish(state: &Arc<AppState>, text: String, litter: u8) -> String {
    enqueue_wish_with_options(state, text, litter, false).await
}

pub async fn enqueue_wish_with_options(
    state: &Arc<AppState>,
    text: String,
    litter: u8,
    continue_last: bool,
) -> String {
    let id = format!("wish-{}", random_hex(6));
    let litter = if litter >= 3 { 3 } else { 1 };
    {
        let mut coord = state.wish_coord.lock().await;
        coord.queue.push_back(QueuedWish {
            id: id.clone(),
            text,
            litter,
            continue_last,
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
    if let Some(a) = coord.active.as_mut() {
        a.ask = None;
        a.phase = "thinking".to_string();
    }
    if let Some((_, tx)) = coord.ask_waiter.take() {
        let _ = tx.send(text);
    }
    Ok(())
}

/// Validates that `choice` is one of the waiting litter's actual candidates before accepting it.
pub async fn choose_litter(
    state: &Arc<AppState>,
    wish_id: &str,
    choice: String,
) -> Result<(), String> {
    let mut coord = state.wish_coord.lock().await;
    let valid_waiter = coord
        .choose_waiter
        .as_ref()
        .is_some_and(|(id, valid_ids, _)| {
            (id == wish_id || wish_id.is_empty()) && valid_ids.iter().any(|v| v == &choice)
        });
    if !valid_waiter {
        let has_litter = coord
            .choose_waiter
            .as_ref()
            .is_some_and(|(id, _, _)| id == wish_id || wish_id.is_empty());
        if has_litter {
            return Err("Unknown litter choice.".to_string());
        }
        return Err("No litter waiting for a choice.".to_string());
    }
    if let Some((_, _, tx)) = coord.choose_waiter.take() {
        let _ = tx.send(choice);
    }
    Ok(())
}

pub async fn notify_save_completed(state: &Arc<AppState>) {
    let mut coord = state.wish_coord.lock().await;
    if let Some(tx) = coord.save_waiter.take() {
        let _ = tx.send(());
    }
}

/// Asks the running game to save and waits briefly for `PUT /api/save`.
pub async fn request_save_before_transition(state: &Arc<AppState>) {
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

    if count == 1 {
        let resume_attempt = if wish.continue_last {
            let mut coord = state.wish_coord.lock().await;
            let matches = coord.last_failed_attempt.as_ref().is_some_and(|a| {
                a.parent_life == parent_id && a.wish_text.trim() == wish.text.trim()
            });
            if matches {
                coord.last_failed_attempt.take()
            } else {
                None
            }
        } else {
            None
        };

        let candidate_id = format!("cand-{}-1", random_hex(5));
        match grow_candidate(
            state.clone(),
            wish.clone(),
            candidate_id.clone(),
            parent_id.clone(),
            parent_tree.clone(),
            mind_cfg.clone(),
            api_key.clone(),
            limits.rounds_per_wish,
            None,
            resume_attempt,
            cancel.clone(),
        )
        .await
        {
            Ok(outcome) => {
                let mut coord = state.wish_coord.lock().await;
                coord.last_failed_attempt = None;
                drop(coord);
                survivors.push(outcome);
            }
            Err(fail) => {
                last_error = fail.message.clone();
                if let Some(attempt) = fail.resumable {
                    let mut coord = state.wish_coord.lock().await;
                    coord.last_failed_attempt = Some(*attempt);
                }
                if !cancel.is_cancelled() {
                    record_stillborn(
                        &state,
                        &wish,
                        &candidate_id,
                        &parent_id,
                        &mind_cfg.name,
                        &fail.message,
                    );
                }
                let store = state.store.lock().unwrap();
                store.remove_candidate(&candidate_id);
            }
        }
    } else {
        // Grow all litter members concurrently; their browser trials take turns via `trial_mutex`.
        let mut set = JoinSet::new();
        for idx in 0..count {
            let state_c = state.clone();
            let wish_c = wish.clone();
            let cand_id = format!("cand-{}-{}", random_hex(5), idx + 1);
            let parent_id_c = parent_id.clone();
            let parent_tree_c = parent_tree.clone();
            let mind_c = mind_cfg.clone();
            let key_c = api_key.clone();
            let cancel_c = cancel.clone();
            let variant_note = format!(
                "You are growing variant {} of {count} for a litter. Give this variant its own distinct character.",
                idx + 1
            );
            set.spawn(async move {
                let res = grow_candidate(
                    state_c,
                    wish_c,
                    cand_id.clone(),
                    parent_id_c,
                    parent_tree_c,
                    mind_c,
                    key_c,
                    limits.rounds_per_wish,
                    Some(variant_note),
                    None,
                    cancel_c,
                )
                .await;
                (idx, cand_id, res)
            });
        }

        let mut indexed_survivors: Vec<(usize, CandidateOutcome)> = Vec::new();
        while let Some(joined) = set.join_next().await {
            if let Ok((idx, cand_id, res)) = joined {
                match res {
                    Ok(outcome) => indexed_survivors.push((idx, outcome)),
                    Err(fail) => {
                        last_error = fail.message.clone();
                        if !cancel.is_cancelled() {
                            record_stillborn(
                                &state,
                                &wish,
                                &cand_id,
                                &parent_id,
                                &mind_cfg.name,
                                &fail.message,
                            );
                        }
                        let store = state.store.lock().unwrap();
                        store.remove_candidate(&cand_id);
                    }
                }
            }
        }
        indexed_survivors.sort_by_key(|(idx, _)| *idx);
        survivors = indexed_survivors.into_iter().map(|(_, o)| o).collect();
    }

    if cancel.is_cancelled() {
        for s in &survivors {
            let store = state.store.lock().unwrap();
            store.remove_candidate(&s.candidate_id);
        }
        state.emit(
            "failed",
            serde_json::json!({ "wish": wish.id, "reason": "Stopped." }),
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

    let candidate_views: Vec<LitterCandidateView> = survivors
        .iter()
        .map(|s| LitterCandidateView {
            id: s.candidate_id.clone(),
            title: s.title.clone(),
            note: s.summary.clone(),
            url: format!("/at/{}/game/", s.candidate_id),
        })
        .collect();
    let valid_ids: Vec<String> = candidate_views.iter().map(|c| c.id.clone()).collect();

    let (choose_tx, choose_rx) = oneshot::channel();
    {
        let mut coord = state.wish_coord.lock().await;
        if let Some(a) = coord.active.as_mut() {
            a.phase = "choosing".to_string();
            a.candidates = candidate_views.clone();
        }
        coord.choose_waiter = Some((wish.id.clone(), valid_ids, choose_tx));
    }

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

    let Some(winner_pos) = survivors.iter().position(|s| s.candidate_id == chosen_id) else {
        for s in &survivors {
            let store = state.store.lock().unwrap();
            store.remove_candidate(&s.candidate_id);
        }
        state.emit(
            "failed",
            serde_json::json!({ "wish": wish.id, "reason": "Unknown litter choice." }),
        );
        clear_active_wish(&state).await;
        return;
    };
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

async fn clear_active_wish(state: &Arc<AppState>) {
    let mut coord = state.wish_coord.lock().await;
    coord.active = None;
    coord.cancel = None;
    coord.ask_waiter = None;
    coord.choose_waiter = None;
}
