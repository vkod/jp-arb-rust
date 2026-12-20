//! Exchange feed trait, shared book sink, and reconnect helpers.
//!
//! Each live venue runs as its own Tokio task. The task owns the socket,
//! parses venue-specific JSON, and writes normalized [`OrderBook`] snapshots
//! into a shared map. If the socket drops, [`run_with_reconnect`] sleeps with
//! exponential backoff and tries again — market-data gaps are expected, and
//! the scanner's 10-second staleness guard keeps a frozen book from printing
//! a phantom arb.

pub mod binance;
pub mod bitbank;
pub mod coincheck;
pub mod demo;
pub mod gmo;

use crate::orderbook::OrderBookEngine;
use crate::types::{Exchange, FeedHealth, OrderBook, Pair};
use anyhow::Result;
use chrono::{DateTime, Utc};
use futures_util::{SinkExt, StreamExt};
use parking_lot::RwLock;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::watch;
use tokio_tungstenite::tungstenite::Message;
use tracing::{info, warn};

/// Shared live books plus per-venue health counters.
#[derive(Clone)]
pub struct BookSink {
    inner: Arc<BookSinkInner>,
}

struct BookSinkInner {
    books: RwLock<HashMap<(Exchange, Pair), OrderBookEngine>>,
    health: RwLock<HashMap<Exchange, FeedHealth>>,
    ticks: AtomicU64,
    notify: watch::Sender<u64>,
}

impl BookSink {
    /// Empty sink covering every Phase 1 venue.
    pub fn new() -> Self {
        let mut health = HashMap::new();
        for ex in Exchange::ALL {
            health.insert(
                ex,
                FeedHealth {
                    exchange: ex,
                    connected: false,
                    latency_ms: 0,
                    reconnects: 0,
                    last_error: None,
                    ticks: 0,
                },
            );
        }
        let (notify, _) = watch::channel(0u64);
        Self {
            inner: Arc::new(BookSinkInner {
                books: RwLock::new(HashMap::new()),
                health: RwLock::new(health),
                ticks: AtomicU64::new(0),
                notify,
            }),
        }
    }

    /// Subscribe to book-generation ticks (scanner / tests).
    pub fn subscribe(&self) -> watch::Receiver<u64> {
        self.inner.notify.subscribe()
    }

    /// Publish a full engine snapshot.
    pub fn publish_engine(&self, engine: &OrderBookEngine) {
        self.publish_book(engine.snapshot());
    }

    /// Publish a normalized book and bump health counters.
    pub fn publish_book(&self, book: OrderBook) {
        let exchange = book.exchange;
        let now = Utc::now();
        let latency_ms = now
            .signed_duration_since(book.updated_at)
            .num_milliseconds()
            .max(0) as u64;
        {
            let mut books = self.inner.books.write();
            books.insert(
                (book.exchange, book.pair),
                OrderBookEngine::from_snapshot(&book),
            );
        }
        {
            let mut health = self.inner.health.write();
            if let Some(h) = health.get_mut(&exchange) {
                h.connected = true;
                h.latency_ms = latency_ms.min(60_000);
                h.last_error = None;
                h.ticks = h.ticks.saturating_add(1);
            }
        }
        let n = self.inner.ticks.fetch_add(1, Ordering::Relaxed) + 1;
        let _ = self.inner.notify.send(n);
    }

    /// Mark a venue connected or disconnected.
    pub fn set_connected(&self, exchange: Exchange, connected: bool, error: Option<String>) {
        let mut health = self.inner.health.write();
        if let Some(h) = health.get_mut(&exchange) {
            h.connected = connected;
            if !connected {
                h.reconnects = h.reconnects.saturating_add(1);
            }
            h.last_error = error;
        }
    }

    /// Record a retryable feed error without flipping reconnects twice.
    pub fn set_error(&self, exchange: Exchange, error: String) {
        let mut health = self.inner.health.write();
        if let Some(h) = health.get_mut(&exchange) {
            h.connected = false;
            h.last_error = Some(error);
        }
    }

    /// Clone the current books as immutable snapshots.
    pub fn snapshot_books(&self) -> HashMap<(Exchange, Pair), OrderBook> {
        self.inner
            .books
            .read()
            .iter()
            .map(|(k, v)| (*k, v.snapshot()))
            .collect()
    }

    /// Clone feed health rows in dashboard order.
    pub fn health_rows(&self) -> Vec<FeedHealth> {
        let health = self.inner.health.read();
        Exchange::ALL
            .iter()
            .filter_map(|ex| health.get(ex).cloned())
            .collect()
    }

    /// Total book updates since start.
    pub fn total_ticks(&self) -> u64 {
        self.inner.ticks.load(Ordering::Relaxed)
    }

    /// Refresh `latency_ms` from book ages (called by the health ticker).
    pub fn refresh_latency(&self, now: DateTime<Utc>) {
        let books = self.inner.books.read();
        let mut newest: HashMap<Exchange, DateTime<Utc>> = HashMap::new();
        for ((ex, _), engine) in books.iter() {
            newest
                .entry(*ex)
                .and_modify(|t| {
                    if engine.updated_at() > *t {
                        *t = engine.updated_at();
                    }
                })
                .or_insert(engine.updated_at());
        }
        drop(books);
        let mut health = self.inner.health.write();
        for (ex, ts) in newest {
            if let Some(h) = health.get_mut(&ex) {
                h.latency_ms = now.signed_duration_since(ts).num_milliseconds().max(0) as u64;
            }
        }
    }
}

impl Default for BookSink {
    fn default() -> Self {
        Self::new()
    }
}

/// Venue-specific market-data task.
pub trait ExchangeFeed: Send + Sync {
    /// Venue this feed owns.
    fn exchange(&self) -> Exchange;

    /// Run until the socket dies. Reconnect is handled by the caller.
    fn run<'a>(
        &'a self,
        sink: BookSink,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<()>> + Send + 'a>>;
}

/// Drive `feed` forever with exponential backoff (1s → 30s).
pub async fn run_with_reconnect(feed: Arc<dyn ExchangeFeed>, sink: BookSink) {
    let exchange = feed.exchange();
    let mut delay = Duration::from_secs(1);
    loop {
        info!(%exchange, "feed connecting");
        match feed.run(sink.clone()).await {
            Ok(()) => {
                warn!(%exchange, "feed ended without error; reconnecting");
                sink.set_connected(exchange, false, Some("feed ended".into()));
            }
            Err(err) => {
                warn!(%exchange, error = %err, "feed error");
                sink.set_connected(exchange, false, Some(err.to_string()));
            }
        }
        tokio::time::sleep(delay).await;
        delay = (delay * 2).min(Duration::from_secs(30));
    }
}

/// Connect a WebSocket URL with a rustls connector (webpki roots).
pub async fn ws_connect(
    url: &str,
) -> Result<
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>,
> {
    let (ws, _) = tokio_tungstenite::connect_async(url).await?;
    Ok(ws)
}

/// Read the next text/binary payload, answering protocol pings.
pub async fn next_text<S>(ws: &mut S) -> Result<Option<String>>
where
    S: StreamExt<Item = Result<Message, tokio_tungstenite::tungstenite::Error>>
        + SinkExt<Message>
        + Unpin,
    <S as futures_util::Sink<Message>>::Error: std::error::Error + Send + Sync + 'static,
{
    while let Some(msg) = ws.next().await {
        match msg? {
            Message::Text(t) => return Ok(Some(t.to_string())),
            Message::Binary(b) => {
                if let Ok(t) = String::from_utf8(b.to_vec()) {
                    return Ok(Some(t));
                }
            }
            Message::Ping(p) => {
                ws.send(Message::Pong(p)).await?;
            }
            Message::Pong(_) | Message::Frame(_) => {}
            Message::Close(_) => return Ok(None),
        }
    }
    Ok(None)
}

/// Parse a JSON number that may arrive as a string.
pub fn parse_f64(v: &serde_json::Value) -> Option<f64> {
    match v {
        serde_json::Value::Number(n) => n.as_f64(),
        serde_json::Value::String(s) => s.parse().ok(),
        _ => None,
    }
}

/// Parse `[price, qty]` pairs used by Binance, bitbank, and Coincheck.
pub fn parse_levels(arr: &serde_json::Value) -> Vec<(f64, f64)> {
    let Some(rows) = arr.as_array() else {
        return Vec::new();
    };
    let mut out = Vec::with_capacity(rows.len());
    for row in rows {
        if let Some(pair) = row.as_array() {
            if pair.len() >= 2 {
                if let (Some(px), Some(qty)) = (parse_f64(&pair[0]), parse_f64(&pair[1])) {
                    out.push((px, qty));
                }
            }
        }
    }
    out
}

/// Shared HTTP client for REST snapshots.
pub fn http_client() -> reqwest::Client {
    reqwest::Client::builder()
        .timeout(Duration::from_secs(8))
        .user_agent("jp-arb-rust/0.1 (paper scanner)")
        .build()
        .expect("reqwest client")
}
