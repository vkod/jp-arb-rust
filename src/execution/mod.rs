//! Authenticated exchange execution layer.
//!
//! Each venue implements [`ExecutionVenue`]: fetch balances, place / cancel /
//! fetch an order. Adapters sign with HMAC-SHA256 and talk REST. Tests inject
//! a mock base URL so signing, headers, payloads, and parsers can be exercised
//! against a local HTTP server without touching a real exchange.

pub mod binance;
pub mod bitbank;
pub mod coincheck;
pub mod gmo;
pub mod mock;
pub mod sign;

use crate::credentials::{CredentialStore, ExchangeCredentials};
use crate::types::{Exchange, Pair};
use anyhow::{anyhow, Result};
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

pub use binance::BinanceExecution;
pub use bitbank::BitbankExecution;
pub use coincheck::CoincheckExecution;
pub use gmo::GmoExecution;
pub use mock::MockExecutionVenue;

/// Buy or sell the base asset.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum OrderSide {
    /// Lift asks / spend JPY.
    Buy,
    /// Hit bids / spend coin.
    Sell,
}

impl OrderSide {
    /// Upper-case label used by Binance and GMO.
    pub fn as_upper(self) -> &'static str {
        match self {
            OrderSide::Buy => "BUY",
            OrderSide::Sell => "SELL",
        }
    }

    /// Lower-case label used by bitbank.
    pub fn as_lower(self) -> &'static str {
        match self {
            OrderSide::Buy => "buy",
            OrderSide::Sell => "sell",
        }
    }
}

/// How aggressively the order should take liquidity.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum LiveOrderType {
    /// Immediate-or-cancel / fill-and-kill limit at `limit_price`.
    LimitIoc,
    /// Unpriced market take.
    Market,
}

/// Request submitted to one venue.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OrderRequest {
    /// Market.
    pub pair: Pair,
    /// Buy or sell.
    pub side: OrderSide,
    /// Base quantity.
    pub qty: f64,
    /// Limit price in JPY (required for [`LiveOrderType::LimitIoc`]).
    pub limit_price: Option<f64>,
    /// IOC limit or market.
    pub order_type: LiveOrderType,
}

/// Venue acknowledgement / fill snapshot.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OrderAck {
    /// Venue.
    pub exchange: Exchange,
    /// Venue order id.
    pub order_id: String,
    /// Market.
    pub pair: Pair,
    /// Side.
    pub side: OrderSide,
    /// Venue status string.
    pub status: String,
    /// Quantity originally requested.
    pub requested_qty: f64,
    /// Quantity filled so far.
    pub filled_qty: f64,
    /// Average fill price in JPY (0 if nothing filled).
    pub avg_price: f64,
}

impl OrderAck {
    /// Treat a fill as complete when at least 99% of the requested size printed.
    pub fn is_filled(&self) -> bool {
        self.requested_qty > 0.0 && self.filled_qty + 1e-12 >= self.requested_qty * 0.99
    }

    /// Any positive fill.
    pub fn has_fill(&self) -> bool {
        self.filled_qty > 1e-12
    }
}

/// Free balances on one venue.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VenueBalances {
    /// Venue.
    pub exchange: Exchange,
    /// Free JPY cash.
    pub jpy_free: f64,
    /// Free coin inventory keyed by base ticker (`BTC`, `ETH`, …).
    pub coins: HashMap<String, f64>,
}

impl VenueBalances {
    /// Empty book for `exchange`.
    pub fn empty(exchange: Exchange) -> Self {
        Self {
            exchange,
            jpy_free: 0.0,
            coins: HashMap::new(),
        }
    }

    /// Free quantity of `asset` (case-insensitive).
    pub fn free_coin(&self, asset: &str) -> f64 {
        let upper = asset.to_ascii_uppercase();
        self.coins
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(&upper))
            .map(|(_, v)| *v)
            .unwrap_or(0.0)
    }
}

/// Authenticated private REST surface for one exchange.
#[async_trait]
pub trait ExecutionVenue: Send + Sync {
    /// Venue this adapter owns.
    fn exchange(&self) -> Exchange;

    /// Pull free JPY + coin balances.
    async fn fetch_balances(&self) -> Result<VenueBalances>;

    /// Submit a new order.
    async fn place_order(&self, req: &OrderRequest) -> Result<OrderAck>;

    /// Cancel a working order.
    async fn cancel_order(&self, pair: Pair, order_id: &str) -> Result<()>;

    /// Refresh one order's status / fills.
    async fn fetch_order(&self, pair: Pair, order_id: &str) -> Result<OrderAck>;
}

/// Shared HTTP client for private REST (5 s timeout matches the live leg budget).
pub fn private_http_client() -> reqwest::Client {
    reqwest::Client::builder()
        .timeout(Duration::from_secs(5))
        .user_agent("jp-arb-rust/0.2 (live execution)")
        .tcp_nodelay(true)
        .pool_max_idle_per_host(4)
        .pool_idle_timeout(Duration::from_secs(90))
        .http2_keep_alive_interval(Some(Duration::from_secs(20)))
        .build()
        .expect("reqwest private client")
}

/// Build live adapters for every venue that has credentials.
pub fn build_venues(store: &CredentialStore) -> HashMap<Exchange, Arc<dyn ExecutionVenue>> {
    let mut out: HashMap<Exchange, Arc<dyn ExecutionVenue>> = HashMap::new();
    if let Some(c) = store.get(Exchange::BinanceJapan) {
        out.insert(Exchange::BinanceJapan, Arc::new(BinanceExecution::new(c)));
    }
    if let Some(c) = store.get(Exchange::GmoCoin) {
        out.insert(Exchange::GmoCoin, Arc::new(GmoExecution::new(c)));
    }
    if let Some(c) = store.get(Exchange::Bitbank) {
        out.insert(Exchange::Bitbank, Arc::new(BitbankExecution::new(c)));
    }
    if let Some(c) = store.get(Exchange::Coincheck) {
        out.insert(Exchange::Coincheck, Arc::new(CoincheckExecution::new(c)));
    }
    out
}

/// Construct an adapter from explicit credentials (tests / custom bases).
pub fn venue_from_credentials(creds: &ExchangeCredentials) -> Arc<dyn ExecutionVenue> {
    match creds.exchange {
        Exchange::BinanceJapan => Arc::new(BinanceExecution::new(creds)),
        Exchange::GmoCoin => Arc::new(GmoExecution::new(creds)),
        Exchange::Bitbank => Arc::new(BitbankExecution::new(creds)),
        Exchange::Coincheck => Arc::new(CoincheckExecution::new(creds)),
    }
}

/// Parse a JSON number that may arrive as a string.
pub fn parse_f64(v: &serde_json::Value) -> Option<f64> {
    match v {
        serde_json::Value::Number(n) => n.as_f64(),
        serde_json::Value::String(s) => s.parse().ok(),
        _ => None,
    }
}

/// Format a base quantity without scientific notation.
pub fn fmt_qty(qty: f64) -> String {
    let s = format!("{qty:.8}");
    let trimmed = s.trim_end_matches('0').trim_end_matches('.');
    if trimmed.is_empty() {
        "0".into()
    } else {
        trimmed.to_string()
    }
}

/// Format a JPY price with pair-aware decimals.
pub fn fmt_price(pair: Pair, price: f64) -> String {
    match pair.price_decimals() {
        0 => format!("{:.0}", price.round()),
        d => format!("{price:.d$}"),
    }
}

/// Unix epoch milliseconds as a decimal string.
pub fn now_millis() -> String {
    chrono::Utc::now().timestamp_millis().to_string()
}

/// Require HTTP success and return the body text.
pub async fn read_body(resp: reqwest::Response) -> Result<String> {
    let status = resp.status();
    let body = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        return Err(anyhow!("HTTP {status}: {body}"));
    }
    Ok(body)
}

/// Next strictly increasing nonce (ms clock, bumped on collision).
pub fn next_nonce(last: &std::sync::atomic::AtomicU64) -> String {
    use std::sync::atomic::Ordering;
    let now = chrono::Utc::now().timestamp_millis().max(0) as u64;
    loop {
        let prev = last.load(Ordering::Relaxed);
        let next = now.max(prev.saturating_add(1));
        if last
            .compare_exchange(prev, next, Ordering::SeqCst, Ordering::Relaxed)
            .is_ok()
        {
            return next.to_string();
        }
    }
}
