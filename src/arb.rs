//! Cross-exchange arbitrage detector.
//!
//! For every pair and every ordered venue pair `(buy, sell)` the scanner:
//!
//! 1. Drops books older than the staleness window (default 10 seconds).
//! 2. Spends `trade_size_jpy` walking the buy venue's asks (VWAP).
//! 3. Sells that same base quantity walking the sell venue's bids.
//! 4. Applies exact maker/taker fees, including **negative rebates**.
//! 5. Optionally shrinks the clip when later depth is no longer profitable.
//! 6. Relaxes or mildly tightens the hurdle from inventory skew and book age.
//! 7. Emits gross %, net %, and net JPY profit for the dashboard matrix.
//!
//! A route is *executable* only when both sides filled the full size. Thin
//! books still appear in the matrix with `depth_ok = false` so the UI can
//! show why a fat top-of-book spread is not actually takeable.

use crate::config::{buy_cash_out, sell_cash_in};
use crate::orderbook::{walk_optimal_clip, OrderBookEngine};
use crate::settings::{RuntimeSettings, MIN_CLIP_JPY};
use crate::types::{Exchange, FeeMode, InventoryView, OrderBook, Pair, SpreadOpportunity};
use chrono::{DateTime, Duration, Utc};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

/// Scan every live route using the current runtime settings.
pub fn scan_opportunities(
    books: &HashMap<(Exchange, Pair), Arc<OrderBook>>,
    settings: &RuntimeSettings,
    now: DateTime<Utc>,
) -> Vec<SpreadOpportunity> {
    scan_opportunities_for(books, settings, now, None, None)
}

/// Scan selected pairs (or every pair when `pairs` is `None`).
pub fn scan_opportunities_for(
    books: &HashMap<(Exchange, Pair), Arc<OrderBook>>,
    settings: &RuntimeSettings,
    now: DateTime<Utc>,
    pairs: Option<&HashSet<Pair>>,
    inventory: Option<&InventoryView>,
) -> Vec<SpreadOpportunity> {
    let max_age = Duration::seconds(settings.stale_secs as i64);
    let fee_mode = settings.fee_mode;
    let mut out = Vec::new();

    for pair in Pair::ALL {
        if pairs.is_some_and(|set| !set.contains(&pair)) {
            continue;
        }
        for buy_ex in Exchange::ALL {
            for sell_ex in Exchange::ALL {
                if buy_ex == sell_ex {
                    continue;
                }
                if let Some(opp) = quote_route(
                    books, settings, fee_mode, pair, buy_ex, sell_ex, now, max_age, inventory,
                ) {
                    out.push(opp);
                }
            }
        }
    }

    out.sort_by(|a, b| {
        b.net_pct
            .partial_cmp(&a.net_pct)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    out
}

/// Merge a dirty-pair rescan into the previous opportunity list.
pub fn merge_opportunities(
    previous: &[SpreadOpportunity],
    updated: Vec<SpreadOpportunity>,
    dirty: &HashSet<Pair>,
) -> Vec<SpreadOpportunity> {
    let mut out: Vec<SpreadOpportunity> = previous
        .iter()
        .filter(|o| !dirty.contains(&o.pair))
        .cloned()
        .collect();
    out.extend(updated);
    out.sort_by(|a, b| {
        b.net_pct
            .partial_cmp(&a.net_pct)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    out
}

/// Best (highest net %) opportunity, if any route could be quoted.
pub fn best_opportunity(opps: &[SpreadOpportunity]) -> Option<SpreadOpportunity> {
    opps.iter()
        .filter(|o| o.depth_ok)
        .max_by(|a, b| {
            a.net_pct
                .partial_cmp(&b.net_pct)
                .unwrap_or(std::cmp::Ordering::Equal)
        })
        .cloned()
        .or_else(|| opps.first().cloned())
}

/// Extra hurdle in bps from the older of the two books.
pub fn book_age_buffer_bps(
    buy_book: &OrderBook,
    sell_book: &OrderBook,
    now: DateTime<Utc>,
    bps_per_100ms: f64,
) -> f64 {
    if bps_per_100ms <= 0.0 {
        return 0.0;
    }
    let age = |book: &OrderBook| {
        now.signed_duration_since(book.updated_at)
            .num_milliseconds()
            .max(0) as f64
    };
    let max_age_ms = age(buy_book).max(age(sell_book));
    (max_age_ms / 100.0) * bps_per_100ms
}

/// Inventory-skew bonus in bps for buying `buy_ex` and selling `sell_ex`.
///
/// Positive when the route improves JPY/coin symmetry. A mild symmetric
/// penalty (capped at 25% of `skew_bps`) applies when the route worsens it.
pub fn rebalance_bonus_bps(
    inventory: &InventoryView,
    pair: Pair,
    buy_ex: Exchange,
    sell_ex: Exchange,
    skew_bps: f64,
) -> f64 {
    if skew_bps <= 0.0 {
        return 0.0;
    }
    let buy_excess = venue_jpy_excess(inventory, buy_ex, pair);
    let sell_excess = venue_jpy_excess(inventory, sell_ex, pair);
    // Buying spends JPY (helps a JPY-heavy venue). Selling spends coin
    // (helps a coin-heavy / JPY-light venue).
    let score = ((buy_excess - sell_excess) / 2.0).clamp(-1.0, 1.0);
    if score >= 0.0 {
        skew_bps * score
    } else {
        // Mild penalty so inventory still drifts back without blocking
        // otherwise profitable routes.
        skew_bps * score * 0.25
    }
}

fn venue_jpy_excess(inventory: &InventoryView, exchange: Exchange, pair: Pair) -> f64 {
    let jpy = inventory.jpy.get(&exchange).copied().unwrap_or(0.0);
    let mark = inventory
        .marks
        .get(&pair)
        .copied()
        .filter(|p| *p > 0.0)
        .unwrap_or(0.0);
    let coin_qty = inventory
        .coins
        .get(&(exchange, pair))
        .copied()
        .unwrap_or(0.0);
    let coin_jpy = coin_qty * mark;
    let slice = jpy + coin_jpy;
    if slice <= 1.0 {
        return 0.0;
    }
    ((jpy - coin_jpy) / slice).clamp(-1.0, 1.0)
}

#[allow(clippy::too_many_arguments)]
fn quote_route(
    books: &HashMap<(Exchange, Pair), Arc<OrderBook>>,
    settings: &RuntimeSettings,
    fee_mode: FeeMode,
    pair: Pair,
    buy_ex: Exchange,
    sell_ex: Exchange,
    now: DateTime<Utc>,
    max_age: Duration,
    inventory: Option<&InventoryView>,
) -> Option<SpreadOpportunity> {
    if !buy_ex.supports_pair(pair) || !sell_ex.supports_pair(pair) {
        return None;
    }
    let buy_book = books.get(&(buy_ex, pair))?;
    let sell_book = books.get(&(sell_ex, pair))?;

    if is_stale(buy_book, now, max_age) || is_stale(sell_book, now, max_age) {
        return None;
    }

    let buy_fees = settings.fees(buy_ex, pair);
    let sell_fees = settings.fees(sell_ex, pair);
    let buy_fee = buy_fees.buy_fee(fee_mode);
    let sell_fee = sell_fees.sell_fee(fee_mode);

    let age_buffer = book_age_buffer_bps(
        buy_book,
        sell_book,
        now,
        settings.book_age_buffer_bps_per_100ms,
    );
    let bonus = inventory
        .map(|inv| rebalance_bonus_bps(inv, pair, buy_ex, sell_ex, settings.rebalance_skew_bps))
        .unwrap_or(0.0);
    let effective_min_net_bps = settings.min_net_bps + age_buffer - bonus;

    let ceiling = settings.trade_size_jpy;
    let floor = settings.min_clip_jpy();
    let fixed = quote_fixed(buy_book, sell_book, ceiling, buy_fee, sell_fee)?;

    let mut chosen = fixed;
    let mut dynamically_sized = false;
    if settings.dynamic_sizing {
        if let Some(optimal) = quote_optimal(
            buy_book,
            sell_book,
            ceiling,
            buy_fee,
            sell_fee,
            effective_min_net_bps,
        ) {
            // Prefer a smaller clip when later depth turns the configured size
            // into a worse (or negative) round-trip. Keep the fixed clip for
            // negative / watch quotes when shrinking does not improve net JPY.
            if optimal.trade_size_jpy + 1e-6 < fixed.trade_size_jpy
                && optimal.net_jpy > fixed.net_jpy
            {
                // A profitable dust clip below the operator floor is not
                // executable on live venues; skip the route instead of
                // quoting a size the exchange would reject.
                if optimal.trade_size_jpy + 1e-6 < floor {
                    return None;
                }
                chosen = optimal;
                dynamically_sized = true;
            }
        }
    }

    if chosen.trade_size_jpy + 1e-6 < floor {
        return None;
    }

    Some(SpreadOpportunity {
        ts: now,
        pair,
        buy_exchange: buy_ex,
        sell_exchange: sell_ex,
        trade_size_jpy: chosen.trade_size_jpy,
        effective_trade_size_jpy: chosen.trade_size_jpy,
        dynamically_sized,
        rebalance_bonus_bps: bonus,
        book_age_buffer_bps: age_buffer,
        effective_min_net_bps,
        qty: chosen.qty,
        buy_vwap: chosen.buy_vwap,
        sell_vwap: chosen.sell_vwap,
        gross_pct: chosen.gross_pct,
        fee_pct: chosen.fee_pct,
        net_pct: chosen.net_pct,
        net_jpy: chosen.net_jpy,
        fee_mode,
        depth_ok: chosen.depth_ok,
    })
}

#[derive(Clone, Copy)]
struct QuotedClip {
    trade_size_jpy: f64,
    qty: f64,
    buy_vwap: f64,
    sell_vwap: f64,
    gross_pct: f64,
    fee_pct: f64,
    net_pct: f64,
    net_jpy: f64,
    depth_ok: bool,
}

fn quote_fixed(
    buy_book: &OrderBook,
    sell_book: &OrderBook,
    ceiling: f64,
    buy_fee: f64,
    sell_fee: f64,
) -> Option<QuotedClip> {
    let buy_engine = OrderBookEngine::from_snapshot(buy_book);
    let sell_engine = OrderBookEngine::from_snapshot(sell_book);

    let buy_fill = buy_engine.buy_for_jpy(ceiling)?;
    let qty = buy_fill.filled_qty;
    let sell_fill = sell_engine.effective_sell_price(qty)?;

    let depth_ok = buy_fill.complete && sell_fill.complete && (sell_fill.filled_qty + 1e-12) >= qty;
    let buy_notional = buy_fill.notional_jpy;
    let sell_notional = if sell_fill.complete {
        sell_fill.notional_jpy
    } else {
        sell_fill.vwap * sell_fill.filled_qty
    };
    Some(finish_quote(
        buy_notional,
        sell_notional,
        buy_fill.vwap,
        sell_fill.vwap,
        qty,
        buy_fee,
        sell_fee,
        depth_ok,
        buy_notional,
    ))
}

fn quote_optimal(
    buy_book: &OrderBook,
    sell_book: &OrderBook,
    ceiling: f64,
    buy_fee: f64,
    sell_fee: f64,
    effective_min_net_bps: f64,
) -> Option<QuotedClip> {
    // Convert the bps hurdle into a per-coin JPY edge using the top of book.
    let buy_px = buy_book.best_ask()?;
    let min_unit_edge = buy_px * (1.0 + buy_fee) * (effective_min_net_bps / 10_000.0);
    let walk = walk_optimal_clip(
        buy_book,
        sell_book,
        ceiling,
        buy_fee,
        sell_fee,
        min_unit_edge.max(0.0),
    )?;
    if walk.buy_notional + 1e-6 < MIN_CLIP_JPY {
        return None;
    }
    Some(finish_quote(
        walk.buy_notional,
        walk.sell_notional,
        walk.buy_vwap,
        walk.sell_vwap,
        walk.qty,
        buy_fee,
        sell_fee,
        true,
        walk.buy_notional,
    ))
}

#[allow(clippy::too_many_arguments)]
fn finish_quote(
    buy_notional: f64,
    sell_notional: f64,
    buy_vwap: f64,
    sell_vwap: f64,
    qty: f64,
    buy_fee: f64,
    sell_fee: f64,
    depth_ok: bool,
    trade_size_jpy: f64,
) -> QuotedClip {
    let cash_out = buy_cash_out(buy_notional, buy_fee);
    let cash_in = sell_cash_in(sell_notional, sell_fee);
    let net_jpy = cash_in - cash_out;
    let gross_pct = if buy_vwap > 0.0 {
        (sell_vwap - buy_vwap) / buy_vwap * 100.0
    } else {
        0.0
    };
    let net_pct = if cash_out.abs() > 0.0 {
        net_jpy / cash_out * 100.0
    } else {
        0.0
    };
    QuotedClip {
        trade_size_jpy,
        qty,
        buy_vwap,
        sell_vwap,
        gross_pct,
        fee_pct: gross_pct - net_pct,
        net_pct,
        net_jpy,
        depth_ok,
    }
}

fn is_stale(book: &OrderBook, now: DateTime<Utc>, max_age: Duration) -> bool {
    now.signed_duration_since(book.updated_at) > max_age
}

/// Classify a net spread for the dashboard colour legend.
pub fn classify_net(net_pct: f64) -> SpreadClass {
    if net_pct > 0.0 {
        SpreadClass::Profitable
    } else if net_pct >= -0.05 {
        SpreadClass::NearHurdle
    } else {
        SpreadClass::BelowFees
    }
}

/// UI bucket for a net spread.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpreadClass {
    /// Net > 0 after fees.
    Profitable,
    /// Net in `[-0.05%, 0%]`.
    NearHurdle,
    /// Net below `-0.05%`.
    BelowFees,
}

/// Wrap owned books in `Arc` (tests / helpers).
pub fn arc_books(
    books: HashMap<(Exchange, Pair), OrderBook>,
) -> HashMap<(Exchange, Pair), Arc<OrderBook>> {
    books.into_iter().map(|(k, v)| (k, Arc::new(v))).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::PriceLevel;
    use chrono::TimeZone;

    fn book(exchange: Exchange, pair: Pair, bid: f64, ask: f64, ts: DateTime<Utc>) -> OrderBook {
        OrderBook {
            exchange,
            pair,
            bids: vec![PriceLevel {
                price: bid,
                qty: 50.0,
            }],
            asks: vec![PriceLevel {
                price: ask,
                qty: 50.0,
            }],
            updated_at: ts,
            sequence: None,
        }
    }

    fn cfg() -> RuntimeSettings {
        RuntimeSettings {
            // Keep unit tests on the configured clip unless a case opts in.
            dynamic_sizing: false,
            rebalance_skew_bps: 0.0,
            book_age_buffer_bps_per_100ms: 0.0,
            // Cheap alts with qty=50 can fill less than the ¥1,500 default floor.
            min_trade_jpy: 100.0,
            ..RuntimeSettings::default()
        }
    }

    fn insert(
        books: &mut HashMap<(Exchange, Pair), Arc<OrderBook>>,
        exchange: Exchange,
        pair: Pair,
        bid: f64,
        ask: f64,
        ts: DateTime<Utc>,
    ) {
        books.insert(
            (exchange, pair),
            Arc::new(book(exchange, pair, bid, ask, ts)),
        );
    }

    #[test]
    fn detects_positive_route_after_zero_fees() {
        let now = Utc.with_ymd_and_hms(2026, 12, 20, 3, 0, 0).unwrap();
        let mut books = HashMap::new();
        insert(
            &mut books,
            Exchange::Coincheck,
            Pair::EthJpy,
            249_000.0,
            250_000.0,
            now,
        );
        insert(
            &mut books,
            Exchange::GmoCoin,
            Pair::EthJpy,
            251_000.0,
            251_100.0,
            now,
        );
        let opps = scan_opportunities(&books, &cfg(), now);
        let route = opps
            .iter()
            .find(|o| o.buy_exchange == Exchange::Coincheck && o.sell_exchange == Exchange::GmoCoin)
            .unwrap();
        assert!(route.gross_pct > 0.0);
        assert!(route.net_pct > 0.0);
        assert!(route.depth_ok);
    }

    #[test]
    fn stale_books_are_ignored() {
        let now = Utc.with_ymd_and_hms(2026, 12, 20, 3, 0, 0).unwrap();
        let stale = now - Duration::seconds(11);
        let mut books = HashMap::new();
        insert(
            &mut books,
            Exchange::Coincheck,
            Pair::BtcJpy,
            7_500_000.0,
            7_500_100.0,
            stale,
        );
        insert(
            &mut books,
            Exchange::Bitbank,
            Pair::BtcJpy,
            7_510_000.0,
            7_510_100.0,
            now,
        );
        let opps = scan_opportunities(&books, &cfg(), now);
        assert!(opps.is_empty());
    }

    #[test]
    fn live_stale_secs_hot_reload() {
        let now = Utc.with_ymd_and_hms(2026, 12, 20, 3, 0, 0).unwrap();
        let aged = now - Duration::seconds(8);
        let mut books = HashMap::new();
        insert(
            &mut books,
            Exchange::Coincheck,
            Pair::BtcJpy,
            7_500_000.0,
            7_500_100.0,
            aged,
        );
        insert(
            &mut books,
            Exchange::Bitbank,
            Pair::BtcJpy,
            7_510_000.0,
            7_510_100.0,
            now,
        );
        let mut settings = cfg();
        settings.stale_secs = 10;
        assert!(!scan_opportunities(&books, &settings, now).is_empty());
        settings.stale_secs = 5;
        assert!(scan_opportunities(&books, &settings, now).is_empty());
    }

    #[test]
    fn live_trade_size_changes_vwap_clip() {
        let now = Utc.with_ymd_and_hms(2026, 12, 20, 3, 0, 0).unwrap();
        let mut books = HashMap::new();
        insert(
            &mut books,
            Exchange::Coincheck,
            Pair::EthJpy,
            249_000.0,
            250_000.0,
            now,
        );
        insert(
            &mut books,
            Exchange::GmoCoin,
            Pair::EthJpy,
            251_000.0,
            251_100.0,
            now,
        );
        let mut settings = cfg();
        settings.trade_size_jpy = 50_000.0;
        let small = scan_opportunities(&books, &settings, now);
        settings.trade_size_jpy = 80_000.0;
        let large = scan_opportunities(&books, &settings, now);
        let s = small
            .iter()
            .find(|o| o.buy_exchange == Exchange::Coincheck && o.sell_exchange == Exchange::GmoCoin)
            .unwrap();
        let l = large
            .iter()
            .find(|o| o.buy_exchange == Exchange::Coincheck && o.sell_exchange == Exchange::GmoCoin)
            .unwrap();
        assert!((s.trade_size_jpy - 50_000.0).abs() < 1e-9);
        assert!((l.trade_size_jpy - 80_000.0).abs() < 1e-9);
        assert!(l.qty > s.qty);
    }

    #[test]
    fn maker_rebate_improves_net_vs_taker() {
        let now = Utc.with_ymd_and_hms(2026, 12, 20, 3, 0, 0).unwrap();
        let mut books = HashMap::new();
        insert(
            &mut books,
            Exchange::GmoCoin,
            Pair::EthJpy,
            250_000.0,
            250_100.0,
            now,
        );
        insert(
            &mut books,
            Exchange::Coincheck,
            Pair::EthJpy,
            250_200.0,
            250_300.0,
            now,
        );
        let mut taker_settings = cfg();
        taker_settings.fee_mode = FeeMode::TakerTaker;
        let mut maker_settings = cfg();
        maker_settings.fee_mode = FeeMode::MakerTaker;
        let taker = scan_opportunities(&books, &taker_settings, now);
        let maker = scan_opportunities(&books, &maker_settings, now);
        let t = taker
            .iter()
            .find(|o| o.buy_exchange == Exchange::GmoCoin && o.sell_exchange == Exchange::Coincheck)
            .unwrap();
        let m = maker
            .iter()
            .find(|o| o.buy_exchange == Exchange::GmoCoin && o.sell_exchange == Exchange::Coincheck)
            .unwrap();
        assert!(m.net_pct > t.net_pct);
    }

    #[test]
    fn binance_bnb_discount_hot_reload_changes_fees() {
        let now = Utc.with_ymd_and_hms(2026, 12, 20, 3, 0, 0).unwrap();
        let mut books = HashMap::new();
        insert(
            &mut books,
            Exchange::BinanceJapan,
            Pair::EthJpy,
            249_000.0,
            250_000.0,
            now,
        );
        insert(
            &mut books,
            Exchange::Coincheck,
            Pair::EthJpy,
            251_000.0,
            251_100.0,
            now,
        );
        let mut full = cfg();
        full.binance_bnb_discount = false;
        let mut discounted = cfg();
        discounted.binance_bnb_discount = true;
        let a = scan_opportunities(&books, &full, now);
        let b = scan_opportunities(&books, &discounted, now);
        let route_a = a
            .iter()
            .find(|o| {
                o.buy_exchange == Exchange::BinanceJapan && o.sell_exchange == Exchange::Coincheck
            })
            .unwrap();
        let route_b = b
            .iter()
            .find(|o| {
                o.buy_exchange == Exchange::BinanceJapan && o.sell_exchange == Exchange::Coincheck
            })
            .unwrap();
        assert!(route_b.net_pct > route_a.net_pct);
        assert!(route_b.fee_pct < route_a.fee_pct);
    }

    #[test]
    fn classify_legend_buckets() {
        assert_eq!(classify_net(0.002), SpreadClass::Profitable);
        assert_eq!(classify_net(-0.01), SpreadClass::NearHurdle);
        assert_eq!(classify_net(-0.20), SpreadClass::BelowFees);
    }

    #[test]
    fn dynamic_sizing_prefers_smaller_clip_when_depth_thins() {
        let now = Utc.with_ymd_and_hms(2026, 12, 20, 3, 0, 0).unwrap();
        // Top of book is a fat edge; the next levels invert the spread.
        let buy = OrderBook {
            exchange: Exchange::Coincheck,
            pair: Pair::EthJpy,
            bids: vec![PriceLevel {
                price: 249_000.0,
                qty: 10.0,
            }],
            asks: vec![
                PriceLevel {
                    price: 250_000.0,
                    qty: 0.002, // ¥500
                },
                PriceLevel {
                    price: 260_000.0,
                    qty: 10.0,
                },
            ],
            updated_at: now,
            sequence: None,
        };
        let sell = OrderBook {
            exchange: Exchange::GmoCoin,
            pair: Pair::EthJpy,
            bids: vec![
                PriceLevel {
                    price: 255_000.0,
                    qty: 0.002,
                },
                PriceLevel {
                    price: 240_000.0,
                    qty: 10.0,
                },
            ],
            asks: vec![PriceLevel {
                price: 256_000.0,
                qty: 10.0,
            }],
            updated_at: now,
            sequence: None,
        };
        let mut books = HashMap::new();
        books.insert((Exchange::Coincheck, Pair::EthJpy), Arc::new(buy));
        books.insert((Exchange::GmoCoin, Pair::EthJpy), Arc::new(sell));

        let mut fixed = cfg();
        fixed.trade_size_jpy = 50_000.0;
        fixed.dynamic_sizing = false;
        let fixed_opps = scan_opportunities(&books, &fixed, now);
        let fixed_route = fixed_opps
            .iter()
            .find(|o| o.buy_exchange == Exchange::Coincheck && o.sell_exchange == Exchange::GmoCoin)
            .unwrap();

        let mut dynamic = fixed.clone();
        dynamic.dynamic_sizing = true;
        // Top of book is only ¥500; keep the floor below that clip.
        dynamic.min_trade_jpy = 100.0;
        let dyn_opps = scan_opportunities(&books, &dynamic, now);
        let dyn_route = dyn_opps
            .iter()
            .find(|o| o.buy_exchange == Exchange::Coincheck && o.sell_exchange == Exchange::GmoCoin)
            .unwrap();

        assert!(
            dyn_route.dynamically_sized,
            "expected a smaller optimal clip, got size {}",
            dyn_route.trade_size_jpy
        );
        assert!(dyn_route.trade_size_jpy + 1e-6 < 50_000.0);
        assert!(dyn_route.trade_size_jpy + 1e-6 >= 100.0);
        assert!(
            dyn_route.net_jpy > fixed_route.net_jpy,
            "optimal clip net {} should beat fixed clip net {}",
            dyn_route.net_jpy,
            fixed_route.net_jpy
        );
    }

    #[test]
    fn negative_spreads_keep_fixed_clip_for_the_matrix() {
        let now = Utc.with_ymd_and_hms(2026, 12, 20, 3, 0, 0).unwrap();
        let mut books = HashMap::new();
        insert(
            &mut books,
            Exchange::Coincheck,
            Pair::EthJpy,
            251_000.0,
            252_000.0,
            now,
        );
        insert(
            &mut books,
            Exchange::GmoCoin,
            Pair::EthJpy,
            249_000.0,
            250_000.0,
            now,
        );
        let mut settings = cfg();
        settings.dynamic_sizing = true;
        settings.trade_size_jpy = 50_000.0;
        let opps = scan_opportunities(&books, &settings, now);
        let route = opps
            .iter()
            .find(|o| o.buy_exchange == Exchange::Coincheck && o.sell_exchange == Exchange::GmoCoin)
            .unwrap();
        assert!(route.net_pct < 0.0);
        assert!(!route.dynamically_sized);
        assert!((route.trade_size_jpy - 50_000.0).abs() < 1.0);
    }

    #[test]
    fn inventory_skew_relaxes_hurdle_in_rebalancing_direction() {
        let now = Utc.with_ymd_and_hms(2026, 12, 20, 3, 0, 0).unwrap();
        let mut inventory = InventoryView::default();
        inventory.marks.insert(Pair::EthJpy, 250_000.0);
        // Coincheck is JPY-heavy / coin-light; GMO is coin-heavy / JPY-light.
        inventory.jpy.insert(Exchange::Coincheck, 900_000.0);
        inventory.jpy.insert(Exchange::GmoCoin, 100_000.0);
        inventory
            .coins
            .insert((Exchange::Coincheck, Pair::EthJpy), 0.4); // ¥100k
        inventory
            .coins
            .insert((Exchange::GmoCoin, Pair::EthJpy), 3.6); // ¥900k

        let bonus = rebalance_bonus_bps(
            &inventory,
            Pair::EthJpy,
            Exchange::Coincheck,
            Exchange::GmoCoin,
            5.0,
        );
        assert!(
            bonus > 1.0,
            "rebalancing buy-Coincheck/sell-GMO should earn a hurdle bonus, got {bonus}"
        );

        let reverse = rebalance_bonus_bps(
            &inventory,
            Pair::EthJpy,
            Exchange::GmoCoin,
            Exchange::Coincheck,
            5.0,
        );
        assert!(
            reverse < 0.0,
            "the worsening direction should get only a mild penalty, got {reverse}"
        );
        assert!(reverse.abs() < bonus);

        let mut books = HashMap::new();
        insert(
            &mut books,
            Exchange::Coincheck,
            Pair::EthJpy,
            249_000.0,
            250_000.0,
            now,
        );
        insert(
            &mut books,
            Exchange::GmoCoin,
            Pair::EthJpy,
            251_000.0,
            251_100.0,
            now,
        );
        let mut settings = cfg();
        settings.rebalance_skew_bps = 5.0;
        settings.min_net_bps = 10.0;
        let opps = scan_opportunities_for(&books, &settings, now, None, Some(&inventory));
        let route = opps
            .iter()
            .find(|o| o.buy_exchange == Exchange::Coincheck && o.sell_exchange == Exchange::GmoCoin)
            .unwrap();
        assert!(route.rebalance_bonus_bps > 0.0);
        assert!(route.effective_min_net_bps < settings.min_net_bps);
    }

    #[test]
    fn book_age_buffer_raises_effective_hurdle() {
        let now = Utc.with_ymd_and_hms(2026, 12, 20, 3, 0, 0).unwrap();
        let aged = now - Duration::milliseconds(400);
        let mut books = HashMap::new();
        insert(
            &mut books,
            Exchange::Coincheck,
            Pair::EthJpy,
            249_000.0,
            250_000.0,
            aged,
        );
        insert(
            &mut books,
            Exchange::GmoCoin,
            Pair::EthJpy,
            251_000.0,
            251_100.0,
            now,
        );
        let mut settings = cfg();
        settings.book_age_buffer_bps_per_100ms = 0.5;
        settings.min_net_bps = 0.0;
        let opps = scan_opportunities(&books, &settings, now);
        let route = opps
            .iter()
            .find(|o| o.buy_exchange == Exchange::Coincheck && o.sell_exchange == Exchange::GmoCoin)
            .unwrap();
        // 400 ms * 0.5 bps / 100 ms = 2.0 bps
        assert!((route.book_age_buffer_bps - 2.0).abs() < 1e-9);
        assert!((route.effective_min_net_bps - 2.0).abs() < 1e-9);
    }

    #[test]
    fn scans_new_altcoins_only_on_venues_that_list_them() {
        let now = Utc.with_ymd_and_hms(2026, 12, 20, 3, 0, 0).unwrap();
        let mut books = HashMap::new();
        for pair in [Pair::AdaJpy, Pair::AvaxJpy, Pair::SuiJpy] {
            for ex in Exchange::ALL {
                if !ex.supports_pair(pair) {
                    continue;
                }
                let (bid, ask) = match pair {
                    Pair::AdaJpy => (21.2, 21.3),
                    Pair::AvaxJpy => (976.0, 977.0),
                    _ => (96.5, 96.7),
                };
                insert(&mut books, ex, pair, bid, ask + 0.4, now);
            }
        }
        let opps = scan_opportunities(&books, &cfg(), now);
        assert!(opps.iter().any(|o| o.pair == Pair::AdaJpy));
        assert!(opps.iter().any(|o| o.pair == Pair::SuiJpy));
        assert!(opps.iter().any(|o| o.pair == Pair::AvaxJpy));
        assert!(opps.iter().all(|o| {
            o.buy_exchange.supports_pair(o.pair) && o.sell_exchange.supports_pair(o.pair)
        }));
        assert!(!opps.iter().any(|o| {
            o.pair == Pair::AdaJpy
                && (o.buy_exchange == Exchange::Coincheck || o.sell_exchange == Exchange::Coincheck)
        }));
        assert!(!opps.iter().any(|o| {
            o.pair == Pair::AvaxJpy
                && (o.buy_exchange == Exchange::BinanceJapan
                    || o.sell_exchange == Exchange::BinanceJapan
                    || o.buy_exchange == Exchange::GmoCoin
                    || o.sell_exchange == Exchange::GmoCoin)
        }));
    }

    #[test]
    fn dirty_pair_scan_only_quotes_requested_pairs() {
        let now = Utc.with_ymd_and_hms(2026, 12, 20, 3, 0, 0).unwrap();
        let mut books = HashMap::new();
        insert(
            &mut books,
            Exchange::Coincheck,
            Pair::EthJpy,
            249_000.0,
            250_000.0,
            now,
        );
        insert(
            &mut books,
            Exchange::GmoCoin,
            Pair::EthJpy,
            251_000.0,
            251_100.0,
            now,
        );
        insert(
            &mut books,
            Exchange::Coincheck,
            Pair::BtcJpy,
            7_500_000.0,
            7_500_100.0,
            now,
        );
        insert(
            &mut books,
            Exchange::GmoCoin,
            Pair::BtcJpy,
            7_510_000.0,
            7_510_100.0,
            now,
        );
        let mut dirty = HashSet::new();
        dirty.insert(Pair::EthJpy);
        let opps = scan_opportunities_for(&books, &cfg(), now, Some(&dirty), None);
        assert!(opps.iter().all(|o| o.pair == Pair::EthJpy));
        assert!(!opps.is_empty());
    }

    #[test]
    fn dynamic_sizing_skips_tiny_clip_below_min_trade_jpy() {
        let now = Utc.with_ymd_and_hms(2026, 12, 20, 3, 0, 0).unwrap();
        // Top of book is a fat edge worth only ¥155; later depth inverts.
        let buy = OrderBook {
            exchange: Exchange::Coincheck,
            pair: Pair::EthJpy,
            bids: vec![PriceLevel {
                price: 249_000.0,
                qty: 10.0,
            }],
            asks: vec![
                PriceLevel {
                    price: 250_000.0,
                    qty: 0.00062, // ¥155
                },
                PriceLevel {
                    price: 260_000.0,
                    qty: 10.0,
                },
            ],
            updated_at: now,
            sequence: None,
        };
        let sell = OrderBook {
            exchange: Exchange::GmoCoin,
            pair: Pair::EthJpy,
            bids: vec![
                PriceLevel {
                    price: 255_000.0,
                    qty: 0.00062,
                },
                PriceLevel {
                    price: 240_000.0,
                    qty: 10.0,
                },
            ],
            asks: vec![PriceLevel {
                price: 256_000.0,
                qty: 10.0,
            }],
            updated_at: now,
            sequence: None,
        };
        let mut books = HashMap::new();
        books.insert((Exchange::Coincheck, Pair::EthJpy), Arc::new(buy));
        books.insert((Exchange::GmoCoin, Pair::EthJpy), Arc::new(sell));

        let mut settings = cfg();
        settings.trade_size_jpy = 50_000.0;
        settings.dynamic_sizing = true;
        settings.min_trade_jpy = 1_500.0;
        let skipped = scan_opportunities(&books, &settings, now);
        assert!(
            skipped.iter().all(|o| {
                !(o.buy_exchange == Exchange::Coincheck && o.sell_exchange == Exchange::GmoCoin)
            }),
            "¥155 clip should be skipped when min_trade_jpy = 1500"
        );

        settings.min_trade_jpy = 100.0;
        let accepted = scan_opportunities(&books, &settings, now);
        let route = accepted
            .iter()
            .find(|o| o.buy_exchange == Exchange::Coincheck && o.sell_exchange == Exchange::GmoCoin)
            .expect("¥155 clip should be accepted when min_trade_jpy = 100");
        assert!(route.dynamically_sized);
        assert!(
            (route.trade_size_jpy - 155.0).abs() < 1.0,
            "expected ~¥155 clip, got {}",
            route.trade_size_jpy
        );
        assert!(route.net_jpy > 0.0);
        assert!(route.depth_ok);
    }
}
