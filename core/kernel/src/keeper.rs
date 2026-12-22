use std::sync::Arc;

use axum::extract::{Query, Request, State};
use axum::http::{HeaderValue, Method, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{Html, IntoResponse, Redirect, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::AppState;
use crate::minds::{
    ChatMessage, MessageRole, MindRequest, discover_minds, list_models, stream_mind,
};
use crate::security::random_hex;
use crate::store::{Limits, MindConfig, MindKind};

const KEEPER_CSS: &str = include_str!("../assets/keeper/keeper.css");
const KEEPER_JS: &str = include_str!("../assets/keeper/keeper.js");
const FONT_WOFF2: &[u8] = include_bytes!("../assets/fonts/FamiljenGrotesk.woff2");
const FONT_LICENSE: &str = include_str!("../assets/fonts/OFL.txt");

pub fn build_router(state: Arc<AppState>) -> Router {
    Router::new()
        .route("/", get(root_redirect))
        .route("/_auth", get(auth_exchange))
        .route("/keeper.css", get(serve_css))
        .route("/keeper.js", get(serve_js))
        .route("/fonts/FamiljenGrotesk.woff2", get(serve_font))
        .route("/fonts/OFL.txt", get(serve_font_license))
        .route("/minds", get(page_minds))
        .route("/limits", get(page_limits))
        .route("/recovery", get(page_recovery))
        .route("/seeds", get(page_seeds))
        .route("/core", get(page_core))
        .route("/api/done", post(api_done))
        .route("/api/minds", get(api_minds_list))
        .route("/api/minds/discover", get(api_minds_discover))
        .route("/api/minds/models", post(api_minds_models))
        .route("/api/minds/add", post(api_minds_add))
        .route("/api/minds/update", post(api_minds_update))
        .route("/api/minds/select", post(api_minds_select))
        .route("/api/minds/remove", post(api_minds_remove))
        .route("/api/minds/test", post(api_minds_test))
        .route("/api/limits", get(api_limits_get).post(api_limits_set))
        .route("/api/recovery", get(api_recovery_list))
        .route("/api/recovery/return", post(api_recovery_return))
        .layer(middleware::from_fn_with_state(
            state.clone(),
            keeper_security_middleware,
        ))
        .with_state(state)
}

async fn keeper_security_middleware(
    State(state): State<Arc<AppState>>,
    req: Request,
    next: Next,
) -> Response {
    let guard = &state.keeper_guard;

    if !guard.verify_host(req.headers()) {
        let mut resp = (StatusCode::FORBIDDEN, "Forbidden host.").into_response();
        guard.apply_security_headers(resp.headers_mut());
        return resp;
    }

    if !guard.verify_origin(req.method(), req.headers()) {
        let mut resp = (StatusCode::FORBIDDEN, "Forbidden origin.").into_response();
        guard.apply_security_headers(resp.headers_mut());
        return resp;
    }

    let path = req.uri().path();
    let is_auth = *req.method() == Method::GET
        && (path == "/_auth"
            || (path == "/"
                && req
                    .uri()
                    .query()
                    .is_some_and(|q| q.split('&').any(|kv| kv.starts_with("token=")))));

    if !is_auth && !guard.verify_cookie(req.headers()) {
        let mut resp =
            (StatusCode::UNAUTHORIZED, "Keeper session cookie required.").into_response();
        guard.apply_security_headers(resp.headers_mut());
        return resp;
    }

    let mut resp = next.run(req).await;
    guard.apply_security_headers(resp.headers_mut());
    resp
}

#[derive(Deserialize)]
struct AuthQuery {
    token: String,
    #[serde(default)]
    next: Option<String>,
}

async fn auth_exchange(State(state): State<Arc<AppState>>, Query(q): Query<AuthQuery>) -> Response {
    let next = q.next.as_deref().unwrap_or("/minds");
    state.keeper_guard.build_auth_redirect(&q.token, next)
}

#[derive(Deserialize)]
struct RootQuery {
    #[serde(default)]
    token: Option<String>,
}

async fn root_redirect(State(state): State<Arc<AppState>>, Query(q): Query<RootQuery>) -> Response {
    if let Some(tok) = q.token {
        return state.keeper_guard.build_auth_redirect(&tok, "/minds");
    }
    Redirect::to("/minds").into_response()
}

async fn serve_css() -> Response {
    (
        [(
            header::CONTENT_TYPE,
            HeaderValue::from_static("text/css; charset=utf-8"),
        )],
        KEEPER_CSS,
    )
        .into_response()
}

async fn serve_js() -> Response {
    (
        [(
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/javascript; charset=utf-8"),
        )],
        KEEPER_JS,
    )
        .into_response()
}

async fn serve_font() -> Response {
    (
        [(header::CONTENT_TYPE, HeaderValue::from_static("font/woff2"))],
        FONT_WOFF2,
    )
        .into_response()
}

async fn serve_font_license() -> Response {
    (
        [(
            header::CONTENT_TYPE,
            HeaderValue::from_static("text/plain; charset=utf-8"),
        )],
        FONT_LICENSE,
    )
        .into_response()
}

fn render_shell(active_page: &str, title: &str, body_html: &str) -> Html<String> {
    let nav_item = |slug: &str, label: &str| {
        if slug == active_page {
            format!(r#"<a href="/{slug}" aria-current="page">{label}</a>"#)
        } else {
            format!(r#"<a href="/{slug}">{label}</a>"#)
        }
    };
    let nav = format!(
        "{}{}{}",
        nav_item("minds", "Minds"),
        nav_item("limits", "Limits"),
        nav_item("recovery", "Recovery"),
    );
    Html(format!(
        r#"<!doctype html>
<html lang="en">
<head>
  <meta charset="utf-8">
  <meta name="viewport" content="width=device-width, initial-scale=1">
  <title>{title} — Evolutio</title>
  <link rel="stylesheet" href="/keeper.css">
</head>
<body data-page="{active_page}">
  <main class="wrap">
    <nav class="topbar" aria-label="Keeper sections">
      <div class="nav-links">{nav}</div>
      <button type="button" id="done-btn" class="primary">Done</button>
    </nav>
    <p id="status-line" class="status-line" role="status" aria-live="polite"></p>
    {body_html}
    <footer class="colophon">
      Typeface: Familjen Grotesk (<a href="/fonts/OFL.txt">SIL Open Font Licence</a>).
    </footer>
  </main>
  <script src="/keeper.js"></script>
</body>
</html>"#
    ))
}

async fn page_minds() -> Html<String> {
    render_shell(
        "minds",
        "Minds",
        r#"<h1>Choose a mind</h1>
<p class="lead">A mind is the AI helper that turns your wishes into changes in the game. Without one, the first cell still lives and evolves on its own.</p>
<p id="secret-backend-note" class="note"></p>

<h2>Connected minds</h2>
<ul id="minds-list" class="list"></ul>

<h2>Found on this computer</h2>
<p class="note">Local AI servers, assistant tools on your computer, and keys already set in your environment appear here in alphabetical order.</p>
<p><button type="button" id="discover-btn">Look again</button></p>
<ul id="discovered-list" class="list"></ul>

<h2>Connect another mind</h2>
<p class="note">First choose what kind of mind you want to connect.</p>
<div class="step-choices" role="group" aria-label="Mind kind">
  <button type="button" data-kind-choice="anthropic" aria-pressed="false">Anthropic</button>
  <button type="button" data-kind-choice="command" aria-pressed="false">Command on this computer</button>
  <button type="button" data-kind-choice="gemini" aria-pressed="false">Gemini</button>
  <button type="button" data-kind-choice="openai" aria-pressed="false">OpenAI-compatible server</button>
</div>

<form id="add-mind-form" class="stack">
  <input type="hidden" id="mind-kind" value="">
  <div id="add-mind-fields" class="stack hidden">
    <div class="field">
      <label for="mind-name">Name</label>
      <span class="hint">Any label you will recognise later.</span>
      <input type="text" id="mind-name" required>
    </div>

    <div class="field" id="field-url">
      <label for="mind-url">Server address</label>
      <span class="hint">Leave the suggested address for hosted services, or enter a local server address. Changing this later clears the saved key.</span>
      <input type="url" id="mind-url">
    </div>

    <div class="field" id="field-key">
      <label for="mind-key">Access key</label>
      <span class="hint">The secret password your provider gave you. Leave blank for local servers that do not need one.</span>
      <input type="password" id="mind-key" autocomplete="off">
    </div>

    <div class="field" id="field-model">
      <label for="mind-model">Model</label>
      <span class="hint">Ask the server for its models, or type a model name.</span>
      <input type="text" id="mind-model" list="model-options">
      <datalist id="model-options"></datalist>
      <div><button type="button" id="load-models-btn">Load models</button></div>
    </div>

    <div class="field hidden" id="field-command">
      <label for="mind-command">Program name</label>
      <span class="hint">A program on your computer that reads a prompt from standard input and writes text to standard output.</span>
      <input type="text" id="mind-command">
    </div>

    <div class="field hidden" id="field-args">
      <label for="mind-args">Arguments (optional)</label>
      <span class="hint">Space-separated flags passed directly to the program without using a shell.</span>
      <input type="text" id="mind-args">
    </div>

    <div>
      <button type="submit" class="primary">Save mind</button>
    </div>
  </div>
</form>"#,
    )
}

async fn page_limits() -> Html<String> {
    render_shell(
        "limits",
        "Limits",
        r#"<h1>Limits</h1>
<p class="lead">These limits prevent a wish or an evolved game from making more AI calls than you expect.</p>
<form id="limits-form" class="stack">
  <div class="field">
    <label for="rounds-per-wish">Steps a mind may take for one wish</label>
    <span class="hint">Default is 24. Higher numbers allow larger rewrites.</span>
    <input type="number" id="rounds-per-wish" min="1" max="200" required>
  </div>
  <div class="field">
    <label for="game-wishes-per-hour">Wishes the game may start by itself each hour</label>
    <span class="hint">Default is 0, meaning only you can start a wish.</span>
    <input type="number" id="game-wishes-per-hour" min="0" max="100" required>
  </div>
  <div class="field">
    <label for="ask-per-hour">In-game questions to the mind each hour</label>
    <span class="hint">Used when the game itself asks the mind for names, stories or replies.</span>
    <input type="number" id="ask-per-hour" min="0" max="1000" required>
  </div>
  <div class="field">
    <label for="ask-max-chars">Maximum length of each in-game question, in characters</label>
    <span class="hint">Default is 8000 characters.</span>
    <input type="number" id="ask-max-chars" min="100" max="200000" required>
  </div>
  <div>
    <button type="submit" class="primary">Save limits</button>
  </div>
</form>"#,
    )
}

async fn page_recovery() -> Html<String> {
    render_shell(
        "recovery",
        "Recovery",
        r#"<h1>Recovery</h1>
<p class="lead">Every version of your game is kept here. Returning to an earlier version never erases later ones; your next wish simply grows a new branch from there.</p>
<p>
  <label class="inline-check">
    <input type="checkbox" id="show-all-fates">
    <span>Show unchosen variants and versions that did not survive</span>
  </label>
</p>
<ul id="lives-list" class="list"></ul>"#,
    )
}

async fn page_seeds() -> Html<String> {
    render_shell(
        "seeds",
        "Seeds",
        r#"<h1>Seeds</h1>
<p class="lead">Exporting and growing shared seeds will arrive in a later update.</p>
<p><a href="/recovery">View your versions in Recovery</a></p>"#,
    )
}

async fn page_core() -> Html<String> {
    render_shell(
        "core",
        "Core",
        r#"<h1>Rebuilding the core</h1>
<p class="lead">Rebuilding the Rust simulation and kernel from inside Evolutio will arrive in a later update.</p>
<p><a href="/minds">Return to Minds</a></p>"#,
    )
}

async fn api_done(State(state): State<Arc<AppState>>) -> Json<serde_json::Value> {
    let returned = state.window_control.open_play_url(state.play_home_url());
    Json(serde_json::json!({"returned": returned}))
}

async fn api_minds_list(State(state): State<Arc<AppState>>) -> Json<serde_json::Value> {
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

async fn api_minds_discover(State(state): State<Arc<AppState>>) -> Json<serde_json::Value> {
    let found = discover_minds(&state.http_client).await;
    Json(serde_json::json!({"found": found}))
}

#[derive(Deserialize)]
struct ModelsReq {
    kind: MindKind,
    #[serde(default)]
    base_url: String,
    #[serde(default)]
    api_key: String,
    #[serde(default)]
    import_env: String,
}

async fn api_minds_models(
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
struct AddMindReq {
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
    timeout_secs: Option<u64>,
}

async fn api_minds_add(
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
        timeout_secs: req.timeout_secs.unwrap_or(120),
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

    let save_res = {
        let store = state.store.lock().unwrap();
        let mut file = store.load_minds().unwrap_or_default();
        file.minds.push(cfg.clone());
        if req.select || file.active.is_none() {
            file.active = Some(id.clone());
        }
        store.save_minds(&file)
    };

    match save_res {
        Ok(()) => Json(serde_json::json!({
            "mind": {
                "id": cfg.id,
                "name": cfg.name,
                "kind": cfg.kind,
                "base_url": cfg.base_url,
                "model": cfg.model,
            }
        }))
        .into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({"error": e})),
        )
            .into_response(),
    }
}

#[derive(Deserialize)]
struct UpdateMindReq {
    id: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    base_url: Option<String>,
    #[serde(default)]
    model: Option<String>,
    #[serde(default)]
    api_key: Option<String>,
}

async fn api_minds_update(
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

    // Changing the base URL always clears the stored key (key bound to base URL).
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
struct MindIdReq {
    id: String,
}

async fn api_minds_select(
    State(state): State<Arc<AppState>>,
    Json(req): Json<MindIdReq>,
) -> Response {
    let store = state.store.lock().unwrap();
    let mut file = store.load_minds().unwrap_or_default();
    if !file.minds.iter().any(|m| m.id == req.id) {
        return (
            StatusCode::NOT_FOUND,
            Json(serde_json::json!({"error": "Mind not found."})),
        )
            .into_response();
    }
    file.active = Some(req.id);
    match store.save_minds(&file) {
        Ok(()) => Json(serde_json::json!({"ok": true})).into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({"error": e})),
        )
            .into_response(),
    }
}

async fn api_minds_remove(
    State(state): State<Arc<AppState>>,
    Json(req): Json<MindIdReq>,
) -> Response {
    state.secrets.delete_key(&req.id);
    let store = state.store.lock().unwrap();
    let mut file = store.load_minds().unwrap_or_default();
    file.minds.retain(|m| m.id != req.id);
    if file.active.as_deref() == Some(req.id.as_str()) {
        file.active = file.minds.first().map(|m| m.id.clone());
    }
    match store.save_minds(&file) {
        Ok(()) => Json(serde_json::json!({"ok": true})).into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({"error": e})),
        )
            .into_response(),
    }
}

async fn api_minds_test(
    State(state): State<Arc<AppState>>,
    Json(req): Json<MindIdReq>,
) -> Response {
    let cfg = {
        let store = state.store.lock().unwrap();
        let file = store.load_minds().unwrap_or_default();
        file.minds.into_iter().find(|m| m.id == req.id)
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
    let handle = tokio::spawn(async move {
        stream_mind(
            &client,
            &cfg,
            key.as_deref(),
            &mind_req,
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
        Ok(Ok(())) => Json(serde_json::json!({"ok": true, "reply": reply.trim()})).into_response(),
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

async fn api_limits_get(State(state): State<Arc<AppState>>) -> Json<Limits> {
    let store = state.store.lock().unwrap();
    Json(store.load_limits().unwrap_or_default())
}

async fn api_limits_set(
    State(state): State<Arc<AppState>>,
    Json(limits): Json<Limits>,
) -> Response {
    let clean = Limits {
        rounds_per_wish: limits.rounds_per_wish.clamp(1, 200),
        game_wishes_per_hour: limits.game_wishes_per_hour.min(100),
        ask_per_hour: limits.ask_per_hour.min(1000),
        ask_max_chars: limits.ask_max_chars.clamp(100, 200_000),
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

async fn api_recovery_list(State(state): State<Arc<AppState>>) -> Json<serde_json::Value> {
    let store = state.store.lock().unwrap();
    Json(serde_json::json!({
        "current": store.current_life_id(),
        "lives": store.list_summaries()
    }))
}

#[derive(Deserialize)]
struct RecoveryReturnReq {
    life: String,
}

async fn api_recovery_return(
    State(state): State<Arc<AppState>>,
    Json(req): Json<RecoveryReturnReq>,
) -> Response {
    let res = {
        let mut store = state.store.lock().unwrap();
        store.set_current_life(&req.life, true)
    };
    match res {
        Ok(()) => {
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
