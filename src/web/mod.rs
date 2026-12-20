//! Axum server: Command Deck HTML, REST snapshots, and `/ws` live frames.
//!
//! The dashboard is compiled into the binary with [`include_str!`], so
//! `cargo run --release` is enough — there is no separate Node front-end.
//! Browsers open `/ws` and receive a JSON [`DashboardState`] every ~300 ms.
//! REST endpoints exist for curl, tests, and clients that cannot hold a socket.

use crate::engine::AppState;
use crate::live::ArmBody;
use crate::settings::SettingsPatch;
use crate::types::FeeMode;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::State;
use axum::http::{header, StatusCode};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use tower_http::cors::CorsLayer;
use tracing::{info, warn};

const INDEX_HTML: &str = include_str!("static/index.html");
const STYLES_CSS: &str = include_str!("static/styles.css");
const APP_JS: &str = include_str!("static/app.js");

/// Build the application router.
pub fn router(state: AppState) -> Router {
    Router::new()
        .route("/", get(index))
        .route("/favicon.ico", get(favicon))
        .route("/styles.css", get(styles))
        .route("/app.js", get(script))
        .route("/api/state", get(api_state))
        .route("/api/opportunities", get(api_opportunities))
        .route("/api/trades", get(api_trades))
        .route("/api/health", get(api_health))
        .route("/api/paper/reset", post(api_paper_reset))
        .route("/api/fee-mode", post(api_fee_mode))
        .route(
            "/api/settings",
            get(api_settings_get).post(api_settings_post),
        )
        .route("/api/live/arm", post(api_live_arm))
        .route("/api/live/disarm", post(api_live_disarm))
        .route("/api/live/kill", post(api_live_kill))
        .route("/api/live/orders", get(api_live_orders))
        .route("/api/live/sync-balances", post(api_live_sync_balances))
        .route("/ws", get(ws_upgrade))
        .layer(CorsLayer::permissive())
        .with_state(state)
}

/// Bind `config.bind:config.port` and serve until the process is stopped.
pub async fn serve(state: AppState) -> anyhow::Result<()> {
    let config = state.config();
    let addr = format!("{}:{}", config.bind, config.port);
    let listener = tokio::net::TcpListener::bind(&addr).await?;
    info!(%addr, "Command Deck listening");
    axum::serve(listener, router(state)).await?;
    Ok(())
}

async fn index() -> Html<&'static str> {
    Html(INDEX_HTML)
}

async fn favicon() -> impl IntoResponse {
    (
        [(header::CONTENT_TYPE, "image/svg+xml")],
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 32 32"><rect width="32" height="32" rx="8" fill="#6366F1"/><text x="16" y="22" text-anchor="middle" font-size="16" fill="#0B1120" font-family="sans-serif">¥</text></svg>"##,
    )
}

async fn styles() -> impl IntoResponse {
    (
        [(header::CONTENT_TYPE, "text/css; charset=utf-8")],
        STYLES_CSS,
    )
}

async fn script() -> impl IntoResponse {
    (
        [(
            header::CONTENT_TYPE,
            "application/javascript; charset=utf-8",
        )],
        APP_JS,
    )
}

async fn api_state(State(state): State<AppState>) -> impl IntoResponse {
    Json(state.dashboard_state().await)
}

async fn api_opportunities(State(state): State<AppState>) -> impl IntoResponse {
    Json(state.opportunities())
}

async fn api_trades(State(state): State<AppState>) -> impl IntoResponse {
    Json(state.trades())
}

async fn api_health(State(state): State<AppState>) -> impl IntoResponse {
    Json(state.health().await)
}

async fn api_paper_reset(State(state): State<AppState>) -> impl IntoResponse {
    state.reset_paper().await;
    Json(serde_json::json!({"ok": true}))
}

#[derive(Debug, Deserialize)]
struct FeeModeBody {
    fee_mode: String,
}

async fn api_fee_mode(State(state): State<AppState>, Json(body): Json<FeeModeBody>) -> Response {
    match FeeMode::parse_label(&body.fee_mode) {
        Some(mode) => {
            state.set_fee_mode(mode);
            Json(serde_json::json!({"ok": true, "fee_mode": mode})).into_response()
        }
        None => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({"ok": false, "error": "unknown fee_mode"})),
        )
            .into_response(),
    }
}

async fn api_settings_get(State(state): State<AppState>) -> impl IntoResponse {
    Json(state.settings())
}

async fn api_settings_post(
    State(state): State<AppState>,
    Json(patch): Json<SettingsPatch>,
) -> Response {
    match state.update_settings(&patch) {
        Ok(settings) => Json(serde_json::json!({"ok": true, "settings": settings})).into_response(),
        Err(err) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({"ok": false, "error": err.to_string()})),
        )
            .into_response(),
    }
}

async fn api_live_arm(State(state): State<AppState>, Json(body): Json<ArmBody>) -> Response {
    match state.live().arm(&body.confirm) {
        Ok(()) => Json(state.live().dashboard()).into_response(),
        Err(err) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({"ok": false, "error": err.to_string()})),
        )
            .into_response(),
    }
}

async fn api_live_disarm(State(state): State<AppState>) -> impl IntoResponse {
    state.live().disarm("manual disarm");
    Json(state.live().dashboard())
}

async fn api_live_kill(State(state): State<AppState>) -> impl IntoResponse {
    let _ = state.live().kill("kill switch").await;
    Json(state.live().dashboard())
}

async fn api_live_orders(State(state): State<AppState>) -> impl IntoResponse {
    Json(state.live_orders())
}

async fn api_live_sync_balances(State(state): State<AppState>) -> impl IntoResponse {
    state.live().sync_balances().await;
    Json(state.live().dashboard())
}

async fn ws_upgrade(ws: WebSocketUpgrade, State(state): State<AppState>) -> impl IntoResponse {
    ws.on_upgrade(move |socket| ws_session(socket, state))
}

async fn ws_session(mut socket: WebSocket, state: AppState) {
    let mut rx = state.subscribe_dashboard();
    // Push the latest snapshot immediately so the first paint is not blank.
    if let Ok(text) = serde_json::to_string(&state.dashboard_state().await) {
        if socket.send(Message::Text(text)).await.is_err() {
            return;
        }
    }
    loop {
        tokio::select! {
            incoming = socket.recv() => {
                match incoming {
                    Some(Ok(Message::Close(_))) | None => break,
                    Some(Ok(Message::Ping(p))) => {
                        if socket.send(Message::Pong(p)).await.is_err() {
                            break;
                        }
                    }
                    Some(Ok(_)) => {}
                    Some(Err(err)) => {
                        warn!(error = %err, "dashboard websocket error");
                        break;
                    }
                }
            }
            frame = rx.recv() => {
                match frame {
                    Ok(state_frame) => {
                        match serde_json::to_string(&state_frame) {
                            Ok(text) => {
                                if socket.send(Message::Text(text)).await.is_err() {
                                    break;
                                }
                            }
                            Err(err) => warn!(error = %err, "serialize dashboard frame"),
                        }
                    }
                    Err(broadcast_err) => {
                        // Lagged clients simply skip to the next frame.
                        if matches!(broadcast_err, tokio::sync::broadcast::error::RecvError::Closed) {
                            break;
                        }
                    }
                }
            }
        }
    }
}
