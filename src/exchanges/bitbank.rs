//! bitbank public depth feed over Socket.IO v4 / Engine.IO v4.
//!
//! Connect: `wss://stream.bitbank.cc/socket.io/?EIO=4&transport=websocket`
//! Handshake: server `0{...}` → client `40` → server `40{...}`
//! Join: `42["join-room","depth_whole_btc_jpy"]`
//! Heartbeat: server `2` → client `3`
//!
//! `depth_whole_*` already carries up to 200 levels, so each message replaces
//! the local book. REST bootstrap: `https://public.bitbank.cc/btc_jpy/depth`.

use super::{http_client, next_text, parse_levels, ws_connect, BookSink, ExchangeFeed};
use crate::orderbook::OrderBookEngine;
use crate::types::{Exchange, Pair};
use anyhow::{anyhow, Result};
use chrono::Utc;
use futures_util::SinkExt;
use serde_json::Value;
use std::future::Future;
use std::pin::Pin;
use tokio_tungstenite::tungstenite::Message;
use tracing::{info, warn};

const WS_URL: &str = "wss://stream.bitbank.cc/socket.io/?EIO=4&transport=websocket";

/// Live bitbank depth feed.
#[derive(Debug, Default, Clone)]
pub struct BitbankFeed;

impl ExchangeFeed for BitbankFeed {
    fn exchange(&self) -> Exchange {
        Exchange::Bitbank
    }

    fn run<'a>(&'a self, sink: BookSink) -> Pin<Box<dyn Future<Output = Result<()>> + Send + 'a>> {
        Box::pin(async move { run_bitbank(sink).await })
    }
}

async fn run_bitbank(sink: BookSink) -> Result<()> {
    bootstrap_rest(&sink).await;
    let mut ws = ws_connect(WS_URL).await?;
    info!("bitbank websocket connected, waiting for Engine.IO open");

    // Engine.IO open packet.
    let open = next_text(&mut ws)
        .await?
        .ok_or_else(|| anyhow!("bitbank closed before open packet"))?;
    if !open.starts_with('0') {
        return Err(anyhow!("unexpected bitbank open packet: {open}"));
    }
    ws.send(Message::Text("40".into())).await?;

    // Wait for the namespace ack, answering pings if they arrive first.
    loop {
        let Some(msg) = next_text(&mut ws).await? else {
            return Err(anyhow!("bitbank closed during handshake"));
        };
        if msg == "2" {
            ws.send(Message::Text("3".into())).await?;
            continue;
        }
        if msg.starts_with("40") {
            break;
        }
    }

    for pair in Exchange::Bitbank.supported_pairs() {
        let room = format!("depth_whole_{}", pair.snake_symbol());
        let frame = format!(r#"42["join-room","{room}"]"#);
        ws.send(Message::Text(frame)).await?;
    }
    sink.set_connected(Exchange::Bitbank, true, None);
    info!("bitbank joined depth_whole rooms");

    // depth_whole can pause longer than the 10s staleness guard. REST keepalive
    // keeps bitbank routes visible between whole-book pushes.
    let mut poll = tokio::time::interval(std::time::Duration::from_secs(2));
    poll.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tokio::select! {
            msg = next_text(&mut ws) => {
                let Some(msg) = msg? else {
                    return Err(anyhow!("bitbank websocket closed"));
                };
                if msg == "2" {
                    ws.send(Message::Text("3".into())).await?;
                    continue;
                }
                if let Err(err) = handle_sio_message(&msg, &sink) {
                    warn!(error = %err, "bitbank message parse error");
                }
            }
            _ = poll.tick() => {
                bootstrap_rest(&sink).await;
            }
        }
    }
}

fn handle_sio_message(msg: &str, sink: &BookSink) -> Result<()> {
    let Some(json_part) = msg.strip_prefix("42") else {
        return Ok(());
    };
    let v: Value = serde_json::from_str(json_part)?;
    let Some(arr) = v.as_array() else {
        return Ok(());
    };
    if arr.first().and_then(|x| x.as_str()) != Some("message") {
        return Ok(());
    }
    let payload = arr.get(1).ok_or_else(|| anyhow!("missing payload"))?;
    let room = payload
        .get("room_name")
        .and_then(|r| r.as_str())
        .unwrap_or("");
    let Some(pair) = room
        .strip_prefix("depth_whole_")
        .and_then(Pair::parse_label)
    else {
        return Ok(());
    };
    let data = payload
        .get("message")
        .and_then(|m| m.get("data"))
        .ok_or_else(|| anyhow!("missing depth data"))?;
    apply_depth(pair, data, sink);
    Ok(())
}

fn apply_depth(pair: Pair, data: &Value, sink: &BookSink) {
    let bids = data.get("bids").map(parse_levels).unwrap_or_default();
    let asks = data.get("asks").map(parse_levels).unwrap_or_default();
    if bids.is_empty() && asks.is_empty() {
        return;
    }
    let seq = data.get("sequenceId").and_then(|s| {
        s.as_u64()
            .or_else(|| s.as_str().and_then(|t| t.parse().ok()))
    });
    let mut engine = OrderBookEngine::new(Exchange::Bitbank, pair);
    engine.replace_snapshot(bids, asks, seq, Utc::now());
    sink.publish_engine(&engine);
}

async fn bootstrap_rest(sink: &BookSink) {
    let client = http_client();
    for pair in Exchange::Bitbank.supported_pairs() {
        let url = format!("https://public.bitbank.cc/{}/depth", pair.snake_symbol());
        match client.get(&url).send().await {
            Ok(resp) => match resp.error_for_status() {
                Ok(ok) => match ok.json::<Value>().await {
                    Ok(v) => {
                        if v.get("success").and_then(|s| s.as_i64()) == Some(1) {
                            if let Some(data) = v.get("data") {
                                apply_depth(pair, data, sink);
                            }
                        }
                    }
                    Err(err) => warn!(%pair, error = %err, "bitbank REST JSON error"),
                },
                Err(err) => warn!(%pair, error = %err, "bitbank REST HTTP error"),
            },
            Err(err) => warn!(%pair, error = %err, "bitbank REST bootstrap failed"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_socketio_depth_whole() {
        let sink = BookSink::new();
        let msg = r#"42["message",{"room_name":"depth_whole_btc_jpy","message":{"data":{"asks":[["7555000","0.1"]],"bids":[["7554000","0.2"]],"sequenceId":"99"}}}]"#;
        handle_sio_message(msg, &sink).unwrap();
        let books = sink.snapshot_books();
        let book = books.get(&(Exchange::Bitbank, Pair::BtcJpy)).unwrap();
        assert_eq!(book.best_bid(), Some(7_554_000.0));
        assert_eq!(book.best_ask(), Some(7_555_000.0));
        assert_eq!(book.sequence, Some(99));
    }
}
