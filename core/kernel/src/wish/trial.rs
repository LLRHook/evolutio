use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use serde::Deserialize;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::security::random_hex;
use crate::store::now_epoch_ms;
use crate::{AppState, RunMode};

#[derive(Debug, Clone, Deserialize)]
pub struct ProbeReport {
    #[serde(rename = "trialId")]
    pub trial_id: String,
    pub candidate: String,
    pub kind: String,
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default, rename = "visibilityState")]
    pub visibility_state: Option<String>,
    #[serde(default)]
    pub ok: bool,
    #[serde(default)]
    pub visible: Option<bool>,
    #[serde(default)]
    pub errors: Vec<String>,
    #[serde(default)]
    pub frames: u32,
    #[serde(default)]
    pub portrait: Option<String>,
}

#[derive(Debug, Clone)]
pub enum TrialFailure {
    /// Normal candidate failure that can go back to the mind for repair (up to 4 times).
    Retryable(String),
    /// Fatal condition (window closed, no frame connected, stuck page, stopped): do NOT retry mind.
    Fatal(String),
}

impl TrialFailure {
    pub fn message(&self) -> &str {
        match self {
            TrialFailure::Retryable(s) | TrialFailure::Fatal(s) => s,
        }
    }
}

pub async fn deliver_probe_report(state: &Arc<AppState>, report: ProbeReport) {
    let is_interim = report.status.as_deref() == Some("hidden");
    let mut coord = state.wish_coord.lock().await;
    if is_interim {
        if let Some(tx) = coord.probe_waiters.get(&report.trial_id) {
            let _ = tx.send(report);
        }
    } else if let Some(tx) = coord.probe_waiters.remove(&report.trial_id) {
        let _ = tx.send(report);
    }
}

pub async fn run_trial(
    state: &Arc<AppState>,
    wish_id: &str,
    candidate_id: &str,
    check_frame: bool,
    cancel: CancellationToken,
) -> Result<ProbeReport, TrialFailure> {
    // Litter candidates grow concurrently, while browser trials take turns cleanly.
    let _trial_guard = tokio::select! {
        _ = cancel.cancelled() => return Err(TrialFailure::Fatal("Stopped.".to_string())),
        g = state.trial_mutex.lock() => g,
    };

    if !state.is_frame_connected() {
        return Err(TrialFailure::Fatal(
            "No game window is connected to try this change.".to_string(),
        ));
    }

    let game_rep = run_single_probe(state, wish_id, candidate_id, "game", cancel.clone()).await?;
    if !game_rep.ok {
        let msg = format_probe_failure("Game", &game_rep);
        return Err(TrialFailure::Retryable(msg));
    }

    if check_frame {
        let frame_rep = run_single_probe(state, wish_id, candidate_id, "frame", cancel).await?;
        if !frame_rep.ok {
            let msg = format_probe_failure("Frame", &frame_rep);
            return Err(TrialFailure::Retryable(msg));
        }
    }

    Ok(game_rep)
}

fn format_probe_failure(label: &str, rep: &ProbeReport) -> String {
    if !rep.errors.is_empty() {
        format!("{label} errors: {}", rep.errors.join("; "))
    } else if rep.visible == Some(false) {
        format!("{label} rendered nothing visible on screen.")
    } else {
        format!("{label} drew {} frames without passing trial.", rep.frames)
    }
}

async fn run_single_probe(
    state: &Arc<AppState>,
    wish_id: &str,
    candidate_id: &str,
    kind: &str,
    cancel: CancellationToken,
) -> Result<ProbeReport, TrialFailure> {
    let trial_id = format!("trial-{}", random_hex(6));
    let (tx, mut rx) = mpsc::unbounded_channel();
    {
        let mut coord = state.wish_coord.lock().await;
        coord.probe_waiters.insert(trial_id.clone(), tx);
    }

    let heartbeat_before = state.frame_health.lock().unwrap().last_alive_ms;
    let sse_started = state.sse_clients.load(Ordering::Relaxed) > 0;
    let url = format!("/at/{candidate_id}/{kind}/?trialId={trial_id}");

    if wish_id != "hand" {
        state.emit(
            "status",
            serde_json::json!({
                "wish": wish_id,
                "phase": "trying"
            }),
        );
        state.emit(
            "say",
            serde_json::json!({
                "wish": wish_id,
                "candidate": candidate_id,
                "text": if kind == "frame" {
                    "Trying out the updated interface"
                } else {
                    "Trying out the new version"
                },
                "auto": true
            }),
        );
    }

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

    let mut is_hidden = false;
    let mut visible_deadline = Instant::now() + state.trial_timeout;

    let res = loop {
        // Check every 300ms so we catch window closes promptly without polling aggressively.
        let step_wait = Duration::from_millis(300);

        tokio::select! {
            _ = cancel.cancelled() => {
                break Err(TrialFailure::Fatal("Stopped.".to_string()));
            }
            msg = rx.recv() => {
                match msg {
                    None => break Err(TrialFailure::Fatal("The game window disconnected before the new version could be tested.".to_string())),
                    Some(rep) if rep.status.as_deref() == Some("hidden") => {
                        if !is_hidden {
                            is_hidden = true;
                            state.set_trial_waiting_hidden(true);
                            state.emit(
                                "say",
                                serde_json::json!({
                                    "wish": wish_id,
                                    "candidate": candidate_id,
                                    "text": "Waiting for the window to become visible before trying this change."
                                }),
                            );
                            state.emit(
                                "status",
                                serde_json::json!({
                                    "wish": wish_id,
                                    "phase": "waiting-visible"
                                }),
                            );
                        }
                    }
                    Some(rep) => {
                        state.set_trial_waiting_hidden(false);
                        break Ok(rep);
                    }
                }
            }
            _ = tokio::time::sleep(step_wait) => {
                // If an SSE-connected browser tab closed cleanly mid-trial, fail immediately
                // instead of burning mind retries.
                let sse_now = state.sse_clients.load(Ordering::Relaxed);
                let last_alive = state.frame_health.lock().unwrap().last_alive_ms;
                let now = now_epoch_ms();
                if sse_started && sse_now == 0 && now.saturating_sub(last_alive) > 2_500 {
                    break Err(TrialFailure::Fatal(
                        "The game window closed before the change could be tried.".to_string(),
                    ));
                }

                if is_hidden {
                    // While hidden, wait patiently without counting a failure.
                    visible_deadline = Instant::now() + state.trial_timeout;
                    continue;
                }

                if Instant::now() >= visible_deadline {
                    // Did heartbeats stop while this trial was running? If so, the candidate froze the page (B3).
                    let page_stuck = heartbeat_before > 0
                        && last_alive == heartbeat_before
                        && now.saturating_sub(heartbeat_before) >= 2_500;
                    if page_stuck {
                        tracing::warn!("Trial {trial_id} froze the game page; recovering window.");
                        let recreated = state
                            .window_control
                            .recreate_play_url(state.play_auth_url());
                        if !recreated && state.mode == RunMode::Serve {
                            eprintln!(
                                "Evolutio: the trial froze the browser tab. Close or reload the tab to return to the previous version."
                            );
                        }
                        break Err(TrialFailure::Fatal(
                            "The candidate froze the game window, so Evolutio stopped trying it and reloaded the previous version."
                                .to_string(),
                        ));
                    }
                    break Err(TrialFailure::Retryable(
                        "The new version took too long to appear during testing.".to_string(),
                    ));
                }
            }
        }
    };

    state.set_trial_waiting_hidden(false);
    {
        let mut coord = state.wish_coord.lock().await;
        coord.probe_waiters.remove(&trial_id);
    }
    res
}
