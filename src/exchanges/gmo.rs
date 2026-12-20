//! GMO Coin public order-book feed.
//!
//! Socket: `wss://api.coin.z.com/ws/public/v1`
//! Subscribe: `{"command":"subscribe","channel":"orderbooks","symbol":"BTC_JPY"}`
//!
//! GMO rate-limits subscribe frames, so this feed staggers them by one second.
//! Each `orderbooks` message is a full snapshot (asks ascending, bids
//! descending). REST bootstrap: `GET /public/v1/orderbooks?symbol=BTC_JPY`.

use super::{http_client, next_text, parse_f64, ws_connect, BookSink, ExchangeFeed};
use crate::orderbook::OrderBookEngine;
use crate::types::{Exchange, Pair};
use anyhow::{anyhow, Result};
use chrono::Utc;
use futures_util::SinkExt;
use serde_json::{json, Value};
use std::future::Future;
use std::pin::Pin;
use std::time::Duration;
use tokio_tungstenite::tungstenite::Message;
use tracing::{info, warn};

const WS_URL: &str = "wss://api.coin.z.com/ws/public/v1";
const REST_URL: &str = "https://api.coin.z.com/public/v1/orderbooks";

/// Live GMO Coin order-book feed.
#[derive(Debug, Default, Clone)]
pub struct GmoFeed;

impl ExchangeFeed for GmoFeed {
    fn exchange(&self) -> Exchange {
        Exchange::GmoCoin
    }

    fn run<'a>(&'a self, sink: BookSink) -> Pin<Box<dyn Future<Output = Result<()>> + Send + 'a>> {
        Box::pin(async move { run_gmo(sink).await })
    }
}

async fn run_gmo(sink: BookSink) -> Result<()> {
    bootstrap_rest(&sink).await;
    let mut ws = ws_connect(WS_URL).await?;
    sink.set_connected(Exchange::GmoCoin, true, None);
    info!("GMO Coin websocket connected");

    for pair in Exchange::GmoCoin.supported_pairs() {
        let sub = json!({
            "command": "subscribe",
            "channel": "orderbooks",
            "symbol": pair.gmo_symbol(),
        });
        ws.send(Message::Text(sub.to_string())).await?;
        tokio::time::sleep(Duration::from_secs(1)).await;
    }

    loop {
        let Some(text) = next_text(&mut ws).await? else {
            return Err(anyhow!("GMO websocket closed"));
        };
        if let Err(err) = handle_message(&text, &sink) {
            warn!(error = %err, "GMO message parse error");
        }
    }
}

fn handle_message(text: &str, sink: &BookSink) -> Result<()> {
    let v: Value = serde_json::from_str(text)?;
    if v.get("channel").and_then(|c| c.as_str()) != Some("orderbooks") {
        return Ok(());
    }
    let symbol = v.get("symbol").and_then(|s| s.as_str()).unwrap_or("");
    let Some(pair) = Pair::parse_label(symbol) else {
        return Ok(());
    };
    apply_book(pair, &v, sink);
    Ok(())
}

fn apply_book(pair: Pair, v: &Value, sink: &BookSink) {
    let bids = parse_gmo_side(v.get("bids"));
    let asks = parse_gmo_side(v.get("asks"));
    if bids.is_empty() && asks.is_empty() {
        return;
    }
    let mut engine = OrderBookEngine::new(Exchange::GmoCoin, pair);
    engine.replace_snapshot(bids, asks, None, Utc::now());
    sink.publish_engine(&engine);
}

fn parse_gmo_side(side: Option<&Value>) -> Vec<(f64, f64)> {
    let Some(rows) = side.and_then(|s| s.as_array()) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for row in rows {
        let px = row.get("price").and_then(parse_f64);
        let qty = row.get("size").and_then(parse_f64);
        if let (Some(px), Some(qty)) = (px, qty) {
            out.push((px, qty));
        }
    }
    out
}

async fn bootstrap_rest(sink: &BookSink) {
    let client = http_client();
    for pair in Exchange::GmoCoin.supported_pairs() {
        let url = format!("{REST_URL}?symbol={}", pair.gmo_symbol());
        match client.get(&url).send().await {
            Ok(resp) => match resp.error_for_status() {
                Ok(ok) => match ok.json::<Value>().await {
                    Ok(v) => {
                        if let Some(data) = v.get("data") {
                            apply_book(pair, data, sink);
                        }
                    }
                    Err(err) => warn!(%pair, error = %err, "GMO REST JSON error"),
                },
                Err(err) => warn!(%pair, error = %err, "GMO REST HTTP error"),
            },
            Err(err) => warn!(%pair, error = %err, "GMO REST bootstrap failed"),
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_gmo_snapshot() {
        let sink = BookSink::new();
        let payload = r#"{
            "channel":"orderbooks",
            "symbol":"ETH_JPY",
            "asks":[{"price":"251100","size":"1.2"}],
            "bids":[{"price":"251000","size":"0.8"}],
            "timestamp":"2026-12-20T02:00:00.000Z"
        }"#;
        handle_message(payload, &sink).unwrap();
        let books = sink.snapshot_books();
        let book = books.get(&(Exchange::GmoCoin, Pair::EthJpy)).unwrap();
        assert_eq!(book.best_bid(), Some(251000.0));
        assert_eq!(book.best_ask(), Some(251100.0));
    }
}
