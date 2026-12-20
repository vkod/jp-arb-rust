//! Coincheck public order-book feed.
//!
//! Coincheck streams **diffs**, not full snapshots. The feed therefore:
//!
//! 1. Downloads `GET https://coincheck.com/api/order_books?pair=btc_jpy`.
//! 2. Subscribes to `[pair]-orderbook`.
//! 3. Applies each diff locally; quantity `0` deletes a price level.
//!
//! The Phase 1 brief lists `wss://stream.coincheck.com`. That host currently
//! answers public subscribe frames with `Invalid JSON format` / `Unauthorized`
//! (it behaves like the private socket). The documented public endpoint
//! `wss://ws-api.coincheck.com/` accepts
//! `{"type":"subscribe","channel":"btc_jpy-orderbook"}` and is used as the
//! working fallback after the specified URL is tried first.

use super::{http_client, next_text, parse_levels, ws_connect, BookSink, ExchangeFeed};
use crate::orderbook::OrderBookEngine;
use crate::types::{Exchange, Pair};
use anyhow::{anyhow, Result};
use chrono::Utc;
use futures_util::SinkExt;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use tokio::sync::Mutex;
use tokio_tungstenite::tungstenite::Message;
use tracing::{info, warn};

const PRIMARY_WS: &str = "wss://stream.coincheck.com";
const FALLBACK_WS: &str = "wss://ws-api.coincheck.com/";
const REST_URL: &str = "https://coincheck.com/api/order_books";

/// Live Coincheck order-book feed.
#[derive(Debug, Default, Clone)]
pub struct CoincheckFeed;

impl ExchangeFeed for CoincheckFeed {
    fn exchange(&self) -> Exchange {
        Exchange::Coincheck
    }

    fn run<'a>(&'a self, sink: BookSink) -> Pin<Box<dyn Future<Output = Result<()>> + Send + 'a>> {
        Box::pin(async move { run_coincheck(sink).await })
    }
}

async fn run_coincheck(sink: BookSink) -> Result<()> {
    let books = Arc::new(Mutex::new(HashMap::<Pair, OrderBookEngine>::new()));
    bootstrap_rest(&sink, &books).await;

    match stream_loop(PRIMARY_WS, &sink, &books).await {
        Ok(()) => Ok(()),
        Err(err) => {
            warn!(error = %err, "Coincheck primary WS failed; trying ws-api.coincheck.com");
            stream_loop(FALLBACK_WS, &sink, &books).await
        }
    }
}

async fn stream_loop(
    url: &str,
    sink: &BookSink,
    books: &Arc<Mutex<HashMap<Pair, OrderBookEngine>>>,
) -> Result<()> {
    let mut ws = ws_connect(url).await?;
    for pair in Exchange::Coincheck.supported_pairs() {
        let sub = json!({
            "type": "subscribe",
            "channel": format!("{}-orderbook", pair.snake_symbol()),
        });
        ws.send(Message::Text(sub.to_string())).await?;
    }
    sink.set_connected(Exchange::Coincheck, true, None);
    info!(url, "Coincheck websocket subscribed");

    let mut heal = tokio::time::interval(std::time::Duration::from_secs(3));
    heal.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tokio::select! {
            msg = next_text(&mut ws) => {
                let Some(text) = msg? else {
                    return Err(anyhow!("Coincheck websocket closed"));
                };
                if text.contains("Invalid JSON") || text.contains("Unauthorized") {
                    return Err(anyhow!("Coincheck subscribe rejected: {text}"));
                }
                if let Err(err) = handle_message(&text, sink, books).await {
                    warn!(error = %err, "Coincheck message parse error");
                }
            }
            _ = heal.tick() => {
                // Periodic REST resync keeps the local diff book honest.
                bootstrap_rest(sink, books).await;
            }
        }
    }
}

async fn handle_message(
    text: &str,
    sink: &BookSink,
    books: &Arc<Mutex<HashMap<Pair, OrderBookEngine>>>,
) -> Result<bool> {
    let v: Value = serde_json::from_str(text)?;
    let Some(arr) = v.as_array() else {
        return Ok(false);
    };
    let pair_label = arr.first().and_then(|x| x.as_str()).unwrap_or("");
    let Some(pair) = Pair::parse_label(pair_label) else {
        return Ok(false);
    };
    let data = arr
        .get(1)
        .ok_or_else(|| anyhow!("missing coincheck data"))?;
    let bids = data.get("bids").map(parse_levels).unwrap_or_default();
    let asks = data.get("asks").map(parse_levels).unwrap_or_default();

    let mut guard = books.lock().await;
    let engine = guard
        .entry(pair)
        .or_insert_with(|| OrderBookEngine::new(Exchange::Coincheck, pair));
    engine.apply_diff(bids, asks, Utc::now());
    if engine.is_crossed() {
        // Missed deletes can leave a phantom bid above the ask. Heal from REST
        // rather than publishing a crossed book into the scanner.
        drop(guard);
        warn!(%pair, "Coincheck local book crossed; refreshing REST snapshot");
        refresh_pair(pair, sink, books).await;
        return Ok(true);
    }
    sink.publish_engine(engine);
    Ok(true)
}

async fn bootstrap_rest(sink: &BookSink, books: &Arc<Mutex<HashMap<Pair, OrderBookEngine>>>) {
    for pair in Exchange::Coincheck.supported_pairs() {
        refresh_pair(pair, sink, books).await;
    }
}

async fn refresh_pair(
    pair: Pair,
    sink: &BookSink,
    books: &Arc<Mutex<HashMap<Pair, OrderBookEngine>>>,
) {
    let client = http_client();
    let url = format!("{REST_URL}?pair={}", pair.snake_symbol());
    match client.get(&url).send().await {
        Ok(resp) => match resp.error_for_status() {
            Ok(ok) => match ok.json::<Value>().await {
                Ok(v) => {
                    let bids = v.get("bids").map(parse_levels).unwrap_or_default();
                    let asks = v.get("asks").map(parse_levels).unwrap_or_default();
                    let mut engine = OrderBookEngine::new(Exchange::Coincheck, pair);
                    engine.replace_snapshot(bids, asks, None, Utc::now());
                    sink.publish_engine(&engine);
                    books.lock().await.insert(pair, engine);
                }
                Err(err) => warn!(%pair, error = %err, "Coincheck REST JSON error"),
            },
            Err(err) => warn!(%pair, error = %err, "Coincheck REST HTTP error"),
        },
        Err(err) => warn!(%pair, error = %err, "Coincheck REST bootstrap failed"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn applies_diff_and_deletes_zero_qty() {
        let sink = BookSink::new();
        let books = Arc::new(Mutex::new(HashMap::new()));
        {
            let mut engine = OrderBookEngine::new(Exchange::Coincheck, Pair::BtcJpy);
            engine.replace_snapshot(
                vec![(100.0, 1.0), (99.0, 1.0)],
                vec![(101.0, 1.0)],
                None,
                Utc::now(),
            );
            books.lock().await.insert(Pair::BtcJpy, engine);
        }
        let msg = r#"["btc_jpy",{"bids":[["100.0","0"],["98.5","2.0"]],"asks":[["101.0","0.5"]],"last_update_at":"1"}]"#;
        handle_message(msg, &sink, &books).await.unwrap();
        let snap = sink.snapshot_books();
        let book = snap.get(&(Exchange::Coincheck, Pair::BtcJpy)).unwrap();
        assert_eq!(book.best_bid(), Some(99.0));
        assert_eq!(book.best_ask(), Some(101.0));
        assert_eq!(book.asks[0].qty, 0.5);
    }
}
