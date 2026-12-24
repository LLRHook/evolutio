mod api;
mod pages;

use std::sync::Arc;

use axum::Router;
use axum::extract::{DefaultBodyLimit, Request, State};
use axum::http::StatusCode;
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Redirect, Response};
use axum::routing::{get, post};

use crate::AppState;
use crate::security::OriginGuard;
use crate::seeds::MAX_SEED_COMPRESSED_BYTES;

pub fn build_router(state: Arc<AppState>) -> Router {
    let api_router = Router::new()
        .route("/done", post(api::api_done))
        .route("/open-external", post(api::api_open_external))
        .route("/minds", get(api::api_minds_list))
        .route("/minds/discover", get(api::api_minds_discover))
        .route("/minds/models", post(api::api_minds_models))
        .route("/minds/add", post(api::api_minds_add))
        .route("/minds/update", post(api::api_minds_update))
        .route("/minds/select", post(api::api_minds_select))
        .route("/minds/remove", post(api::api_minds_remove))
        .route("/minds/test", post(api::api_minds_test))
        .route(
            "/limits",
            get(api::api_limits_get).post(api::api_limits_set),
        )
        .route("/recovery", get(api::api_recovery_list))
        .route("/recovery/portrait/{life}", get(api::api_recovery_portrait))
        .route("/recovery/return", post(api::api_recovery_return))
        .route(
            "/recovery/restore-moment",
            post(api::api_recovery_restore_moment),
        )
        .route("/core", get(api::api_core_status))
        .route("/core/decide", post(api::api_core_decide))
        .route(
            "/core/install-toolchain",
            post(api::api_core_install_toolchain),
        )
        .route("/core/revert", post(api::api_core_revert))
        .route("/core/activate", post(api::api_core_activate))
        .route("/core/dismiss-upgrade", post(api::api_core_dismiss_upgrade))
        .route("/seeds/info", get(api::api_seeds_info))
        .route("/seeds/export", post(api::api_seeds_export))
        .route(
            "/seeds/inspect",
            post(api::api_seeds_inspect)
                .layer(DefaultBodyLimit::max(MAX_SEED_COMPRESSED_BYTES + 1024)),
        )
        .route(
            "/seeds/grow",
            post(api::api_seeds_grow)
                .layer(DefaultBodyLimit::max(MAX_SEED_COMPRESSED_BYTES + 1024)),
        )
        .layer(middleware::from_fn_with_state(
            state.clone(),
            keeper_api_auth_middleware,
        ));

    Router::new()
        .route("/", get(|| async { Redirect::to("/minds") }))
        .route("/keeper.css", get(pages::serve_css))
        .route("/keeper.js", get(pages::serve_js))
        .route("/fonts/FamiljenGrotesk.woff2", get(pages::serve_font))
        .route("/fonts/OFL.txt", get(pages::serve_font_license))
        .route("/license", get(pages::serve_license))
        .route(
            "/third-party-licenses",
            get(pages::serve_third_party_licenses),
        )
        .route("/minds", get(pages::page_minds))
        .route("/limits", get(pages::page_limits))
        .route("/recovery", get(pages::page_recovery))
        .route("/seeds", get(pages::page_seeds))
        .route("/core", get(pages::page_core))
        .nest("/api", api_router)
        .layer(middleware::from_fn_with_state(
            state.clone(),
            keeper_security_middleware,
        ))
        .with_state(state)
}

/// Applies strict Host, Origin, Service-Worker refusal, and security headers to every keeper route.
/// Static pages hold no private data and use ZERO cookies (B18).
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

    if OriginGuard::is_service_worker_request(req.headers()) {
        let mut resp = (StatusCode::FORBIDDEN, "Service workers are not allowed.").into_response();
        guard.apply_security_headers(resp.headers_mut());
        return resp;
    }

    let mut resp = next.run(req).await;
    guard.apply_security_headers(resp.headers_mut());
    resp
}

/// Enforces the `X-Evolutio-Keeper` header token on every keeper `/api/*` endpoint.
async fn keeper_api_auth_middleware(
    State(state): State<Arc<AppState>>,
    req: Request,
    next: Next,
) -> Response {
    if !state.keeper_guard.verify_keeper_header(req.headers()) {
        let mut resp = (StatusCode::UNAUTHORIZED, "Keeper token required.").into_response();
        state
            .keeper_guard
            .apply_security_headers(resp.headers_mut());
        return resp;
    }
    next.run(req).await
}
