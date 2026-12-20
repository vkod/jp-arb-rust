//! bitbank private REST adapter.
//!
//! Auth headers: `ACCESS-KEY`, `ACCESS-NONCE`, `ACCESS-SIGNATURE`.
//! GET signs `nonce + path_and_query` (path includes `/v1`); POST signs
//! `nonce + json_body`.

use super::sign::{bitbank_sign_get, bitbank_sign_post};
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

/// Signed bitbank spot client.
pub struct BitbankExecution {
    api_key: String,
    api_secret: String,
    base_url: String,
    http: reqwest::Client,
    nonce: AtomicU64,
}

impl fmt::Debug for BitbankExecution {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BitbankExecution")
            .field("api_key", &"***")
            .field("api_secret", &"***")
            .field("base_url", &self.base_url)
            .finish()
    }
}

impl BitbankExecution {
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

    async fn get(&self, path_and_query: &str) -> Result<Value> {
        let nonce = next_nonce(&self.nonce);
        let sign = bitbank_sign_get(&self.api_secret, &nonce, path_and_query);
        let url = format!("{}{path_and_query}", self.base_url);
        let resp = self
            .http
            .get(url)
            .header("ACCESS-KEY", &self.api_key)
            .header("ACCESS-NONCE", &nonce)
            .header("ACCESS-SIGNATURE", sign)
            .send()
            .await?;
        parse_bitbank(read_body(resp).await?)
    }

    async fn post(&self, path: &str, body: &str) -> Result<Value> {
        let nonce = next_nonce(&self.nonce);
        let sign = bitbank_sign_post(&self.api_secret, &nonce, body);
        let url = format!("{}{path}", self.base_url);
        let resp = self
            .http
            .post(url)
            .header("ACCESS-KEY", &self.api_key)
            .header("ACCESS-NONCE", &nonce)
            .header("ACCESS-SIGNATURE", sign)
            .header("Content-Type", "application/json")
            .body(body.to_string())
            .send()
            .await?;
        parse_bitbank(read_body(resp).await?)
    }
}

fn parse_bitbank(text: String) -> Result<Value> {
    let value: Value = serde_json::from_str(&text)?;
    let success = value.get("success").and_then(|v| v.as_i64()).unwrap_or(0);
    if success != 1 {
        return Err(anyhow!("bitbank error: {text}"));
    }
    Ok(value)
}

#[async_trait]
impl ExecutionVenue for BitbankExecution {
    fn exchange(&self) -> Exchange {
        Exchange::Bitbank
    }

    async fn fetch_balances(&self) -> Result<VenueBalances> {
        let value = self.get("/v1/user/assets").await?;
        let mut balances = VenueBalances::empty(Exchange::Bitbank);
        let rows = value
            .pointer("/data/assets")
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default();
        for row in rows {
            let asset = row
                .get("asset")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_ascii_uppercase();
            let free = row.get("free_amount").and_then(parse_f64).unwrap_or(0.0);
            if asset == "JPY" {
                balances.jpy_free = free;
            } else if !asset.is_empty() {
                balances.coins.insert(asset, free);
            }
        }
        Ok(balances)
    }

    async fn place_order(&self, req: &OrderRequest) -> Result<OrderAck> {
        let mut body = json!({
            "pair": req.pair.snake_symbol(),
            "amount": fmt_qty(req.qty),
            "side": req.side.as_lower(),
        });
        match req.order_type {
            LiveOrderType::Market => {
                body["type"] = json!("market");
            }
            LiveOrderType::LimitIoc => {
                let price = req
                    .limit_price
                    .ok_or_else(|| anyhow!("limit IOC requires limit_price"))?;
                body["type"] = json!("limit");
                body["price"] = json!(fmt_price(req.pair, price));
            }
        }
        let raw = serde_json::to_string(&body)?;
        let value = self.post("/v1/user/spot/order", &raw).await?;
        let data = value
            .get("data")
            .ok_or_else(|| anyhow!("bitbank order missing data: {value}"))?;
        parse_order(req.pair, data)
    }

    async fn cancel_order(&self, pair: Pair, order_id: &str) -> Result<()> {
        let order_num: i64 = order_id.parse().unwrap_or(0);
        let body = json!({
            "pair": pair.snake_symbol(),
            "order_id": order_num,
        });
        let raw = serde_json::to_string(&body)?;
        self.post("/v1/user/spot/cancel_order", &raw).await?;
        Ok(())
    }

    async fn fetch_order(&self, pair: Pair, order_id: &str) -> Result<OrderAck> {
        let path = format!(
            "/v1/user/spot/order?pair={}&order_id={order_id}",
            pair.snake_symbol()
        );
        let value = self.get(&path).await?;
        let data = value
            .get("data")
            .ok_or_else(|| anyhow!("bitbank fetch missing data: {value}"))?;
        parse_order(pair, data)
    }
}

fn parse_order(pair: Pair, data: &Value) -> Result<OrderAck> {
    let order_id = data
        .get("order_id")
        .map(|v| match v {
            Value::Number(n) => n.to_string(),
            Value::String(s) => s.clone(),
            _ => String::new(),
        })
        .filter(|s| !s.is_empty())
        .ok_or_else(|| anyhow!("bitbank order missing order_id: {data}"))?;
    let filled = data
        .get("executed_amount")
        .and_then(parse_f64)
        .unwrap_or(0.0);
    let avg = data.get("average_price").and_then(parse_f64).unwrap_or(0.0);
    let side = match data.get("side").and_then(|v| v.as_str()) {
        Some("sell") => OrderSide::Sell,
        _ => OrderSide::Buy,
    };
    Ok(OrderAck {
        exchange: Exchange::Bitbank,
        order_id,
        pair,
        side,
        status: data
            .get("status")
            .and_then(|v| v.as_str())
            .unwrap_or("UNKNOWN")
            .to_string(),
        requested_qty: data.get("start_amount").and_then(parse_f64).unwrap_or(0.0),
        filled_qty: filled,
        avg_price: avg,
    })
}
