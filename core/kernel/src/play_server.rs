use std::convert::Infallible;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use axum::body::Body;
use axum::extract::{OriginalUri, Path, Query, Request, State};
use axum::http::{HeaderValue, Method, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Redirect, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use futures_util::Stream;
use serde::Deserialize;
use tokio::sync::mpsc;
use tokio_stream::wrappers::ReceiverStream;
use tokio_util::sync::CancellationToken;

use crate::AppState;
use crate::minds::{ChatMessage, MessageRole, MindRequest, stream_mind};
use crate::paths::normalize_http_subpath;
use crate::wish::{
    ProbeReport, answer_wish, choose_litter, deliver_probe_report, enqueue_wish,
    notify_save_completed, stop_wish,
};

const PROBE_JS: &str = r#"(function () {
  var params = new URLSearchParams(location.search);
  var trialId = params.get("trialId");
  if (!trialId) return;
  var m = location.pathname.match(/^\/at\/([^/]+)\/(game|frame)\//);
  if (!m) return;
  var candidate = m[1];
  var kind = m[2];
  var errors = [];
  var frames = 0;
  var sent = false;

  function recordError(msg) {
    if (errors.length < 20) {
      errors.push(String(msg || "Unknown error").slice(0, 400));
    }
    if (!sent && errors.length === 1) {
      setTimeout(finishNow, 250);
    }
  }

  window.addEventListener("error", function (ev) {
    recordError(ev.message || (ev.error && ev.error.message) || "Runtime error");
  });
  window.addEventListener("unhandledrejection", function (ev) {
    var r = ev.reason;
    recordError((r && r.message) || String(r || "Unhandled promise rejection"));
  });

  var origConsoleError = console.error;
  console.error = function () {
    try {
      var parts = Array.prototype.slice.call(arguments).map(function (a) {
        return typeof a === "string" ? a : JSON.stringify(a);
      });
      recordError("console.error: " + parts.join(" "));
    } catch (_) {
      recordError("console.error");
    }
    if (origConsoleError) return origConsoleError.apply(console, arguments);
  };

  function tick() {
    frames += 1;
    if (!sent) requestAnimationFrame(tick);
  }
  requestAnimationFrame(tick);

  function capturePortrait() {
    if (kind !== "game") return null;
    try {
      var src = document.querySelector("canvas");
      if (!src || !src.width || !src.height) return null;
      var out = document.createElement("canvas");
      out.width = 240;
      out.height = 240;
      var ctx = out.getContext("2d");
      if (!ctx) return null;
      ctx.drawImage(src, 0, 0, out.width, out.height);
      var webp = out.toDataURL("image/webp", 0.82);
      if (webp && webp.indexOf("data:image/webp") === 0) return webp;
      return out.toDataURL("image/png");
    } catch (_) {
      return null;
    }
  }

  function finishNow() {
    if (sent) return;
    sent = true;
    var ok = errors.length === 0 && frames > 0;
    var portrait = ok ? capturePortrait() : null;
    fetch("/api/probe", {
      method: "POST",
      credentials: "same-origin",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({
        trialId: trialId,
        candidate: candidate,
        kind: kind,
        ok: ok,
        errors: errors,
        frames: frames,
        portrait: portrait
      })
    }).catch(function () {});
  }

  setTimeout(finishNow, 3000);
})();
"#;

pub fn build_router(state: Arc<AppState>) -> Router {
    let api = Router::new()
        .route("/status", get(api_status))
        .route("/wish", post(api_wish))
        .route("/wish/stop", post(api_wish_stop))
        .route("/wish/answer", post(api_wish_answer))
        .route("/choose", post(api_choose))
        .route("/lives", get(api_lives))
        .route("/return", post(api_return))
        .route("/portrait/{life}", get(api_portrait))
        .route("/save", get(api_save_get).put(api_save_put))
        .route("/ask", post(api_ask))
        .route("/keeper", post(api_keeper))
        .route("/probe", post(api_probe))
        .route("/alive", post(api_alive))
        .route("/events", get(api_events));

    Router::new()
        .route("/", get(root_redirect))
        .route("/_auth", get(auth_exchange))
        .route("/_probe.js", get(serve_probe_js))
        .nest("/api", api)
        .route("/at/{id}", get(serve_at_root))
        .route("/at/{id}/", get(serve_at_root))
        .route("/at/{id}/{*rest}", get(serve_at_path))
        .fallback(get(serve_current_path))
        .layer(middleware::from_fn_with_state(
            state.clone(),
            play_security_middleware,
        ))
        .with_state(state)
}

async fn play_security_middleware(
    State(state): State<Arc<AppState>>,
    req: Request,
    next: Next,
) -> Response {
    let guard = &state.play_guard;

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
        let mut resp = (StatusCode::UNAUTHORIZED, "Session cookie required.").into_response();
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
    let next = q.next.as_deref().unwrap_or("/frame/");
    state.play_guard.build_auth_redirect(&q.token, next)
}

#[derive(Deserialize)]
struct RootQuery {
    #[serde(default)]
    token: Option<String>,
}

async fn root_redirect(State(state): State<Arc<AppState>>, Query(q): Query<RootQuery>) -> Response {
    if let Some(tok) = q.token {
        return state.play_guard.build_auth_redirect(&tok, "/frame/");
    }
    Redirect::to("/frame/").into_response()
}

async fn serve_probe_js() -> Response {
    (
        [(
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/javascript; charset=utf-8"),
        )],
        PROBE_JS,
    )
        .into_response()
}

async fn serve_at_root(Path(id): Path<String>) -> Response {
    Redirect::to(&format!("/at/{id}/game/")).into_response()
}

async fn serve_at_path(
    State(state): State<Arc<AppState>>,
    Path((id, _rest)): Path<(String, String)>,
    OriginalUri(orig): OriginalUri,
) -> Response {
    // Parse raw tail directly from OriginalUri to catch encoded traversal before router decoding.
    let prefix = format!("/at/{id}/");
    let raw_tail = match orig.path().strip_prefix(&prefix) {
        Some(t) => t,
        None => return (StatusCode::BAD_REQUEST, "Invalid path.").into_response(),
    };
    let clean_id = match normalize_http_subpath(&id, false) {
        Ok(i) if !i.contains('/') => i,
        _ => return (StatusCode::BAD_REQUEST, "Invalid identifier.").into_response(),
    };
    let effective_rel = match resolve_file_subpath(raw_tail) {
        Ok(p) => p,
        Err(_) => return (StatusCode::BAD_REQUEST, "Invalid path.").into_response(),
    };

    // Check life store first, then nursery candidate.
    let data = {
        let store = state.store.lock().unwrap();
        match store.read_life_file(&clean_id, &effective_rel) {
            Ok(Some(bytes)) => Ok(Some(bytes)),
            Ok(None) => store.read_candidate_file(&clean_id, &effective_rel),
            Err(e) => Err(e),
        }
    };

    let bytes = match data {
        Ok(Some(b)) => b,
        Ok(None) => return (StatusCode::NOT_FOUND, "Not found.").into_response(),
        Err(_) => return (StatusCode::FORBIDDEN, "Access denied.").into_response(),
    };

    let inject_probe = effective_rel.ends_with(".html")
        && (effective_rel.starts_with("game/") || effective_rel.starts_with("frame/"));
    build_asset_response(&effective_rel, bytes, inject_probe)
}

async fn serve_current_path(
    State(state): State<Arc<AppState>>,
    OriginalUri(orig): OriginalUri,
) -> Response {
    let raw = orig.path().trim_start_matches('/');
    let effective_rel = match resolve_file_subpath(raw) {
        Ok(p) => p,
        Err(_) => return (StatusCode::BAD_REQUEST, "Invalid path.").into_response(),
    };

    let data = {
        let store = state.store.lock().unwrap();
        let cur_id = store.current_life_id().to_string();
        store.read_life_file(&cur_id, &effective_rel)
    };

    let bytes = match data {
        Ok(Some(b)) => b,
        Ok(None) => return (StatusCode::NOT_FOUND, "Not found.").into_response(),
        Err(_) => return (StatusCode::FORBIDDEN, "Access denied.").into_response(),
    };

    let inject_probe = effective_rel.ends_with(".html") && effective_rel.starts_with("game/");
    build_asset_response(&effective_rel, bytes, inject_probe)
}

fn resolve_file_subpath(raw_tail: &str) -> Result<String, ()> {
    let wants_index = raw_tail.is_empty() || raw_tail.ends_with('/');
    let norm = normalize_http_subpath(raw_tail, wants_index).map_err(|_| ())?;
    if wants_index {
        if norm.is_empty() {
            Ok("frame/index.html".to_string())
        } else {
            Ok(format!("{norm}/index.html"))
        }
    } else {
        Ok(norm)
    }
}

fn build_asset_response(rel_path: &str, bytes: Vec<u8>, inject_probe: bool) -> Response {
    let content_type = content_type_for_path(rel_path);
    let body = if inject_probe {
        let html = String::from_utf8_lossy(&bytes);
        inject_probe_script(&html).into_bytes()
    } else {
        bytes
    };
    (
        [(header::CONTENT_TYPE, HeaderValue::from_static(content_type))],
        body,
    )
        .into_response()
}

pub fn inject_probe_script(html: &str) -> String {
    const TAG: &str = r#"<script src="/_probe.js"></script>"#;
    let lower = html.to_ascii_lowercase();
    if let Some(pos) = lower.find("<head>") {
        let idx = pos + "<head>".len();
        let mut out = String::with_capacity(html.len() + TAG.len() + 1);
        out.push_str(&html[..idx]);
        out.push_str(TAG);
        out.push_str(&html[idx..]);
        return out;
    }
    if let Some(pos) = lower.find("<head ")
        && let Some(end) = lower[pos..].find('>')
    {
        let idx = pos + end + 1;
        let mut out = String::with_capacity(html.len() + TAG.len() + 1);
        out.push_str(&html[..idx]);
        out.push_str(TAG);
        out.push_str(&html[idx..]);
        return out;
    }
    format!("{TAG}\n{html}")
}

fn content_type_for_path(path: &str) -> &'static str {
    let ext = path
        .rsplit('.')
        .next()
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    match ext.as_str() {
        "html" | "htm" => "text/html; charset=utf-8",
        "js" | "mjs" => "application/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "json" => "application/json; charset=utf-8",
        "wasm" => "application/wasm",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "webp" => "image/webp",
        "jpg" | "jpeg" => "image/jpeg",
        "woff2" => "font/woff2",
        "ttf" => "font/ttf",
        "md" | "txt" => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}

async fn api_status(State(state): State<Arc<AppState>>) -> Json<serde_json::Value> {
    let (life, limits, mind) = {
        let store = state.store.lock().unwrap();
        let life = store.current_life_id().to_string();
        let limits = store.load_limits().unwrap_or_default();
        let minds = store.load_minds().unwrap_or_default();
        let active_mind = minds.active.as_deref().and_then(|id| {
            minds
                .minds
                .iter()
                .find(|m| m.id == id)
                .map(|m| serde_json::json!({"name": m.name}))
        });
        (life, limits, active_mind)
    };
    let wish = {
        let coord = state.wish_coord.lock().await;
        coord.active.clone()
    };
    Json(serde_json::json!({
        "version": env!("CARGO_PKG_VERSION"),
        "life": life,
        "mind": mind,
        "wish": wish,
        "limits": limits,
        "mode": state.mode,
    }))
}

#[derive(Deserialize)]
struct WishBody {
    text: String,
    #[serde(default = "default_litter")]
    litter: u8,
    #[serde(default, rename = "fromGame")]
    from_game: bool,
}

fn default_litter() -> u8 {
    1
}

async fn api_wish(State(state): State<Arc<AppState>>, Json(body): Json<WishBody>) -> Response {
    let text = body.text.trim().to_string();
    if text.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({"error": "Wish text must not be empty."})),
        )
            .into_response();
    }
    if body.from_game {
        let limit = {
            let store = state.store.lock().unwrap();
            store.load_limits().unwrap_or_default().game_wishes_per_hour
        };
        let allowed = {
            let mut rl = state.rate_limits.lock().unwrap();
            rl.try_consume_game_wish(limit)
        };
        if !allowed {
            return (
                StatusCode::TOO_MANY_REQUESTS,
                Json(serde_json::json!({"error": "Game-started wishes are disabled or at their hourly limit."})),
            )
                .into_response();
        }
    }

    let id = enqueue_wish(&state, text, body.litter).await;
    Json(serde_json::json!({"wish": id})).into_response()
}

#[derive(Deserialize)]
struct WishIdBody {
    #[serde(default)]
    wish: String,
}

async fn api_wish_stop(
    State(state): State<Arc<AppState>>,
    Json(body): Json<WishIdBody>,
) -> Json<serde_json::Value> {
    let stopped = stop_wish(&state, &body.wish).await;
    Json(serde_json::json!({"stopped": stopped}))
}

#[derive(Deserialize)]
struct WishAnswerBody {
    #[serde(default)]
    wish: String,
    text: String,
}

async fn api_wish_answer(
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
struct ChooseBody {
    #[serde(default)]
    wish: String,
    life: String,
}

async fn api_choose(State(state): State<Arc<AppState>>, Json(body): Json<ChooseBody>) -> Response {
    match choose_litter(&state, &body.wish, body.life).await {
        Ok(()) => Json(serde_json::json!({"ok": true})).into_response(),
        Err(e) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({"error": e})),
        )
            .into_response(),
    }
}

async fn api_lives(State(state): State<Arc<AppState>>) -> Json<serde_json::Value> {
    let summaries = {
        let store = state.store.lock().unwrap();
        store.list_summaries()
    };
    Json(serde_json::json!(summaries))
}

#[derive(Deserialize)]
struct ReturnBody {
    life: String,
}

async fn api_return(State(state): State<Arc<AppState>>, Json(body): Json<ReturnBody>) -> Response {
    let res = {
        let mut store = state.store.lock().unwrap();
        store.set_current_life(&body.life, true)
    };
    match res {
        Ok(()) => {
            state.emit(
                "returned",
                serde_json::json!({
                    "life": body.life,
                    "reloadFrame": true
                }),
            );
            Json(serde_json::json!({"ok": true, "life": body.life})).into_response()
        }
        Err(e) => (StatusCode::NOT_FOUND, Json(serde_json::json!({"error": e}))).into_response(),
    }
}

async fn api_portrait(State(state): State<Arc<AppState>>, Path(life): Path<String>) -> Response {
    let res = {
        let store = state.store.lock().unwrap();
        store.load_portrait(&life)
    };
    match res {
        Ok(Some((bytes, mime))) => (
            [(header::CONTENT_TYPE, HeaderValue::from_static(mime))],
            bytes,
        )
            .into_response(),
        Ok(None) => (StatusCode::NOT_FOUND, "No portrait.").into_response(),
        Err(_) => (StatusCode::BAD_REQUEST, "Invalid life id.").into_response(),
    }
}

#[derive(Deserialize)]
struct SaveQuery {
    #[serde(default)]
    life: Option<String>,
}

async fn api_save_get(State(state): State<Arc<AppState>>, Query(q): Query<SaveQuery>) -> Response {
    let res = {
        let store = state.store.lock().unwrap();
        let target = q
            .life
            .unwrap_or_else(|| store.current_life_id().to_string());
        store.load_world_state(&target)
    };
    match res {
        Ok(Some(bytes)) => (
            [(
                header::CONTENT_TYPE,
                HeaderValue::from_static("application/octet-stream"),
            )],
            bytes,
        )
            .into_response(),
        Ok(None) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => (StatusCode::BAD_REQUEST, e).into_response(),
    }
}

async fn api_save_put(State(state): State<Arc<AppState>>, body: axum::body::Bytes) -> Response {
    if body.len() > 32 * 1024 * 1024 {
        return (StatusCode::PAYLOAD_TOO_LARGE, "Save exceeds 32 MiB limit.").into_response();
    }
    let res = {
        let store = state.store.lock().unwrap();
        let cur = store.current_life_id().to_string();
        store.save_world_state(&cur, &body)
    };
    notify_save_completed(&state).await;
    match res {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e).into_response(),
    }
}

#[derive(Deserialize)]
struct AskBody {
    #[serde(default)]
    system: String,
    prompt: String,
}

async fn api_ask(State(state): State<Arc<AppState>>, Json(body): Json<AskBody>) -> Response {
    let limits = {
        let store = state.store.lock().unwrap();
        store.load_limits().unwrap_or_default()
    };

    if body.prompt.chars().count() + body.system.chars().count() > limits.ask_max_chars {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({"error": "Prompt exceeds configured character limit."})),
        )
            .into_response();
    }

    let allowed = {
        let mut rl = state.rate_limits.lock().unwrap();
        rl.try_consume_ask(limits.ask_per_hour)
    };
    if !allowed {
        return (
            StatusCode::TOO_MANY_REQUESTS,
            Json(serde_json::json!({"error": "Hourly limit for in-game mind questions reached."})),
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

    let (chunk_tx, chunk_rx) = mpsc::channel::<String>(32);
    let client = state.http_client.clone();
    let req = MindRequest {
        system: body.system,
        messages: vec![ChatMessage {
            role: MessageRole::User,
            content: body.prompt,
        }],
    };
    tokio::spawn(async move {
        let _ = stream_mind(
            &client,
            &cfg,
            api_key.as_deref(),
            &req,
            CancellationToken::new(),
            chunk_tx,
        )
        .await;
    });

    let stream = ReceiverStream::new(chunk_rx);
    let byte_stream = tokio_stream::StreamExt::map(stream, Ok::<String, Infallible>);
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "text/plain; charset=utf-8")
        .body(Body::from_stream(byte_stream))
        .unwrap()
}

#[derive(Deserialize)]
struct KeeperBody {
    #[serde(default = "default_keeper_page")]
    page: String,
}

fn default_keeper_page() -> String {
    "minds".to_string()
}

async fn api_keeper(
    State(state): State<Arc<AppState>>,
    Json(body): Json<KeeperBody>,
) -> Json<serde_json::Value> {
    let url = state.keeper_auth_url(&body.page);
    let opened = state.window_control.open_keeper_url(url);
    Json(serde_json::json!({"opened": opened}))
}

async fn api_probe(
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

async fn api_alive(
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

async fn api_events(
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
            serde_json::json!({"life": store.current_life_id()})
        };
        let _ = tx
            .send(Ok(Event::default()
                .event("status")
                .data(initial.to_string())))
            .await;

        loop {
            match rx.recv().await {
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
