//! Cross-exchange arbitrage detector.
//!
//! For every pair and every ordered venue pair `(buy, sell)` the scanner:
//!
//! 1. Drops books older than the staleness window (default 10 seconds).
//! 2. Spends `trade_size_jpy` walking the buy venue's asks (VWAP).
//! 3. Sells that same base quantity walking the sell venue's bids.
//! 4. Applies exact maker/taker fees, including **negative rebates**.
//! 5. Emits gross %, net %, and net JPY profit for the dashboard matrix.
//!
//! A route is *executable* only when both sides filled the full size. Thin
//! books still appear in the matrix with `depth_ok = false` so the UI can
//! show why a fat top-of-book spread is not actually takeable.

use crate::config::{buy_cash_out, sell_cash_in};
use crate::orderbook::OrderBookEngine;
use crate::settings::RuntimeSettings;
use crate::types::{Exchange, FeeMode, OrderBook, Pair, SpreadOpportunity};
use chrono::{DateTime, Duration, Utc};
use std::collections::HashMap;

/// Scan every live route using the current runtime settings.
pub fn scan_opportunities(
    books: &HashMap<(Exchange, Pair), OrderBook>,
    settings: &RuntimeSettings,
    now: DateTime<Utc>,
) -> Vec<SpreadOpportunity> {
    let max_age = Duration::seconds(settings.stale_secs as i64);
    let fee_mode = settings.fee_mode;
    let mut out = Vec::new();

    for pair in Pair::ALL {
        for buy_ex in Exchange::ALL {
            for sell_ex in Exchange::ALL {
                if buy_ex == sell_ex {
                    continue;
                }
                if let Some(opp) = quote_route(
                    books, settings, fee_mode, pair, buy_ex, sell_ex, now, max_age,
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

#[allow(clippy::too_many_arguments)]
fn quote_route(
    books: &HashMap<(Exchange, Pair), OrderBook>,
    settings: &RuntimeSettings,
    fee_mode: FeeMode,
    pair: Pair,
    buy_ex: Exchange,
    sell_ex: Exchange,
    now: DateTime<Utc>,
    max_age: Duration,
) -> Option<SpreadOpportunity> {
    let buy_book = books.get(&(buy_ex, pair))?;
    let sell_book = books.get(&(sell_ex, pair))?;

    if is_stale(buy_book, now, max_age) || is_stale(sell_book, now, max_age) {
        return None;
    }

    let buy_engine = OrderBookEngine::from_snapshot(buy_book);
    let sell_engine = OrderBookEngine::from_snapshot(sell_book);

    let buy_fill = buy_engine.buy_for_jpy(settings.trade_size_jpy)?;
    let qty = buy_fill.filled_qty;
    let sell_fill = sell_engine.effective_sell_price(qty)?;

    let depth_ok = buy_fill.complete && sell_fill.complete && (sell_fill.filled_qty + 1e-12) >= qty;
    let buy_notional = buy_fill.notional_jpy;
    let sell_notional = if sell_fill.complete {
        sell_fill.notional_jpy
    } else {
        // Partial sell: mark proceeds on the filled slice only.
        sell_fill.vwap * sell_fill.filled_qty
    };

    let buy_fees = settings.fees(buy_ex, pair);
    let sell_fees = settings.fees(sell_ex, pair);
    let buy_fee = buy_fees.buy_fee(fee_mode);
    let sell_fee = sell_fees.sell_fee(fee_mode);

    let cash_out = buy_cash_out(buy_notional, buy_fee);
    let cash_in = sell_cash_in(sell_notional, sell_fee);
    let net_jpy = cash_in - cash_out;

    let gross_pct = if buy_fill.vwap > 0.0 {
        (sell_fill.vwap - buy_fill.vwap) / buy_fill.vwap * 100.0
    } else {
        0.0
    };
    let net_pct = if cash_out.abs() > 0.0 {
        net_jpy / cash_out * 100.0
    } else {
        0.0
    };
    let fee_pct = gross_pct - net_pct;

    Some(SpreadOpportunity {
        ts: now,
        pair,
        buy_exchange: buy_ex,
        sell_exchange: sell_ex,
        trade_size_jpy: settings.trade_size_jpy,
        qty,
        buy_vwap: buy_fill.vwap,
        sell_vwap: sell_fill.vwap,
        gross_pct,
        fee_pct,
        net_pct,
        net_jpy,
        fee_mode,
        depth_ok,
    })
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
        RuntimeSettings::default()
    }

    #[test]
    fn detects_positive_route_after_zero_fees() {
        let now = Utc.with_ymd_and_hms(2026, 12, 20, 3, 0, 0).unwrap();
        let mut books = HashMap::new();
        // Coincheck is zero-fee. Buy cheap, sell rich.
        books.insert(
            (Exchange::Coincheck, Pair::EthJpy),
            book(Exchange::Coincheck, Pair::EthJpy, 249_000.0, 250_000.0, now),
        );
        books.insert(
            (Exchange::GmoCoin, Pair::EthJpy),
            book(Exchange::GmoCoin, Pair::EthJpy, 251_000.0, 251_100.0, now),
        );
        let opps = scan_opportunities(&books, &cfg(), now);
        let route = opps
            .iter()
            .find(|o| o.buy_exchange == Exchange::Coincheck && o.sell_exchange == Exchange::GmoCoin)
            .unwrap();
        assert!(route.gross_pct > 0.0);
        // GMO taker 0.05% still leaves net positive on a ~0.4% gross.
        assert!(route.net_pct > 0.0);
        assert!(route.depth_ok);
    }

    #[test]
    fn stale_books_are_ignored() {
        let now = Utc.with_ymd_and_hms(2026, 12, 20, 3, 0, 0).unwrap();
        let stale = now - Duration::seconds(11);
        let mut books = HashMap::new();
        books.insert(
            (Exchange::Coincheck, Pair::BtcJpy),
            book(
                Exchange::Coincheck,
                Pair::BtcJpy,
                7_500_000.0,
                7_500_100.0,
                stale,
            ),
        );
        books.insert(
            (Exchange::Bitbank, Pair::BtcJpy),
            book(
                Exchange::Bitbank,
                Pair::BtcJpy,
                7_510_000.0,
                7_510_100.0,
                now,
            ),
        );
        let opps = scan_opportunities(&books, &cfg(), now);
        assert!(opps.is_empty());
    }

    #[test]
    fn live_stale_secs_hot_reload() {
        let now = Utc.with_ymd_and_hms(2026, 12, 20, 3, 0, 0).unwrap();
        let aged = now - Duration::seconds(8);
        let mut books = HashMap::new();
        books.insert(
            (Exchange::Coincheck, Pair::BtcJpy),
            book(
                Exchange::Coincheck,
                Pair::BtcJpy,
                7_500_000.0,
                7_500_100.0,
                aged,
            ),
        );
        books.insert(
            (Exchange::Bitbank, Pair::BtcJpy),
            book(
                Exchange::Bitbank,
                Pair::BtcJpy,
                7_510_000.0,
                7_510_100.0,
                now,
            ),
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
        books.insert(
            (Exchange::Coincheck, Pair::EthJpy),
            book(Exchange::Coincheck, Pair::EthJpy, 249_000.0, 250_000.0, now),
        );
        books.insert(
            (Exchange::GmoCoin, Pair::EthJpy),
            book(Exchange::GmoCoin, Pair::EthJpy, 251_000.0, 251_100.0, now),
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
        books.insert(
            (Exchange::GmoCoin, Pair::EthJpy),
            book(Exchange::GmoCoin, Pair::EthJpy, 250_000.0, 250_100.0, now),
        );
        books.insert(
            (Exchange::Coincheck, Pair::EthJpy),
            book(Exchange::Coincheck, Pair::EthJpy, 250_200.0, 250_300.0, now),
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
        // Maker buy on GMO earns a rebate; taker buy pays 0.05%.
        assert!(m.net_pct > t.net_pct);
    }

    #[test]
    fn binance_bnb_discount_hot_reload_changes_fees() {
        let now = Utc.with_ymd_and_hms(2026, 12, 20, 3, 0, 0).unwrap();
        let mut books = HashMap::new();
        books.insert(
            (Exchange::BinanceJapan, Pair::EthJpy),
            book(
                Exchange::BinanceJapan,
                Pair::EthJpy,
                249_000.0,
                250_000.0,
                now,
            ),
        );
        books.insert(
            (Exchange::Coincheck, Pair::EthJpy),
            book(Exchange::Coincheck, Pair::EthJpy, 251_000.0, 251_100.0, now),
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
}
