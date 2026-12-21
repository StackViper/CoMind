//! Router assembly and serving.

use std::net::SocketAddr;
use std::sync::Arc;

use axum::extract::DefaultBodyLimit;
use axum::routing::{delete, get, post};
use axum::{Router, middleware};
use rmcp::transport::streamable_http_server::session::never::NeverSessionManager;
use rmcp::transport::streamable_http_server::{StreamableHttpServerConfig, StreamableHttpService};
use sqlx::PgPool;
use tokio::net::TcpListener;
use tower_http::trace::TraceLayer;

use crate::api;
use crate::auth::{SeenThrottle, require_auth};
use crate::config::Config;
use crate::events::{BroadcastSink, ContextEventSink};
use crate::mcp::ComindMcp;
use crate::ratelimit::RateLimiter;

#[derive(Clone)]
pub struct AppState {
    pub pool: PgPool,
    pub config: Arc<Config>,
    pub limiter: Arc<RateLimiter>,
    pub events: Arc<dyn ContextEventSink>,
    pub(crate) seen: Arc<SeenThrottle>,
}

impl AppState {
    pub fn new(pool: PgPool, config: Config) -> Self {
        Self {
            pool,
            config: Arc::new(config),
            limiter: Arc::new(RateLimiter::default()),
            events: Arc::new(BroadcastSink::new()),
            seen: Arc::new(SeenThrottle::default()),
        }
    }
}

pub fn router(state: AppState) -> Router {
    let mut mcp_config = StreamableHttpServerConfig::default()
        .with_legacy_session_mode(false)
        .with_json_response(true)
        .with_max_request_body_bytes(512 * 1024);
    mcp_config = if state.config.allowed_hosts.is_empty() {
        mcp_config.disable_allowed_hosts()
    } else {
        mcp_config.with_allowed_hosts(state.config.allowed_hosts.clone())
    };
    let mcp_state = state.clone();
    let mcp = StreamableHttpService::new(
        move || Ok(ComindMcp::new(mcp_state.clone())),
        Arc::new(NeverSessionManager::default()),
        mcp_config,
    );

    let authed = Router::new()
        .route("/api/v1/me", get(api::me))
        .route("/api/v1/agents/current", delete(api::revoke_agent))
        .route("/api/v1/invites", post(api::create_invite))
        .route("/api/v1/members/{handle}", delete(api::remove_member))
        .route(
            "/api/v1/projects",
            get(api::list_projects).post(api::create_project),
        )
        .route("/api/v1/project-members", post(api::add_project_member))
        .route("/api/v1/digest", get(api::digest))
        .route("/api/v1/hints", get(api::hints))
        .route("/api/v1/teammates", get(api::teammates))
        .route("/api/v1/context", get(api::list_context).post(api::share))
        .route("/api/v1/context/{id}", delete(api::delete_context))
        .route("/api/v1/ask", post(api::ask))
        .route("/api/v1/events", get(api::events))
        .route(
            "/api/v1/requests",
            get(api::list_requests).post(api::create_request),
        )
        .route("/api/v1/requests/{id}", get(api::get_request))
        .route("/api/v1/requests/{id}/answer", post(api::answer_request))
        .route("/api/v1/requests/{id}/decision", post(api::decide_request))
        .nest_service("/mcp", mcp)
        .route_layer(middleware::from_fn_with_state(state.clone(), require_auth));

    Router::new()
        .route("/health", get(api::health))
        .route("/api/v1/teams", post(api::create_team))
        .route("/api/v1/join", post(api::join))
        .route("/join/{code}", get(api::join_page))
        .merge(authed)
        .layer(DefaultBodyLimit::max(256 * 1024))
        .layer(TraceLayer::new_for_http())
        .with_state(state)
}

/// Serves until the future resolves; exposes the client socket address for rate limiting.
pub async fn serve(
    listener: TcpListener,
    state: AppState,
    shutdown: impl std::future::Future<Output = ()> + Send + 'static,
) -> std::io::Result<()> {
    axum::serve(
        listener,
        router(state).into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(shutdown)
    .await
}
