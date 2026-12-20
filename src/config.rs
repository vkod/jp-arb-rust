//! CLI configuration and the Phase 1 fee schedule.
//!
//! Fees are stored as **fractions**, not percents: `0.001` means 0.10%.
//! Negative maker fees are rebates — GMO Coin and bitbank pay you to rest
//! liquidity on selected pairs. The scanner must keep the sign; dropping it
//! would overstate the hurdle and hide real (paper) edge.

use crate::types::{Exchange, FeeMode, Pair};
use clap::Parser;
use std::path::PathBuf;

/// Command-line flags for the single-binary scanner + dashboard.
#[derive(Debug, Clone, Parser)]
#[command(
    name = "jp-arb-rust",
    about = "Japan crypto arbitrage scanner, paper trader, and Command Deck dashboard"
)]
pub struct Config {
    /// HTTP port for the dashboard and API (`PORT` env overrides the default).
    #[arg(long, env = "PORT", default_value_t = 8080)]
    pub port: u16,

    /// Bind address. Defaults to all interfaces so containers and LAN clients work.
    #[arg(long, default_value = "0.0.0.0")]
    pub bind: String,

    /// Target notional in JPY used to walk both books (VWAP, not top-of-book).
    /// Runtime validation accepts clips from ¥100 so small paper tests work;
    /// live venues still enforce their own per-pair minimum order sizes.
    /// The Command Deck `min_trade_jpy` floor (default ¥1,500) skips smaller
    /// dynamically sized clips after start.
    #[arg(long, default_value_t = 50_000.0)]
    pub trade_size_jpy: f64,

    /// Minimum net spread in **basis points** required to paper-trade (`1 bp = 0.01%`).
    #[arg(long, default_value_t = 0.0)]
    pub min_net_bps: f64,

    /// Use deterministic synthetic books instead of live exchange sockets.
    #[arg(long, default_value_t = false)]
    pub demo: bool,

    /// SQLite path for opportunities, trades, and spread snapshots.
    #[arg(long, default_value = "jp-arb.sqlite")]
    pub db_path: PathBuf,

    /// Starting JPY cash **per exchange**. Each venue is also given coin inventory
    /// marked at roughly the same JPY value, so four venues start near ¥4,000,000.
    /// Values such as ¥100 or ¥1,000 are accepted for small paper tests.
    #[arg(long, default_value_t = 500_000.0)]
    pub start_jpy_per_exchange: f64,

    /// Starting coin inventory value in JPY **per exchange**.
    /// Values such as ¥100 or ¥1,000 are accepted for small paper tests.
    #[arg(long, default_value_t = 500_000.0)]
    pub start_coin_jpy_per_exchange: f64,

    /// Apply Binance's optional 0.075% BNB fee instead of the 0.100% default.
    #[arg(long, default_value_t = false)]
    pub binance_bnb_discount: bool,

    /// Initial fee mode (`TakerTaker` or `MakerTaker`). The dashboard can toggle it.
    #[arg(long, default_value = "TakerTaker")]
    pub fee_mode: String,

    /// Ignore books older than this many seconds.
    #[arg(long, default_value_t = 10)]
    pub stale_secs: u64,

    /// Per-route paper-trade cooldown in milliseconds.
    #[arg(long, default_value_t = 2_500)]
    pub cooldown_ms: u64,

    /// Enable the live-execution code path. The process still boots **DISARMED**.
    /// Arming requires an explicit UI / API confirmation after start.
    #[arg(long, default_value_t = false)]
    pub live: bool,
}

impl Config {
    /// Minimum net spread as a percent (`min_net_bps / 100`).
    pub fn min_net_pct(&self) -> f64 {
        self.min_net_bps / 100.0
    }

    /// Parsed fee mode, defaulting to taker-taker when the flag is unknown.
    pub fn fee_mode(&self) -> FeeMode {
        FeeMode::parse_label(&self.fee_mode).unwrap_or(FeeMode::TakerTaker)
    }

    /// Maker/taker fee fractions for `exchange` × `pair`.
    pub fn fees(&self, exchange: Exchange, pair: Pair) -> FeeSchedule {
        fee_schedule(exchange, pair, self.binance_bnb_discount)
    }
}

/// Maker and taker fees as fractions of notional. Negative maker = rebate.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FeeSchedule {
    /// Fee paid (or rebate received) when providing liquidity.
    pub maker: f64,
    /// Fee paid when taking liquidity.
    pub taker: f64,
}

impl FeeSchedule {
    /// Fee fraction for the buy leg under `mode`.
    pub fn buy_fee(self, mode: FeeMode) -> f64 {
        match mode {
            FeeMode::TakerTaker => self.taker,
            FeeMode::MakerTaker => self.maker,
        }
    }

    /// Fee fraction for the sell leg under `mode`.
    ///
    /// Maker-taker in this scanner means: rest the buy, take the sell. That is
    /// the usual "post on the cheap venue, hit the rich venue" paper path.
    pub fn sell_fee(self, _mode: FeeMode) -> f64 {
        self.taker
    }
}

/// Look up the published Phase 1 spot fee schedule.
pub fn fee_schedule(exchange: Exchange, pair: Pair, binance_bnb_discount: bool) -> FeeSchedule {
    match exchange {
        Exchange::BinanceJapan => {
            let fee = if binance_bnb_discount { 0.00075 } else { 0.001 };
            FeeSchedule {
                maker: fee,
                taker: fee,
            }
        }
        Exchange::GmoCoin => match pair {
            Pair::BtcJpy | Pair::EthJpy | Pair::XrpJpy => FeeSchedule {
                maker: -0.0001,
                taker: 0.0005,
            },
            Pair::SolJpy
            | Pair::DogeJpy
            | Pair::AdaJpy
            | Pair::LinkJpy
            | Pair::AvaxJpy
            | Pair::LtcJpy
            | Pair::SuiJpy => FeeSchedule {
                maker: -0.0003,
                taker: 0.0009,
            },
        },
        Exchange::Bitbank => match pair {
            Pair::BtcJpy => FeeSchedule {
                maker: 0.0,
                taker: 0.001,
            },
            Pair::EthJpy
            | Pair::XrpJpy
            | Pair::SolJpy
            | Pair::DogeJpy
            | Pair::AdaJpy
            | Pair::LinkJpy
            | Pair::AvaxJpy
            | Pair::LtcJpy
            | Pair::SuiJpy => FeeSchedule {
                maker: -0.0002,
                taker: 0.0012,
            },
        },
        Exchange::Coincheck => FeeSchedule {
            maker: 0.0,
            taker: 0.0,
        },
    }
}

/// JPY cash movement for a buy of `notional` at fee fraction `fee`.
///
/// A negative fee (rebate) *reduces* the cash spent.
pub fn buy_cash_out(notional: f64, fee: f64) -> f64 {
    notional * (1.0 + fee)
}

/// JPY cash received for a sell of `notional` at fee fraction `fee`.
///
/// A negative fee (rebate) *increases* the cash received.
pub fn sell_cash_in(notional: f64, fee: f64) -> f64 {
    notional * (1.0 - fee)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gmo_btc_maker_is_rebate() {
        let f = fee_schedule(Exchange::GmoCoin, Pair::BtcJpy, false);
        assert!(f.maker < 0.0);
        assert_eq!(f.taker, 0.0005);
    }

    #[test]
    fn gmo_sol_uses_alt_schedule() {
        let f = fee_schedule(Exchange::GmoCoin, Pair::SolJpy, false);
        assert_eq!(f.maker, -0.0003);
        assert_eq!(f.taker, 0.0009);
    }

    #[test]
    fn bitbank_btc_maker_is_zero_alts_rebate() {
        let btc = fee_schedule(Exchange::Bitbank, Pair::BtcJpy, false);
        let eth = fee_schedule(Exchange::Bitbank, Pair::EthJpy, false);
        assert_eq!(btc.maker, 0.0);
        assert_eq!(btc.taker, 0.001);
        assert_eq!(eth.maker, -0.0002);
        assert_eq!(eth.taker, 0.0012);
    }

    #[test]
    fn coincheck_is_zero_fee() {
        let f = fee_schedule(Exchange::Coincheck, Pair::DogeJpy, false);
        assert_eq!(f.maker, 0.0);
        assert_eq!(f.taker, 0.0);
    }

    #[test]
    fn binance_bnb_discount() {
        let full = fee_schedule(Exchange::BinanceJapan, Pair::BtcJpy, false);
        let bnb = fee_schedule(Exchange::BinanceJapan, Pair::BtcJpy, true);
        assert_eq!(full.taker, 0.001);
        assert_eq!(bnb.taker, 0.00075);
    }

    #[test]
    fn rebate_improves_cash_legs() {
        // Buy 100_000 JPY notional with a -0.01% maker rebate.
        let spent = buy_cash_out(100_000.0, -0.0001);
        assert!((spent - 99_990.0).abs() < 1e-9);
        // Sell 100_000 JPY notional with a -0.02% maker rebate.
        let received = sell_cash_in(100_000.0, -0.0002);
        assert!((received - 100_020.0).abs() < 1e-9);
    }
}
