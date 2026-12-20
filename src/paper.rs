//! Pre-funded paper-trading simulator.
//!
//! Real cross-exchange arb in Japan is almost always an **inventory** trade:
//! you already hold JPY on the cheap venue and coin on the rich venue, then
//! buy and sell *simultaneously*. You do **not** withdraw, wait for a chain
//! confirmation, and deposit — that path is slower than the spread lifetime.
//!
//! This simulator starts each of the four exchanges with virtual JPY plus
//! coin inventory. When a route's net spread clears the hurdle it:
//!
//! * checks balances and a per-route cooldown,
//! * debits JPY / credits coin on the buy venue,
//! * debits coin / credits JPY on the sell venue,
//! * records realized P&L as `sell_cash_in - buy_cash_out`,
//! * flags a venue when inventory can no longer support the next clip.

use crate::config::{buy_cash_out, sell_cash_in, Config};
use crate::types::{
    CoinBalance, Exchange, ExchangeBalances, Pair, PaperTrade, PortfolioSnapshot, SpreadOpportunity,
};
use chrono::{DateTime, Duration, Utc};
use std::collections::HashMap;
use uuid_lite::new_id;

/// In-memory paper account. Persistence is handled by [`crate::storage`].
#[derive(Debug, Clone)]
pub struct PaperEngine {
    start_equity_jpy: f64,
    jpy: HashMap<Exchange, f64>,
    coins: HashMap<(Exchange, Pair), f64>,
    marks: HashMap<Pair, f64>,
    realized_pnl_jpy: f64,
    fill_count: u64,
    win_count: u64,
    trades: Vec<PaperTrade>,
    cooldowns: HashMap<String, DateTime<Utc>>,
    cooldown: Duration,
    min_net_pct: f64,
    start_coin_jpy: f64,
}

impl PaperEngine {
    /// Build a flat book. Call [`PaperEngine::seed_inventory`] once marks exist.
    pub fn new(config: &Config) -> Self {
        let mut jpy = HashMap::new();
        let mut coins = HashMap::new();
        for ex in Exchange::ALL {
            jpy.insert(ex, config.start_jpy_per_exchange);
            for pair in Pair::ALL {
                coins.insert((ex, pair), 0.0);
            }
        }
        Self {
            start_equity_jpy: 0.0,
            jpy,
            coins,
            marks: HashMap::new(),
            realized_pnl_jpy: 0.0,
            fill_count: 0,
            win_count: 0,
            trades: Vec::new(),
            cooldowns: HashMap::new(),
            cooldown: Duration::milliseconds(config.cooldown_ms as i64),
            min_net_pct: config.min_net_pct(),
            start_coin_jpy: config.start_coin_jpy_per_exchange,
        }
    }

    /// Allocate coin inventory from current marks. Safe to call more than once
    /// only before the first fill; later calls are ignored so P&L stays honest.
    pub fn seed_inventory(&mut self, marks: &HashMap<Pair, f64>) {
        if self.fill_count > 0 || self.start_equity_jpy > 0.0 {
            for (pair, px) in marks {
                self.marks.insert(*pair, *px);
            }
            return;
        }
        self.marks = marks.clone();
        let per_coin = self.start_coin_jpy / Pair::ALL.len() as f64;
        for ex in Exchange::ALL {
            for pair in Pair::ALL {
                if let Some(px) = marks.get(&pair).copied().filter(|p| *p > 0.0) {
                    self.coins.insert((ex, pair), per_coin / px);
                }
            }
        }
        self.start_equity_jpy = self.equity_jpy();
    }

    /// Reset balances, P&L, trades, and cooldowns, then re-seed from `marks`.
    pub fn reset(&mut self, config: &Config, marks: &HashMap<Pair, f64>) {
        *self = Self::new(config);
        self.seed_inventory(marks);
    }

    /// Update mark prices used for equity and rebalance flags.
    pub fn set_marks(&mut self, marks: HashMap<Pair, f64>) {
        for (pair, px) in marks {
            if px > 0.0 {
                self.marks.insert(pair, px);
            }
        }
    }

    /// Attempt to paper-trade `opp`. Returns the fill when executed.
    pub fn try_execute(
        &mut self,
        opp: &SpreadOpportunity,
        config: &Config,
        now: DateTime<Utc>,
    ) -> Option<PaperTrade> {
        if !opp.depth_ok {
            return None;
        }
        if opp.net_pct + 1e-12 < self.min_net_pct {
            return None;
        }
        let key = opp.route_key();
        if let Some(last) = self.cooldowns.get(&key) {
            if now.signed_duration_since(*last) < self.cooldown {
                return None;
            }
        }

        let buy_fee = config
            .fees(opp.buy_exchange, opp.pair)
            .buy_fee(opp.fee_mode);
        let sell_fee = config
            .fees(opp.sell_exchange, opp.pair)
            .sell_fee(opp.fee_mode);
        let buy_notional = opp.buy_vwap * opp.qty;
        let sell_notional = opp.sell_vwap * opp.qty;
        let cash_out = buy_cash_out(buy_notional, buy_fee);
        let cash_in = sell_cash_in(sell_notional, sell_fee);

        let buy_jpy = *self.jpy.get(&opp.buy_exchange).unwrap_or(&0.0);
        let sell_coin = *self
            .coins
            .get(&(opp.sell_exchange, opp.pair))
            .unwrap_or(&0.0);
        if buy_jpy + 1e-9 < cash_out || sell_coin + 1e-12 < opp.qty {
            return None;
        }

        *self.jpy.get_mut(&opp.buy_exchange).unwrap() -= cash_out;
        *self
            .coins
            .entry((opp.buy_exchange, opp.pair))
            .or_insert(0.0) += opp.qty;
        *self.coins.get_mut(&(opp.sell_exchange, opp.pair)).unwrap() -= opp.qty;
        *self.jpy.get_mut(&opp.sell_exchange).unwrap() += cash_in;

        let pnl = cash_in - cash_out;
        self.realized_pnl_jpy += pnl;
        self.fill_count += 1;
        if pnl > 0.0 {
            self.win_count += 1;
        }
        self.cooldowns.insert(key, now);

        let trade = PaperTrade {
            id: new_id(),
            ts: now,
            pair: opp.pair,
            buy_exchange: opp.buy_exchange,
            sell_exchange: opp.sell_exchange,
            qty: opp.qty,
            buy_vwap: opp.buy_vwap,
            sell_vwap: opp.sell_vwap,
            buy_jpy: cash_out,
            sell_jpy: cash_in,
            pnl_jpy: pnl,
            net_pct: opp.net_pct,
            fee_mode: opp.fee_mode,
        };
        self.trades.push(trade.clone());
        if self.trades.len() > 500 {
            self.trades.remove(0);
        }
        Some(trade)
    }

    /// Current mark-to-market equity.
    pub fn equity_jpy(&self) -> f64 {
        let mut total = 0.0;
        for ex in Exchange::ALL {
            total += self.exchange_equity(ex);
        }
        total
    }

    fn exchange_equity(&self, ex: Exchange) -> f64 {
        let mut eq = *self.jpy.get(&ex).unwrap_or(&0.0);
        for pair in Pair::ALL {
            let qty = *self.coins.get(&(ex, pair)).unwrap_or(&0.0);
            let mark = *self.marks.get(&pair).unwrap_or(&0.0);
            eq += qty * mark;
        }
        eq
    }

    /// Snapshot for the dashboard / API.
    pub fn snapshot(&self, trade_size_jpy: f64) -> PortfolioSnapshot {
        let exchanges = Exchange::ALL
            .iter()
            .map(|ex| {
                let jpy = *self.jpy.get(ex).unwrap_or(&0.0);
                let coins = Pair::ALL
                    .iter()
                    .map(|pair| {
                        let qty = *self.coins.get(&(*ex, *pair)).unwrap_or(&0.0);
                        let mark = *self.marks.get(pair).unwrap_or(&0.0);
                        CoinBalance {
                            asset: pair.base().to_string(),
                            qty,
                            mark_jpy: mark,
                        }
                    })
                    .collect::<Vec<_>>();
                let needs_rebalance = jpy < trade_size_jpy
                    || Pair::ALL.iter().any(|pair| {
                        let qty = *self.coins.get(&(*ex, *pair)).unwrap_or(&0.0);
                        let mark = *self.marks.get(pair).unwrap_or(&0.0);
                        mark > 0.0 && qty * mark < trade_size_jpy * 0.25
                    });
                ExchangeBalances {
                    exchange: *ex,
                    jpy,
                    coins,
                    equity_jpy: self.exchange_equity(*ex),
                    needs_rebalance,
                }
            })
            .collect();

        PortfolioSnapshot {
            start_equity_jpy: self.start_equity_jpy,
            equity_jpy: self.equity_jpy(),
            realized_pnl_jpy: self.realized_pnl_jpy,
            fill_count: self.fill_count,
            win_count: self.win_count,
            exchanges,
        }
    }

    /// Recent trades, newest last.
    pub fn trades(&self) -> &[PaperTrade] {
        &self.trades
    }

    /// Realized P&L in JPY.
    pub fn realized_pnl_jpy(&self) -> f64 {
        self.realized_pnl_jpy
    }

    /// Conservation identity used by tests: cash + marked coin − start equity
    /// equals realized P&L when marks are unchanged.
    pub fn marked_pnl_jpy(&self) -> f64 {
        self.equity_jpy() - self.start_equity_jpy
    }

    /// Minimum net spread (percent) required to fire a paper trade.
    pub fn min_net_pct(&self) -> f64 {
        self.min_net_pct
    }
}

/// Tiny unique-id helper so we do not pull the `uuid` crate.
mod uuid_lite {
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};

    static COUNTER: AtomicU64 = AtomicU64::new(1);

    /// Time-based id with a monotonic suffix.
    pub fn new_id() -> String {
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0);
        format!("pt-{ms}-{n}")
    }
}

/// Fallback marks used before the first live books arrive.
pub fn fallback_marks() -> HashMap<Pair, f64> {
    HashMap::from([
        (Pair::BtcJpy, 7_550_000.0),
        (Pair::EthJpy, 251_000.0),
        (Pair::XrpJpy, 127.0),
        (Pair::SolJpy, 9_650.0),
        (Pair::DogeJpy, 8.0),
    ])
}

/// Collect mid prices from the live book map.
pub fn marks_from_books(
    books: &HashMap<(Exchange, Pair), crate::types::OrderBook>,
) -> HashMap<Pair, f64> {
    let mut marks = fallback_marks();
    for pair in Pair::ALL {
        let mut mids = Vec::new();
        for ex in Exchange::ALL {
            if let Some(book) = books.get(&(ex, pair)) {
                if let Some(mid) = book.mid() {
                    mids.push(mid);
                }
            }
        }
        if !mids.is_empty() {
            mids.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
            marks.insert(pair, mids[mids.len() / 2]);
        }
    }
    marks
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    use crate::types::{FeeMode, SpreadOpportunity};

    fn cfg() -> Config {
        Config {
            port: 8080,
            bind: "127.0.0.1".into(),
            trade_size_jpy: 50_000.0,
            min_net_bps: 0.0,
            demo: true,
            db_path: "test.sqlite".into(),
            start_jpy_per_exchange: 500_000.0,
            start_coin_jpy_per_exchange: 500_000.0,
            binance_bnb_discount: false,
            fee_mode: "TakerTaker".into(),
            stale_secs: 10,
            cooldown_ms: 2_500,
            live: false,
        }
    }

    fn seeded() -> (PaperEngine, Config) {
        let config = cfg();
        let mut paper = PaperEngine::new(&config);
        paper.seed_inventory(&fallback_marks());
        (paper, config)
    }

    fn opp(now: DateTime<Utc>, net_pct: f64) -> SpreadOpportunity {
        SpreadOpportunity {
            ts: now,
            pair: Pair::EthJpy,
            buy_exchange: Exchange::Coincheck,
            sell_exchange: Exchange::GmoCoin,
            trade_size_jpy: 50_000.0,
            qty: 0.05,
            buy_vwap: 250_000.0,
            sell_vwap: 251_000.0,
            gross_pct: 0.4,
            fee_pct: 0.05,
            net_pct,
            net_jpy: 175.0,
            fee_mode: FeeMode::TakerTaker,
            depth_ok: true,
        }
    }

    #[test]
    fn profitable_fill_updates_balances_and_pnl() {
        let (mut paper, config) = seeded();
        let start_eq = paper.equity_jpy();
        let now = Utc::now();
        let trade = paper.try_execute(&opp(now, 0.30), &config, now).unwrap();
        assert!(trade.pnl_jpy > 0.0);
        assert_eq!(paper.trades().len(), 1);
        // Marks unchanged ⇒ marked P&L ≈ realized P&L.
        let marked = paper.equity_jpy() - start_eq;
        assert!((marked - trade.pnl_jpy).abs() < 1.0);
        assert!((paper.realized_pnl_jpy() - trade.pnl_jpy).abs() < 1e-6);
    }

    #[test]
    fn cooldown_blocks_duplicate_tick() {
        let (mut paper, config) = seeded();
        let now = Utc::now();
        assert!(paper.try_execute(&opp(now, 0.30), &config, now).is_some());
        assert!(paper
            .try_execute(&opp(now, 0.30), &config, now + Duration::milliseconds(100))
            .is_none());
        assert!(paper
            .try_execute(
                &opp(now, 0.30),
                &config,
                now + Duration::milliseconds(3_000)
            )
            .is_some());
    }

    #[test]
    fn below_hurdle_does_not_trade() {
        let (mut paper, config) = seeded();
        let now = Utc::now();
        assert!(paper.try_execute(&opp(now, -0.01), &config, now).is_none());
        assert!(paper.trades().is_empty());
    }

    #[test]
    fn reset_restores_start_equity() {
        let (mut paper, config) = seeded();
        let start = paper.snapshot(config.trade_size_jpy).start_equity_jpy;
        let now = Utc::now();
        paper.try_execute(&opp(now, 0.30), &config, now);
        paper.reset(&config, &fallback_marks());
        let snap = paper.snapshot(config.trade_size_jpy);
        assert!((snap.equity_jpy - start).abs() < 1.0);
        assert_eq!(snap.fill_count, 0);
        assert!((snap.realized_pnl_jpy).abs() < 1e-9);
    }
}
