//! Mock-HTTP tests for signed private REST adapters.

use axum::extract::Request;
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::Router;
use jp_arb_rust::credentials::ExchangeCredentials;
use jp_arb_rust::execution::sign::{binance_sign, bitbank_sign_get, coincheck_sign, gmo_sign};
use jp_arb_rust::execution::{
    BinanceExecution, BitbankExecution, CoincheckExecution, ExecutionVenue, GmoExecution,
    LiveOrderType, OrderRequest, OrderSide,
};
use jp_arb_rust::types::{Exchange, Pair};
use std::sync::{Arc, Mutex};
use tokio::net::TcpListener;

#[derive(Clone, Default)]
struct Capture {
    headers: Arc<Mutex<Vec<(String, String)>>>,
    body: Arc<Mutex<String>>,
    uri: Arc<Mutex<String>>,
}

async fn spawn(app: Router) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    format!("http://{addr}")
}

fn creds(exchange: Exchange, base: String) -> ExchangeCredentials {
    ExchangeCredentials {
        exchange,
        api_key: "test-key".into(),
        api_secret: "testsecret".into(),
        base_url: base,
    }
}

fn header_map(req: &Request) -> Vec<(String, String)> {
    req.headers()
        .iter()
        .map(|(k, v)| (k.as_str().to_string(), v.to_str().unwrap_or("").to_string()))
        .collect()
}

fn header<'a>(headers: &'a [(String, String)], name: &str) -> &'a str {
    headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(name))
        .map(|(_, v)| v.as_str())
        .unwrap_or("")
}

#[tokio::test]
async fn binance_signs_account_and_parses_balances() {
    let capture = Capture::default();
    let cap = capture.clone();
    let app = Router::new().route(
        "/api/v3/account",
        get(move |req: Request| {
            let cap = cap.clone();
            async move {
                *cap.headers.lock().unwrap() = header_map(&req);
                *cap.uri.lock().unwrap() = req.uri().to_string();
                axum::Json(serde_json::json!({
                    "balances": [
                        {"asset": "JPY", "free": "123456.0", "locked": "0"},
                        {"asset": "ETH", "free": "1.25", "locked": "0"}
                    ]
                }))
            }
        }),
    );
    let base = spawn(app).await;
    let venue = BinanceExecution::new(&creds(Exchange::BinanceJapan, base));
    let bal = venue.fetch_balances().await.unwrap();
    assert!((bal.jpy_free - 123_456.0).abs() < 1e-6);
    assert!((bal.free_coin("ETH") - 1.25).abs() < 1e-9);

    let headers = capture.headers.lock().unwrap().clone();
    assert_eq!(header(&headers, "x-mbx-apikey"), "test-key");
    let uri = capture.uri.lock().unwrap().clone();
    let query = uri.split('?').nth(1).unwrap();
    let (payload, sig) = query.rsplit_once("&signature=").unwrap();
    assert!(payload.contains("timestamp="));
    assert!(payload.contains("recvWindow=5000"));
    assert_eq!(sig, binance_sign("testsecret", payload));
}

#[tokio::test]
async fn binance_places_ioc_limit_order() {
    let capture = Capture::default();
    let cap = capture.clone();
    let app = Router::new().route(
        "/api/v3/order",
        post(move |req: Request| {
            let cap = cap.clone();
            async move {
                *cap.uri.lock().unwrap() = req.uri().to_string();
                *cap.headers.lock().unwrap() = header_map(&req);
                axum::Json(serde_json::json!({
                    "orderId": 99,
                    "status": "FILLED",
                    "side": "BUY",
                    "origQty": "0.20000000",
                    "executedQty": "0.20000000",
                    "cummulativeQuoteQty": "50000.0"
                }))
            }
        }),
    );
    let base = spawn(app).await;
    let venue = BinanceExecution::new(&creds(Exchange::BinanceJapan, base));
    let ack = venue
        .place_order(&OrderRequest {
            pair: Pair::EthJpy,
            side: OrderSide::Buy,
            qty: 0.2,
            limit_price: Some(250_000.0),
            order_type: LiveOrderType::LimitIoc,
        })
        .await
        .unwrap();
    assert_eq!(ack.order_id, "99");
    assert!(ack.is_filled());
    let uri = capture.uri.lock().unwrap().clone();
    assert!(uri.contains("timeInForce=IOC"));
    assert!(uri.contains("type=LIMIT"));
    let query = uri.split('?').nth(1).unwrap();
    let (payload, sig) = query.rsplit_once("&signature=").unwrap();
    assert_eq!(sig, binance_sign("testsecret", payload));
}

#[tokio::test]
async fn gmo_signs_assets_and_order() {
    let capture = Capture::default();
    let cap = capture.clone();
    let cap2 = capture.clone();
    let app = Router::new()
        .route(
            "/v1/account/assets",
            get(move |req: Request| {
                let cap = cap.clone();
                async move {
                    *cap.headers.lock().unwrap() = header_map(&req);
                    axum::Json(serde_json::json!({
                        "status": 0,
                        "data": [
                            {"symbol": "JPY", "available": "200000", "amount": "200000"},
                            {"symbol": "ETH", "available": "2.5", "amount": "2.5"}
                        ]
                    }))
                }
            }),
        )
        .route(
            "/v1/order",
            post(move |req: Request| {
                let cap = cap2.clone();
                async move {
                    *cap.headers.lock().unwrap() = header_map(&req);
                    let bytes = axum::body::to_bytes(req.into_body(), 1024 * 16)
                        .await
                        .unwrap();
                    *cap.body.lock().unwrap() = String::from_utf8(bytes.to_vec()).unwrap();
                    axum::Json(serde_json::json!({"status": 0, "data": "637000"}))
                }
            }),
        )
        .route(
            "/v1/orders",
            get(|| async {
                axum::Json(serde_json::json!({
                    "status": 0,
                    "data": {"list": [{
                        "orderId": 637000,
                        "side": "BUY",
                        "size": "0.2",
                        "executedSize": "0.2",
                        "price": "250000",
                        "status": "EXECUTED"
                    }]}
                }))
            }),
        );
    let base = spawn(app).await;
    let venue = GmoExecution::new(&creds(Exchange::GmoCoin, base));
    let bal = venue.fetch_balances().await.unwrap();
    assert!((bal.jpy_free - 200_000.0).abs() < 1e-6);
    let headers = capture.headers.lock().unwrap().clone();
    let ts = header(&headers, "api-timestamp");
    let sign = header(&headers, "api-sign");
    assert_eq!(header(&headers, "api-key"), "test-key");
    assert_eq!(
        sign,
        gmo_sign("testsecret", ts, "GET", "/v1/account/assets", "")
    );

    let ack = venue
        .place_order(&OrderRequest {
            pair: Pair::EthJpy,
            side: OrderSide::Buy,
            qty: 0.2,
            limit_price: Some(250_000.0),
            order_type: LiveOrderType::LimitIoc,
        })
        .await
        .unwrap();
    assert_eq!(ack.order_id, "637000");
    assert!(ack.is_filled());
    let body = capture.body.lock().unwrap().clone();
    assert!(body.contains("\"timeInForce\":\"FAK\""));
    let headers = capture.headers.lock().unwrap().clone();
    let ts = header(&headers, "api-timestamp");
    let sign = header(&headers, "api-sign");
    assert_eq!(sign, gmo_sign("testsecret", ts, "POST", "/v1/order", &body));
}

#[tokio::test]
async fn bitbank_signs_get_and_post() {
    let capture = Capture::default();
    let cap = capture.clone();
    let cap2 = capture.clone();
    let app = Router::new()
        .route(
            "/v1/user/assets",
            get(move |req: Request| {
                let cap = cap.clone();
                async move {
                    *cap.headers.lock().unwrap() = header_map(&req);
                    axum::Json(serde_json::json!({
                        "success": 1,
                        "data": {"assets": [
                            {"asset": "jpy", "free_amount": "88000"},
                            {"asset": "eth", "free_amount": "3.0"}
                        ]}
                    }))
                }
            }),
        )
        .route(
            "/v1/user/spot/order",
            post(move |req: Request| {
                let cap = cap2.clone();
                async move {
                    *cap.headers.lock().unwrap() = header_map(&req);
                    let bytes = axum::body::to_bytes(req.into_body(), 1024 * 16)
                        .await
                        .unwrap();
                    *cap.body.lock().unwrap() = String::from_utf8(bytes.to_vec()).unwrap();
                    axum::Json(serde_json::json!({
                        "success": 1,
                        "data": {
                            "order_id": 42,
                            "side": "sell",
                            "start_amount": "0.2",
                            "executed_amount": "0.2",
                            "average_price": "251000",
                            "status": "FULLY_FILLED"
                        }
                    }))
                }
            }),
        );
    let base = spawn(app).await;
    let venue = BitbankExecution::new(&creds(Exchange::Bitbank, base));
    let bal = venue.fetch_balances().await.unwrap();
    assert!((bal.jpy_free - 88_000.0).abs() < 1e-6);
    let headers = capture.headers.lock().unwrap().clone();
    let nonce = header(&headers, "access-nonce");
    let sign = header(&headers, "access-signature");
    assert_eq!(header(&headers, "access-key"), "test-key");
    assert_eq!(
        sign,
        bitbank_sign_get("testsecret", nonce, "/v1/user/assets")
    );

    let ack = venue
        .place_order(&OrderRequest {
            pair: Pair::EthJpy,
            side: OrderSide::Sell,
            qty: 0.2,
            limit_price: Some(251_000.0),
            order_type: LiveOrderType::LimitIoc,
        })
        .await
        .unwrap();
    assert_eq!(ack.order_id, "42");
    let body = capture.body.lock().unwrap().clone();
    let headers = capture.headers.lock().unwrap().clone();
    let nonce = header(&headers, "access-nonce");
    let sign = header(&headers, "access-signature");
    assert_eq!(
        sign,
        jp_arb_rust::execution::sign::bitbank_sign_post("testsecret", nonce, &body)
    );
}

#[tokio::test]
async fn coincheck_signs_balance_and_order() {
    let capture = Capture::default();
    let cap = capture.clone();
    let cap2 = capture.clone();
    let app = Router::new()
        .route(
            "/api/accounts/balance",
            get(move |req: Request| {
                let cap = cap.clone();
                async move {
                    *cap.headers.lock().unwrap() = header_map(&req);
                    *cap.uri.lock().unwrap() = req.uri().to_string();
                    axum::Json(serde_json::json!({
                        "success": true,
                        "jpy": "77000",
                        "eth": "1.1",
                        "jpy_reserved": "0"
                    }))
                }
            }),
        )
        .route(
            "/api/exchange/orders",
            post(move |req: Request| {
                let cap = cap2.clone();
                async move {
                    *cap.headers.lock().unwrap() = header_map(&req);
                    let bytes = axum::body::to_bytes(req.into_body(), 1024 * 16)
                        .await
                        .unwrap();
                    *cap.body.lock().unwrap() = String::from_utf8(bytes.to_vec()).unwrap();
                    axum::Json(serde_json::json!({
                        "success": true,
                        "id": 12345,
                        "rate": "250000",
                        "amount": "0.2",
                        "order_type": "buy",
                        "pair": "eth_jpy"
                    }))
                }
            }),
        )
        .route(
            "/api/exchange/orders/12345",
            get(|| async {
                axum::Json(serde_json::json!({
                    "success": true,
                    "id": 12345,
                    "pair": "eth_jpy",
                    "status": "FILLED",
                    "order_type": "buy",
                    "rate": "250000",
                    "amount": "0.2",
                    "executed_amount": "0.2"
                }))
            })
            .delete(|| async { axum::Json(serde_json::json!({"success": true, "id": 12345})) }),
        );
    let base = spawn(app).await;
    let venue = CoincheckExecution::new(&creds(Exchange::Coincheck, base.clone()));
    let bal = venue.fetch_balances().await.unwrap();
    assert!((bal.jpy_free - 77_000.0).abs() < 1e-6);
    assert!((bal.free_coin("ETH") - 1.1).abs() < 1e-9);
    let headers = capture.headers.lock().unwrap().clone();
    let nonce = header(&headers, "access-nonce");
    let sign = header(&headers, "access-signature");
    let url = format!("{base}/api/accounts/balance");
    assert_eq!(sign, coincheck_sign("testsecret", nonce, &url, ""));

    let ack = venue
        .place_order(&OrderRequest {
            pair: Pair::EthJpy,
            side: OrderSide::Buy,
            qty: 0.2,
            limit_price: Some(250_000.0),
            order_type: LiveOrderType::LimitIoc,
        })
        .await
        .unwrap();
    assert_eq!(ack.order_id, "12345");
    assert!(ack.is_filled());
    venue.cancel_order(Pair::EthJpy, "12345").await.unwrap();
}

#[tokio::test]
async fn venue_http_error_is_surfaced() {
    let app = Router::new().route(
        "/api/v3/account",
        get(|| async { (StatusCode::UNAUTHORIZED, "bad key") }),
    );
    let base = spawn(app).await;
    let venue = BinanceExecution::new(&creds(Exchange::BinanceJapan, base));
    let err = venue.fetch_balances().await.unwrap_err();
    assert!(err.to_string().contains("401") || err.to_string().contains("HTTP"));
}
