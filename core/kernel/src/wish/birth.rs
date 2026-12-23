use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use base64::Engine;
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;

use crate::AppState;
use crate::FailedAttempt;
use crate::core_rebuild::{activate_rebuilt_core_for_tree, core_tree_hash};
use crate::security::random_hex;
use crate::store::{
    Fate, HeldBirth, HeldCandidate, Life, PendingWatchdog, changed_prefixes, now_epoch_ms,
    now_iso8601, plain_disk_error, touches_frame_or_bridge,
};

use super::actions::decode_data_url_portrait;
use super::grow::CandidateOutcome;
use super::trial::run_trial;
use super::{
    ActiveWishInfo, BirthDecision, QueuedWish, SaveReply, WishCommand, clear_active_wish,
    request_save_with_timeout,
};

/// Arms the 8-second frame-alive watchdog (persisted on disk so restarts preserve it).
pub fn arm_frame_watchdog(state: Arc<AppState>, new_life_id: String, previous_life_id: String) {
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
    let shutdown = state.shutdown.clone();
    tokio::spawn(async move {
        tokio::select! {
            _ = shutdown.cancelled() => {}
            _ = token.cancelled() => {}
            _ = tokio::time::sleep(timeout) => {
                // Finding 14: Clear `pending_watchdog.json` ONLY AFTER rollback succeeds (or if
                // `current` already moved away) so a failed rollback retries on the next start.
                let rolled_back = {
                    let mut store = state.store.lock().unwrap();
                    if store.current_life_id() == new_life_id {
                        match store.set_current_life(&previous_life_id, true) {
                            Ok(()) => {
                                store.clear_pending_watchdog();
                                true
                            }
                            Err(e) => {
                                tracing::warn!(
                                    "Frame watchdog rollback failed (keeping pending_watchdog for next start): {e}"
                                );
                                false
                            }
                        }
                    } else {
                        store.clear_pending_watchdog();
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
                    state.bump_frame_generation();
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
                    // In native window mode, reload the window directly even if the broken frame is dead.
                    state.window_control.recreate_play_url(state.play_auth_url());
                }
            }
        }
    });
}

fn to_held_candidate(c: &CandidateOutcome) -> HeldCandidate {
    let (portrait_b64, portrait_ext) = match c.portrait {
        Some((ref bytes, ext)) => (
            Some(base64::engine::general_purpose::STANDARD.encode(bytes)),
            Some(ext.to_string()),
        ),
        None => (None, None),
    };
    HeldCandidate {
        candidate_id: c.candidate_id.clone(),
        title: c.title.clone(),
        summary: c.summary.clone(),
        tree: c.tree.clone(),
        portrait_b64,
        portrait_ext,
        touches_frame: c.touches_frame,
        built_core_id: c.built_core_id.clone(),
    }
}

fn from_held_candidate(c: HeldCandidate) -> CandidateOutcome {
    let portrait = match (c.portrait_b64, c.portrait_ext.as_deref()) {
        (Some(b64), Some("webp")) => base64::engine::general_purpose::STANDARD
            .decode(b64)
            .ok()
            .map(|b| (b, "webp")),
        (Some(b64), Some("png")) => base64::engine::general_purpose::STANDARD
            .decode(b64)
            .ok()
            .map(|b| (b, "png")),
        _ => None,
    };
    CandidateOutcome {
        candidate_id: c.candidate_id,
        title: c.title,
        summary: c.summary,
        tree: c.tree,
        portrait,
        touches_frame: c.touches_frame,
        built_core_id: c.built_core_id,
    }
}

/// Restores a persisted `held_birth.json` on startup so `/api/status` reports `phase: "save-held"`
/// and `POST /api/birth` (`retry` or `proceed`) can resolve it across a restart.
pub async fn resume_held_birth_on_boot(state: Arc<AppState>, held: HeldBirth) {
    let cancel = CancellationToken::new();
    {
        let mut coord = state.wish_coord.lock().await;
        coord.active = Some(ActiveWishInfo {
            id: held.wish_id.clone(),
            text: held.wish_text.clone(),
            litter: held.litter,
            phase: "save-held".to_string(),
            reason: Some(held.reason.clone()),
            ask: None,
            candidates: Vec::new(),
        });
        coord.cancel = Some(cancel.clone());
    }

    let shutdown = state.shutdown.clone();
    tokio::spawn(async move {
        let wish = QueuedWish {
            id: held.wish_id.clone(),
            text: held.wish_text.clone(),
            litter: held.litter,
            continue_last: false,
        };
        let winner = from_held_candidate(held.winner);
        let siblings: Vec<CandidateOutcome> =
            held.siblings.into_iter().map(from_held_candidate).collect();
        let saved_bytes = wait_while_birth_held(
            &state,
            &wish,
            &winner,
            &siblings,
            &held.parent_id,
            &held.mind_name,
            held.litter_tag.clone(),
            held.reason,
            cancel.clone(),
            shutdown,
        )
        .await;
        match saved_bytes {
            Some(opt_bytes) => {
                commit_birth_now(
                    &state,
                    &wish,
                    winner,
                    siblings,
                    &held.parent_id,
                    &held.mind_name,
                    held.litter_tag,
                    opt_bytes,
                )
                .await;
                clear_active_wish(&state).await;
                let _ = state.wish_tx.send(WishCommand::StartNext);
            }
            None => {
                if !state.shutdown.is_cancelled() {
                    state.store.lock().unwrap().clear_held_birth();
                    state.emit(
                        "failed",
                        serde_json::json!({ "wish": wish.id, "reason": "Stopped." }),
                    );
                    clear_active_wish(&state).await;
                    let _ = state.wish_tx.send(WishCommand::StartNext);
                }
            }
        }
    });
}

#[allow(clippy::too_many_arguments)]
async fn wait_while_birth_held(
    state: &Arc<AppState>,
    wish: &QueuedWish,
    winner: &CandidateOutcome,
    siblings: &[CandidateOutcome],
    parent_id: &str,
    mind_name: &str,
    litter_tag: Option<String>,
    mut reason: String,
    cancel: CancellationToken,
    shutdown: CancellationToken,
) -> Option<Option<Vec<u8>>> {
    loop {
        let held_record = HeldBirth {
            wish_id: wish.id.clone(),
            wish_text: wish.text.clone(),
            litter: wish.litter,
            parent_id: parent_id.to_string(),
            mind_name: mind_name.to_string(),
            litter_tag: litter_tag.clone(),
            reason: reason.clone(),
            winner: to_held_candidate(winner),
            siblings: siblings.iter().map(to_held_candidate).collect(),
        };
        {
            let store = state.store.lock().unwrap();
            let _ = store.save_held_birth(&held_record);
        }

        let (dec_tx, dec_rx) = oneshot::channel();
        {
            let mut coord = state.wish_coord.lock().await;
            if let Some(a) = coord.active.as_mut() {
                a.phase = "save-held".to_string();
                a.reason = Some(reason.clone());
            }
            coord.birth_decision_waiter = Some(dec_tx);
        }
        state.emit(
            "status",
            serde_json::json!({
                "wish": wish.id,
                "phase": "save-held",
                "reason": reason
            }),
        );
        state.emit(
            "say",
            serde_json::json!({
                "wish": wish.id,
                "text": reason
            }),
        );

        let decision = tokio::select! {
            _ = shutdown.cancelled() => return None,
            _ = cancel.cancelled() => return None,
            res = dec_rx => match res {
                Ok(d) => d,
                Err(_) => return None,
            },
        };

        match decision {
            BirthDecision::Proceed => {
                {
                    let mut coord = state.wish_coord.lock().await;
                    if let Some(a) = coord.active.as_mut() {
                        a.reason = None;
                    }
                }
                return Some(None);
            }
            BirthDecision::Retry => {
                {
                    let mut coord = state.wish_coord.lock().await;
                    if let Some(a) = coord.active.as_mut() {
                        a.phase = "saving".to_string();
                        a.reason = None;
                    }
                }
                match request_save_with_timeout(
                    state,
                    Some(&wish.id),
                    state.birth_save_timeout,
                    &cancel,
                )
                .await
                {
                    None => return None,
                    Some(SaveReply::Saved(bytes)) => return Some(Some(bytes)),
                    Some(SaveReply::NothingToSave) => return Some(None),
                    Some(SaveReply::Failed(next_reason)) => {
                        reason = next_reason;
                    }
                }
            }
        }
    }
}

pub(super) async fn birth_candidate(
    state: &Arc<AppState>,
    wish: &QueuedWish,
    winner: CandidateOutcome,
    siblings: Vec<CandidateOutcome>,
    parent_id: &str,
    mind_name: &str,
    litter_tag: Option<String>,
) {
    let cancel = {
        let coord = state.wish_coord.lock().await;
        coord.cancel.clone().unwrap_or_default()
    };

    let saved_bytes =
        match request_save_with_timeout(state, Some(&wish.id), state.birth_save_timeout, &cancel)
            .await
        {
            None => {
                state.emit(
                    "failed",
                    serde_json::json!({ "wish": wish.id, "reason": "Stopped." }),
                );
                return;
            }
            Some(SaveReply::Saved(bytes)) => Some(bytes),
            Some(SaveReply::NothingToSave) => None,
            Some(SaveReply::Failed(reason)) => {
                match wait_while_birth_held(
                    state,
                    wish,
                    &winner,
                    &siblings,
                    parent_id,
                    mind_name,
                    litter_tag.clone(),
                    reason,
                    cancel.clone(),
                    state.shutdown.clone(),
                )
                .await
                {
                    Some(opt_bytes) => opt_bytes,
                    None => {
                        if !state.shutdown.is_cancelled() {
                            let store = state.store.lock().unwrap();
                            store.clear_held_birth();
                            store.remove_candidate(&winner.candidate_id);
                            for s in &siblings {
                                store.remove_candidate(&s.candidate_id);
                            }
                            drop(store);
                            state.emit(
                                "failed",
                                serde_json::json!({ "wish": wish.id, "reason": "Stopped." }),
                            );
                        }
                        return;
                    }
                }
            }
        };

    commit_birth_now(
        state,
        wish,
        winner,
        siblings,
        parent_id,
        mind_name,
        litter_tag,
        saved_bytes,
    )
    .await;
}

#[allow(clippy::too_many_arguments)]
async fn commit_birth_now(
    state: &Arc<AppState>,
    wish: &QueuedWish,
    winner: CandidateOutcome,
    siblings: Vec<CandidateOutcome>,
    parent_id: &str,
    mind_name: &str,
    litter_tag: Option<String>,
    saved_bytes: Option<Vec<u8>>,
) {
    let new_life_id = format!("life-{}", random_hex(6));
    let mut sibling_ids = Vec::new();
    let winner_for_recovery = to_held_candidate(&winner);
    let siblings_for_recovery: Vec<HeldCandidate> =
        siblings.iter().map(to_held_candidate).collect();
    let winner_tree_backup = winner.tree.clone();

    let commit_err: Option<String> = {
        let mut store = state.store.lock().unwrap();
        if let Some(ref bytes) = saved_bytes {
            let _ = store.record_birth_moment(parent_id, bytes);
        } else if let Ok(Some(existing)) = store.load_world_state(parent_id) {
            let _ = store.record_birth_moment(parent_id, &existing);
        }

        let (parent_core_modified, parent_custom_core, parent_tree_for_diff) = store
            .get_life(parent_id)
            .map(|l| (l.core_modified, l.custom_core_id.clone(), l.tree.clone()))
            .unwrap_or_default();

        for sib in &siblings {
            let sib_id = format!("life-{}", random_hex(6));
            let sib_core_mod = (parent_core_modified
                || sib.built_core_id.is_some()
                || changed_prefixes(&parent_tree_for_diff, &sib.tree)
                    .iter()
                    .any(|p| p.starts_with("core/")))
                && crate::core_rebuild::tree_differs_from_builtin_core(&sib.tree);
            let sib_custom_core = sib
                .built_core_id
                .clone()
                .or_else(|| parent_custom_core.clone());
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
                core_modified: sib_core_mod,
                custom_core_id: sib_custom_core,
            };
            if store.append_life(sib_life).is_ok() {
                if let Some((ref bytes, ext)) = sib.portrait {
                    let _ = store.save_portrait(&sib_id, bytes, ext);
                }
                sibling_ids.push(sib_id);
            }
            store.remove_candidate(&sib.candidate_id);
        }

        let winner_core_mod = (parent_core_modified
            || winner.built_core_id.is_some()
            || changed_prefixes(&parent_tree_for_diff, &winner.tree)
                .iter()
                .any(|p| p.starts_with("core/")))
            && crate::core_rebuild::tree_differs_from_builtin_core(&winner.tree);
        let winner_custom_core = winner
            .built_core_id
            .clone()
            .or_else(|| parent_custom_core.clone());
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
            litter: litter_tag.clone(),
            core_modified: winner_core_mod,
            custom_core_id: winner_custom_core,
        };
        if let Err(e) = store.append_life(born_life) {
            tracing::error!("Failed recording life: {e}");
            let plain = plain_disk_error(&e);
            let _ = store.save_held_birth(&HeldBirth {
                wish_id: wish.id.clone(),
                wish_text: wish.text.clone(),
                litter: wish.litter,
                parent_id: parent_id.to_string(),
                mind_name: mind_name.to_string(),
                litter_tag: litter_tag.clone(),
                reason: plain.clone(),
                winner: winner_for_recovery,
                siblings: siblings_for_recovery,
            });
            Some(plain)
        } else {
            if let Some((ref bytes, ext)) = winner.portrait {
                let _ = store.save_portrait(&new_life_id, bytes, ext);
            }
            if winner.touches_frame {
                // Persist unproven version before moving `current` so restart cannot strand a broken frame (B5b).
                let _ = store.save_pending_watchdog(&PendingWatchdog {
                    new_life: new_life_id.clone(),
                    previous_life: parent_id.to_string(),
                });
            }
            if let Err(e) = store.set_current_life(&new_life_id, true) {
                tracing::error!("Failed activating life: {e}");
                if winner.touches_frame {
                    store.clear_pending_watchdog();
                }
                let plain = plain_disk_error(&e);
                let _ = store.save_held_birth(&HeldBirth {
                    wish_id: wish.id.clone(),
                    wish_text: wish.text.clone(),
                    litter: wish.litter,
                    parent_id: parent_id.to_string(),
                    mind_name: mind_name.to_string(),
                    litter_tag,
                    reason: plain.clone(),
                    winner: winner_for_recovery,
                    siblings: siblings_for_recovery,
                });
                Some(plain)
            } else {
                // Finding 15: Clear held_birth ONLY AFTER recording and activation both succeeded!
                store.clear_held_birth();
                if let Some(ref core_id) = winner.built_core_id {
                    let core_hash = core_tree_hash(&winner.tree);
                    if let Err(e) =
                        activate_rebuilt_core_for_tree(store.root(), core_id, Some(&core_hash))
                    {
                        tracing::error!("Failed activating rebuilt core {core_id}: {e}");
                    }
                }
                store.remove_candidate(&winner.candidate_id);
                None
            }
        }
    };

    if let Some(reason) = commit_err {
        {
            let mut coord = state.wish_coord.lock().await;
            coord.last_failed_attempt = Some(FailedAttempt {
                wish_text: wish.text.clone(),
                parent_life: parent_id.to_string(),
                tree: winner_tree_backup,
                messages: Vec::new(),
                failure_reason: reason.clone(),
            });
        }
        state.emit(
            "failed",
            serde_json::json!({"wish": wish.id, "reason": reason}),
        );
        return;
    }

    let restart_core = winner.built_core_id.is_some();
    if winner.touches_frame && !restart_core {
        state.bump_frame_generation();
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
            "restartCore": restart_core,
            "siblings": sibling_ids
        }),
    );

    if restart_core {
        state.relaunch_requested.store(true, Ordering::SeqCst);
        let shutdown = state.shutdown.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(250)).await;
            shutdown.cancel();
        });
    }
}

pub(super) fn record_stillborn(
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
        core_modified: false,
        custom_core_id: None,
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

impl AppState {
    /// Handles a debounced hand edit in `<data>/genome/`.
    /// If `current` moves while the hand trial runs (e.g. a wish is born concurrently),
    /// rebases the hand edit onto the new `current` life and re-trials so neither change is lost (B7).
    pub async fn handle_hand_edit(self: &Arc<Self>) {
        let mut rebase_attempts = 0usize;
        let mut forced_tree: Option<BTreeMap<String, String>> = None;

        loop {
            let (parent_id, parent_tree, edited_tree, candidate_id) = {
                let store = self.store.lock().unwrap();
                let cur = store.current_life().clone();
                let target_tree = match forced_tree.take() {
                    Some(t) => t,
                    None => {
                        // A file that cannot be read now (an editor may hold it) is not a change.
                        match store.snapshot_hand_edits() {
                            Ok((new_tree, unread)) if unread.is_empty() => new_tree,
                            _ => return,
                        }
                    }
                };
                if target_tree.is_empty() || target_tree == cur.tree {
                    return;
                }
                let cand_id = format!("hand-{}", random_hex(5));
                let cand_dir = match store.candidate_dir(&cand_id) {
                    Ok(d) => d,
                    Err(_) => return,
                };
                if store
                    .materialize_tree_to_dir(&target_tree, &cand_dir)
                    .is_err()
                {
                    return;
                }
                (cur.id, cur.tree, target_tree, cand_id)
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
                    // Check if `current` moved during the trial (B7 race with a concurrent wish birth).
                    let moved_tree = {
                        let store = self.store.lock().unwrap();
                        if store.current_life_id() != parent_id {
                            Some(store.current_life().tree.clone())
                        } else {
                            None
                        }
                    };
                    if let Some(new_cur_tree) = moved_tree
                        && rebase_attempts < 2
                    {
                        rebase_attempts += 1;
                        let mut merged = new_cur_tree;
                        for path in changed_prefixes(&parent_tree, &edited_tree) {
                            if let Some(sha) = edited_tree.get(&path) {
                                merged.insert(path, sha.clone());
                            } else {
                                merged.remove(&path);
                            }
                        }
                        forced_tree = Some(merged);
                        continue;
                    }

                    // Finding 9: Hand edits follow the exact same world-safety save contract as wishes:
                    // never switch to a new version if the running game could not save.
                    let portrait = rep.portrait.as_deref().and_then(decode_data_url_portrait);
                    let hand_wish_id = format!("hand-{}", random_hex(5));
                    let hand_cancel = CancellationToken::new();
                    let hand_wish = QueuedWish {
                        id: hand_wish_id.clone(),
                        text: String::new(),
                        litter: 1,
                        continue_last: false,
                    };
                    let hand_candidate = CandidateOutcome {
                        candidate_id: candidate_id.clone(),
                        title: "Hand edit".to_string(),
                        summary: "Edited directly in the genome folder.".to_string(),
                        tree: edited_tree.clone(),
                        portrait: portrait.clone(),
                        touches_frame: check_frame,
                        built_core_id: None,
                    };

                    let save_outcome = request_save_with_timeout(
                        self,
                        Some(&hand_wish_id),
                        self.birth_save_timeout,
                        &hand_cancel,
                    )
                    .await;

                    let saved_bytes = match save_outcome {
                        None => return,
                        Some(SaveReply::Saved(bytes)) => Some(bytes),
                        Some(SaveReply::NothingToSave) => None,
                        Some(SaveReply::Failed(reason)) => {
                            let claimed_active = {
                                let mut coord = self.wish_coord.lock().await;
                                if coord.active.is_none() {
                                    coord.active = Some(ActiveWishInfo {
                                        id: hand_wish_id.clone(),
                                        text: "Hand edit".to_string(),
                                        litter: 1,
                                        phase: "save-held".to_string(),
                                        reason: Some(reason.clone()),
                                        ask: None,
                                        candidates: Vec::new(),
                                    });
                                    coord.cancel = Some(hand_cancel.clone());
                                    true
                                } else {
                                    false
                                }
                            };
                            if !claimed_active {
                                self.emit(
                                    "hand",
                                    serde_json::json!({
                                        "ok": false,
                                        "reason": reason
                                    }),
                                );
                                return;
                            }
                            let held_res = wait_while_birth_held(
                                self,
                                &hand_wish,
                                &hand_candidate,
                                &[],
                                &parent_id,
                                "hand",
                                None,
                                reason,
                                hand_cancel.clone(),
                                self.shutdown.clone(),
                            )
                            .await;
                            match held_res {
                                Some(opt_bytes) => {
                                    clear_active_wish(self).await;
                                    let _ = self.wish_tx.send(WishCommand::StartNext);
                                    opt_bytes
                                }
                                None => {
                                    if !self.shutdown.is_cancelled() {
                                        self.store.lock().unwrap().clear_held_birth();
                                        clear_active_wish(self).await;
                                        let _ = self.wish_tx.send(WishCommand::StartNext);
                                        self.emit(
                                            "hand",
                                            serde_json::json!({
                                                "ok": false,
                                                "reason": "Stopped."
                                            }),
                                        );
                                    }
                                    return;
                                }
                            }
                        }
                    };

                    let life_id = format!("life-{}", random_hex(6));
                    let materialize_merged = rebase_attempts > 0;
                    let ok = {
                        let mut store = self.store.lock().unwrap();
                        let cur_parent = store.current_life_id().to_string();
                        if let Some(ref bytes) = saved_bytes {
                            let _ = store.record_birth_moment(&cur_parent, bytes);
                        } else if let Ok(Some(existing)) = store.load_world_state(&cur_parent) {
                            let _ = store.record_birth_moment(&cur_parent, &existing);
                        }
                        let (parent_core_mod, parent_custom_core, cur_tree) = {
                            let cur = store.current_life();
                            (
                                cur.core_modified,
                                cur.custom_core_id.clone(),
                                cur.tree.clone(),
                            )
                        };
                        let hand_core_changed = changed_prefixes(&cur_tree, &edited_tree)
                            .iter()
                            .any(|p| p.starts_with("core/"));
                        let hand_core_mod = (parent_core_mod || hand_core_changed)
                            && crate::core_rebuild::tree_differs_from_builtin_core(&edited_tree);
                        let life = Life {
                            id: life_id.clone(),
                            parent: Some(cur_parent.clone()),
                            wish: String::new(),
                            title: "Hand edit".to_string(),
                            note: "Edited directly in the genome folder.".to_string(),
                            by: "hand".to_string(),
                            at: now_iso8601(),
                            tree: edited_tree,
                            fate: Fate::Born,
                            litter: None,
                            core_modified: hand_core_mod,
                            custom_core_id: parent_custom_core,
                        };
                        let appended = store.append_life(life).is_ok();
                        if appended {
                            if let Some((ref bytes, ext)) = portrait {
                                let _ = store.save_portrait(&life_id, bytes, ext);
                            }
                            if check_frame {
                                let _ = store.save_pending_watchdog(&PendingWatchdog {
                                    new_life: life_id.clone(),
                                    previous_life: cur_parent,
                                });
                            }
                            let switched =
                                store.set_current_life(&life_id, materialize_merged).is_ok();
                            if switched {
                                store.clear_held_birth();
                            }
                            switched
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
                    return;
                }
                Err(err) => {
                    // Leave the person's files untouched; keep current life running and report why.
                    self.emit(
                        "hand",
                        serde_json::json!({
                            "ok": false,
                            "reason": err.message()
                        }),
                    );
                    return;
                }
            }
        }
    }
}
