//! Axum integration tests for the Command Deck REST surface.

use axum::body::Body;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use jp_arb_rust::config::Config;
use jp_arb_rust::engine::AppState;
use jp_arb_rust::web;
use tower::ServiceExt;

fn test_config(db: &std::path::Path) -> Config {
    Config {
        port: 0,
        bind: "127.0.0.1".into(),
        trade_size_jpy: 50_000.0,
        min_net_bps: 0.0,
        demo: true,
        db_path: db.to_path_buf(),
        start_jpy_per_exchange: 500_000.0,
        start_coin_jpy_per_exchange: 500_000.0,
        binance_bnb_discount: false,
        fee_mode: "TakerTaker".into(),
        stale_secs: 10,
        cooldown_ms: 2_500,
        live: false,
    }
}

async fn json_get(app: axum::Router, path: &str) -> (StatusCode, serde_json::Value) {
    let response = app
        .oneshot(Request::builder().uri(path).body(Body::empty()).unwrap())
        .await
        .unwrap();
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    let value = serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null);
    (status, value)
}

#[tokio::test]
async fn health_and_state_return_json() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("api.sqlite");
    let state = AppState::new(test_config(&db)).unwrap();
    let app = web::router(state);

    let (status, health) = json_get(app.clone(), "/api/health").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(health["demo"], true);
    assert_eq!(health["total_feeds"], 4);
    assert!(health["mode"].as_str().unwrap().contains("PAPER MODE"));

    let (status, dash) = json_get(app.clone(), "/api/state").await;
    assert_eq!(status, StatusCode::OK);
    assert!(dash["portfolio"]["exchanges"].as_array().unwrap().len() == 4);
    assert!(dash["fee_mode"].as_str().is_some());

    let (status, _) = json_get(app.clone(), "/api/opportunities").await;
    assert_eq!(status, StatusCode::OK);
    let (status, _) = json_get(app.clone(), "/api/trades").await;
    assert_eq!(status, StatusCode::OK);

    let html = app
        .oneshot(Request::builder().uri("/").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(html.status(), StatusCode::OK);
}

#[tokio::test]
async fn paper_reset_ok() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("reset.sqlite");
    let state = AppState::new(test_config(&db)).unwrap();
    let app = web::router(state);
    let response = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/paper/reset")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
}
