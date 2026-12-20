//! Binance Japan signed REST adapter.
//!
//! Auth: `X-MBX-APIKEY` plus HMAC-SHA256 of the query string (`timestamp` +
//! `recvWindow`). Orders default to `LIMIT` + `IOC` so a missed take does not
//! rest on the book.

use super::sign::binance_sign;
use super::{
    fmt_price, fmt_qty, now_millis, parse_f64, private_http_client, read_body, ExecutionVenue,
    LiveOrderType, OrderAck, OrderRequest, OrderSide, VenueBalances,
};
use crate::credentials::ExchangeCredentials;
use crate::types::{Exchange, Pair};
use anyhow::{anyhow, Result};
use async_trait::async_trait;
use serde_json::Value;
use std::fmt;

const RECV_WINDOW: &str = "5000";

/// Signed Binance spot client.
#[derive(Clone)]
pub struct BinanceExecution {
    api_key: String,
    api_secret: String,
    base_url: String,
    http: reqwest::Client,
}

impl fmt::Debug for BinanceExecution {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BinanceExecution")
            .field("api_key", &"***")
            .field("api_secret", &"***")
            .field("base_url", &self.base_url)
            .finish()
    }
}

impl BinanceExecution {
    /// Build from credentials. `base_url` is injectable for mock servers.
    pub fn new(creds: &ExchangeCredentials) -> Self {
        Self {
            api_key: creds.api_key.clone(),
            api_secret: creds.api_secret.clone(),
            base_url: creds.base_url.trim_end_matches('/').to_string(),
            http: private_http_client(),
        }
    }

    fn signed_query(&self, mut params: Vec<(&str, String)>) -> String {
        params.push(("recvWindow", RECV_WINDOW.into()));
        params.push(("timestamp", now_millis()));
        let query = params
            .iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect::<Vec<_>>()
            .join("&");
        let signature = binance_sign(&self.api_secret, &query);
        format!("{query}&signature={signature}")
    }

    async fn signed(
        &self,
        method: reqwest::Method,
        path: &str,
        params: Vec<(&str, String)>,
    ) -> Result<Value> {
        let query = self.signed_query(params);
        let url = format!("{}{path}?{query}", self.base_url);
        let resp = self
            .http
            .request(method, url)
            .header("X-MBX-APIKEY", &self.api_key)
            .send()
            .await?;
        let body = read_body(resp).await?;
        let value: Value = serde_json::from_str(&body)?;
        if let Some(code) = value.get("code").and_then(|c| c.as_i64()) {
            if code < 0 {
                return Err(anyhow!("binance error {code}: {body}"));
            }
        }
        Ok(value)
    }
}

#[async_trait]
impl ExecutionVenue for BinanceExecution {
    fn exchange(&self) -> Exchange {
        Exchange::BinanceJapan
    }

    async fn fetch_balances(&self) -> Result<VenueBalances> {
        let value = self
            .signed(reqwest::Method::GET, "/api/v3/account", Vec::new())
            .await?;
        let mut balances = VenueBalances::empty(Exchange::BinanceJapan);
        if let Some(rows) = value.get("balances").and_then(|v| v.as_array()) {
            for row in rows {
                let asset = row
                    .get("asset")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_ascii_uppercase();
                let free = row.get("free").and_then(parse_f64).unwrap_or(0.0);
                if asset == "JPY" {
                    balances.jpy_free = free;
                } else if !asset.is_empty() {
                    balances.coins.insert(asset, free);
                }
            }
        }
        Ok(balances)
    }

    async fn place_order(&self, req: &OrderRequest) -> Result<OrderAck> {
        let mut params = vec![
            ("symbol", req.pair.binance_symbol().to_string()),
            ("side", req.side.as_upper().to_string()),
            ("quantity", fmt_qty(req.qty)),
            ("newOrderRespType", "RESULT".into()),
        ];
        match req.order_type {
            LiveOrderType::Market => {
                params.push(("type", "MARKET".into()));
            }
            LiveOrderType::LimitIoc => {
                let price = req
                    .limit_price
                    .ok_or_else(|| anyhow!("limit IOC requires limit_price"))?;
                params.push(("type", "LIMIT".into()));
                params.push(("timeInForce", "IOC".into()));
                params.push(("price", fmt_price(req.pair, price)));
            }
        }
        let value = self
            .signed(reqwest::Method::POST, "/api/v3/order", params)
            .await?;
        parse_order(req, &value)
    }

    async fn cancel_order(&self, pair: Pair, order_id: &str) -> Result<()> {
        self.signed(
            reqwest::Method::DELETE,
            "/api/v3/order",
            vec![
                ("symbol", pair.binance_symbol().to_string()),
                ("orderId", order_id.to_string()),
            ],
        )
        .await?;
        Ok(())
    }

    async fn fetch_order(&self, pair: Pair, order_id: &str) -> Result<OrderAck> {
        let value = self
            .signed(
                reqwest::Method::GET,
                "/api/v3/order",
                vec![
                    ("symbol", pair.binance_symbol().to_string()),
                    ("orderId", order_id.to_string()),
                ],
            )
            .await?;
        let dummy = OrderRequest {
            pair,
            side: OrderSide::Buy,
            qty: 0.0,
            limit_price: None,
            order_type: LiveOrderType::LimitIoc,
        };
        parse_order(&dummy, &value)
    }
}

fn parse_order(req: &OrderRequest, value: &Value) -> Result<OrderAck> {
    let order_id = value
        .get("orderId")
        .map(|v| match v {
            Value::Number(n) => n.to_string(),
            Value::String(s) => s.clone(),
            _ => String::new(),
        })
        .filter(|s| !s.is_empty())
        .ok_or_else(|| anyhow!("binance order missing orderId: {value}"))?;
    let filled = value.get("executedQty").and_then(parse_f64).unwrap_or(0.0);
    let quote = value
        .get("cummulativeQuoteQty")
        .and_then(parse_f64)
        .unwrap_or(0.0);
    let avg = if filled > 0.0 { quote / filled } else { 0.0 };
    let side = match value.get("side").and_then(|v| v.as_str()) {
        Some("SELL") => OrderSide::Sell,
        Some("BUY") => OrderSide::Buy,
        _ => req.side,
    };
    Ok(OrderAck {
        exchange: Exchange::BinanceJapan,
        order_id,
        pair: req.pair,
        side,
        status: value
            .get("status")
            .and_then(|v| v.as_str())
            .unwrap_or("UNKNOWN")
            .to_string(),
        requested_qty: value.get("origQty").and_then(parse_f64).unwrap_or(req.qty),
        filled_qty: filled,
        avg_price: avg,
    })
}
