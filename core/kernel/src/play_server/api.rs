use std::convert::Infallible;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use axum::Json;
use axum::body::Body;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use futures_util::Stream;
use serde::Deserialize;
use tokio::sync::mpsc;
use tokio_stream::wrappers::ReceiverStream;
use tokio_util::sync::CancellationToken;

use crate::AppState;
use crate::core_rebuild::{clear_fallback_notice, peek_fallback_notice, sync_core_for_life};
use crate::minds::{ChatMessage, MessageRole, MindRequest, stream_mind_with_limits};
use crate::store::{HeldWish, SaveLoadError, SaveWhich, is_disk_full_error, plain_disk_error};
use crate::wish::{
    ProbeReport, answer_wish, choose_litter, deliver_birth_decision, deliver_probe_report,
    deliver_save_answer, enqueue_wish_with_options, notify_save_put_result,
    request_save_before_transition, stop_wish,
};

pub async fn api_status(State(state): State<Arc<AppState>>) -> Json<serde_json::Value> {
    let (life, fresh, limits, mind, data_dir) = {
        let store = state.store.lock().unwrap();
        let life = store.current_life_id().to_string();
        let fresh = store.all_lives().len() == 1 && !store.has_any_world_save();
        let limits = store.load_limits().unwrap_or_default();
        let minds = store.load_minds().unwrap_or_default();
        let active_mind = minds.active.as_deref().and_then(|id| {
            minds
                .minds
                .iter()
                .find(|m| m.id == id)
                .map(|m| serde_json::json!({"name": m.name}))
        });
        (life, fresh, limits, active_mind, store.root().to_path_buf())
    };
    let wish = {
        let coord = state.wish_coord.lock().await;
        coord.active.clone()
    };
    let save_error = state.last_save_error();
    let core_fallback_notice = peek_fallback_notice(&data_dir);
    Json(serde_json::json!({
        "version": env!("CARGO_PKG_VERSION"),
        "life": life,
        "fresh": fresh,
        "frameGeneration": state.frame_generation(),
        "saveEpoch": state.save_epoch(),
        "mind": mind,
        "wish": wish,
        "saveError": save_error,
        "coreFallbackNotice": core_fallback_notice,
        "limits": limits,
        "mode": state.mode,
    }))
}

#[derive(Deserialize)]
pub struct WishBody {
    text: String,
    #[serde(default = "default_litter")]
    litter: u8,
    #[serde(default, rename = "continueLast")]
    continue_last: bool,
}

fn default_litter() -> u8 {
    1
}

pub async fn api_wish(State(state): State<Arc<AppState>>, Json(body): Json<WishBody>) -> Response {
    let text = body.text.trim().to_string();
    if text.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({"error": "Wish text must not be empty."})),
        )
            .into_response();
    }

    // B13: Unified hourly mind-call limit enforced for everyone regardless of caller.
    let limit = {
        let store = state.store.lock().unwrap();
        store.load_limits().unwrap_or_default().mind_calls_per_hour
    };
    let has_budget = {
        let mut rl = state.rate_limits.lock().unwrap();
        rl.has_mind_call_budget(limit)
    };
    if !has_budget {
        return (
            StatusCode::TOO_MANY_REQUESTS,
            Json(serde_json::json!({
                "error": format!("Reached the hourly limit of {limit} mind calls. You can change this limit in Keeper -> Limits.")
            })),
        )
            .into_response();
    }

    let id = enqueue_wish_with_options(&state, text, body.litter, body.continue_last).await;
    Json(serde_json::json!({"wish": id})).into_response()
}

#[derive(Deserialize)]
pub struct WishIdBody {
    #[serde(default)]
    wish: String,
}

pub async fn api_wish_stop(
    State(state): State<Arc<AppState>>,
    Json(body): Json<WishIdBody>,
) -> Json<serde_json::Value> {
    let stopped = stop_wish(&state, &body.wish).await;
    Json(serde_json::json!({"stopped": stopped}))
}

#[derive(Deserialize)]
pub struct WishAnswerBody {
    #[serde(default)]
    wish: String,
    text: String,
}

pub async fn api_wish_answer(
    State(state): State<Arc<AppState>>,
    Json(body): Json<WishAnswerBody>,
) -> Response {
    match answer_wish(&state, &body.wish, body.text).await {
        Ok(()) => Json(serde_json::json!({"ok": true})).into_response(),
        Err(e) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({"error": e})),
        )
            .into_response(),
    }
}

#[derive(Deserialize)]
pub struct ChooseBody {
    #[serde(default)]
    wish: String,
    life: String,
}

pub async fn api_choose(
    State(state): State<Arc<AppState>>,
    Json(body): Json<ChooseBody>,
) -> Response {
    match choose_litter(&state, &body.wish, body.life).await {
        Ok(()) => Json(serde_json::json!({"ok": true})).into_response(),
        Err(e) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({"error": e})),
        )
            .into_response(),
    }
}

pub async fn api_lives(State(state): State<Arc<AppState>>) -> Json<serde_json::Value> {
    let summaries = {
        let store = state.store.lock().unwrap();
        store.list_summaries()
    };
    Json(serde_json::json!(summaries))
}

#[derive(Deserialize)]
pub struct RulesQuery {
    #[serde(default)]
    at: Option<String>,
}

pub async fn api_rules(
    State(state): State<Arc<AppState>>,
    Query(q): Query<RulesQuery>,
) -> Response {
    let res = {
        let store = state.store.lock().unwrap();
        store.list_rule_files(q.at.as_deref())
    };
    match res {
        Ok(files) => Json(serde_json::json!({ "rules": files })).into_response(),
        Err(e) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": e })),
        )
            .into_response(),
    }
}

#[derive(Deserialize)]
pub struct ReturnBody {
    life: String,
}

pub async fn api_return(
    State(state): State<Arc<AppState>>,
    Json(body): Json<ReturnBody>,
) -> Response {
    request_save_before_transition(&state).await;
    let res = {
        let mut store = state.store.lock().unwrap();
        store.clear_pending_watchdog();
        store.set_current_life(&body.life, true).map(|()| {
            let life = store.current_life().clone();
            let root = store.root().to_path_buf();
            sync_core_for_life(&root, &life).unwrap_or(false)
        })
    };
    match res {
        Ok(restart_core) => {
            {
                let mut coord = state.wish_coord.lock().await;
                coord.last_failed_attempt = None;
            }
            state.bump_frame_generation();
            state.emit(
                "returned",
                serde_json::json!({
                    "life": body.life,
                    "reloadFrame": true,
                    "restartCore": restart_core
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
            Json(serde_json::json!({"ok": true, "life": body.life, "restartCore": restart_core}))
                .into_response()
        }
        Err(e) => (StatusCode::NOT_FOUND, Json(serde_json::json!({"error": e}))).into_response(),
    }
}

pub async fn api_portrait(
    State(state): State<Arc<AppState>>,
    Path(life): Path<String>,
) -> Response {
    let res = {
        let store = state.store.lock().unwrap();
        store.load_portrait(&life)
    };
    match res {
        Ok(Some((bytes, mime))) => (
            [
                (header::CONTENT_TYPE, HeaderValue::from_static(mime)),
                (header::CACHE_CONTROL, HeaderValue::from_static("no-store")),
            ],
            bytes,
        )
            .into_response(),
        Ok(None) => (StatusCode::NOT_FOUND, "No portrait.").into_response(),
        Err(_) => (StatusCode::BAD_REQUEST, "Invalid life id.").into_response(),
    }
}

/// Uploads a live portrait (WebP or PNG, up to 512 KiB) for the current life only.
/// Refuses trial/litter candidates even when the page suppresses `Referer`.
pub async fn api_portrait_put(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(q): Query<SaveQuery>,
    body: axum::body::Bytes,
) -> Response {
    if let Some(referer) = headers.get(header::REFERER).and_then(|v| v.to_str().ok()) {
        if referer.contains("/at/") {
            return (
                StatusCode::FORBIDDEN,
                "Trial candidates cannot overwrite live portraits.",
            )
                .into_response();
        }
        let expected_origin = state.play_guard.expected_origin();
        let allowed_referer = referer.starts_with(&format!("{expected_origin}/game/"))
            || referer.starts_with(&format!("{expected_origin}/frame/"));
        if !allowed_referer {
            return (
                StatusCode::FORBIDDEN,
                "Portraits may only be uploaded from the live game.",
            )
                .into_response();
        }
    } else if headers.contains_key("sec-fetch-mode") || headers.contains_key("sec-fetch-dest") {
        // Browser requests that strip Referer (e.g. referrerPolicy: "no-referrer") are refused
        // so a trial candidate cannot bypass the /at/ check by suppressing Referer.
        return (
            StatusCode::FORBIDDEN,
            "Portraits may only be uploaded from the live game.",
        )
            .into_response();
    }

    if state.is_candidate_active().await {
        return (
            StatusCode::FORBIDDEN,
            "Portraits cannot be updated while a candidate is being tried or chosen.",
        )
            .into_response();
    }

    let Some(life_id) = q.life.filter(|s| !s.is_empty()) else {
        return (
            StatusCode::BAD_REQUEST,
            "Portrait requests must specify ?life=<id>.",
        )
            .into_response();
    };

    if body.is_empty() || body.len() > 512 * 1024 {
        return (
            StatusCode::PAYLOAD_TOO_LARGE,
            "Portrait must be non-empty and under 512 KiB.",
        )
            .into_response();
    }

    let ext = if body.len() >= 12 && &body[0..4] == b"RIFF" && &body[8..12] == b"WEBP" {
        "webp"
    } else if body.len() >= 8 && &body[0..8] == b"\x89PNG\r\n\x1a\n" {
        "png"
    } else {
        return (
            StatusCode::BAD_REQUEST,
            "Portrait must be a valid WebP or PNG image.",
        )
            .into_response();
    };

    let res = {
        let store = state.store.lock().unwrap();
        if !store.has_life(&life_id) {
            return (StatusCode::BAD_REQUEST, "Unknown life id.").into_response();
        }
        if store.current_life_id() != life_id {
            return (
                StatusCode::FORBIDDEN,
                "Only the currently living version's portrait can be updated.",
            )
                .into_response();
        }
        store.save_portrait(&life_id, &body, ext)
    };

    match res {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => {
            let status = if is_disk_full_error(&e) {
                StatusCode::INSUFFICIENT_STORAGE
            } else {
                StatusCode::INTERNAL_SERVER_ERROR
            };
            (status, plain_disk_error(&e)).into_response()
        }
    }
}

#[derive(Deserialize)]
pub struct SaveQuery {
    #[serde(default)]
    life: Option<String>,
    #[serde(default)]
    which: Option<String>,
    #[serde(default)]
    request: Option<String>,
    #[serde(default)]
    epoch: Option<u64>,
}

/// B14 + "A world is never lost":
/// - `200 OK` with bytes when a save exists and reads cleanly;
/// - `204 No Content` ONLY when no save exists;
/// - `500 Internal Server Error` with a plain message when a save exists on disk but cannot be read.
pub async fn api_save_get(
    State(state): State<Arc<AppState>>,
    Query(q): Query<SaveQuery>,
) -> Response {
    let which = match q.which.as_deref() {
        None | Some("") | Some("latest") => SaveWhich::Latest,
        Some("previous") => SaveWhich::Previous,
        Some(_) => {
            return (
                StatusCode::BAD_REQUEST,
                "Save selector must be \"latest\" or \"previous\".",
            )
                .into_response();
        }
    };
    let epoch = state.save_epoch();
    let res = {
        let store = state.store.lock().unwrap();
        let target = match q.life {
            Some(ref id) if !store.has_life(id) => {
                return (StatusCode::BAD_REQUEST, "Unknown life id.").into_response();
            }
            Some(id) => id,
            None => store.current_life_id().to_string(),
        };
        store.load_world_state_which(&target, which)
    };
    let epoch_header = (
        header::HeaderName::from_static("x-evolutio-save-epoch"),
        HeaderValue::from_str(&epoch.to_string()).unwrap_or_else(|_| HeaderValue::from_static("1")),
    );
    match res {
        Ok(Some(bytes)) => {
            state.note_save_epoch_loaded(epoch);
            (
                [
                    (
                        header::CONTENT_TYPE,
                        HeaderValue::from_static("application/octet-stream"),
                    ),
                    (header::CACHE_CONTROL, HeaderValue::from_static("no-store")),
                    epoch_header,
                ],
                bytes,
            )
                .into_response()
        }
        Ok(None) => {
            state.note_save_epoch_loaded(epoch);
            ([epoch_header], StatusCode::NO_CONTENT).into_response()
        }
        Err(SaveLoadError::InvalidLife) => {
            (StatusCode::BAD_REQUEST, "Unknown life id.").into_response()
        }
        Err(SaveLoadError::Io(e)) => {
            tracing::warn!("Failed reading saved world from disk: {e}");
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                "Could not read the saved world from disk.",
            )
                .into_response()
        }
    }
}

/// B6 + S5 + Finding 8 + "A world is never lost":
/// Every save names its life (`?life=<id>`), saves from candidates are refused,
/// stale saves from an outgoing page after a restored moment (epoch mismatch) are refused
/// with `409 Conflict` so a restored world is never overwritten,
/// disk errors return a plain player-facing sentence with zero paths and update `/api/status`
/// `saveError`, and birth save requests receive the real success or failure result.
pub async fn api_save_put(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(q): Query<SaveQuery>,
    body: axum::body::Bytes,
) -> Response {
    // Refuse saves sent from trial candidate iframes (/at/<candidate>/...).
    if let Some(referer) = headers.get(header::REFERER).and_then(|v| v.to_str().ok())
        && referer.contains("/at/")
    {
        return (
            StatusCode::FORBIDDEN,
            "Trial candidates cannot overwrite live saves.",
        )
            .into_response();
    }

    let Some(life_id) = q.life.filter(|s| !s.is_empty()) else {
        return (
            StatusCode::BAD_REQUEST,
            "Save requests must specify ?life=<id>.",
        )
            .into_response();
    };

    // Finding 8: Refuse stale saves from an outgoing page after a moment restore or switch.
    let current_epoch = state.save_epoch();
    let loaded_epoch = state.save_epoch_loaded.load(Ordering::SeqCst);
    let is_stale_epoch = match q.epoch {
        Some(e) => e != current_epoch,
        None => current_epoch > 1 && loaded_epoch < current_epoch,
    };
    if is_stale_epoch {
        return (
            StatusCode::CONFLICT,
            "Ignored stale save from an outgoing world.",
        )
            .into_response();
    }

    if body.len() > 64 * 1024 * 1024 {
        let msg = "Your world save is larger than the 64 MiB limit.".to_string();
        state.set_save_error(Some(msg.clone()));
        if q.request.is_some() {
            notify_save_put_result(&state, q.request.as_deref(), Err(msg.clone())).await;
        }
        return (StatusCode::PAYLOAD_TOO_LARGE, msg).into_response();
    }

    let (res, is_current) = {
        let store = state.store.lock().unwrap();
        if !store.has_life(&life_id) {
            return (StatusCode::BAD_REQUEST, "Unknown life id.").into_response();
        }
        let is_cur = store.current_life_id() == life_id;
        (store.save_world_state(&life_id, &body), is_cur)
    };

    match res {
        Ok(()) => {
            state.set_save_error(None);
            if is_current {
                notify_save_put_result(&state, q.request.as_deref(), Ok(body.to_vec())).await;
            }
            StatusCode::NO_CONTENT.into_response()
        }
        Err(e) => {
            tracing::warn!("PUT /api/save failed: {e}");
            let plain = plain_disk_error(&e);
            state.set_save_error(Some(plain.clone()));
            if is_current {
                notify_save_put_result(&state, q.request.as_deref(), Err(plain.clone())).await;
            }
            let status = if is_disk_full_error(&e) {
                StatusCode::INSUFFICIENT_STORAGE
            } else {
                StatusCode::INTERNAL_SERVER_ERROR
            };
            (status, plain).into_response()
        }
    }
}

#[derive(Deserialize)]
pub struct SaveAnswerBody {
    #[serde(default, alias = "id")]
    request: String,
    #[serde(alias = "status")]
    result: String,
    #[serde(default)]
    reason: Option<String>,
}

/// Companion to `PUT /api/save` for answering a birth save request with `"nothing"` or `"failed"`.
/// Also accepts `"saved"` (after `PUT /api/save`) and aliases `id`/`status` for bridge compatibility.
pub async fn api_save_answer(
    State(state): State<Arc<AppState>>,
    Json(body): Json<SaveAnswerBody>,
) -> Response {
    if body.result.trim() == "saved" {
        return Json(serde_json::json!({"ok": true})).into_response();
    }
    match deliver_save_answer(&state, &body.request, &body.result, body.reason).await {
        Ok(()) => Json(serde_json::json!({"ok": true})).into_response(),
        Err(e) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({"error": e})),
        )
            .into_response(),
    }
}

#[derive(Deserialize)]
pub struct BirthActionBody {
    action: String,
}

/// Resolves a held birth (`phase: "save-held"`) with `{"action": "retry" | "proceed"}`.
pub async fn api_birth(
    State(state): State<Arc<AppState>>,
    Json(body): Json<BirthActionBody>,
) -> Response {
    match deliver_birth_decision(&state, &body.action).await {
        Ok(()) => Json(serde_json::json!({"ok": true})).into_response(),
        Err(e) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({"error": e})),
        )
            .into_response(),
    }
}

pub async fn api_held_wish_get(State(state): State<Arc<AppState>>) -> Response {
    let held = {
        let store = state.store.lock().unwrap();
        store.load_held_wish()
    };
    match held {
        Some(hw) => (
            [(header::CACHE_CONTROL, HeaderValue::from_static("no-store"))],
            Json(hw),
        )
            .into_response(),
        None => StatusCode::NO_CONTENT.into_response(),
    }
}

#[derive(Deserialize)]
pub struct HeldWishBody {
    text: String,
    #[serde(default = "default_litter")]
    litter: u8,
}

pub async fn api_held_wish_put(
    State(state): State<Arc<AppState>>,
    Json(body): Json<HeldWishBody>,
) -> Response {
    let text = body.text.trim().to_string();
    if text.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({"error": "Held wish text must not be empty."})),
        )
            .into_response();
    }
    let hw = HeldWish {
        text,
        litter: if body.litter >= 3 { 3 } else { 1 },
    };
    let res = {
        let store = state.store.lock().unwrap();
        store.save_held_wish(&hw)
    };
    match res {
        Ok(()) => Json(hw).into_response(),
        Err(e) => {
            let status = if is_disk_full_error(&e) {
                StatusCode::INSUFFICIENT_STORAGE
            } else {
                StatusCode::INTERNAL_SERVER_ERROR
            };
            (
                status,
                Json(serde_json::json!({"error": plain_disk_error(&e)})),
            )
                .into_response()
        }
    }
}

pub async fn api_held_wish_delete(State(state): State<Arc<AppState>>) -> Response {
    let store = state.store.lock().unwrap();
    store.clear_held_wish();
    StatusCode::NO_CONTENT.into_response()
}

#[derive(Deserialize)]
pub struct AskBody {
    #[serde(default)]
    system: String,
    prompt: String,
}

pub async fn api_ask(State(state): State<Arc<AppState>>, Json(body): Json<AskBody>) -> Response {
    let limits = {
        let store = state.store.lock().unwrap();
        store.load_limits().unwrap_or_default()
    };

    if body.prompt.chars().count() + body.system.chars().count() > limits.ask_max_chars {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({
                "error": format!("Prompt exceeds the {} character limit. You can change this in Keeper -> Limits.", limits.ask_max_chars)
            })),
        )
            .into_response();
    }

    let rl_res = {
        let mut rl = state.rate_limits.lock().unwrap();
        rl.try_consume_ask(limits.ask_per_hour, limits.mind_calls_per_hour)
    };
    if let Err(which) = rl_res {
        let msg = if which == "ask" {
            format!(
                "Reached the hourly limit of {} in-game questions. You can change this in Keeper -> Limits.",
                limits.ask_per_hour
            )
        } else {
            format!(
                "Reached the hourly limit of {} mind calls. You can change this in Keeper -> Limits.",
                limits.mind_calls_per_hour
            )
        };
        return (
            StatusCode::TOO_MANY_REQUESTS,
            Json(serde_json::json!({"error": msg})),
        )
            .into_response();
    }

    let Some((cfg, api_key)) = state.active_mind() else {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(serde_json::json!({"error": "No mind is connected."})),
        )
            .into_response();
    };

    let (chunk_tx, mut chunk_rx) = mpsc::channel::<Result<String, String>>(32);
    let client = state.http_client.clone();
    let reply_timeout = Duration::from_secs(limits.command_timeout_secs.max(5));
    let mut sl = state.mind_limits;
    sl.command_timeout = reply_timeout;
    sl.idle_timeout = reply_timeout;
    let req = MindRequest {
        system: body.system,
        messages: vec![ChatMessage {
            role: MessageRole::User,
            content: body.prompt,
        }],
    };
    tokio::spawn(async move {
        let (text_tx, mut text_rx) = mpsc::channel::<String>(32);
        let fwd_tx = chunk_tx.clone();
        let fwd = tokio::spawn(async move {
            while let Some(chunk) = text_rx.recv().await {
                if fwd_tx.send(Ok(chunk)).await.is_err() {
                    break;
                }
            }
        });
        let res = stream_mind_with_limits(
            &client,
            &cfg,
            api_key.as_deref(),
            &req,
            sl,
            CancellationToken::new(),
            text_tx,
        )
        .await;
        let _ = fwd.await;
        if let Err(err) = res {
            let _ = chunk_tx.send(Err(err)).await;
        }
    });

    // Wait for the first chunk or an immediate error so /api/ask surfaces mind errors honestly
    // instead of returning an empty 200 OK.
    let first_chunk = match chunk_rx.recv().await {
        Some(Err(err)) => {
            return (
                StatusCode::BAD_GATEWAY,
                Json(serde_json::json!({"error": err})),
            )
                .into_response();
        }
        Some(Ok(chunk)) => Some(chunk),
        None => None,
    };

    let (out_tx, out_rx) = mpsc::channel::<Result<String, Infallible>>(32);
    tokio::spawn(async move {
        if let Some(first) = first_chunk
            && out_tx.send(Ok(first)).await.is_err()
        {
            return;
        }
        while let Some(item) = chunk_rx.recv().await {
            match item {
                Ok(text) => {
                    if out_tx.send(Ok(text)).await.is_err() {
                        break;
                    }
                }
                Err(err) => {
                    tracing::warn!("Mid-stream /api/ask error: {err}");
                    break;
                }
            }
        }
    });

    let byte_stream = ReceiverStream::new(out_rx);
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "text/plain; charset=utf-8")
        .body(Body::from_stream(byte_stream))
        .unwrap()
}

#[derive(Deserialize)]
pub struct KeeperBody {
    #[serde(default = "default_keeper_page")]
    page: String,
}

fn default_keeper_page() -> String {
    "minds".to_string()
}

/// Confirms that the game frame has displayed the one-time core fallback notice and clears
/// it from disk (Decision D4). Gives the frame zero power to change, activate, or revert cores.
pub async fn api_core_fallback_ack(State(state): State<Arc<AppState>>) -> Response {
    let data_dir = {
        let store = state.store.lock().unwrap();
        store.root().to_path_buf()
    };
    let _ = clear_fallback_notice(&data_dir);
    StatusCode::NO_CONTENT.into_response()
}

pub async fn api_keeper(
    State(state): State<Arc<AppState>>,
    Json(body): Json<KeeperBody>,
) -> Json<serde_json::Value> {
    if state.mode == crate::RunMode::Window {
        request_save_before_transition(&state).await;
    }
    let url = state.keeper_page_url(&body.page);
    let opened = state.window_control.open_keeper_url(url);
    Json(serde_json::json!({"opened": opened}))
}

pub async fn api_probe(
    State(state): State<Arc<AppState>>,
    Json(report): Json<ProbeReport>,
) -> Json<serde_json::Value> {
    deliver_probe_report(&state, report).await;
    Json(serde_json::json!({"ok": true}))
}

#[derive(Deserialize, Default)]
struct AliveBody {
    #[serde(default)]
    life: Option<String>,
}

pub async fn api_alive(
    State(state): State<Arc<AppState>>,
    body: axum::body::Bytes,
) -> Json<serde_json::Value> {
    let parsed: AliveBody = serde_json::from_slice(&body).unwrap_or_default();
    state.record_frame_alive(parsed.life.as_deref());
    tracing::info!(
        life = parsed.life.as_deref().unwrap_or(""),
        "frame heartbeat received"
    );
    Json(serde_json::json!({"ok": true}))
}

struct SseClientGuard {
    state: Arc<AppState>,
}

impl Drop for SseClientGuard {
    fn drop(&mut self) {
        self.state.sse_clients.fetch_sub(1, Ordering::Relaxed);
    }
}

pub async fn api_events(
    State(state): State<Arc<AppState>>,
) -> Sse<impl Stream<Item = Result<Event, Infallible>>> {
    state.sse_clients.fetch_add(1, Ordering::Relaxed);
    let mut rx = state.events_tx.subscribe();
    let guard = SseClientGuard {
        state: state.clone(),
    };

    let (tx, out_rx) = mpsc::channel::<Result<Event, Infallible>>(64);
    tokio::spawn(async move {
        let _keep_guard = guard;
        let initial = {
            let store = state.store.lock().unwrap();
            serde_json::json!({
                "life": store.current_life_id(),
                "frameGeneration": state.frame_generation()
            })
        };
        let _ = tx
            .send(Ok(Event::default()
                .event("status")
                .data(initial.to_string())))
            .await;

        loop {
            // Notice at once when the page has gone, not at the next event: while Keeper is open
            // the game must not count as a page that stopped answering.
            let next = tokio::select! {
                _ = tx.closed() => break,
                next = rx.recv() => next,
            };
            match next {
                Ok(ev) => {
                    let event = Event::default().event(ev.event).data(ev.data.to_string());
                    if tx.send(Ok(event)).await.is_err() {
                        break;
                    }
                }
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
            }
        }
    });

    Sse::new(ReceiverStream::new(out_rx))
        .keep_alive(KeepAlive::new().interval(Duration::from_secs(15)))
}
