pub mod api;
pub mod assets;

use std::sync::Arc;

use axum::Router;
use axum::extract::{DefaultBodyLimit, Query, Request, State};
use axum::http::{HeaderMap, Method, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Redirect, Response};
use axum::routing::{get, post};
use serde::Deserialize;

use crate::AppState;
use crate::security::OriginGuard;

const MAX_SAVE_BODY_BYTES: usize = 64 * 1024 * 1024; // 64 MiB

pub fn build_router(state: Arc<AppState>) -> Router {
    let save_route = Router::new()
        .route("/save", get(api::api_save_get).put(api::api_save_put))
        .layer(DefaultBodyLimit::max(MAX_SAVE_BODY_BYTES));

    let api_router = Router::new()
        .route("/status", get(api::api_status))
        .route("/wish", post(api::api_wish))
        .route("/wish/stop", post(api::api_wish_stop))
        .route("/wish/answer", post(api::api_wish_answer))
        .route("/choose", post(api::api_choose))
        .route("/birth", post(api::api_birth))
        .route("/save/answer", post(api::api_save_answer))
        .route("/save/reply", post(api::api_save_answer))
        .route(
            "/held-wish",
            get(api::api_held_wish_get)
                .put(api::api_held_wish_put)
                .delete(api::api_held_wish_delete),
        )
        .route("/lives", get(api::api_lives))
        .route("/rules", get(api::api_rules))
        .route("/return", post(api::api_return))
        .route("/portrait", axum::routing::put(api::api_portrait_put))
        .route("/portrait/{life}", get(api::api_portrait))
        .route("/ask", post(api::api_ask))
        .route("/keeper", post(api::api_keeper))
        .route("/core-fallback-ack", post(api::api_core_fallback_ack))
        .route("/probe", post(api::api_probe))
        .route("/alive", post(api::api_alive))
        .route("/events", get(api::api_events))
        .merge(save_route);

    Router::new()
        .route("/", get(root_redirect))
        .route("/_auth", get(auth_exchange))
        .route("/_probe.js", get(assets::serve_probe_js))
        .route("/_frame_guard.js", get(assets::serve_frame_guard_js))
        .nest("/api", api_router)
        .route("/at/{id}", get(assets::serve_at_root))
        .route("/at/{id}/", get(assets::serve_at_root))
        .route("/at/{id}/{*rest}", get(assets::serve_at_path))
        .fallback(get(assets::serve_current_path))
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

    // B15: Refuse Service Worker script registrations outright.
    if OriginGuard::is_service_worker_request(req.headers()) {
        let mut resp = (StatusCode::FORBIDDEN, "Service workers are not allowed.").into_response();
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
    #[serde(default)]
    cleared: Option<u8>,
}

async fn auth_exchange(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(q): Query<AuthQuery>,
) -> Response {
    let next = q.next.as_deref().unwrap_or("/frame/");
    state
        .play_guard
        .build_auth_redirect(&q.token, next, &headers, q.cleared == Some(1))
}

#[derive(Deserialize)]
struct RootQuery {
    #[serde(default)]
    token: Option<String>,
}

async fn root_redirect(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(q): Query<RootQuery>,
) -> Response {
    if let Some(tok) = q.token {
        return state
            .play_guard
            .build_auth_redirect(&tok, "/frame/", &headers, false);
    }
    Redirect::to("/frame/").into_response()
}
