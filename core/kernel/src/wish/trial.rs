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
    #[serde(default, rename = "firstPictureMs")]
    pub first_picture_ms: Option<u64>,
    #[serde(default, rename = "elapsedMs")]
    pub elapsed_ms: Option<u64>,
    #[serde(default, rename = "noPictureTimeout")]
    pub no_picture_timeout: bool,
    #[serde(default)]
    pub portrait: Option<String>,
}

#[derive(Debug, Clone)]
pub enum TrialFailure {
    /// Normal candidate failure that can go back to the mind for repair (up to 4 times).
    Retryable(String),
    /// The machine/browser was too slow for even the current known-good game to draw in time.
    /// Must NOT count as one of the candidate's 4 tries.
    EnvironmentSlow(String),
    /// Fatal condition (no page came back, stuck page, stopped): do NOT retry mind.
    Fatal(String),
}

impl TrialFailure {
    pub fn message(&self) -> &str {
        match self {
            TrialFailure::Retryable(s)
            | TrialFailure::EnvironmentSlow(s)
            | TrialFailure::Fatal(s) => s,
        }
    }
}

pub async fn deliver_probe_report(state: &Arc<AppState>, report: ProbeReport) {
    let is_interim = matches!(report.status.as_deref(), Some("hidden") | Some("progress"));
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

    let current_life_id = {
        let store = state.store.lock().unwrap();
        store.current_life_id().to_string()
    };

    let game_rep =
        match run_single_probe(state, wish_id, candidate_id, "game", cancel.clone(), false).await {
            Ok(rep) => rep,
            Err(TrialFailure::Retryable(timeout_msg)) if candidate_id != current_life_id => {
                return verify_against_baseline(
                    state,
                    wish_id,
                    &current_life_id,
                    "game",
                    timeout_msg,
                    cancel,
                )
                .await;
            }
            Err(other) => return Err(other),
        };

    if !game_rep.ok {
        let msg = format_probe_failure("Game", &game_rep);
        if is_pure_no_picture_failure(&game_rep) && candidate_id != current_life_id {
            return verify_against_baseline(state, wish_id, &current_life_id, "game", msg, cancel)
                .await;
        }
        return Err(TrialFailure::Retryable(msg));
    }

    if check_frame {
        let frame_rep =
            match run_single_probe(state, wish_id, candidate_id, "frame", cancel.clone(), false)
                .await
            {
                Ok(rep) => rep,
                Err(TrialFailure::Retryable(timeout_msg)) if candidate_id != current_life_id => {
                    return verify_against_baseline(
                        state,
                        wish_id,
                        &current_life_id,
                        "frame",
                        timeout_msg,
                        cancel,
                    )
                    .await;
                }
                Err(other) => return Err(other),
            };
        if !frame_rep.ok {
            let msg = format_probe_failure("Frame", &frame_rep);
            return Err(TrialFailure::Retryable(msg));
        }
    }

    Ok(game_rep)
}

fn is_pure_no_picture_failure(rep: &ProbeReport) -> bool {
    if rep.no_picture_timeout {
        return true;
    }
    if rep.visible == Some(false) && rep.errors.is_empty() {
        return true;
    }
    !rep.errors.is_empty()
        && rep.errors.iter().all(|e| {
            let low = e.to_ascii_lowercase();
            low.contains("never drew") || low.contains("drew nothing visible")
        })
}

async fn verify_against_baseline(
    state: &Arc<AppState>,
    wish_id: &str,
    current_life_id: &str,
    kind: &str,
    candidate_msg: String,
    cancel: CancellationToken,
) -> Result<ProbeReport, TrialFailure> {
    match run_single_probe(state, wish_id, current_life_id, kind, cancel, true).await {
        Ok(base_rep) if base_rep.ok => {
            let timing = match base_rep.first_picture_ms {
                Some(ms) => format!(
                    " (for comparison, the current game drew its first picture in {:.1} s)",
                    ms as f64 / 1000.0
                ),
                None => " (for comparison, the current game drew cleanly)".to_string(),
            };
            Err(TrialFailure::Retryable(format!("{candidate_msg}{timing}")))
        }
        Ok(base_rep) if is_pure_no_picture_failure(&base_rep) => {
            let waited = base_rep
                .elapsed_ms
                .map(|ms| format!("{:.1} s", ms as f64 / 1000.0))
                .unwrap_or_else(|| format!("{} s", state.trial_timeout.as_secs()));
            Err(TrialFailure::EnvironmentSlow(format!(
                "Your computer was too busy to finish testing the new version (even the current game could not draw within {waited})."
            )))
        }
        Err(TrialFailure::Retryable(_)) | Err(TrialFailure::EnvironmentSlow(_)) => {
            Err(TrialFailure::EnvironmentSlow(format!(
                "Your computer was too busy to finish testing the new version (even the current game did not respond within {} s).",
                state.trial_timeout.as_secs()
            )))
        }
        Err(TrialFailure::Fatal(msg)) => Err(TrialFailure::Fatal(msg)),
        Ok(_) => Err(TrialFailure::Retryable(candidate_msg)),
    }
}

fn format_probe_failure(label: &str, rep: &ProbeReport) -> String {
    if !rep.errors.is_empty() {
        format!("{label} errors: {}", rep.errors.join("; "))
    } else if rep.visible == Some(false) {
        if let Some(ms) = rep.elapsed_ms {
            format!(
                "{label} rendered nothing visible on screen after {:.1} s ({} frames).",
                ms as f64 / 1000.0,
                rep.frames
            )
        } else {
            format!("{label} rendered nothing visible on screen.")
        }
    } else {
        format!("{label} drew {} frames without passing trial.", rep.frames)
    }
}

/// How long a finished version waits for a game page to be tried in. The player may be in Keeper,
/// or may have closed the browser tab for a while.
const PAGE_PATIENCE: Duration = Duration::from_secs(30 * 60);

/// Whether a game page is there now. In a hidden tab the heartbeats are rare but the event stream
/// stays open; with neither, the page is gone.
fn page_is_here(state: &AppState) -> bool {
    let last_alive = state.frame_health.lock().unwrap().last_alive_ms;
    state.sse_clients.load(Ordering::Relaxed) > 0
        || now_epoch_ms().saturating_sub(last_alive) <= 2_500
}

/// Waits until a game page can try something. A page that comes back is ready once it has sent a
/// heartbeat: by then it listens for trials.
async fn wait_for_page(state: &AppState, cancel: &CancellationToken) -> Result<(), TrialFailure> {
    if page_is_here(state) {
        return Ok(());
    }
    let beat = |s: &AppState| s.frame_health.lock().unwrap().last_alive_ms;
    let before = beat(state);
    let deadline = Instant::now() + PAGE_PATIENCE;
    while Instant::now() < deadline {
        tokio::select! {
            _ = cancel.cancelled() => return Err(TrialFailure::Fatal("Stopped.".to_string())),
            _ = tokio::time::sleep(Duration::from_millis(200)) => {}
        }
        if beat(state) != before && page_is_here(state) {
            return Ok(());
        }
    }
    Err(TrialFailure::Fatal(
        "The new version was ready, but no game window came back to try it in.".to_string(),
    ))
}

/// Opens the game again and waits until it answers, so that the reason given next is seen.
async fn reopen_page(state: &AppState, patience: Duration, cancel: &CancellationToken) {
    let before = state.frame_health.lock().unwrap().last_alive_ms;
    let _ = state
        .window_control
        .recreate_play_url(state.play_auth_url());
    let deadline = Instant::now() + patience;
    while Instant::now() < deadline && !cancel.is_cancelled() {
        tokio::time::sleep(Duration::from_millis(200)).await;
        if state.frame_health.lock().unwrap().last_alive_ms != before && page_is_here(state) {
            return;
        }
    }
}

/// How often one version may lose its game page for no known reason. In the window that is a crash
/// (or a rare reload); in a browser it may also be the player closing the tab.
const LOST_PAGES_WINDOW: u32 = 2;
const LOST_PAGES_SERVE: u32 = 3;

/// Tries one version in the game page. If the page goes away meanwhile (the player opened Keeper),
/// waits for it and tries again from the start: a finished wish must not be lost for that. A version
/// that makes the page crash is given up instead of being tried for ever.
async fn run_single_probe(
    state: &Arc<AppState>,
    wish_id: &str,
    candidate_id: &str,
    kind: &str,
    cancel: CancellationToken,
    quiet: bool,
) -> Result<ProbeReport, TrialFailure> {
    let mut lost = 0;
    loop {
        wait_for_page(state, &cancel).await?;
        let tried = probe_once(state, wish_id, candidate_id, kind, cancel.clone(), quiet).await?;
        if let Some(report) = tried {
            return Ok(report);
        }
        if state.keeper_shown.load(Ordering::Relaxed) {
            continue;
        }
        lost += 1;
        let (limit, patience) = match state.mode {
            RunMode::Window => (LOST_PAGES_WINDOW, Duration::from_secs(30)),
            RunMode::Serve => (LOST_PAGES_SERVE, PAGE_PATIENCE),
        };
        if lost >= limit {
            tracing::warn!("The game page went away {lost} times during a trial; giving up.");
            reopen_page(state, patience, &cancel).await;
            return Err(TrialFailure::Fatal(
                "The game closed each time the new version was tried, so Evolutio stopped trying it."
                    .to_string(),
            ));
        }
    }
}

/// `None` when the page went away before it could answer.
async fn probe_once(
    state: &Arc<AppState>,
    wish_id: &str,
    candidate_id: &str,
    kind: &str,
    cancel: CancellationToken,
    quiet: bool,
) -> Result<Option<ProbeReport>, TrialFailure> {
    let trial_id = format!("trial-{}", random_hex(6));
    let (tx, mut rx) = mpsc::unbounded_channel();
    {
        let mut coord = state.wish_coord.lock().await;
        coord.probe_waiters.insert(trial_id.clone(), tx);
    }

    let heartbeat_before = state.frame_health.lock().unwrap().last_alive_ms;
    let url = format!("/at/{candidate_id}/{kind}/?trialId={trial_id}");

    if wish_id != "hand" && !quiet {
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
    let mut last_probe_activity = Instant::now();
    let started_at = Instant::now();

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
                        last_probe_activity = Instant::now();
                        if !is_hidden {
                            is_hidden = true;
                            state.set_trial_waiting_hidden(true);
                            if !quiet {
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
                    }
                    Some(rep) if rep.status.as_deref() == Some("progress") => {
                        last_probe_activity = Instant::now();
                        if is_hidden {
                            is_hidden = false;
                            state.set_trial_waiting_hidden(false);
                        }
                    }
                    Some(rep) => {
                        state.set_trial_waiting_hidden(false);
                        break Ok(Some(rep));
                    }
                }
            }
            _ = tokio::time::sleep(step_wait) => {
                if !page_is_here(state) {
                    break Ok(None);
                }
                let last_alive = state.frame_health.lock().unwrap().last_alive_ms;
                let now = now_epoch_ms();
                if is_hidden {
                    // While hidden, wait patiently without counting a failure.
                    visible_deadline = Instant::now() + state.trial_timeout;
                    continue;
                }

                // Detect a genuinely frozen page promptly (either heartbeats stopped for >= 6 s
                // with no probe progress, or heartbeats stayed frozen through a short test timeout).
                let hit_deadline = Instant::now() >= visible_deadline;
                let silent_too_long = last_probe_activity.elapsed() >= Duration::from_secs(6)
                    && started_at.elapsed() >= Duration::from_secs(6);
                let page_stuck = heartbeat_before > 0
                    && last_alive == heartbeat_before
                    && now.saturating_sub(heartbeat_before) >= 2_500
                    && (hit_deadline || (silent_too_long && now.saturating_sub(heartbeat_before) >= 6_000));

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

                if hit_deadline {
                    break Err(TrialFailure::Retryable(format!(
                        "The new version did not report back after waiting {:.1} s during testing.",
                        started_at.elapsed().as_secs_f64()
                    )));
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
