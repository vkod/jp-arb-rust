//! Axum integration tests for the Command Deck REST surface.

use axum::body::Body;
use axum::http::{Request, StatusCode};
use chrono::Utc;
use http_body_util::BodyExt;
use jp_arb_rust::config::Config;
use jp_arb_rust::engine::{scan_once, AppState};
use jp_arb_rust::types::{Exchange, OrderBook, Pair, PriceLevel};
use jp_arb_rust::web;
use serde_json::json;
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

async fn json_send(
    app: axum::Router,
    method: &str,
    path: &str,
    body: serde_json::Value,
) -> (StatusCode, serde_json::Value) {
    let response = app
        .oneshot(
            Request::builder()
                .method(method)
                .uri(path)
                .header("content-type", "application/json")
                .body(Body::from(serde_json::to_vec(&body).unwrap()))
                .unwrap(),
        )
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
    assert!(dash["settings"]["trade_size_jpy"].as_f64().is_some());
    assert!(dash.get("pause_reason").is_some());

    let (status, _) = json_get(app.clone(), "/api/opportunities").await;
    assert_eq!(status, StatusCode::OK);
    let (status, _) = json_get(app.clone(), "/api/trades").await;
    assert_eq!(status, StatusCode::OK);

    let html = app
        .clone()
        .oneshot(Request::builder().uri("/").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(html.status(), StatusCode::OK);
    let html_bytes = html.into_body().collect().await.unwrap().to_bytes();
    let html_text = String::from_utf8_lossy(&html_bytes);
    assert!(html_text.contains("Live Controls"));
    assert!(html_text.contains("Pause Paper"));
    assert!(html_text.contains("data-i18n=\"colSize\""));
    assert!(html_text.contains("m3_ui_lang") || html_text.contains("/i18n.js"));

    let i18n = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/i18n.js")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(i18n.status(), StatusCode::OK);
    let i18n_bytes = i18n.into_body().collect().await.unwrap().to_bytes();
    let i18n_text = String::from_utf8_lossy(&i18n_bytes);
    assert!(i18n_text.contains("ペーパーモード"));
    assert!(i18n_text.contains("片足約定"));
    assert!(i18n_text.contains("colSize: \"Size\""));
    assert!(i18n_text.contains("colSize: \"取引額\""));
}

fn eth_book(exchange: Exchange, bid: f64, ask: f64) -> OrderBook {
    OrderBook {
        exchange,
        pair: Pair::EthJpy,
        bids: vec![PriceLevel {
            price: bid,
            qty: 50.0,
        }],
        asks: vec![PriceLevel {
            price: ask,
            qty: 50.0,
        }],
        updated_at: Utc::now(),
        sequence: None,
    }
}

#[tokio::test]
async fn state_log_includes_size_jpy_for_fills_and_opportunities() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("log-size-api.sqlite");
    let mut config = test_config(&db);
    // Default API fixture seeds ¥500k coin across 10 pairs, which is too thin
    // for a ¥50k ETH clip on the sell venue.
    config.start_coin_jpy_per_exchange = 1_000_000.0;
    let state = AppState::new(config).unwrap();
    state
        .sink()
        .publish_book(eth_book(Exchange::Coincheck, 249_900.0, 250_000.0));
    state
        .sink()
        .publish_book(eth_book(Exchange::GmoCoin, 252_000.0, 252_100.0));
    scan_once(&state).await.unwrap();

    let app = web::router(state.clone());
    let (status, dash) = json_get(app, "/api/state").await;
    assert_eq!(status, StatusCode::OK);
    let log = dash["log"].as_array().expect("log array");
    assert!(!log.is_empty(), "scan should populate the opportunity log");

    let fill = log
        .iter()
        .find(|row| row["result"] == "PAPER FILL")
        .expect("paper fill row");
    let fill_size = fill["size_jpy"].as_f64().expect("paper fill size_jpy");
    let trade_buy = dash["trades"]
        .as_array()
        .and_then(|rows| rows.last())
        .and_then(|row| row["buy_jpy"].as_f64())
        .expect("paper trade buy_jpy");
    assert!((fill_size - trade_buy).abs() < 1e-6);
    assert!(fill["qty"].as_f64().unwrap() > 0.0);

    let opportunity = log
        .iter()
        .find(|row| row["result"] == "WATCH" || row["result"] == "BELOW FEES")
        .expect("opportunity log row");
    assert!(opportunity["size_jpy"].as_f64().unwrap() > 0.0);
    assert!(opportunity["qty"].as_f64().unwrap() > 0.0);
    assert!(opportunity.get("dynamically_sized").is_some());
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

#[tokio::test]
async fn settings_get_put_reset_and_validation() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("settings-api.sqlite");
    let state = AppState::new(test_config(&db)).unwrap();
    let app = web::router(state.clone());

    let (status, body) = json_get(app.clone(), "/api/settings").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["settings"]["trade_size_jpy"], 50_000.0);
    assert_eq!(body["settings"]["min_trade_jpy"], 1_500.0);
    assert_eq!(body["defaults"]["min_trade_jpy"], 1_500.0);
    assert_eq!(body["defaults"]["cooldown_ms"], 2_500);
    assert!(body["pause_reason"].is_null());

    let (status, saved) = json_send(
        app.clone(),
        "PUT",
        "/api/settings",
        json!({
            "trade_size_jpy": 75_000.0,
            "min_net_bps": 2.5,
            "fee_mode": "MakerTaker",
            "binance_bnb_discount": true,
            "cooldown_ms": 1_000,
            "stale_secs": 8,
            "paper_paused": false,
            "daily_max_loss_jpy": 15_000.0,
            "start_jpy_per_exchange": 400_000.0,
            "start_coin_jpy_per_exchange": 350_000.0
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(saved["settings"]["trade_size_jpy"], 75_000.0);
    assert_eq!(saved["settings"]["fee_mode"], "MakerTaker");
    assert_eq!(state.settings().trade_size_jpy, 75_000.0);

    let (status, posted) = json_send(
        app.clone(),
        "POST",
        "/api/settings",
        json!({ "min_net_bps": 4.0 }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(posted["settings"]["min_net_bps"], 4.0);
    assert_eq!(posted["settings"]["trade_size_jpy"], 75_000.0);

    let (status, bad) = json_send(
        app.clone(),
        "PUT",
        "/api/settings",
        json!({ "trade_size_jpy": 99.0 }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(bad["ok"], false);
    assert!(bad["errors"]
        .as_array()
        .unwrap()
        .iter()
        .any(|e| e["field"] == "trade_size_jpy"));

    let (status, yen100) = json_send(
        app.clone(),
        "PUT",
        "/api/settings",
        json!({ "trade_size_jpy": 100.0, "max_trade_jpy": 100.0, "min_trade_jpy": 100.0 }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(yen100["settings"]["trade_size_jpy"], 100.0);

    let (status, bad_min) = json_send(
        app.clone(),
        "PUT",
        "/api/settings",
        json!({ "min_trade_jpy": 50.0 }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(bad_min["errors"]
        .as_array()
        .unwrap()
        .iter()
        .any(|e| e["field"] == "min_trade_jpy"));

    let (status, bad_min_vs_size) = json_send(
        app.clone(),
        "PUT",
        "/api/settings",
        json!({ "trade_size_jpy": 1_000.0, "min_trade_jpy": 1_500.0 }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(bad_min_vs_size["errors"]
        .as_array()
        .unwrap()
        .iter()
        .any(|e| e["field"] == "min_trade_jpy"));

    let (status, saved_min) = json_send(
        app.clone(),
        "PUT",
        "/api/settings",
        json!({ "trade_size_jpy": 50_000.0, "max_trade_jpy": 50_000.0, "min_trade_jpy": 2_000.0 }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(saved_min["settings"]["min_trade_jpy"], 2_000.0);

    let (status, bad_loss) = json_send(
        app.clone(),
        "PUT",
        "/api/settings",
        json!({ "daily_max_loss_jpy": 0.0 }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(bad_loss["errors"]
        .as_array()
        .unwrap()
        .iter()
        .any(|e| e["field"] == "daily_max_loss_jpy"));

    let (status, fee) = json_send(
        app.clone(),
        "POST",
        "/api/fee-mode",
        json!({ "fee_mode": "TakerTaker" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(fee["fee_mode"], "TakerTaker");
    assert_eq!(state.fee_mode(), jp_arb_rust::types::FeeMode::TakerTaker);

    let (status, reset) = json_send(app.clone(), "POST", "/api/settings/reset", json!({})).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(reset["settings"]["trade_size_jpy"], 50_000.0);
    assert_eq!(reset["settings"]["min_trade_jpy"], 1_500.0);
    assert_eq!(reset["settings"]["fee_mode"], "TakerTaker");

    drop(app);
    drop(state);
    let reopened = AppState::new(test_config(&db)).unwrap();
    assert_eq!(reopened.settings().trade_size_jpy, 50_000.0);
}

#[tokio::test]
async fn fee_mode_persists_across_reopen() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("fee-persist.sqlite");
    {
        let state = AppState::new(test_config(&db)).unwrap();
        let app = web::router(state);
        let (status, _) = json_send(
            app,
            "POST",
            "/api/fee-mode",
            json!({ "fee_mode": "MakerTaker" }),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
    }
    let state = AppState::new(test_config(&db)).unwrap();
    assert_eq!(state.fee_mode(), jp_arb_rust::types::FeeMode::MakerTaker);
}
