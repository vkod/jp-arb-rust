//! Live arming, execution, unhedged-leg, circuit-breaker, and kill-switch tests.

use axum::body::Body;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use jp_arb_rust::config::Config;
use jp_arb_rust::credentials::{CredentialStore, ExchangeCredentials};
use jp_arb_rust::engine::AppState;
use jp_arb_rust::execution::mock::{MockExecutionVenue, MockPlaceBehavior};
use jp_arb_rust::execution::{ExecutionVenue, VenueBalances};
use jp_arb_rust::live::{LiveOutcome, TrackedOrder, ARM_CONFIRM_TOKEN};
use jp_arb_rust::settings::RuntimeSettings;
use jp_arb_rust::storage::Store;
use jp_arb_rust::types::{Exchange, FeeMode, Pair, SpreadOpportunity};
use jp_arb_rust::web;
use std::collections::HashMap;
use std::sync::Arc;
use tower::ServiceExt;

fn test_config(db: &std::path::Path, live: bool) -> Config {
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
        cooldown_ms: 100,
        live,
    }
}

fn funded_coins() -> HashMap<String, f64> {
    HashMap::from([
        ("BTC".into(), 1.0),
        ("ETH".into(), 10.0),
        ("XRP".into(), 10_000.0),
        ("SOL".into(), 50.0),
        ("DOGE".into(), 50_000.0),
    ])
}

fn two_mocks() -> (
    MockExecutionVenue,
    MockExecutionVenue,
    HashMap<Exchange, Arc<dyn ExecutionVenue>>,
    CredentialStore,
) {
    let gmo =
        MockExecutionVenue::filling(Exchange::GmoCoin, 1_000_000.0, funded_coins(), 250_000.0);
    let bitbank =
        MockExecutionVenue::filling(Exchange::Bitbank, 1_000_000.0, funded_coins(), 251_000.0);
    let mut venues: HashMap<Exchange, Arc<dyn ExecutionVenue>> = HashMap::new();
    venues.insert(Exchange::GmoCoin, Arc::new(gmo.clone()));
    venues.insert(Exchange::Bitbank, Arc::new(bitbank.clone()));
    let mut creds = CredentialStore::empty();
    creds.insert(ExchangeCredentials {
        exchange: Exchange::GmoCoin,
        api_key: "gmo-key".into(),
        api_secret: "gmo-secret".into(),
        base_url: "http://127.0.0.1:9".into(),
    });
    creds.insert(ExchangeCredentials {
        exchange: Exchange::Bitbank,
        api_key: "bb-key".into(),
        api_secret: "bb-secret".into(),
        base_url: "http://127.0.0.1:9".into(),
    });
    (gmo, bitbank, venues, creds)
}

fn inject_fresh(state: &AppState) {
    for ex in [Exchange::GmoCoin, Exchange::Bitbank] {
        let mut bal = VenueBalances::empty(ex);
        bal.jpy_free = 1_000_000.0;
        bal.coins = funded_coins();
        state.live().inject_balances(bal);
    }
}

fn sample_opp() -> SpreadOpportunity {
    SpreadOpportunity {
        ts: chrono::Utc::now(),
        pair: Pair::EthJpy,
        buy_exchange: Exchange::GmoCoin,
        sell_exchange: Exchange::Bitbank,
        trade_size_jpy: 50_000.0,
        qty: 0.2,
        buy_vwap: 250_000.0,
        sell_vwap: 251_000.0,
        gross_pct: 0.4,
        fee_pct: 0.15,
        net_pct: 0.25,
        net_jpy: 125.0,
        fee_mode: FeeMode::TakerTaker,
        depth_ok: true,
        effective_trade_size_jpy: 50_000.0,
        dynamically_sized: false,
        rebalance_bonus_bps: 0.0,
        book_age_buffer_bps: 0.0,
        effective_min_net_bps: 0.0,
    }
}

async fn json_post(
    app: axum::Router,
    path: &str,
    body: serde_json::Value,
) -> (StatusCode, serde_json::Value) {
    let response = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(path)
                .header("content-type", "application/json")
                .body(Body::from(body.to_string()))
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
async fn boots_disarmed_and_rejects_arm_without_live_flag() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("arm-nolive.sqlite");
    let (_g, _b, venues, creds) = two_mocks();
    let state = AppState::with_live(test_config(&db, false), creds, venues).unwrap();
    assert!(!state.live().is_armed());
    let dash = state.dashboard_state().await;
    assert!(!dash.live.live_armed);
    assert_eq!(dash.live.mode, "PAPER");

    let app = web::router(state);
    let (status, body) = json_post(
        app,
        "/api/live/arm",
        serde_json::json!({"confirm": "ARM_LIVE"}),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(body["error"].as_str().unwrap().contains("--live"));
}

#[tokio::test]
async fn arm_requires_confirm_token_and_two_venues() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("arm-token.sqlite");
    let (_g, _b, venues, creds) = two_mocks();
    let state = AppState::with_live(test_config(&db, true), creds, venues).unwrap();
    assert!(!state.live().is_armed());

    let err = state.live().arm("please").unwrap_err();
    assert!(err.to_string().contains("ARM_LIVE"));

    let dir2 = tempfile::tempdir().unwrap();
    let db2 = dir2.path().join("arm-one.sqlite");
    let gmo =
        MockExecutionVenue::filling(Exchange::GmoCoin, 1_000_000.0, funded_coins(), 250_000.0);
    let mut venues = HashMap::new();
    venues.insert(Exchange::GmoCoin, Arc::new(gmo) as Arc<dyn ExecutionVenue>);
    let mut creds = CredentialStore::empty();
    creds.insert(ExchangeCredentials {
        exchange: Exchange::GmoCoin,
        api_key: "k".into(),
        api_secret: "s".into(),
        base_url: "http://127.0.0.1:9".into(),
    });
    let state = AppState::with_live(test_config(&db2, true), creds, venues).unwrap();
    let err = state.live().arm(ARM_CONFIRM_TOKEN).unwrap_err();
    assert!(err.to_string().contains("at least 2"));
}

#[tokio::test]
async fn happy_path_live_round_trip_persists() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("happy.sqlite");
    let (_g, _b, venues, creds) = two_mocks();
    let state = AppState::with_live(test_config(&db, true), creds, venues).unwrap();
    inject_fresh(&state);
    state.live().arm(ARM_CONFIRM_TOKEN).unwrap();
    assert!(state.live().is_armed());

    let settings = RuntimeSettings::default();
    let exec = state
        .live()
        .try_execute(&sample_opp(), &settings)
        .await
        .unwrap()
        .expect("execution");
    assert_eq!(exec.outcome, LiveOutcome::Filled);
    assert!(exec.buy_filled_qty > 0.0);
    assert!(exec.sell_filled_qty > 0.0);
    assert!(state.live().is_armed());

    let store = Store::open(&db).unwrap();
    let rows = store.recent_live_executions(10).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].outcome, LiveOutcome::Filled);
    assert!(rows[0].buy_order_id.is_some());
}

#[tokio::test]
async fn unhedged_leg_auto_disarms_and_alerts() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("unhedged.sqlite");
    let (gmo, bitbank, venues, creds) = two_mocks();
    bitbank.set_behavior(MockPlaceBehavior::Fail {
        message: "sell rejected".into(),
    });
    let state = AppState::with_live(test_config(&db, true), creds, venues).unwrap();
    inject_fresh(&state);
    state.live().arm(ARM_CONFIRM_TOKEN).unwrap();

    let exec = state
        .live()
        .try_execute(&sample_opp(), &RuntimeSettings::default())
        .await
        .unwrap()
        .expect("execution");
    assert_eq!(exec.outcome, LiveOutcome::UnhedgedLeg);
    assert!(!state.live().is_armed());
    let dash = state.live().dashboard();
    assert!(dash.unhedged_alert.is_some());
    assert!(dash.live_halt_reason.unwrap().contains("UNHEDGED"));

    let store = Store::open(&db).unwrap();
    let rows = store.recent_live_executions(5).unwrap();
    assert_eq!(rows[0].outcome, LiveOutcome::UnhedgedLeg);
    assert!(!gmo.placed().is_empty());
}

#[tokio::test]
async fn consecutive_error_circuit_breaker() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("breaker.sqlite");
    let (gmo, bitbank, venues, creds) = two_mocks();
    gmo.set_behavior(MockPlaceBehavior::Fail {
        message: "buy down".into(),
    });
    bitbank.set_behavior(MockPlaceBehavior::Fail {
        message: "sell down".into(),
    });
    let state = AppState::with_live(test_config(&db, true), creds, venues).unwrap();
    inject_fresh(&state);
    state.live().arm(ARM_CONFIRM_TOKEN).unwrap();

    let settings = RuntimeSettings {
        max_consecutive_errors: 3,
        cooldown_ms: 100,
        ..RuntimeSettings::default()
    };
    for i in 0..3 {
        let exec = state
            .live()
            .try_execute(&sample_opp(), &settings)
            .await
            .unwrap()
            .expect("execution");
        assert_eq!(exec.outcome, LiveOutcome::Error);
        if i < 2 {
            assert!(state.live().is_armed());
            tokio::time::sleep(std::time::Duration::from_millis(120)).await;
        }
    }
    assert!(!state.live().is_armed());
    let reason = state.live().dashboard().live_halt_reason.unwrap();
    assert!(reason.contains("circuit breaker"));
}

#[tokio::test]
async fn daily_max_loss_auto_disarms() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("loss.sqlite");
    let (_g, _b, venues, creds) = two_mocks();
    let state = AppState::with_live(test_config(&db, true), creds, venues).unwrap();
    state.live().arm(ARM_CONFIRM_TOKEN).unwrap();
    state.live().set_live_pnl(-50_000.0);
    let settings = RuntimeSettings {
        daily_max_loss_jpy: Some(50_000.0),
        ..RuntimeSettings::default()
    };
    state.live().check_daily_loss(&settings);
    assert!(!state.live().is_armed());
    assert!(state
        .live()
        .dashboard()
        .live_halt_reason
        .unwrap()
        .contains("daily max loss"));
}

#[tokio::test]
async fn kill_switch_disarms_and_cancels_tracked_orders() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("kill.sqlite");
    let (gmo, _b, venues, creds) = two_mocks();
    let state = AppState::with_live(test_config(&db, true), creds, venues).unwrap();
    state.live().arm(ARM_CONFIRM_TOKEN).unwrap();
    gmo.track_open_order(jp_arb_rust::execution::OrderAck {
        exchange: Exchange::GmoCoin,
        order_id: "open-1".into(),
        pair: Pair::EthJpy,
        side: jp_arb_rust::execution::OrderSide::Buy,
        status: "ORDERED".into(),
        requested_qty: 0.2,
        filled_qty: 0.0,
        avg_price: 0.0,
    });
    state.live().track_order(TrackedOrder {
        exchange: Exchange::GmoCoin,
        pair: Pair::EthJpy,
        order_id: "open-1".into(),
    });

    let app = web::router(state.clone());
    let response = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/live/kill")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert!(!state.live().is_armed());
    assert_eq!(gmo.cancelled(), vec!["open-1".to_string()]);
    assert!(state.live().dashboard().kill_reason.is_some());
}

#[tokio::test]
async fn live_orders_endpoint_and_state_omit_secrets() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("secrets.sqlite");
    let (_g, _b, venues, creds) = two_mocks();
    let state = AppState::with_live(test_config(&db, true), creds, venues).unwrap();
    let app = web::router(state);
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/state")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    let text = String::from_utf8(bytes.to_vec()).unwrap();
    assert!(!text.contains("gmo-secret"));
    assert!(!text.contains("bb-secret"));
    assert!(!text.contains("gmo-key"));

    let response = app
        .oneshot(
            Request::builder()
                .uri("/api/live/orders")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
}

fn thin_book(
    exchange: Exchange,
    pair: Pair,
    bid: f64,
    ask: f64,
    qty: f64,
) -> jp_arb_rust::types::OrderBook {
    jp_arb_rust::types::OrderBook {
        exchange,
        pair,
        bids: vec![jp_arb_rust::types::PriceLevel { price: bid, qty }],
        asks: vec![jp_arb_rust::types::PriceLevel { price: ask, qty }],
        updated_at: chrono::Utc::now(),
        sequence: None,
    }
}

#[tokio::test]
async fn hard_leg_zero_fill_skips_second_leg_without_halt() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("hard-zero.sqlite");
    let (gmo, bitbank, venues, creds) = two_mocks();
    gmo.set_behavior(MockPlaceBehavior::ZeroFill);
    let state = AppState::with_live(test_config(&db, true), creds, venues).unwrap();
    inject_fresh(&state);
    state.live().arm(ARM_CONFIRM_TOKEN).unwrap();

    let mut books = HashMap::new();
    books.insert(
        (Exchange::GmoCoin, Pair::EthJpy),
        Arc::new(thin_book(
            Exchange::GmoCoin,
            Pair::EthJpy,
            249_900.0,
            250_000.0,
            0.01,
        )),
    );
    books.insert(
        (Exchange::Bitbank, Pair::EthJpy),
        Arc::new(thin_book(
            Exchange::Bitbank,
            Pair::EthJpy,
            251_000.0,
            251_100.0,
            5.0,
        )),
    );
    let ctx = jp_arb_rust::live::LiveExecContext {
        books,
        latency_ms: HashMap::from([(Exchange::GmoCoin, 40), (Exchange::Bitbank, 5)]),
    };
    let settings = RuntimeSettings {
        hard_leg_first: true,
        cooldown_ms: 0,
        ..RuntimeSettings::default()
    };
    let exec = state
        .live()
        .try_execute_with(&sample_opp(), &settings, Some(&ctx))
        .await
        .unwrap()
        .expect("execution");
    assert_eq!(exec.outcome, LiveOutcome::SkippedNoFill);
    assert!(state.live().is_armed());
    assert!(state.live().dashboard().unhedged_alert.is_none());
    assert!(
        bitbank.placed().is_empty(),
        "leg 2 must not fire after a zero fill"
    );
    assert_eq!(gmo.placed().len(), 1);
}

#[tokio::test]
async fn hard_leg_partial_fill_hedges_exact_qty() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("hard-partial.sqlite");
    let (gmo, bitbank, venues, creds) = two_mocks();
    gmo.set_behavior(MockPlaceBehavior::Partial {
        qty: 0.07,
        price: 250_000.0,
    });
    let state = AppState::with_live(test_config(&db, true), creds, venues).unwrap();
    inject_fresh(&state);
    state.live().arm(ARM_CONFIRM_TOKEN).unwrap();

    let mut books = HashMap::new();
    books.insert(
        (Exchange::GmoCoin, Pair::EthJpy),
        Arc::new(thin_book(
            Exchange::GmoCoin,
            Pair::EthJpy,
            249_900.0,
            250_000.0,
            0.01,
        )),
    );
    books.insert(
        (Exchange::Bitbank, Pair::EthJpy),
        Arc::new(thin_book(
            Exchange::Bitbank,
            Pair::EthJpy,
            251_000.0,
            251_100.0,
            5.0,
        )),
    );
    let ctx = jp_arb_rust::live::LiveExecContext {
        books,
        latency_ms: HashMap::from([(Exchange::GmoCoin, 40), (Exchange::Bitbank, 5)]),
    };
    let settings = RuntimeSettings {
        hard_leg_first: true,
        cooldown_ms: 0,
        ..RuntimeSettings::default()
    };
    let exec = state
        .live()
        .try_execute_with(&sample_opp(), &settings, Some(&ctx))
        .await
        .unwrap()
        .expect("execution");
    assert_eq!(exec.outcome, LiveOutcome::Filled);
    assert!((exec.buy_filled_qty - 0.07).abs() < 1e-12);
    assert!((exec.sell_filled_qty - 0.07).abs() < 1e-12);
    let sell = bitbank.placed();
    assert_eq!(sell.len(), 1);
    assert!((sell[0].qty - 0.07).abs() < 1e-12);
    assert!(state.live().is_armed());
}
