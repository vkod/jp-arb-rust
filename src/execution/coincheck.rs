//! Coincheck private REST adapter.
//!
//! Auth headers: `ACCESS-KEY`, `ACCESS-NONCE`, `ACCESS-SIGNATURE` =
//! HMAC-SHA256(`nonce + url + body`). Coincheck has no IOC flag; taker flow
//! uses `market_buy` / `market_sell`, and resting `buy` / `sell` limits are
//! cancelled by the live executor if they do not fill.

use super::sign::coincheck_sign;
use super::{
    fmt_price, fmt_qty, next_nonce, parse_f64, private_http_client, read_body, ExecutionVenue,
    LiveOrderType, OrderAck, OrderRequest, OrderSide, VenueBalances,
};
use crate::credentials::ExchangeCredentials;
use crate::types::{Exchange, Pair};
use anyhow::{anyhow, Result};
use async_trait::async_trait;
use serde_json::{json, Value};
use std::fmt;
use std::sync::atomic::AtomicU64;

/// Signed Coincheck spot client.
pub struct CoincheckExecution {
    api_key: String,
    api_secret: String,
    base_url: String,
    http: reqwest::Client,
    nonce: AtomicU64,
}

impl fmt::Debug for CoincheckExecution {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CoincheckExecution")
            .field("api_key", &"***")
            .field("api_secret", &"***")
            .field("base_url", &self.base_url)
            .finish()
    }
}

impl CoincheckExecution {
    /// Build from credentials. `base_url` is injectable for mock servers.
    pub fn new(creds: &ExchangeCredentials) -> Self {
        Self {
            api_key: creds.api_key.clone(),
            api_secret: creds.api_secret.clone(),
            base_url: creds.base_url.trim_end_matches('/').to_string(),
            http: private_http_client(),
            nonce: AtomicU64::new(0),
        }
    }

    fn url(&self, path: &str) -> String {
        format!("{}{path}", self.base_url)
    }

    async fn signed(&self, method: reqwest::Method, path: &str, body: &str) -> Result<Value> {
        let nonce = next_nonce(&self.nonce);
        let url = self.url(path);
        let sign = coincheck_sign(&self.api_secret, &nonce, &url, body);
        let mut builder = self
            .http
            .request(method, &url)
            .header("ACCESS-KEY", &self.api_key)
            .header("ACCESS-NONCE", &nonce)
            .header("ACCESS-SIGNATURE", sign);
        if !body.is_empty() {
            builder = builder
                .header("Content-Type", "application/json")
                .body(body.to_string());
        }
        let resp = builder.send().await?;
        let text = read_body(resp).await?;
        let value: Value = serde_json::from_str(&text)?;
        if value.get("success").and_then(|v| v.as_bool()) == Some(false) {
            return Err(anyhow!("coincheck error: {text}"));
        }
        Ok(value)
    }
}

#[async_trait]
impl ExecutionVenue for CoincheckExecution {
    fn exchange(&self) -> Exchange {
        Exchange::Coincheck
    }

    async fn fetch_balances(&self) -> Result<VenueBalances> {
        let value = self
            .signed(reqwest::Method::GET, "/api/accounts/balance", "")
            .await?;
        let mut balances = VenueBalances::empty(Exchange::Coincheck);
        if let Some(obj) = value.as_object() {
            for (key, val) in obj {
                if key == "success" || key.contains('_') {
                    continue;
                }
                let amount = parse_f64(val).unwrap_or(0.0);
                if key.eq_ignore_ascii_case("jpy") {
                    balances.jpy_free = amount;
                } else {
                    balances.coins.insert(key.to_ascii_uppercase(), amount);
                }
            }
        }
        Ok(balances)
    }

    async fn place_order(&self, req: &OrderRequest) -> Result<OrderAck> {
        let body = match (req.order_type, req.side) {
            (LiveOrderType::Market, OrderSide::Buy) => {
                let price = req.limit_price.unwrap_or(0.0);
                let jpy = if price > 0.0 {
                    req.qty * price
                } else {
                    req.qty
                };
                json!({
                    "pair": req.pair.snake_symbol(),
                    "order_type": "market_buy",
                    "market_buy_amount": fmt_price(Pair::BtcJpy, jpy.max(1.0)),
                })
            }
            (LiveOrderType::Market, OrderSide::Sell) => json!({
                "pair": req.pair.snake_symbol(),
                "order_type": "market_sell",
                "amount": fmt_qty(req.qty),
            }),
            (LiveOrderType::LimitIoc, OrderSide::Buy) => {
                let price = req
                    .limit_price
                    .ok_or_else(|| anyhow!("limit order requires limit_price"))?;
                json!({
                    "pair": req.pair.snake_symbol(),
                    "order_type": "buy",
                    "rate": fmt_price(req.pair, price),
                    "amount": fmt_qty(req.qty),
                })
            }
            (LiveOrderType::LimitIoc, OrderSide::Sell) => {
                let price = req
                    .limit_price
                    .ok_or_else(|| anyhow!("limit order requires limit_price"))?;
                json!({
                    "pair": req.pair.snake_symbol(),
                    "order_type": "sell",
                    "rate": fmt_price(req.pair, price),
                    "amount": fmt_qty(req.qty),
                })
            }
        };
        let raw = serde_json::to_string(&body)?;
        let value = self
            .signed(reqwest::Method::POST, "/api/exchange/orders", &raw)
            .await?;
        let order_id = value
            .get("id")
            .map(|v| match v {
                Value::Number(n) => n.to_string(),
                Value::String(s) => s.clone(),
                _ => String::new(),
            })
            .filter(|s| !s.is_empty())
            .ok_or_else(|| anyhow!("coincheck order missing id: {value}"))?;
        match self.fetch_order(req.pair, &order_id).await {
            Ok(ack) => Ok(ack),
            Err(_) => Ok(OrderAck {
                exchange: Exchange::Coincheck,
                order_id,
                pair: req.pair,
                side: req.side,
                status: "NEW".into(),
                requested_qty: req.qty,
                filled_qty: 0.0,
                avg_price: value.get("rate").and_then(parse_f64).unwrap_or(0.0),
            }),
        }
    }

    async fn cancel_order(&self, _pair: Pair, order_id: &str) -> Result<()> {
        let path = format!("/api/exchange/orders/{order_id}");
        self.signed(reqwest::Method::DELETE, &path, "").await?;
        Ok(())
    }

    async fn fetch_order(&self, pair: Pair, order_id: &str) -> Result<OrderAck> {
        // Prefer the dedicated order endpoint; fall back to the opens list.
        let path = format!("/api/exchange/orders/{order_id}");
        match self.signed(reqwest::Method::GET, &path, "").await {
            Ok(value) if value.get("id").is_some() => parse_order(pair, &value),
            _ => {
                let opens = self
                    .signed(reqwest::Method::GET, "/api/exchange/orders/opens", "")
                    .await?;
                if let Some(rows) = opens.get("orders").and_then(|v| v.as_array()) {
                    for row in rows {
                        let id = row.get("id").map(|v| match v {
                            Value::Number(n) => n.to_string(),
                            Value::String(s) => s.clone(),
                            _ => String::new(),
                        });
                        if id.as_deref() == Some(order_id) {
                            return parse_order(pair, row);
                        }
                    }
                }
                Err(anyhow!("coincheck order {order_id} not found"))
            }
        }
    }
}

fn parse_order(pair: Pair, value: &Value) -> Result<OrderAck> {
    let order_id = value
        .get("id")
        .map(|v| match v {
            Value::Number(n) => n.to_string(),
            Value::String(s) => s.clone(),
            _ => String::new(),
        })
        .filter(|s| !s.is_empty())
        .ok_or_else(|| anyhow!("coincheck order missing id: {value}"))?;
    let filled = value
        .get("executed_amount")
        .and_then(parse_f64)
        .unwrap_or(0.0);
    let amount = value.get("amount").and_then(parse_f64).unwrap_or(0.0);
    let rate = value.get("rate").and_then(parse_f64).unwrap_or(0.0);
    let order_type = value
        .get("order_type")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let side = if order_type.contains("sell") {
        OrderSide::Sell
    } else {
        OrderSide::Buy
    };
    Ok(OrderAck {
        exchange: Exchange::Coincheck,
        order_id,
        pair,
        side,
        status: value
            .get("status")
            .and_then(|v| v.as_str())
            .unwrap_or("NEW")
            .to_string(),
        requested_qty: amount,
        filled_qty: filled,
        avg_price: rate,
    })
}
