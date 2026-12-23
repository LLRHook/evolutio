use std::sync::Arc;
use std::time::Duration;

use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use base64::Engine;
use serde::Deserialize;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::AppState;
use crate::minds::{
    ChatMessage, MessageRole, MindRequest, discover_minds, list_models, stream_mind_with_limits,
};
use crate::security::random_hex;
use crate::store::{Limits, MindConfig, MindKind};

/// Fixed allowlist of documentation/provider links the keeper may open directly in the system browser.
const ALLOWED_EXTERNAL_PREFIXES: &[&str] = &[
    "https://console.anthropic.com/",
    "https://aistudio.google.com/",
    "https://platform.openai.com/",
    "https://openrouter.ai/",
    "https://ollama.com/",
    "https://lmstudio.ai/",
];

pub async fn api_done(State(state): State<Arc<AppState>>) -> Json<serde_json::Value> {
    let returned = state.window_control.open_play_url(state.play_home_url());
    Json(serde_json::json!({"returned": returned}))
}

#[derive(Deserialize)]
pub struct OpenExternalReq {
    url: String,
    #[serde(default, rename = "typedByPlayer")]
    typed_by_player: bool,
}

/// B16: Outside links open ONLY through this authenticated keeper API route,
/// and only for the fixed built-in allowlist or a URL explicitly typed by the player.
pub async fn api_open_external(
    State(state): State<Arc<AppState>>,
    Json(req): Json<OpenExternalReq>,
) -> Response {
    let url = req.url.trim();
    let valid_scheme = url.starts_with("https://") || url.starts_with("http://");
    if !valid_scheme {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({"error": "Only http:// and https:// links can be opened."})),
        )
            .into_response();
    }
    let in_allowlist = ALLOWED_EXTERNAL_PREFIXES
        .iter()
        .any(|prefix| url.starts_with(prefix));
    if !in_allowlist && !req.typed_by_player {
        return (
            StatusCode::FORBIDDEN,
            Json(serde_json::json!({"error": "That external address is not on the keeper allowlist."})),
        )
            .into_response();
    }
    let opened = state.window_control.open_external_url(url.to_string());
    Json(serde_json::json!({"opened": opened})).into_response()
}

pub async fn api_minds_list(State(state): State<Arc<AppState>>) -> Json<serde_json::Value> {
    let file = {
        let store = state.store.lock().unwrap();
        store.load_minds().unwrap_or_default()
    };
    let minds: Vec<_> = file
        .minds
        .iter()
        .map(|m| {
            let has_key = state.secrets.has_key(&m.id, &m.base_url);
            serde_json::json!({
                "id": m.id,
                "name": m.name,
                "kind": m.kind,
                "base_url": m.base_url,
                "model": m.model,
                "command": m.command,
                "args": m.args,
                "hasKey": has_key
            })
        })
        .collect();
    Json(serde_json::json!({
        "active": file.active,
        "minds": minds,
        "secretBackend": state.secrets.backend()
    }))
}

pub async fn api_minds_discover(State(state): State<Arc<AppState>>) -> Json<serde_json::Value> {
    let found = discover_minds(&state.http_client).await;
    Json(serde_json::json!({"found": found}))
}

#[derive(Deserialize)]
pub struct ModelsReq {
    kind: MindKind,
    #[serde(default)]
    base_url: String,
    #[serde(default)]
    api_key: String,
    #[serde(default)]
    import_env: String,
}

pub async fn api_minds_models(
    State(state): State<Arc<AppState>>,
    Json(req): Json<ModelsReq>,
) -> Response {
    let key = resolve_input_key(&req.api_key, &req.import_env);
    match list_models(&state.http_client, req.kind, &req.base_url, key.as_deref()).await {
        Ok(models) => Json(serde_json::json!({"models": models})).into_response(),
        Err(e) => (
            StatusCode::BAD_GATEWAY,
            Json(serde_json::json!({"error": e})),
        )
            .into_response(),
    }
}

#[derive(Deserialize)]
pub struct AddMindReq {
    name: String,
    kind: MindKind,
    #[serde(default)]
    base_url: String,
    #[serde(default)]
    model: String,
    #[serde(default)]
    command: String,
    #[serde(default)]
    args: Vec<String>,
    #[serde(default)]
    api_key: String,
    #[serde(default)]
    import_env: String,
    #[serde(default)]
    select: bool,
    #[serde(default)]
    defer_select: bool,
    #[serde(default)]
    timeout_secs: Option<u64>,
}

pub async fn api_minds_add(
    State(state): State<Arc<AppState>>,
    Json(req): Json<AddMindReq>,
) -> Response {
    let name = req.name.trim().to_string();
    if name.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({"error": "Please give this mind a name."})),
        )
            .into_response();
    }
    if req.kind == MindKind::Command && req.command.trim().is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({"error": "Please enter a program name."})),
        )
            .into_response();
    }

    let id = format!("mind-{}", random_hex(6));
    let cfg = MindConfig {
        id: id.clone(),
        name,
        kind: req.kind,
        base_url: req.base_url.trim().to_string(),
        model: req.model.trim().to_string(),
        command: req.command.trim().to_string(),
        args: req.args,
        timeout_secs: req.timeout_secs.unwrap_or(0),
    };

    if let Some(key) = resolve_input_key(&req.api_key, &req.import_env)
        && let Err(e) = state.secrets.set_key(&id, &cfg.base_url, &key)
    {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({"error": format!("Could not store access key: {e}")})),
        )
            .into_response();
    }

    let (save_res, active_mind, did_change_active) = {
        let store = state.store.lock().unwrap();
        let mut file = store.load_minds().unwrap_or_default();
        file.minds.push(cfg.clone());
        let should_select = !req.defer_select && (req.select || file.active.is_none());
        if should_select {
            file.active = Some(id.clone());
        }
        let active_view = file.active.as_deref().and_then(|aid| {
            file.minds
                .iter()
                .find(|m| m.id == aid)
                .map(|m| serde_json::json!({"name": m.name}))
        });
        (store.save_minds(&file), active_view, should_select)
    };

    match save_res {
        Ok(()) => {
            if did_change_active {
                state.emit("status", serde_json::json!({"mind": active_mind}));
            }
            Json(serde_json::json!({
                "mind": {
                    "id": cfg.id,
                    "name": cfg.name,
                    "kind": cfg.kind,
                    "base_url": cfg.base_url,
                    "model": cfg.model,
                    "command": cfg.command,
                    "args": cfg.args,
                }
            }))
            .into_response()
        }
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({"error": e})),
        )
            .into_response(),
    }
}

#[derive(Deserialize)]
pub struct UpdateMindReq {
    id: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    base_url: Option<String>,
    #[serde(default)]
    model: Option<String>,
    #[serde(default)]
    command: Option<String>,
    #[serde(default)]
    args: Option<Vec<String>>,
    #[serde(default)]
    api_key: Option<String>,
}

pub async fn api_minds_update(
    State(state): State<Arc<AppState>>,
    Json(req): Json<UpdateMindReq>,
) -> Response {
    let mut url_changed = false;
    let updated = {
        let store = state.store.lock().unwrap();
        let mut file = store.load_minds().unwrap_or_default();
        let Some(m) = file.minds.iter_mut().find(|m| m.id == req.id) else {
            return (
                StatusCode::NOT_FOUND,
                Json(serde_json::json!({"error": "Mind not found."})),
            )
                .into_response();
        };
        if let Some(n) = req.name {
            m.name = n.trim().to_string();
        }
        if let Some(u) = req.base_url {
            let next_u = u.trim().to_string();
            if next_u != m.base_url {
                url_changed = true;
                m.base_url = next_u;
            }
        }
        if let Some(model) = req.model {
            m.model = model.trim().to_string();
        }
        if let Some(cmd) = req.command {
            m.command = cmd.trim().to_string();
        }
        if let Some(args) = req.args {
            m.args = args;
        }
        let cloned = m.clone();
        if let Err(e) = store.save_minds(&file) {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(serde_json::json!({"error": e})),
            )
                .into_response();
        }
        cloned
    };

    if url_changed {
        state.secrets.delete_key(&updated.id);
    }
    if let Some(k) = req.api_key.filter(|k| !k.trim().is_empty())
        && let Err(e) = state
            .secrets
            .set_key(&updated.id, &updated.base_url, k.trim())
    {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({"error": e})),
        )
            .into_response();
    }

    Json(serde_json::json!({"ok": true, "urlChanged": url_changed})).into_response()
}

#[derive(Deserialize)]
pub struct MindIdReq {
    id: String,
}

pub async fn api_minds_select(
    State(state): State<Arc<AppState>>,
    Json(req): Json<MindIdReq>,
) -> Response {
    let (res, active_mind) = {
        let store = state.store.lock().unwrap();
        let mut file = store.load_minds().unwrap_or_default();
        let Some(found_name) = file
            .minds
            .iter()
            .find(|m| m.id == req.id)
            .map(|m| m.name.clone())
        else {
            return (
                StatusCode::NOT_FOUND,
                Json(serde_json::json!({"error": "Mind not found."})),
            )
                .into_response();
        };
        file.active = Some(req.id);
        (
            store.save_minds(&file),
            Some(serde_json::json!({"name": found_name})),
        )
    };
    match res {
        Ok(()) => {
            state.emit("status", serde_json::json!({"mind": active_mind}));
            Json(serde_json::json!({"ok": true})).into_response()
        }
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({"error": e})),
        )
            .into_response(),
    }
}

pub async fn api_minds_remove(
    State(state): State<Arc<AppState>>,
    Json(req): Json<MindIdReq>,
) -> Response {
    state.secrets.delete_key(&req.id);
    let (res, active_mind) = {
        let store = state.store.lock().unwrap();
        let mut file = store.load_minds().unwrap_or_default();
        file.minds.retain(|m| m.id != req.id);
        if file.active.as_deref() == Some(req.id.as_str()) {
            file.active = file.minds.first().map(|m| m.id.clone());
        }
        let active_view = file.active.as_deref().and_then(|aid| {
            file.minds
                .iter()
                .find(|m| m.id == aid)
                .map(|m| serde_json::json!({"name": m.name}))
        });
        (store.save_minds(&file), active_view)
    };
    match res {
        Ok(()) => {
            state.emit("status", serde_json::json!({"mind": active_mind}));
            Json(serde_json::json!({"ok": true})).into_response()
        }
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({"error": e})),
        )
            .into_response(),
    }
}

pub async fn api_minds_test(
    State(state): State<Arc<AppState>>,
    Json(req): Json<MindIdReq>,
) -> Response {
    let (cfg, cmd_timeout) = {
        let store = state.store.lock().unwrap();
        let file = store.load_minds().unwrap_or_default();
        let lim = store.load_limits().unwrap_or_default();
        (
            file.minds.into_iter().find(|m| m.id == req.id),
            lim.command_timeout_secs,
        )
    };
    let Some(cfg) = cfg else {
        return (
            StatusCode::NOT_FOUND,
            Json(serde_json::json!({"error": "Mind not found."})),
        )
            .into_response();
    };
    let key = state.secrets.get_key(&cfg.id, &cfg.base_url);
    let mind_req = MindRequest {
        system: "Reply with a short greeting of at most six words.".to_string(),
        messages: vec![ChatMessage {
            role: MessageRole::User,
            content: "Say hello.".to_string(),
        }],
    };
    let (tx, mut rx) = mpsc::channel::<String>(32);
    let client = state.http_client.clone();
    let reply_timeout = Duration::from_secs(cmd_timeout.max(5));
    let mut sl = state.mind_limits;
    sl.command_timeout = reply_timeout;
    sl.idle_timeout = reply_timeout;
    let handle = tokio::spawn(async move {
        stream_mind_with_limits(
            &client,
            &cfg,
            key.as_deref(),
            &mind_req,
            sl,
            CancellationToken::new(),
            tx,
        )
        .await
    });

    let mut reply = String::new();
    while let Some(chunk) = rx.recv().await {
        reply.push_str(&chunk);
        if reply.len() > 240 {
            break;
        }
    }
    match handle.await {
        Ok(Ok(_)) => Json(serde_json::json!({"ok": true, "reply": reply.trim()})).into_response(),
        Ok(Err(e)) => (
            StatusCode::BAD_GATEWAY,
            Json(serde_json::json!({"error": e})),
        )
            .into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({"error": e.to_string()})),
        )
            .into_response(),
    }
}

pub async fn api_limits_get(State(state): State<Arc<AppState>>) -> Json<Limits> {
    let store = state.store.lock().unwrap();
    Json(store.load_limits().unwrap_or_default())
}

pub async fn api_limits_set(
    State(state): State<Arc<AppState>>,
    Json(limits): Json<Limits>,
) -> Response {
    let clean = Limits {
        mind_calls_per_hour: limits.mind_calls_per_hour.min(5000),
        rounds_per_wish: limits.rounds_per_wish.clamp(1, 200),
        ask_per_hour: limits.ask_per_hour.min(1000),
        ask_max_chars: limits.ask_max_chars.clamp(100, 200_000),
        command_timeout_secs: limits.command_timeout_secs.clamp(5, 1800),
    };
    let store = state.store.lock().unwrap();
    match store.save_limits(&clean) {
        Ok(()) => Json(clean).into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({"error": e})),
        )
            .into_response(),
    }
}

pub async fn api_recovery_list(State(state): State<Arc<AppState>>) -> Json<serde_json::Value> {
    let store = state.store.lock().unwrap();
    let lives: Vec<_> = store
        .list_summaries()
        .into_iter()
        .map(|s| {
            let has_portrait = store.has_portrait(&s.id);
            serde_json::json!({
                "id": s.id,
                "parent": s.parent,
                "wish": s.wish,
                "title": s.title,
                "note": s.note,
                "by": s.by,
                "at": s.at,
                "fate": s.fate,
                "litter": s.litter,
                "hasPortrait": has_portrait,
            })
        })
        .collect();
    Json(serde_json::json!({
        "current": store.current_life_id(),
        "lives": lives
    }))
}

pub async fn api_recovery_portrait(
    State(state): State<Arc<AppState>>,
    Path(life): Path<String>,
) -> Response {
    let res = {
        let store = state.store.lock().unwrap();
        store.load_portrait(&life)
    };
    match res {
        Ok(Some((bytes, mime))) => {
            let b64 = base64::engine::general_purpose::STANDARD.encode(&bytes);
            Json(serde_json::json!({
                "dataUrl": format!("data:{mime};base64,{b64}")
            }))
            .into_response()
        }
        Ok(None) => (
            StatusCode::NOT_FOUND,
            Json(serde_json::json!({"error": "No portrait for this version."})),
        )
            .into_response(),
        Err(_) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({"error": "Invalid version id."})),
        )
            .into_response(),
    }
}

#[derive(Deserialize)]
pub struct RecoveryReturnReq {
    life: String,
}

pub async fn api_recovery_return(
    State(state): State<Arc<AppState>>,
    Json(req): Json<RecoveryReturnReq>,
) -> Response {
    let res = {
        let mut store = state.store.lock().unwrap();
        store.clear_pending_watchdog();
        store.set_current_life(&req.life, true)
    };
    match res {
        Ok(()) => {
            state.bump_frame_generation();
            state.emit(
                "returned",
                serde_json::json!({
                    "life": req.life,
                    "reloadFrame": true
                }),
            );
            Json(serde_json::json!({"ok": true, "life": req.life})).into_response()
        }
        Err(e) => (StatusCode::NOT_FOUND, Json(serde_json::json!({"error": e}))).into_response(),
    }
}

fn resolve_input_key(explicit: &str, import_env: &str) -> Option<String> {
    let trimmed = explicit.trim();
    if !trimmed.is_empty() {
        return Some(trimmed.to_string());
    }
    let env_name = import_env.trim();
    if matches!(
        env_name,
        "ANTHROPIC_API_KEY" | "GEMINI_API_KEY" | "OPENAI_API_KEY" | "OPENROUTER_API_KEY"
    ) {
        return std::env::var(env_name)
            .ok()
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty());
    }
    None
}
