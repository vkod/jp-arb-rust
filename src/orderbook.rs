//! Sorted L2 order books and a depth-aware VWAP execution simulator.
//!
//! Top-of-book quotes lie about executable size. A ¥50,000 buy on a thin
//! Coincheck ask can walk several levels and print a worse VWAP than the
//! displayed best ask. Every arbitrage quote in this crate therefore walks
//! the book with [`OrderBookEngine::effective_buy_price`] /
//! [`OrderBookEngine::effective_sell_price`].
//!
//! Internally, prices are stored as integer ticks (`price * 1_000_000`) so
//! `BTreeMap` ordering stays exact for JPY pairs whose ticks are coarser
//! than one micro-yen.

use crate::types::{DepthFill, Exchange, OrderBook, Pair, PriceLevel};
use chrono::{DateTime, Utc};
use std::collections::BTreeMap;

/// Scale used to convert JPY prices into integer map keys.
const PRICE_SCALE: f64 = 1_000_000.0;

/// Quantity dust below which a level is treated as empty.
const QTY_EPS: f64 = 1e-12;

/// Mutable local book with O(log n) level updates.
#[derive(Debug, Clone)]
pub struct OrderBookEngine {
    exchange: Exchange,
    pair: Pair,
    /// Bids keyed by tick; iterate `.rev()` for best bid first.
    bids: BTreeMap<i64, f64>,
    /// Asks keyed by tick; iterate forward for best ask first.
    asks: BTreeMap<i64, f64>,
    updated_at: DateTime<Utc>,
    sequence: Option<u64>,
}

impl OrderBookEngine {
    /// Empty engine for `exchange` × `pair`.
    pub fn new(exchange: Exchange, pair: Pair) -> Self {
        Self {
            exchange,
            pair,
            bids: BTreeMap::new(),
            asks: BTreeMap::new(),
            updated_at: Utc::now(),
            sequence: None,
        }
    }

    /// Replace both sides from a snapshot (Binance depth20, GMO, bitbank whole).
    pub fn replace_snapshot(
        &mut self,
        bids: impl IntoIterator<Item = (f64, f64)>,
        asks: impl IntoIterator<Item = (f64, f64)>,
        sequence: Option<u64>,
        updated_at: DateTime<Utc>,
    ) {
        self.bids.clear();
        self.asks.clear();
        for (price, qty) in bids {
            self.set_bid(price, qty);
        }
        for (price, qty) in asks {
            self.set_ask(price, qty);
        }
        self.sequence = sequence;
        self.updated_at = updated_at;
    }

    /// Apply Coincheck-style diffs. Quantity `0` deletes the level.
    pub fn apply_diff(
        &mut self,
        bids: impl IntoIterator<Item = (f64, f64)>,
        asks: impl IntoIterator<Item = (f64, f64)>,
        updated_at: DateTime<Utc>,
    ) {
        for (price, qty) in bids {
            self.set_bid(price, qty);
        }
        for (price, qty) in asks {
            self.set_ask(price, qty);
        }
        self.updated_at = updated_at;
    }

    /// Insert, update, or delete a bid level.
    pub fn set_bid(&mut self, price: f64, qty: f64) {
        set_level(&mut self.bids, price, qty);
    }

    /// Insert, update, or delete an ask level.
    pub fn set_ask(&mut self, price: f64, qty: f64) {
        set_level(&mut self.asks, price, qty);
    }

    /// Stamp the book without changing levels (used by tests / demo).
    pub fn touch(&mut self, updated_at: DateTime<Utc>) {
        self.updated_at = updated_at;
    }

    /// Best bid price.
    pub fn best_bid(&self) -> Option<f64> {
        self.bids.keys().next_back().copied().map(tick_to_price)
    }

    /// Best ask price.
    pub fn best_ask(&self) -> Option<f64> {
        self.asks.keys().next().copied().map(tick_to_price)
    }

    /// Mid price when both sides exist.
    pub fn mid(&self) -> Option<f64> {
        match (self.best_bid(), self.best_ask()) {
            (Some(b), Some(a)) => Some((a + b) / 2.0),
            (Some(p), None) | (None, Some(p)) => Some(p),
            (None, None) => None,
        }
    }

    /// `true` when the best bid is greater than or equal to the best ask.
    pub fn is_crossed(&self) -> bool {
        match (self.best_bid(), self.best_ask()) {
            (Some(bid), Some(ask)) => bid >= ask,
            _ => false,
        }
    }

    /// Last local update time.
    pub fn updated_at(&self) -> DateTime<Utc> {
        self.updated_at
    }

    /// `true` when the book is older than `max_age`.
    pub fn is_stale(&self, now: DateTime<Utc>, max_age: chrono::Duration) -> bool {
        now.signed_duration_since(self.updated_at) > max_age
    }

    /// Walk the **ask** side to buy `qty` of base asset.
    ///
    /// Returns `None` only when the ask side is empty. A partial fill still
    /// returns a [`DepthFill`] with `complete = false` so callers can decide
    /// whether to skip the route.
    pub fn effective_buy_price(&self, qty: f64) -> Option<DepthFill> {
        walk(self.asks.iter().map(|(k, q)| (tick_to_price(*k), *q)), qty)
    }

    /// Walk the **bid** side to sell `qty` of base asset.
    pub fn effective_sell_price(&self, qty: f64) -> Option<DepthFill> {
        walk(
            self.bids.iter().rev().map(|(k, q)| (tick_to_price(*k), *q)),
            qty,
        )
    }

    /// Buy as much base as `jpy_budget` can lift from the asks (before fees).
    ///
    /// The returned fill's `requested_qty` is the quantity obtained, so a
    /// follow-up sell can use the same size.
    pub fn buy_for_jpy(&self, jpy_budget: f64) -> Option<DepthFill> {
        if jpy_budget <= 0.0 || self.asks.is_empty() {
            return None;
        }
        let mut remaining = jpy_budget;
        let mut filled_qty = 0.0;
        let mut notional = 0.0;
        for (tick, level_qty) in &self.asks {
            if remaining <= QTY_EPS {
                break;
            }
            let price = tick_to_price(*tick);
            let max_qty = remaining / price;
            let take = level_qty.min(max_qty);
            if take <= QTY_EPS {
                continue;
            }
            filled_qty += take;
            notional += take * price;
            remaining -= take * price;
        }
        if filled_qty <= QTY_EPS {
            return None;
        }
        Some(DepthFill {
            requested_qty: filled_qty,
            filled_qty,
            notional_jpy: notional,
            vwap: notional / filled_qty,
            complete: remaining <= 1.0, // leftover < ¥1 counts as fully spent
        })
    }

    /// Export an immutable snapshot for the scanner and the UI.
    pub fn snapshot(&self) -> OrderBook {
        OrderBook {
            exchange: self.exchange,
            pair: self.pair,
            bids: self
                .bids
                .iter()
                .rev()
                .map(|(k, q)| PriceLevel {
                    price: tick_to_price(*k),
                    qty: *q,
                })
                .collect(),
            asks: self
                .asks
                .iter()
                .map(|(k, q)| PriceLevel {
                    price: tick_to_price(*k),
                    qty: *q,
                })
                .collect(),
            updated_at: self.updated_at,
            sequence: self.sequence,
        }
    }

    /// Rebuild an engine from a snapshot (used by the scanner).
    pub fn from_snapshot(book: &OrderBook) -> Self {
        let mut engine = Self::new(book.exchange, book.pair);
        engine.replace_snapshot(
            book.bids.iter().map(|l| (l.price, l.qty)),
            book.asks.iter().map(|l| (l.price, l.qty)),
            book.sequence,
            book.updated_at,
        );
        engine
    }
}

fn set_level(map: &mut BTreeMap<i64, f64>, price: f64, qty: f64) {
    if !price.is_finite() || price <= 0.0 {
        return;
    }
    let key = price_to_tick(price);
    if !qty.is_finite() || qty <= QTY_EPS {
        map.remove(&key);
    } else {
        map.insert(key, qty);
    }
}

fn price_to_tick(price: f64) -> i64 {
    (price * PRICE_SCALE).round() as i64
}

fn tick_to_price(tick: i64) -> f64 {
    tick as f64 / PRICE_SCALE
}

fn walk(levels: impl Iterator<Item = (f64, f64)>, qty: f64) -> Option<DepthFill> {
    if qty <= 0.0 {
        return None;
    }
    let mut remaining = qty;
    let mut filled_qty = 0.0;
    let mut notional = 0.0;
    let mut saw_level = false;
    for (price, level_qty) in levels {
        saw_level = true;
        if remaining <= QTY_EPS {
            break;
        }
        let take = level_qty.min(remaining);
        if take <= QTY_EPS {
            continue;
        }
        filled_qty += take;
        notional += take * price;
        remaining -= take;
    }
    if !saw_level || filled_qty <= QTY_EPS {
        return None;
    }
    Some(DepthFill {
        requested_qty: qty,
        filled_qty,
        notional_jpy: notional,
        vwap: notional / filled_qty,
        complete: remaining <= 1e-9,
    })
}

/// Convenience: walk a snapshot without constructing an engine by hand.
pub fn vwap_buy(book: &OrderBook, qty: f64) -> Option<DepthFill> {
    OrderBookEngine::from_snapshot(book).effective_buy_price(qty)
}

/// Convenience: walk a snapshot's bids.
pub fn vwap_sell(book: &OrderBook, qty: f64) -> Option<DepthFill> {
    OrderBookEngine::from_snapshot(book).effective_sell_price(qty)
}

/// Result of walking buy asks and sell bids together up to a JPY ceiling.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ClipWalk {
    /// Base quantity filled on both sides.
    pub qty: f64,
    /// Buy-side VWAP.
    pub buy_vwap: f64,
    /// Sell-side VWAP.
    pub sell_vwap: f64,
    /// Buy notional in JPY (pre-fee).
    pub buy_notional: f64,
    /// Sell notional in JPY (pre-fee).
    pub sell_notional: f64,
    /// `true` when the walk spent the full requested ceiling (or exhausted a still-profitable book at the ceiling).
    pub complete: bool,
}

/// Visible taking-side quantity up to `target_qty`.
pub fn visible_qty(levels: &[PriceLevel], target_qty: f64) -> f64 {
    if target_qty <= 0.0 {
        return 0.0;
    }
    let mut seen = 0.0;
    for level in levels {
        if seen + 1e-12 >= target_qty {
            break;
        }
        seen += level.qty.max(0.0);
    }
    seen
}

/// Walk buy-venue asks and sell-venue bids together, stopping when the next
/// slice is no longer profitable after fees or the JPY ceiling is reached.
///
/// `min_unit_edge` is the minimum `sell*(1-sell_fee) - buy*(1+buy_fee)` in JPY
/// per coin. Pass `0.0` to require a strictly positive marginal edge.
pub fn walk_optimal_clip(
    buy_book: &OrderBook,
    sell_book: &OrderBook,
    ceiling_jpy: f64,
    buy_fee: f64,
    sell_fee: f64,
    min_unit_edge: f64,
) -> Option<ClipWalk> {
    if ceiling_jpy <= 0.0 || buy_book.asks.is_empty() || sell_book.bids.is_empty() {
        return None;
    }
    let mut ask_i = 0usize;
    let mut bid_i = 0usize;
    let mut ask_left = buy_book.asks[0].qty;
    let mut bid_left = sell_book.bids[0].qty;
    let mut remaining_jpy = ceiling_jpy;
    let mut qty = 0.0;
    let mut buy_notional = 0.0;
    let mut sell_notional = 0.0;

    while remaining_jpy > 1.0 && ask_i < buy_book.asks.len() && bid_i < sell_book.bids.len() {
        if ask_left <= QTY_EPS {
            ask_i += 1;
            if ask_i >= buy_book.asks.len() {
                break;
            }
            ask_left = buy_book.asks[ask_i].qty;
            continue;
        }
        if bid_left <= QTY_EPS {
            bid_i += 1;
            if bid_i >= sell_book.bids.len() {
                break;
            }
            bid_left = sell_book.bids[bid_i].qty;
            continue;
        }
        let buy_px = buy_book.asks[ask_i].price;
        let sell_px = sell_book.bids[bid_i].price;
        if buy_px <= 0.0 || sell_px <= 0.0 {
            break;
        }
        let unit_edge = sell_px * (1.0 - sell_fee) - buy_px * (1.0 + buy_fee);
        if unit_edge <= min_unit_edge {
            break;
        }
        let max_by_budget = remaining_jpy / buy_px;
        let take = ask_left.min(bid_left).min(max_by_budget);
        if take <= QTY_EPS {
            break;
        }
        qty += take;
        buy_notional += take * buy_px;
        sell_notional += take * sell_px;
        remaining_jpy -= take * buy_px;
        ask_left -= take;
        bid_left -= take;
    }

    if qty <= QTY_EPS {
        return None;
    }
    Some(ClipWalk {
        qty,
        buy_vwap: buy_notional / qty,
        sell_vwap: sell_notional / qty,
        buy_notional,
        sell_notional,
        complete: remaining_jpy <= 1.0,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn sample_book() -> OrderBookEngine {
        let mut book = OrderBookEngine::new(Exchange::GmoCoin, Pair::EthJpy);
        let ts = Utc.with_ymd_and_hms(2026, 12, 20, 2, 0, 0).unwrap();
        book.replace_snapshot(
            vec![(100.0, 1.0), (99.0, 2.0), (98.0, 5.0)],
            vec![(101.0, 1.0), (102.0, 2.0), (103.0, 5.0)],
            Some(1),
            ts,
        );
        book
    }

    #[test]
    fn vwap_buy_walks_asks() {
        let book = sample_book();
        // Buy 2.0: 1.0 @ 101 + 1.0 @ 102 => VWAP 101.5
        let fill = book.effective_buy_price(2.0).unwrap();
        assert!(fill.complete);
        assert!((fill.vwap - 101.5).abs() < 1e-9);
        assert!((fill.notional_jpy - 203.0).abs() < 1e-9);
    }

    #[test]
    fn vwap_sell_walks_bids() {
        let book = sample_book();
        // Sell 2.0: 1.0 @ 100 + 1.0 @ 99 => VWAP 99.5
        let fill = book.effective_sell_price(2.0).unwrap();
        assert!(fill.complete);
        assert!((fill.vwap - 99.5).abs() < 1e-9);
    }

    #[test]
    fn partial_fill_when_depth_is_thin() {
        let book = sample_book();
        // Asks hold 1+2+5 = 8. Request 10.
        let fill = book.effective_buy_price(10.0).unwrap();
        assert!(!fill.complete);
        assert!((fill.filled_qty - 8.0).abs() < 1e-9);
        let expected_notional = 101.0 + 204.0 + 515.0;
        assert!((fill.notional_jpy - expected_notional).abs() < 1e-9);
    }

    #[test]
    fn buy_for_jpy_respects_budget() {
        let book = sample_book();
        // ¥101 buys exactly 1.0 at the best ask.
        let fill = book.buy_for_jpy(101.0).unwrap();
        assert!((fill.filled_qty - 1.0).abs() < 1e-9);
        assert!((fill.vwap - 101.0).abs() < 1e-9);
    }

    #[test]
    fn diff_zero_qty_deletes_level() {
        let mut book = sample_book();
        book.apply_diff(vec![(100.0, 0.0)], vec![(101.0, 0.0)], Utc::now());
        assert_eq!(book.best_bid(), Some(99.0));
        assert_eq!(book.best_ask(), Some(102.0));
    }

    #[test]
    fn detects_crossed_book() {
        let mut book = sample_book();
        assert!(!book.is_crossed());
        book.set_bid(102.0, 1.0);
        assert!(book.is_crossed());
    }

    #[test]
    fn stale_guard() {
        let book = sample_book();
        let later = book.updated_at() + chrono::Duration::seconds(11);
        assert!(book.is_stale(later, chrono::Duration::seconds(10)));
        let soon = book.updated_at() + chrono::Duration::seconds(3);
        assert!(!book.is_stale(soon, chrono::Duration::seconds(10)));
    }

    #[test]
    fn optimal_clip_stops_when_marginal_edge_dies() {
        let ts = Utc.with_ymd_and_hms(2026, 12, 20, 2, 0, 0).unwrap();
        let buy = OrderBook {
            exchange: Exchange::Coincheck,
            pair: Pair::EthJpy,
            bids: vec![PriceLevel {
                price: 99.0,
                qty: 10.0,
            }],
            asks: vec![
                PriceLevel {
                    price: 100.0,
                    qty: 1.0,
                },
                PriceLevel {
                    price: 110.0,
                    qty: 10.0,
                },
            ],
            updated_at: ts,
            sequence: None,
        };
        let sell = OrderBook {
            exchange: Exchange::GmoCoin,
            pair: Pair::EthJpy,
            bids: vec![
                PriceLevel {
                    price: 105.0,
                    qty: 1.0,
                },
                PriceLevel {
                    price: 104.0,
                    qty: 10.0,
                },
            ],
            asks: vec![PriceLevel {
                price: 106.0,
                qty: 10.0,
            }],
            updated_at: ts,
            sequence: None,
        };
        // First slice: buy 100 / sell 105 is profitable. Next slice: buy 110 / sell 104 is not.
        let walk = walk_optimal_clip(&buy, &sell, 10_000.0, 0.0, 0.0, 0.0).unwrap();
        assert!((walk.qty - 1.0).abs() < 1e-9);
        assert!((walk.buy_notional - 100.0).abs() < 1e-9);
        assert!(walk.sell_notional > walk.buy_notional);
    }
}
