//! Binance Japan public depth feed.
//!
//! Combined stream (user-specified):
//! `wss://stream.binance.com:9443/stream?streams=btcjpy@depth20@100ms/...`
//!
//! Some networks geo-block `stream.binance.com` with HTTP 451. The feed then
//! falls back to the public market-data mirror
//! `wss://data-stream.binance.vision` (same payload) and, if that also fails,
//! REST snapshots from `https://data-api.binance.vision/api/v3/depth`.
//!
//! `depth20@100ms` already publishes a top-20 snapshot every 100 ms, so the
//! local book is replaced wholesale — no diff sequencing is required.

use super::{http_client, next_text, parse_levels, ws_connect, BookSink, ExchangeFeed};
use crate::orderbook::OrderBookEngine;
use crate::types::{Exchange, Pair};
use anyhow::{anyhow, Result};
use chrono::Utc;
use serde_json::Value;
use std::future::Future;
use std::pin::Pin;
use tracing::{info, warn};

const PRIMARY_WS: &str = "wss://stream.binance.com:9443/stream?streams=";
const FALLBACK_WS: &str = "wss://data-stream.binance.vision/stream?streams=";
const REST_DEPTH: &str = "https://data-api.binance.vision/api/v3/depth";

/// Live Binance Japan depth feed.
#[derive(Debug, Default, Clone)]
pub struct BinanceFeed;

impl ExchangeFeed for BinanceFeed {
    fn exchange(&self) -> Exchange {
        Exchange::BinanceJapan
    }

    fn run<'a>(&'a self, sink: BookSink) -> Pin<Box<dyn Future<Output = Result<()>> + Send + 'a>> {
        Box::pin(async move { run_binance(sink).await })
    }
}

async fn run_binance(sink: BookSink) -> Result<()> {
    bootstrap_rest(&sink).await;
    let streams = Exchange::BinanceJapan
        .supported_pairs()
        .map(|p| format!("{}@depth20@100ms", p.binance_symbol().to_lowercase()))
        .collect::<Vec<_>>()
        .join("/");

    let primary = format!("{PRIMARY_WS}{streams}");
    match stream_loop(&primary, &sink).await {
        Ok(()) => Ok(()),
        Err(err) => {
            warn!(error = %err, "Binance primary WS failed; trying data-stream.binance.vision");
            let fallback = format!("{FALLBACK_WS}{streams}");
            match stream_loop(&fallback, &sink).await {
                Ok(()) => Ok(()),
                Err(err2) => {
                    warn!(error = %err2, "Binance fallback WS failed; polling REST");
                    rest_poll_loop(&sink).await
                }
            }
        }
    }
}

async fn stream_loop(url: &str, sink: &BookSink) -> Result<()> {
    let mut ws = ws_connect(url).await?;
    sink.set_connected(Exchange::BinanceJapan, true, None);
    info!(url, "Binance depth stream connected");
    loop {
        let Some(text) = next_text(&mut ws).await? else {
            return Err(anyhow!("Binance websocket closed"));
        };
        if let Err(err) = handle_message(&text, sink) {
            warn!(error = %err, "Binance message parse error");
        }
    }
}

fn handle_message(text: &str, sink: &BookSink) -> Result<()> {
    let v: Value = serde_json::from_str(text)?;
    let stream = v.get("stream").and_then(|s| s.as_str()).unwrap_or("");
    let data = v.get("data").unwrap_or(&v);
    let pair = pair_from_stream(stream).or_else(|| {
        data.get("s")
            .and_then(|s| s.as_str())
            .and_then(Pair::parse_label)
    });
    let Some(pair) = pair else {
        return Ok(());
    };
    apply_depth(pair, data, sink)
}

fn pair_from_stream(stream: &str) -> Option<Pair> {
    let symbol = stream.split('@').next()?.to_uppercase();
    Pair::parse_label(&symbol)
}

fn apply_depth(pair: Pair, data: &Value, sink: &BookSink) -> Result<()> {
    let bids = data
        .get("bids")
        .or_else(|| data.get("b"))
        .map(parse_levels)
        .unwrap_or_default();
    let asks = data
        .get("asks")
        .or_else(|| data.get("a"))
        .map(parse_levels)
        .unwrap_or_default();
    if bids.is_empty() && asks.is_empty() {
        return Ok(());
    }
    let seq = data.get("lastUpdateId").and_then(|v| v.as_u64());
    let mut engine = OrderBookEngine::new(Exchange::BinanceJapan, pair);
    engine.replace_snapshot(bids, asks, seq, Utc::now());
    sink.publish_engine(&engine);
    Ok(())
}

async fn bootstrap_rest(sink: &BookSink) {
    let client = http_client();
    for pair in Exchange::BinanceJapan.supported_pairs() {
        if let Err(err) = fetch_rest_book(&client, pair, sink).await {
            warn!(%pair, error = %err, "Binance REST bootstrap failed");
        }
    }
}

async fn rest_poll_loop(sink: &BookSink) -> Result<()> {
    let client = http_client();
    sink.set_connected(Exchange::BinanceJapan, true, None);
    loop {
        for pair in Exchange::BinanceJapan.supported_pairs() {
            if let Err(err) = fetch_rest_book(&client, pair, sink).await {
                warn!(%pair, error = %err, "Binance REST poll failed");
            }
        }
        tokio::time::sleep(std::time::Duration::from_millis(400)).await;
    }
}

async fn fetch_rest_book(client: &reqwest::Client, pair: Pair, sink: &BookSink) -> Result<()> {
    let url = format!("{REST_DEPTH}?symbol={}&limit=20", pair.binance_symbol());
    let v: Value = client
        .get(url)
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    apply_depth(pair, &v, sink)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_combined_stream_payload() {
        let sink = BookSink::new();
        let payload = r#"{
            "stream":"ethjpy@depth20@100ms",
            "data":{
                "lastUpdateId": 42,
                "bids":[["251000.00","1.5"]],
                "asks":[["251010.00","1.2"]]
            }
        }"#;
        handle_message(payload, &sink).unwrap();
        let books = sink.snapshot_books();
        let book = books.get(&(Exchange::BinanceJapan, Pair::EthJpy)).unwrap();
        assert_eq!(book.best_bid(), Some(251000.0));
        assert_eq!(book.best_ask(), Some(251010.0));
    }
}
