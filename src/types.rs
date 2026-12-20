//! Domain types shared by the feeds, scanner, paper trader, storage, and UI.
//!
//! These structs are intentionally small and serializable so the same values
//! can travel from a WebSocket parser, through the arbitrage math, into SQLite
//! and out to the browser without a second translation layer.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::fmt;
use std::str::FromStr;

/// The four FSA-registered Japanese spot venues covered in Phase 1.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Exchange {
    /// Binance Japan spot (public Binance market-data endpoints).
    BinanceJapan,
    /// GMO Coin spot.
    GmoCoin,
    /// bitbank spot.
    Bitbank,
    /// Coincheck spot.
    Coincheck,
}

impl Exchange {
    /// Every venue, in dashboard column order.
    pub const ALL: [Exchange; 4] = [
        Exchange::BinanceJapan,
        Exchange::GmoCoin,
        Exchange::Bitbank,
        Exchange::Coincheck,
    ];

    /// `true` when this venue lists `pair` as a JPY spot market.
    ///
    /// Verified 2026-12-20 against public exchange info:
    /// Binance `AVAXJPY` is invalid, GMO `AVAX_JPY` is 404, and Coincheck
    /// returns HTTP 400 for `ada_jpy` / `link_jpy` / `ltc_jpy`.
    pub fn supports_pair(self, pair: Pair) -> bool {
        match (self, pair) {
            (_, Pair::BtcJpy | Pair::EthJpy | Pair::XrpJpy | Pair::SolJpy | Pair::DogeJpy) => true,
            (Exchange::BinanceJapan, Pair::AvaxJpy) => false,
            (Exchange::GmoCoin, Pair::AvaxJpy) => false,
            (Exchange::Coincheck, Pair::AdaJpy | Pair::LinkJpy | Pair::LtcJpy) => false,
            _ => true,
        }
    }

    /// Pairs this venue actually lists, in dashboard order.
    pub fn supported_pairs(self) -> impl Iterator<Item = Pair> {
        Pair::ALL
            .into_iter()
            .filter(move |pair| self.supports_pair(*pair))
    }

    /// Human-readable name used by the Command Deck.
    pub fn display_name(self) -> &'static str {
        match self {
            Exchange::BinanceJapan => "Binance Japan",
            Exchange::GmoCoin => "GMO Coin",
            Exchange::Bitbank => "bitbank",
            Exchange::Coincheck => "Coincheck",
        }
    }

    /// Compact label for tight table cells and the health strip.
    pub fn short_name(self) -> &'static str {
        match self {
            Exchange::BinanceJapan => "Binance JP",
            Exchange::GmoCoin => "GMO Coin",
            Exchange::Bitbank => "bitbank",
            Exchange::Coincheck => "Coincheck",
        }
    }
}

impl fmt::Display for Exchange {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.display_name())
    }
}

impl FromStr for Exchange {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "binance_japan" | "Binance Japan" | "binance" => Ok(Exchange::BinanceJapan),
            "gmo_coin" | "GMO Coin" | "gmo" => Ok(Exchange::GmoCoin),
            "bitbank" | "Bitbank" => Ok(Exchange::Bitbank),
            "coincheck" | "Coincheck" => Ok(Exchange::Coincheck),
            other => Err(format!("unknown exchange: {other}")),
        }
    }
}

/// Shared JPY spot pairs scanned in Phase 1.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Pair {
    /// Bitcoin vs Japanese yen.
    #[serde(rename = "BTC/JPY")]
    BtcJpy,
    /// Ether vs Japanese yen.
    #[serde(rename = "ETH/JPY")]
    EthJpy,
    /// XRP vs Japanese yen.
    #[serde(rename = "XRP/JPY")]
    XrpJpy,
    /// Solana vs Japanese yen.
    #[serde(rename = "SOL/JPY")]
    SolJpy,
    /// Dogecoin vs Japanese yen.
    #[serde(rename = "DOGE/JPY")]
    DogeJpy,
    /// Cardano vs Japanese yen.
    #[serde(rename = "ADA/JPY")]
    AdaJpy,
    /// Chainlink vs Japanese yen.
    #[serde(rename = "LINK/JPY")]
    LinkJpy,
    /// Avalanche vs Japanese yen.
    #[serde(rename = "AVAX/JPY")]
    AvaxJpy,
    /// Litecoin vs Japanese yen.
    #[serde(rename = "LTC/JPY")]
    LtcJpy,
    /// Sui vs Japanese yen.
    #[serde(rename = "SUI/JPY")]
    SuiJpy,
}

impl Pair {
    /// Every pair, in dashboard tab order.
    pub const ALL: [Pair; 10] = [
        Pair::BtcJpy,
        Pair::EthJpy,
        Pair::XrpJpy,
        Pair::SolJpy,
        Pair::DogeJpy,
        Pair::AdaJpy,
        Pair::LinkJpy,
        Pair::AvaxJpy,
        Pair::LtcJpy,
        Pair::SuiJpy,
    ];

    /// Canonical `BASE/QUOTE` label.
    pub fn as_str(self) -> &'static str {
        match self {
            Pair::BtcJpy => "BTC/JPY",
            Pair::EthJpy => "ETH/JPY",
            Pair::XrpJpy => "XRP/JPY",
            Pair::SolJpy => "SOL/JPY",
            Pair::DogeJpy => "DOGE/JPY",
            Pair::AdaJpy => "ADA/JPY",
            Pair::LinkJpy => "LINK/JPY",
            Pair::AvaxJpy => "AVAX/JPY",
            Pair::LtcJpy => "LTC/JPY",
            Pair::SuiJpy => "SUI/JPY",
        }
    }

    /// Ticker of the crypto asset (BTC, ETH, …).
    pub fn base(self) -> &'static str {
        match self {
            Pair::BtcJpy => "BTC",
            Pair::EthJpy => "ETH",
            Pair::XrpJpy => "XRP",
            Pair::SolJpy => "SOL",
            Pair::DogeJpy => "DOGE",
            Pair::AdaJpy => "ADA",
            Pair::LinkJpy => "LINK",
            Pair::AvaxJpy => "AVAX",
            Pair::LtcJpy => "LTC",
            Pair::SuiJpy => "SUI",
        }
    }

    /// Binance stream / REST symbol, e.g. `BTCJPY`.
    pub fn binance_symbol(self) -> &'static str {
        match self {
            Pair::BtcJpy => "BTCJPY",
            Pair::EthJpy => "ETHJPY",
            Pair::XrpJpy => "XRPJPY",
            Pair::SolJpy => "SOLJPY",
            Pair::DogeJpy => "DOGEJPY",
            Pair::AdaJpy => "ADAJPY",
            Pair::LinkJpy => "LINKJPY",
            Pair::AvaxJpy => "AVAXJPY",
            Pair::LtcJpy => "LTCJPY",
            Pair::SuiJpy => "SUIJPY",
        }
    }

    /// GMO Coin symbol, e.g. `BTC_JPY`.
    pub fn gmo_symbol(self) -> &'static str {
        match self {
            Pair::BtcJpy => "BTC_JPY",
            Pair::EthJpy => "ETH_JPY",
            Pair::XrpJpy => "XRP_JPY",
            Pair::SolJpy => "SOL_JPY",
            Pair::DogeJpy => "DOGE_JPY",
            Pair::AdaJpy => "ADA_JPY",
            Pair::LinkJpy => "LINK_JPY",
            Pair::AvaxJpy => "AVAX_JPY",
            Pair::LtcJpy => "LTC_JPY",
            Pair::SuiJpy => "SUI_JPY",
        }
    }

    /// bitbank / Coincheck pair slug, e.g. `btc_jpy`.
    pub fn snake_symbol(self) -> &'static str {
        match self {
            Pair::BtcJpy => "btc_jpy",
            Pair::EthJpy => "eth_jpy",
            Pair::XrpJpy => "xrp_jpy",
            Pair::SolJpy => "sol_jpy",
            Pair::DogeJpy => "doge_jpy",
            Pair::AdaJpy => "ada_jpy",
            Pair::LinkJpy => "link_jpy",
            Pair::AvaxJpy => "avax_jpy",
            Pair::LtcJpy => "ltc_jpy",
            Pair::SuiJpy => "sui_jpy",
        }
    }

    /// Parse a dashboard label such as `ETH/JPY` or `ETH`.
    pub fn parse_label(s: &str) -> Option<Self> {
        match s {
            "BTC/JPY" | "BTC" | "btc_jpy" | "BTCJPY" | "BTC_JPY" => Some(Pair::BtcJpy),
            "ETH/JPY" | "ETH" | "eth_jpy" | "ETHJPY" | "ETH_JPY" => Some(Pair::EthJpy),
            "XRP/JPY" | "XRP" | "xrp_jpy" | "XRPJPY" | "XRP_JPY" => Some(Pair::XrpJpy),
            "SOL/JPY" | "SOL" | "sol_jpy" | "SOLJPY" | "SOL_JPY" => Some(Pair::SolJpy),
            "DOGE/JPY" | "DOGE" | "doge_jpy" | "DOGEJPY" | "DOGE_JPY" => Some(Pair::DogeJpy),
            "ADA/JPY" | "ADA" | "ada_jpy" | "ADAJPY" | "ADA_JPY" => Some(Pair::AdaJpy),
            "LINK/JPY" | "LINK" | "link_jpy" | "LINKJPY" | "LINK_JPY" => Some(Pair::LinkJpy),
            "AVAX/JPY" | "AVAX" | "avax_jpy" | "AVAXJPY" | "AVAX_JPY" => Some(Pair::AvaxJpy),
            "LTC/JPY" | "LTC" | "ltc_jpy" | "LTCJPY" | "LTC_JPY" => Some(Pair::LtcJpy),
            "SUI/JPY" | "SUI" | "sui_jpy" | "SUIJPY" | "SUI_JPY" => Some(Pair::SuiJpy),
            _ => None,
        }
    }

    /// Venues that list this JPY spot pair.
    pub fn supported_exchanges(self) -> Vec<Exchange> {
        Exchange::ALL
            .into_iter()
            .filter(|ex| ex.supports_pair(self))
            .collect()
    }

    /// Dirty-pair bit used by the incremental scanner (`1 << index`).
    pub fn bit(self) -> u16 {
        1 << (self as u16)
    }

    /// Display decimals for JPY prices.
    pub fn price_decimals(self) -> usize {
        match self {
            Pair::XrpJpy | Pair::DogeJpy | Pair::AdaJpy | Pair::SuiJpy | Pair::AvaxJpy => 3,
            Pair::LinkJpy | Pair::LtcJpy => 1,
            Pair::BtcJpy | Pair::EthJpy | Pair::SolJpy => 0,
        }
    }
}

impl fmt::Display for Pair {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Which fee legs the scanner and paper trader apply.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
pub enum FeeMode {
    /// Both legs lift/hit the book and pay the taker fee.
    #[default]
    TakerTaker,
    /// Buy posts as maker (rebate-aware), sell hits as taker.
    MakerTaker,
}

impl FeeMode {
    /// Parse UI / CLI labels.
    pub fn parse_label(s: &str) -> Option<Self> {
        match s {
            "TakerTaker" | "taker_taker" | "taker-taker" | "TT" => Some(FeeMode::TakerTaker),
            "MakerTaker" | "maker_taker" | "maker-taker" | "MT" => Some(FeeMode::MakerTaker),
            _ => None,
        }
    }

    /// Compact label for logs and the dashboard toggle.
    pub fn as_str(self) -> &'static str {
        match self {
            FeeMode::TakerTaker => "TakerTaker",
            FeeMode::MakerTaker => "MakerTaker",
        }
    }
}

impl fmt::Display for FeeMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// One price level on a book. Quantity is in base-asset units.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct PriceLevel {
    /// Limit price in JPY per unit of base asset.
    pub price: f64,
    /// Resting quantity at this price.
    pub qty: f64,
}

impl PriceLevel {
    /// Construct a level, rejecting non-positive prices.
    pub fn new(price: f64, qty: f64) -> Option<Self> {
        if price.is_finite() && qty.is_finite() && price > 0.0 {
            Some(Self { price, qty })
        } else {
            None
        }
    }
}

/// Local L2 book for one exchange + pair.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OrderBook {
    /// Venue that published the book.
    pub exchange: Exchange,
    /// Market this book belongs to.
    pub pair: Pair,
    /// Bids sorted best (highest price) first.
    pub bids: Vec<PriceLevel>,
    /// Asks sorted best (lowest price) first.
    pub asks: Vec<PriceLevel>,
    /// Local receive / generation time used by the staleness guard.
    pub updated_at: DateTime<Utc>,
    /// Optional venue sequence / update id.
    pub sequence: Option<u64>,
}

impl OrderBook {
    /// Empty book stamped at `updated_at`.
    pub fn empty(exchange: Exchange, pair: Pair, updated_at: DateTime<Utc>) -> Self {
        Self {
            exchange,
            pair,
            bids: Vec::new(),
            asks: Vec::new(),
            updated_at,
            sequence: None,
        }
    }

    /// Best bid price, if the bid side is non-empty.
    pub fn best_bid(&self) -> Option<f64> {
        self.bids.first().map(|l| l.price)
    }

    /// Best ask price, if the ask side is non-empty.
    pub fn best_ask(&self) -> Option<f64> {
        self.asks.first().map(|l| l.price)
    }

    /// Mid price, or the only available side.
    pub fn mid(&self) -> Option<f64> {
        match (self.best_bid(), self.best_ask()) {
            (Some(b), Some(a)) => Some((a + b) / 2.0),
            (Some(b), None) => Some(b),
            (None, Some(a)) => Some(a),
            (None, None) => None,
        }
    }
}

/// Result of walking one side of the book for a target quantity.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct DepthFill {
    /// Quantity requested by the caller.
    pub requested_qty: f64,
    /// Quantity the visible book could actually fill.
    pub filled_qty: f64,
    /// JPY notional of the filled quantity (`vwap * filled_qty`).
    pub notional_jpy: f64,
    /// Volume-weighted average price of the fill.
    pub vwap: f64,
    /// `true` when `filled_qty` covers `requested_qty` within rounding dust.
    pub complete: bool,
}

/// One directed cross-exchange route after depth and fees.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SpreadOpportunity {
    /// Detection timestamp (UTC).
    pub ts: DateTime<Utc>,
    /// Market being compared.
    pub pair: Pair,
    /// Venue where the paper trader would buy (lift asks / post bid).
    pub buy_exchange: Exchange,
    /// Venue where the paper trader would sell (hit bids / post ask).
    pub sell_exchange: Exchange,
    /// Target JPY size used to walk both books (the clip actually quoted).
    pub trade_size_jpy: f64,
    /// Clip size actually used after optional dynamic sizing.
    #[serde(default)]
    pub effective_trade_size_jpy: f64,
    /// `true` when the scanner chose a smaller optimal clip than the configured ceiling.
    #[serde(default)]
    pub dynamically_sized: bool,
    /// Hurdle relaxation in bps from inventory-skewed rebalancing (can be slightly negative).
    #[serde(default)]
    pub rebalance_bonus_bps: f64,
    /// Extra hurdle in bps from aging books.
    #[serde(default)]
    pub book_age_buffer_bps: f64,
    /// Effective `min_net_bps` after book-age buffer and rebalance bonus.
    #[serde(default)]
    pub effective_min_net_bps: f64,
    /// Base quantity implied by the buy-side VWAP.
    pub qty: f64,
    /// Depth-aware buy VWAP.
    pub buy_vwap: f64,
    /// Depth-aware sell VWAP.
    pub sell_vwap: f64,
    /// Gross spread in percent: `(sell_vwap - buy_vwap) / buy_vwap * 100`.
    pub gross_pct: f64,
    /// Round-trip fee drag in percent of buy notional (can be reduced by rebates).
    pub fee_pct: f64,
    /// Net spread in percent after fees.
    pub net_pct: f64,
    /// Net JPY profit for `trade_size_jpy` after fees.
    pub net_jpy: f64,
    /// Fee mode used for this quote.
    pub fee_mode: FeeMode,
    /// `true` when both books filled the full size.
    pub depth_ok: bool,
}

impl SpreadOpportunity {
    /// Stable route key used for cooldowns and persistence dedupe.
    pub fn route_key(&self) -> String {
        format!(
            "{}:{}:{}:{}",
            self.pair.as_str(),
            self.buy_exchange.short_name(),
            self.sell_exchange.short_name(),
            self.fee_mode.as_str()
        )
    }

    /// Clip actually quoted, falling back to `trade_size_jpy` for older rows.
    pub fn clip_jpy(&self) -> f64 {
        if self.effective_trade_size_jpy > 0.0 {
            self.effective_trade_size_jpy
        } else {
            self.trade_size_jpy
        }
    }

    /// Effective hurdle in percent, falling back to `fallback_bps` when unset.
    pub fn effective_min_net_pct(&self, fallback_bps: f64) -> f64 {
        let bps = if self.effective_min_net_bps != 0.0
            || self.book_age_buffer_bps != 0.0
            || self.rebalance_bonus_bps != 0.0
        {
            self.effective_min_net_bps
        } else {
            fallback_bps
        };
        bps / 100.0
    }
}

/// Visible inventory used by the rebalance-skew calculator.
#[derive(Debug, Clone, Default)]
pub struct InventoryView {
    /// Free JPY cash per venue.
    pub jpy: std::collections::HashMap<Exchange, f64>,
    /// Coin quantity keyed by venue × pair.
    pub coins: std::collections::HashMap<(Exchange, Pair), f64>,
    /// Mark prices used to value coin inventory.
    pub marks: std::collections::HashMap<Pair, f64>,
}

/// A completed (or skipped) paper round-trip.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PaperTrade {
    /// Unique trade id.
    pub id: String,
    /// Fill timestamp (UTC).
    pub ts: DateTime<Utc>,
    /// Market traded.
    pub pair: Pair,
    /// Buy venue.
    pub buy_exchange: Exchange,
    /// Sell venue.
    pub sell_exchange: Exchange,
    /// Base quantity filled on both legs.
    pub qty: f64,
    /// Buy VWAP.
    pub buy_vwap: f64,
    /// Sell VWAP.
    pub sell_vwap: f64,
    /// JPY spent on the buy leg including fees (rebate reduces spend).
    pub buy_jpy: f64,
    /// JPY received on the sell leg after fees (rebate increases proceeds).
    pub sell_jpy: f64,
    /// Realized P&L in JPY (`sell_jpy - buy_jpy`).
    pub pnl_jpy: f64,
    /// Net spread percent at decision time.
    pub net_pct: f64,
    /// Fee mode used.
    pub fee_mode: FeeMode,
}

/// Per-venue feed health shown on the bottom strip.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FeedHealth {
    /// Venue.
    pub exchange: Exchange,
    /// `true` when the feed task currently has a live socket or demo loop.
    pub connected: bool,
    /// Freshness of the newest book from this venue, in milliseconds.
    pub latency_ms: u64,
    /// Reconnect attempts since process start.
    pub reconnects: u64,
    /// Last error, if the feed is currently retrying.
    pub last_error: Option<String>,
    /// Books received from this venue.
    pub ticks: u64,
}

/// Aggregate engine health for `/api/health` and the footer.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EngineHealth {
    /// Process mode badge, e.g. `PAPER MODE · LIVE FEEDS`.
    pub mode: String,
    /// `true` when `--demo` synthetic books are in use.
    pub demo: bool,
    /// Per-venue feed rows.
    pub feeds: Vec<FeedHealth>,
    /// How many feeds are currently connected.
    pub connected_feeds: usize,
    /// Total feeds expected.
    pub total_feeds: usize,
    /// Order-book updates per second across all venues.
    pub ticks_per_sec: f64,
    /// Median feed→decision latency in milliseconds.
    pub decision_latency_ms: u64,
    /// p99 feed→decision latency in milliseconds.
    pub decision_latency_p99_ms: u64,
    /// Tokio tasks spawned by this process (engine + server).
    pub tokio_tasks: usize,
    /// Worker threads in the Tokio runtime.
    pub workers: usize,
    /// Sum of per-venue reconnect counters.
    pub reconnects: u64,
    /// Resident memory in megabytes, when the OS exposes it.
    pub mem_mb: u64,
    /// Seconds since process start.
    pub uptime_secs: u64,
}

/// Virtual balances held on one exchange.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExchangeBalances {
    /// Venue.
    pub exchange: Exchange,
    /// Free JPY cash.
    pub jpy: f64,
    /// Coin inventory keyed by base ticker (`BTC`, `ETH`, …).
    pub coins: Vec<CoinBalance>,
    /// Mark-to-market equity in JPY.
    pub equity_jpy: f64,
    /// `true` when JPY or coin inventory is too thin for the next trade.
    pub needs_rebalance: bool,
}

/// One coin inventory line.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CoinBalance {
    /// Base ticker.
    pub asset: String,
    /// Quantity held.
    pub qty: f64,
    /// Mark price used for equity.
    pub mark_jpy: f64,
}

/// Snapshot of the whole paper portfolio.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PortfolioSnapshot {
    /// Starting equity across all venues.
    pub start_equity_jpy: f64,
    /// Current mark-to-market equity.
    pub equity_jpy: f64,
    /// Realized paper P&L (sum of trade `pnl_jpy`).
    pub realized_pnl_jpy: f64,
    /// Number of simulated fills.
    pub fill_count: u64,
    /// Fills with positive realized P&L.
    pub win_count: u64,
    /// Per-venue balances.
    pub exchanges: Vec<ExchangeBalances>,
}

/// One row in the dashboard opportunity / trade log.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LogEntry {
    /// Event time (UTC).
    pub ts: DateTime<Utc>,
    /// Pair label.
    pub pair: String,
    /// Route label, e.g. `GMO Coin → bitbank`.
    pub route: String,
    /// Net spread percent.
    pub net_pct: f64,
    /// `PAPER FILL`, `WATCH`, or `BELOW FEES`.
    pub result: String,
    /// Optional realized P&L for fills.
    pub pnl_jpy: Option<f64>,
    /// JPY notional: filled `buy_jpy` for paper fills, or the evaluated clip for opportunities.
    #[serde(default)]
    pub size_jpy: Option<f64>,
    /// Base quantity filled or quoted, when known.
    #[serde(default)]
    pub qty: Option<f64>,
    /// `true` when the scanner chose a smaller clip than the configured ceiling.
    #[serde(default)]
    pub dynamically_sized: bool,
}

/// Top-of-book cell for the four-exchange strip.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TopOfBook {
    /// Venue.
    pub exchange: Exchange,
    /// Best bid, if known.
    pub bid: Option<f64>,
    /// Best ask, if known.
    pub ask: Option<f64>,
    /// Book age in milliseconds.
    pub age_ms: u64,
    /// `true` when the book is older than the staleness guard.
    pub stale: bool,
}

/// Full dashboard snapshot pushed over `/ws` and `/api/state`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DashboardState {
    /// Snapshot timestamp (UTC).
    pub ts: DateTime<Utc>,
    /// JST clock string for the header.
    pub clock_jst: String,
    /// Engine health block.
    pub health: EngineHealth,
    /// Active fee mode.
    pub fee_mode: FeeMode,
    /// Target trade size in JPY.
    pub trade_size_jpy: f64,
    /// Minimum net spread (percent) required to paper-trade.
    pub min_net_pct: f64,
    /// Best current route, if any books are live.
    pub best: Option<SpreadOpportunity>,
    /// All current routes, keyed later by the UI.
    pub opportunities: Vec<SpreadOpportunity>,
    /// Top of book for every pair × exchange.
    pub books: Vec<BookQuote>,
    /// Paper portfolio.
    pub portfolio: PortfolioSnapshot,
    /// Recent trades and watched opportunities.
    pub log: Vec<LogEntry>,
    /// Recent paper trades.
    pub trades: Vec<PaperTrade>,
    /// Live runtime settings currently driving the engine.
    pub settings: crate::settings::RuntimeSettings,
    /// Why paper trading is paused, if it is.
    pub pause_reason: Option<String>,
    /// Today's realized paper P&L in JPY (JST calendar day).
    pub daily_realized_pnl_jpy: f64,
    /// Live-trading status, venue balances, and recent live orders.
    pub live: crate::live::LiveDashboard,
}

/// Top-of-book quote tagged with its pair.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BookQuote {
    /// Market.
    pub pair: Pair,
    /// Venue quote.
    pub top: TopOfBook,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pair_all_has_ten_jpy_markets() {
        assert_eq!(Pair::ALL.len(), 10);
        assert_eq!(Pair::parse_label("ADAJPY"), Some(Pair::AdaJpy));
        assert_eq!(Pair::parse_label("link_jpy"), Some(Pair::LinkJpy));
        assert_eq!(Pair::parse_label("AVAX_JPY"), Some(Pair::AvaxJpy));
        assert_eq!(Pair::LtcJpy.binance_symbol(), "LTCJPY");
        assert_eq!(Pair::SuiJpy.gmo_symbol(), "SUI_JPY");
        assert_eq!(Pair::AdaJpy.snake_symbol(), "ada_jpy");
    }

    #[test]
    fn supports_pair_matches_live_venue_listings() {
        for pair in [
            Pair::BtcJpy,
            Pair::EthJpy,
            Pair::XrpJpy,
            Pair::SolJpy,
            Pair::DogeJpy,
        ] {
            for ex in Exchange::ALL {
                assert!(ex.supports_pair(pair), "{ex} should list {pair}");
            }
        }

        assert!(Exchange::BinanceJapan.supports_pair(Pair::AdaJpy));
        assert!(Exchange::GmoCoin.supports_pair(Pair::AdaJpy));
        assert!(Exchange::Bitbank.supports_pair(Pair::AdaJpy));
        assert!(!Exchange::Coincheck.supports_pair(Pair::AdaJpy));

        assert!(Exchange::BinanceJapan.supports_pair(Pair::LinkJpy));
        assert!(Exchange::GmoCoin.supports_pair(Pair::LinkJpy));
        assert!(Exchange::Bitbank.supports_pair(Pair::LinkJpy));
        assert!(!Exchange::Coincheck.supports_pair(Pair::LinkJpy));

        assert!(!Exchange::BinanceJapan.supports_pair(Pair::AvaxJpy));
        assert!(!Exchange::GmoCoin.supports_pair(Pair::AvaxJpy));
        assert!(Exchange::Bitbank.supports_pair(Pair::AvaxJpy));
        assert!(Exchange::Coincheck.supports_pair(Pair::AvaxJpy));

        assert!(Exchange::BinanceJapan.supports_pair(Pair::LtcJpy));
        assert!(Exchange::GmoCoin.supports_pair(Pair::LtcJpy));
        assert!(Exchange::Bitbank.supports_pair(Pair::LtcJpy));
        assert!(!Exchange::Coincheck.supports_pair(Pair::LtcJpy));

        for ex in Exchange::ALL {
            assert!(ex.supports_pair(Pair::SuiJpy), "{ex} should list SUI/JPY");
        }

        assert_eq!(
            Pair::AvaxJpy.supported_exchanges(),
            vec![Exchange::Bitbank, Exchange::Coincheck]
        );
        assert!(!Exchange::Coincheck
            .supported_pairs()
            .any(|p| p == Pair::AdaJpy));
        assert_eq!(Exchange::Bitbank.supported_pairs().count(), 10);
    }

    #[test]
    fn log_entry_deserializes_without_size_fields() {
        let raw = r#"{
            "ts": "2026-01-02T03:04:05Z",
            "pair": "ETH/JPY",
            "route": "Coincheck → GMO Coin",
            "net_pct": 0.12,
            "result": "WATCH",
            "pnl_jpy": null
        }"#;
        let entry: LogEntry = serde_json::from_str(raw).expect("legacy log row");
        assert_eq!(entry.pair, "ETH/JPY");
        assert_eq!(entry.result, "WATCH");
        assert!(entry.size_jpy.is_none());
        assert!(entry.qty.is_none());
        assert!(!entry.dynamically_sized);
    }
}
