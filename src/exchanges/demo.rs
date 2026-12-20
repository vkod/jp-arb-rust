//! Deterministic synthetic books for `--demo`.
//!
//! Demo mode lets the scanner, paper trader, dashboard, and tests run with
//! **no internet and no exchange reachability**. A seeded LCG walks ten
//! reference mids. Every few seconds one venue is cheapened on purpose so a
//! paper fill appears in the log — otherwise a quiet demo would look broken.

use super::BookSink;
use crate::orderbook::OrderBookEngine;
use crate::types::{Exchange, Pair};
use chrono::Utc;
use std::time::Duration;
use tracing::info;

/// Offline feed that publishes all venues × pairs on a timer.
#[derive(Debug, Clone)]
pub struct DemoFeed {
    seed: u64,
}

impl DemoFeed {
    /// Create a demo generator. `seed = 0` uses a fixed default so tests are stable.
    pub fn new(seed: u64) -> Self {
        Self {
            seed: if seed == 0 { 0xC0FFEE_u64 } else { seed },
        }
    }

    /// Run the synthetic publisher until the process exits.
    pub async fn run(self, sink: BookSink) {
        info!("demo feed started (synthetic books, no exchange sockets)");
        for ex in Exchange::ALL {
            sink.set_connected(ex, true, None);
        }
        let mut rng = Lcg::new(self.seed);
        let mut tick: u64 = 0;
        loop {
            tick = tick.wrapping_add(1);
            let now = Utc::now();
            for pair in Pair::ALL {
                let mid = demo_mid(pair, tick, &mut rng);
                for (i, ex) in Exchange::ALL.iter().enumerate() {
                    if !ex.supports_pair(pair) {
                        continue;
                    }
                    let mut venue_mid = mid * (1.0 + venue_bias(*ex, tick));
                    // Periodically open a takeable gap: GMO cheap, bitbank rich.
                    if tick % 40 < 8 && pair == Pair::EthJpy {
                        if *ex == Exchange::GmoCoin {
                            venue_mid *= 0.9988;
                        }
                        if *ex == Exchange::Bitbank {
                            venue_mid *= 1.0014;
                        }
                    }
                    let engine = synth_book(*ex, pair, venue_mid, i, now);
                    sink.publish_engine(&engine);
                }
            }
            tokio::time::sleep(Duration::from_millis(120)).await;
        }
    }
}

fn demo_mid(pair: Pair, tick: u64, rng: &mut Lcg) -> f64 {
    let base = match pair {
        Pair::BtcJpy => 7_550_000.0,
        Pair::EthJpy => 251_000.0,
        Pair::XrpJpy => 126.8,
        Pair::SolJpy => 9_650.0,
        Pair::DogeJpy => 8.0,
        Pair::AdaJpy => 21.3,
        Pair::LinkJpy => 1_273.0,
        Pair::AvaxJpy => 977.0,
        Pair::LtcJpy => 6_924.0,
        Pair::SuiJpy => 96.7,
    };
    let wave = ((tick as f64) / 17.0).sin() * 0.0004;
    let noise = (rng.next_f64() - 0.5) * 0.0003;
    base * (1.0 + wave + noise)
}

fn venue_bias(ex: Exchange, tick: u64) -> f64 {
    let phase = match ex {
        Exchange::BinanceJapan => 0.0,
        Exchange::GmoCoin => 0.7,
        Exchange::Bitbank => 1.4,
        Exchange::Coincheck => 2.1,
    };
    ((tick as f64) / 11.0 + phase).sin() * 0.00025
}

fn synth_book(
    exchange: Exchange,
    pair: Pair,
    mid: f64,
    venue_idx: usize,
    now: chrono::DateTime<Utc>,
) -> OrderBookEngine {
    let tick = tick_size(pair);
    let half_spread = tick * (1.0 + venue_idx as f64 * 0.15);
    let mut bids = Vec::new();
    let mut asks = Vec::new();
    for level in 0..12 {
        let bid_px = round_tick(mid - half_spread - tick * level as f64, tick);
        let ask_px = round_tick(mid + half_spread + tick * level as f64, tick);
        let qty = level_qty(pair, level);
        bids.push((bid_px, qty));
        asks.push((ask_px, qty * 0.95));
    }
    let mut engine = OrderBookEngine::new(exchange, pair);
    engine.replace_snapshot(bids, asks, Some(now.timestamp_millis() as u64), now);
    engine
}

fn tick_size(pair: Pair) -> f64 {
    match pair {
        Pair::BtcJpy => 1.0,
        Pair::EthJpy => 1.0,
        Pair::XrpJpy => 0.001,
        Pair::SolJpy => 1.0,
        Pair::DogeJpy => 0.001,
        Pair::AdaJpy => 0.001,
        Pair::LinkJpy => 1.0,
        Pair::AvaxJpy => 0.001,
        Pair::LtcJpy => 0.1,
        Pair::SuiJpy => 0.001,
    }
}

fn round_tick(px: f64, tick: f64) -> f64 {
    (px / tick).round() * tick
}

fn level_qty(pair: Pair, level: usize) -> f64 {
    let base = match pair {
        Pair::BtcJpy => 0.08,
        Pair::EthJpy => 1.4,
        Pair::XrpJpy => 8_000.0,
        Pair::SolJpy => 40.0,
        Pair::DogeJpy => 80_000.0,
        Pair::AdaJpy => 20_000.0,
        Pair::LinkJpy => 80.0,
        Pair::AvaxJpy => 60.0,
        Pair::LtcJpy => 8.0,
        Pair::SuiJpy => 800.0,
    };
    base * (1.0 + level as f64 * 0.35)
}

/// Tiny linear congruential generator — no extra crate, fully deterministic.
struct Lcg {
    state: u64,
}

impl Lcg {
    fn new(seed: u64) -> Self {
        Self { state: seed | 1 }
    }

    fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_mul(6364136223846793005).wrapping_add(1);
        self.state
    }

    fn next_f64(&mut self) -> f64 {
        (self.next_u64() >> 11) as f64 / ((1u64 << 53) as f64)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn demo_book_is_uncrossed_and_deep() {
        let book = synth_book(Exchange::GmoCoin, Pair::EthJpy, 251_000.0, 1, Utc::now());
        assert!(book.best_bid().unwrap() < book.best_ask().unwrap());
        let fill = book.buy_for_jpy(50_000.0).unwrap();
        assert!(fill.complete);
    }
}
