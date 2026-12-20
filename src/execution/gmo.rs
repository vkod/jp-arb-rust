//! GMO Coin private REST adapter.
//!
//! Auth headers: `API-KEY`, `API-TIMESTAMP`, `API-SIGN` =
//! HMAC-SHA256(`timestamp + method + path + body`). Query strings are **not**
//! part of the signed path.

use super::sign::gmo_sign;
use super::{
    fmt_price, fmt_qty, now_millis, parse_f64, private_http_client, read_body, ExecutionVenue,
    LiveOrderType, OrderAck, OrderRequest, OrderSide, VenueBalances,
};
use crate::credentials::ExchangeCredentials;
use crate::types::{Exchange, Pair};
use anyhow::{anyhow, Result};
use async_trait::async_trait;
use serde_json::{json, Value};
use std::fmt;

/// Signed GMO Coin spot client.
#[derive(Clone)]
pub struct GmoExecution {
    api_key: String,
    api_secret: String,
    base_url: String,
    http: reqwest::Client,
}

impl fmt::Debug for GmoExecution {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GmoExecution")
            .field("api_key", &"***")
            .field("api_secret", &"***")
            .field("base_url", &self.base_url)
            .finish()
    }
}

impl GmoExecution {
    /// Build from credentials. `base_url` is injectable for mock servers.
    pub fn new(creds: &ExchangeCredentials) -> Self {
        Self {
            api_key: creds.api_key.clone(),
            api_secret: creds.api_secret.clone(),
            base_url: creds.base_url.trim_end_matches('/').to_string(),
            http: private_http_client(),
        }
    }

    async fn signed(
        &self,
        method: reqwest::Method,
        path: &str,
        query: Option<&str>,
        body: &str,
    ) -> Result<Value> {
        let timestamp = now_millis();
        let method_str = method.as_str();
        let sign = gmo_sign(&self.api_secret, &timestamp, method_str, path, body);
        let mut url = format!("{}{path}", self.base_url);
        if let Some(q) = query {
            url.push('?');
            url.push_str(q);
        }
        let mut builder = self
            .http
            .request(method, url)
            .header("API-KEY", &self.api_key)
            .header("API-TIMESTAMP", &timestamp)
            .header("API-SIGN", sign);
        if !body.is_empty() {
            builder = builder
                .header("Content-Type", "application/json")
                .body(body.to_string());
        }
        let resp = builder.send().await?;
        let text = read_body(resp).await?;
        let value: Value = serde_json::from_str(&text)?;
        let status = value.get("status").and_then(|v| v.as_i64()).unwrap_or(-1);
        if status != 0 {
            return Err(anyhow!("gmo error status {status}: {text}"));
        }
        Ok(value)
    }
}

#[async_trait]
impl ExecutionVenue for GmoExecution {
    fn exchange(&self) -> Exchange {
        Exchange::GmoCoin
    }

    async fn fetch_balances(&self) -> Result<VenueBalances> {
        let value = self
            .signed(reqwest::Method::GET, "/v1/account/assets", None, "")
            .await?;
        let mut balances = VenueBalances::empty(Exchange::GmoCoin);
        if let Some(rows) = value.get("data").and_then(|v| v.as_array()) {
            for row in rows {
                let symbol = row
                    .get("symbol")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_ascii_uppercase();
                let free = row
                    .get("available")
                    .and_then(parse_f64)
                    .or_else(|| row.get("amount").and_then(parse_f64))
                    .unwrap_or(0.0);
                if symbol == "JPY" {
                    balances.jpy_free = free;
                } else if !symbol.is_empty() {
                    balances.coins.insert(symbol, free);
                }
            }
        }
        Ok(balances)
    }

    async fn place_order(&self, req: &OrderRequest) -> Result<OrderAck> {
        let mut body = json!({
            "symbol": req.pair.gmo_symbol(),
            "side": req.side.as_upper(),
            "size": fmt_qty(req.qty),
        });
        match req.order_type {
            LiveOrderType::Market => {
                body["executionType"] = json!("MARKET");
            }
            LiveOrderType::LimitIoc => {
                let price = req
                    .limit_price
                    .ok_or_else(|| anyhow!("limit IOC requires limit_price"))?;
                body["executionType"] = json!("LIMIT");
                body["timeInForce"] = json!("FAK");
                body["price"] = json!(fmt_price(req.pair, price));
            }
        }
        let raw = serde_json::to_string(&body)?;
        let value = self
            .signed(reqwest::Method::POST, "/v1/order", None, &raw)
            .await?;
        let order_id = match value.get("data") {
            Some(Value::String(s)) => s.clone(),
            Some(Value::Number(n)) => n.to_string(),
            Some(other) => other
                .get("orderId")
                .map(|v| v.to_string().trim_matches('"').to_string())
                .unwrap_or_default(),
            None => String::new(),
        };
        if order_id.is_empty() {
            return Err(anyhow!("gmo order missing id: {value}"));
        }
        // Placement only returns the id; pull fill details.
        match self.fetch_order(req.pair, &order_id).await {
            Ok(ack) => Ok(ack),
            Err(_) => Ok(OrderAck {
                exchange: Exchange::GmoCoin,
                order_id,
                pair: req.pair,
                side: req.side,
                status: "ORDERED".into(),
                requested_qty: req.qty,
                filled_qty: 0.0,
                avg_price: 0.0,
            }),
        }
    }

    async fn cancel_order(&self, _pair: Pair, order_id: &str) -> Result<()> {
        let order_num: i64 = order_id.parse().unwrap_or(0);
        let body = json!({ "orderId": order_num });
        let raw = serde_json::to_string(&body)?;
        self.signed(reqwest::Method::POST, "/v1/cancelOrder", None, &raw)
            .await?;
        Ok(())
    }

    async fn fetch_order(&self, pair: Pair, order_id: &str) -> Result<OrderAck> {
        let query = format!("orderId={order_id}");
        let value = self
            .signed(reqwest::Method::GET, "/v1/orders", Some(&query), "")
            .await?;
        let row = value
            .pointer("/data/list/0")
            .ok_or_else(|| anyhow!("gmo order {order_id} not found: {value}"))?;
        parse_order(pair, row)
    }
}

fn parse_order(pair: Pair, row: &Value) -> Result<OrderAck> {
    let order_id = row
        .get("orderId")
        .map(|v| match v {
            Value::Number(n) => n.to_string(),
            Value::String(s) => s.clone(),
            _ => String::new(),
        })
        .filter(|s| !s.is_empty())
        .ok_or_else(|| anyhow!("gmo order missing orderId"))?;
    let filled = row.get("executedSize").and_then(parse_f64).unwrap_or(0.0);
    let price = row.get("price").and_then(parse_f64).unwrap_or(0.0);
    let side = match row.get("side").and_then(|v| v.as_str()) {
        Some("SELL") => OrderSide::Sell,
        _ => OrderSide::Buy,
    };
    Ok(OrderAck {
        exchange: Exchange::GmoCoin,
        order_id,
        pair,
        side,
        status: row
            .get("status")
            .and_then(|v| v.as_str())
            .unwrap_or("UNKNOWN")
            .to_string(),
        requested_qty: row.get("size").and_then(parse_f64).unwrap_or(0.0),
        filled_qty: filled,
        avg_price: if filled > 0.0 { price } else { 0.0 },
    })
}
