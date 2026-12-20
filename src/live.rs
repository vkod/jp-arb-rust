//! Double-lock live execution, kill switch, and risk guardrails.
//!
//! Safety model:
//!
//! 1. The process only *loads* private adapters when `--live` is passed **or**
//!    keys are present (balances may still be polled).
//! 2. Even with `--live`, the engine boots **DISARMED**. Arming requires
//!    `POST /api/live/arm` with `{ "confirm": "ARM_LIVE" }` and at least two
//!    configured venues.
//! 3. `live_armed` is never persisted. Restart always returns to paper.
//! 4. A kill switch, unhedged leg, circuit breaker, or daily-loss breach
//!    immediately sets `live_armed = false`.

use crate::credentials::CredentialStore;
use crate::execution::{
    build_venues, ExecutionVenue, LiveOrderType, OrderAck, OrderRequest, OrderSide, VenueBalances,
};
use crate::orderbook::visible_qty;
use crate::settings::RuntimeSettings;
use crate::storage::Store;
use crate::types::{Exchange, OrderBook, Pair, SpreadOpportunity};
use anyhow::{anyhow, bail, Result};
use chrono::{DateTime, Utc};
use parking_lot::RwLock;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::Mutex;
use tracing::{info, warn};

/// Per-leg HTTP / mock timeout.
pub const LEG_TIMEOUT: Duration = Duration::from_secs(5);
/// How stale a balance snapshot may be before live routing refuses it.
pub const BALANCE_FRESH_SECS: i64 = 30;
/// Confirmation token required by `POST /api/live/arm`.
pub const ARM_CONFIRM_TOKEN: &str = "ARM_LIVE";

/// Outcome of one live round-trip attempt.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum LiveOutcome {
    /// Both legs filled.
    Filled,
    /// One leg filled and the other did not.
    UnhedgedLeg,
    /// Venue rejected the order(s) with no fill.
    Rejected,
    /// Transport / timeout / unexpected error.
    Error,
    /// Hard-leg-first IOC expired or filled zero; Leg 2 was never sent.
    SkippedNoFill,
}

impl LiveOutcome {
    /// SQLite / UI label.
    pub fn as_str(self) -> &'static str {
        match self {
            LiveOutcome::Filled => "FILLED",
            LiveOutcome::UnhedgedLeg => "UNHEDGED_LEG",
            LiveOutcome::Rejected => "REJECTED",
            LiveOutcome::Error => "ERROR",
            LiveOutcome::SkippedNoFill => "SKIPPED_NO_FILL",
        }
    }

    /// Parse a stored label.
    pub fn parse(s: &str) -> Self {
        match s {
            "FILLED" => LiveOutcome::Filled,
            "UNHEDGED_LEG" => LiveOutcome::UnhedgedLeg,
            "REJECTED" => LiveOutcome::Rejected,
            "SKIPPED_NO_FILL" => LiveOutcome::SkippedNoFill,
            _ => LiveOutcome::Error,
        }
    }
}

/// Books and venue latency used to score hard-leg-first execution.
#[derive(Debug, Clone, Default)]
pub struct LiveExecContext {
    /// Latest books keyed by venue × pair.
    pub books: HashMap<(Exchange, Pair), Arc<OrderBook>>,
    /// Recent feed latency per venue, in milliseconds.
    pub latency_ms: HashMap<Exchange, u64>,
}

/// One audited live round-trip.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LiveExecution {
    /// Row id.
    pub id: String,
    /// Attempt timestamp (UTC).
    pub ts: DateTime<Utc>,
    /// Market.
    pub pair: Pair,
    /// Buy venue.
    pub buy_exchange: Exchange,
    /// Sell venue.
    pub sell_exchange: Exchange,
    /// Requested base quantity.
    pub requested_qty: f64,
    /// Buy venue order id, if any.
    pub buy_order_id: Option<String>,
    /// Sell venue order id, if any.
    pub sell_order_id: Option<String>,
    /// Buy leg status.
    pub buy_status: String,
    /// Sell leg status.
    pub sell_status: String,
    /// Buy filled quantity.
    pub buy_filled_qty: f64,
    /// Sell filled quantity.
    pub sell_filled_qty: f64,
    /// Buy average price.
    pub buy_avg_price: f64,
    /// Sell average price.
    pub sell_avg_price: f64,
    /// Realized P&L when both legs filled; otherwise 0.
    pub realized_pnl_jpy: f64,
    /// Round-trip outcome.
    pub outcome: LiveOutcome,
    /// Error / reject detail.
    pub error_detail: Option<String>,
}

/// Per-venue credential + balance status for the dashboard. Never includes secrets.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VenueLiveStatus {
    /// Venue.
    pub exchange: Exchange,
    /// `true` when env keys are present.
    pub configured: bool,
    /// Last successful balance sync.
    pub last_sync: Option<DateTime<Utc>>,
    /// Last synced free balances.
    pub balances: Option<VenueBalances>,
    /// Last poll / order error (no secrets).
    pub last_error: Option<String>,
}

/// Live-trading block embedded in [`crate::types::DashboardState`].
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LiveDashboard {
    /// `--live` was passed at process start.
    pub live_flag: bool,
    /// Operator has armed live routing.
    pub live_armed: bool,
    /// `PAPER` or `LIVE`.
    pub mode: String,
    /// Kill-switch reason, if the last halt was a kill.
    pub kill_reason: Option<String>,
    /// Auto-halt reason (unhedged, circuit breaker, daily loss, kill).
    pub live_halt_reason: Option<String>,
    /// Loud unhedged-leg banner text.
    pub unhedged_alert: Option<String>,
    /// Consecutive exchange errors since last success / arm.
    pub consecutive_errors: u32,
    /// Live realized P&L since process start.
    pub live_realized_pnl_jpy: f64,
    /// Per-venue status rows.
    pub venues: Vec<VenueLiveStatus>,
    /// Recent live executions (newest first).
    pub recent_orders: Vec<LiveExecution>,
}

/// Working order tracked so the kill switch can cancel it.
#[derive(Debug, Clone)]
pub struct TrackedOrder {
    /// Venue.
    pub exchange: Exchange,
    /// Market.
    pub pair: Pair,
    /// Venue order id.
    pub order_id: String,
}

#[derive(Debug, Clone)]
struct VenueRuntime {
    configured: bool,
    last_sync: Option<DateTime<Utc>>,
    balances: Option<VenueBalances>,
    last_error: Option<String>,
}

/// Shared live-trading controller.
#[derive(Clone)]
pub struct LiveController {
    inner: Arc<LiveInner>,
}

struct LiveInner {
    live_flag: bool,
    live_armed: AtomicBool,
    venues: HashMap<Exchange, Arc<dyn ExecutionVenue>>,
    status: RwLock<HashMap<Exchange, VenueRuntime>>,
    halt_reason: RwLock<Option<String>>,
    kill_reason: RwLock<Option<String>>,
    unhedged_alert: RwLock<Option<String>>,
    consecutive_errors: AtomicU32,
    live_pnl: RwLock<f64>,
    recent: RwLock<Vec<LiveExecution>>,
    open_orders: RwLock<Vec<TrackedOrder>>,
    cooldowns: RwLock<HashMap<String, DateTime<Utc>>>,
    exec_lock: Mutex<()>,
    store: Store,
}

impl LiveController {
    /// Build from CLI flag, credentials, optional injected venues, and the store.
    pub fn new(
        live_flag: bool,
        credentials: CredentialStore,
        venues: HashMap<Exchange, Arc<dyn ExecutionVenue>>,
        store: Store,
    ) -> Self {
        let mut status = HashMap::new();
        for ex in Exchange::ALL {
            status.insert(
                ex,
                VenueRuntime {
                    configured: credentials.is_configured(ex) || venues.contains_key(&ex),
                    last_sync: None,
                    balances: None,
                    last_error: None,
                },
            );
        }
        let recent = store.recent_live_executions(40).unwrap_or_default();
        Self {
            inner: Arc::new(LiveInner {
                live_flag,
                live_armed: AtomicBool::new(false),
                venues,
                status: RwLock::new(status),
                halt_reason: RwLock::new(None),
                kill_reason: RwLock::new(None),
                unhedged_alert: RwLock::new(None),
                consecutive_errors: AtomicU32::new(0),
                live_pnl: RwLock::new(0.0),
                recent: RwLock::new(recent),
                open_orders: RwLock::new(Vec::new()),
                cooldowns: RwLock::new(HashMap::new()),
                exec_lock: Mutex::new(()),
                store,
            }),
        }
    }

    /// Production constructor: adapters are built from env credentials.
    pub fn from_env(live_flag: bool, store: Store) -> Self {
        let credentials = CredentialStore::from_env();
        let venues = if live_flag || credentials.configured_count() > 0 {
            build_venues(&credentials)
        } else {
            HashMap::new()
        };
        Self::new(live_flag, credentials, venues, store)
    }

    /// `--live` CLI flag.
    pub fn live_flag(&self) -> bool {
        self.inner.live_flag
    }

    /// Current arming bit.
    pub fn is_armed(&self) -> bool {
        self.inner.live_armed.load(Ordering::SeqCst)
    }

    /// How many venues can trade.
    pub fn configured_count(&self) -> usize {
        self.inner
            .status
            .read()
            .values()
            .filter(|v| v.configured)
            .count()
    }

    /// Arm live trading. Double-lock: `--live` plus confirm token plus ≥2 venues.
    pub fn arm(&self, confirm: &str) -> Result<()> {
        if !self.inner.live_flag {
            bail!("live arming rejected: start the process with --live");
        }
        if confirm != ARM_CONFIRM_TOKEN {
            bail!("live arming rejected: confirm token must be ARM_LIVE");
        }
        if self.configured_count() < 2 {
            bail!("live arming rejected: at least 2 exchanges must have API keys configured");
        }
        self.inner.live_armed.store(true, Ordering::SeqCst);
        *self.inner.halt_reason.write() = None;
        *self.inner.kill_reason.write() = None;
        *self.inner.unhedged_alert.write() = None;
        self.inner.consecutive_errors.store(0, Ordering::SeqCst);
        info!("live trading ARMED");
        Ok(())
    }

    /// Manual disarm (does not cancel orders).
    pub fn disarm(&self, reason: impl Into<String>) {
        self.inner.live_armed.store(false, Ordering::SeqCst);
        let reason = reason.into();
        *self.inner.halt_reason.write() = Some(reason.clone());
        info!(%reason, "live trading DISARMED");
    }

    /// Instant kill: disarm, record reason, cancel tracked open orders.
    pub async fn kill(&self, reason: impl Into<String>) -> Result<()> {
        let reason = reason.into();
        self.inner.live_armed.store(false, Ordering::SeqCst);
        *self.inner.kill_reason.write() = Some(reason.clone());
        *self.inner.halt_reason.write() = Some(reason.clone());
        warn!(%reason, "KILL SWITCH engaged");
        self.cancel_tracked_orders().await;
        Ok(())
    }

    /// Snapshot for the dashboard / API. Secrets are never included.
    pub fn dashboard(&self) -> LiveDashboard {
        let status = self.inner.status.read();
        let venues = Exchange::ALL
            .iter()
            .map(|ex| {
                let row = status.get(ex);
                VenueLiveStatus {
                    exchange: *ex,
                    configured: row.map(|r| r.configured).unwrap_or(false),
                    last_sync: row.and_then(|r| r.last_sync),
                    balances: row.and_then(|r| r.balances.clone()),
                    last_error: row.and_then(|r| r.last_error.clone()),
                }
            })
            .collect();
        let armed = self.is_armed();
        LiveDashboard {
            live_flag: self.inner.live_flag,
            live_armed: armed,
            mode: if armed { "LIVE".into() } else { "PAPER".into() },
            kill_reason: self.inner.kill_reason.read().clone(),
            live_halt_reason: self.inner.halt_reason.read().clone(),
            unhedged_alert: self.inner.unhedged_alert.read().clone(),
            consecutive_errors: self.inner.consecutive_errors.load(Ordering::SeqCst),
            live_realized_pnl_jpy: *self.inner.live_pnl.read(),
            venues,
            recent_orders: self.inner.recent.read().clone(),
        }
    }

    /// Recent live executions.
    pub fn recent_orders(&self) -> Vec<LiveExecution> {
        self.inner.recent.read().clone()
    }

    /// Poll every configured venue.
    pub async fn sync_balances(&self) {
        for ex in Exchange::ALL {
            let Some(venue) = self.inner.venues.get(&ex).cloned() else {
                continue;
            };
            match venue.fetch_balances().await {
                Ok(balances) => {
                    let mut status = self.inner.status.write();
                    if let Some(row) = status.get_mut(&ex) {
                        row.configured = true;
                        row.last_sync = Some(Utc::now());
                        row.balances = Some(balances);
                        row.last_error = None;
                    }
                }
                Err(err) => {
                    warn!(exchange = %ex, error = %err, "balance sync failed");
                    let mut status = self.inner.status.write();
                    if let Some(row) = status.get_mut(&ex) {
                        row.last_error = Some(sanitize_error(&err.to_string()));
                    }
                }
            }
        }
    }

    /// Attempt a live round-trip for `opp` when armed and eligible.
    pub async fn try_execute(
        &self,
        opp: &SpreadOpportunity,
        settings: &RuntimeSettings,
    ) -> Result<Option<LiveExecution>> {
        if !self.is_armed() {
            return Ok(None);
        }
        if !opp.depth_ok {
            return Ok(None);
        }
        if opp.clip_jpy() + 1e-6 < settings.min_clip_jpy() {
            return Ok(None);
        }
        let hurdle_pct =
            (settings.min_net_bps + opp.book_age_buffer_bps - opp.rebalance_bonus_bps) / 100.0;
        if opp.net_pct + 1e-12 < hurdle_pct {
            return Ok(None);
        }
        if opp.clip_jpy() - 1e-6 > settings.max_trade_jpy {
            return Ok(None);
        }

        let key = opp.route_key();
        {
            let cds = self.inner.cooldowns.read();
            if let Some(last) = cds.get(&key) {
                let elapsed = Utc::now().signed_duration_since(*last);
                if elapsed.num_milliseconds() < settings.cooldown_ms as i64 {
                    return Ok(None);
                }
            }
        }

        if !self.route_eligible(opp, settings).await {
            return Ok(None);
        }

        let _guard = self.inner.exec_lock.lock().await;
        if !self.is_armed() {
            return Ok(None);
        }

        let execution = self.execute_round_trip(opp, settings, None).await;
        self.inner.cooldowns.write().insert(key, Utc::now());
        self.record_execution(&execution, settings).await?;
        self.sync_balances().await;
        Ok(Some(execution))
    }

    async fn route_eligible(&self, opp: &SpreadOpportunity, settings: &RuntimeSettings) -> bool {
        let status = self.inner.status.read();
        let Some(buy) = status.get(&opp.buy_exchange) else {
            return false;
        };
        let Some(sell) = status.get(&opp.sell_exchange) else {
            return false;
        };
        if !buy.configured || !sell.configured {
            return false;
        }
        if !self.inner.venues.contains_key(&opp.buy_exchange)
            || !self.inner.venues.contains_key(&opp.sell_exchange)
        {
            return false;
        }
        let now = Utc::now();
        let fresh = |row: &VenueRuntime| {
            row.last_sync
                .map(|ts| now.signed_duration_since(ts).num_seconds() <= BALANCE_FRESH_SECS)
                .unwrap_or(false)
        };
        if !fresh(buy) || !fresh(sell) {
            return false;
        }
        let buy_jpy = buy.balances.as_ref().map(|b| b.jpy_free).unwrap_or(0.0);
        let sell_coin = sell
            .balances
            .as_ref()
            .map(|b| b.free_coin(opp.pair.base()))
            .unwrap_or(0.0);
        let need_jpy = opp.clip_jpy().min(settings.live_trade_size_jpy()) * 1.01;
        buy_jpy + 1e-6 >= need_jpy && sell_coin + 1e-12 >= opp.qty
    }

    /// Attempt a live round-trip with book / latency context for hard-leg scoring.
    pub async fn try_execute_with(
        &self,
        opp: &SpreadOpportunity,
        settings: &RuntimeSettings,
        ctx: Option<&LiveExecContext>,
    ) -> Result<Option<LiveExecution>> {
        if !self.is_armed() {
            return Ok(None);
        }
        if !opp.depth_ok {
            return Ok(None);
        }
        if opp.clip_jpy() + 1e-6 < settings.min_clip_jpy() {
            return Ok(None);
        }
        let hurdle_pct =
            (settings.min_net_bps + opp.book_age_buffer_bps - opp.rebalance_bonus_bps) / 100.0;
        if opp.net_pct + 1e-12 < hurdle_pct {
            return Ok(None);
        }
        if opp.clip_jpy() - 1e-6 > settings.max_trade_jpy {
            return Ok(None);
        }

        let key = opp.route_key();
        {
            let cds = self.inner.cooldowns.read();
            if let Some(last) = cds.get(&key) {
                let elapsed = Utc::now().signed_duration_since(*last);
                if elapsed.num_milliseconds() < settings.cooldown_ms as i64 {
                    return Ok(None);
                }
            }
        }

        if !self.route_eligible(opp, settings).await {
            return Ok(None);
        }

        let _guard = self.inner.exec_lock.lock().await;
        if !self.is_armed() {
            return Ok(None);
        }

        let execution = self.execute_round_trip(opp, settings, ctx).await;
        self.inner.cooldowns.write().insert(key, Utc::now());
        self.record_execution(&execution, settings).await?;
        self.sync_balances().await;
        Ok(Some(execution))
    }

    async fn execute_round_trip(
        &self,
        opp: &SpreadOpportunity,
        settings: &RuntimeSettings,
        ctx: Option<&LiveExecContext>,
    ) -> LiveExecution {
        let buy_venue = self.inner.venues.get(&opp.buy_exchange).cloned();
        let sell_venue = self.inner.venues.get(&opp.sell_exchange).cloned();
        let ts = Utc::now();
        let id = format!("lx-{}-{}", ts.timestamp_millis(), opp.pair.base());

        let (Some(buy_venue), Some(sell_venue)) = (buy_venue, sell_venue) else {
            return LiveExecution {
                id,
                ts,
                pair: opp.pair,
                buy_exchange: opp.buy_exchange,
                sell_exchange: opp.sell_exchange,
                requested_qty: opp.qty,
                buy_order_id: None,
                sell_order_id: None,
                buy_status: "ERROR".into(),
                sell_status: "ERROR".into(),
                buy_filled_qty: 0.0,
                sell_filled_qty: 0.0,
                buy_avg_price: 0.0,
                sell_avg_price: 0.0,
                realized_pnl_jpy: 0.0,
                outcome: LiveOutcome::Error,
                error_detail: Some("venue adapter missing".into()),
            };
        };

        let buy_req = OrderRequest {
            pair: opp.pair,
            side: OrderSide::Buy,
            qty: opp.qty,
            limit_price: Some(opp.buy_vwap),
            order_type: LiveOrderType::LimitIoc,
        };
        let sell_req = OrderRequest {
            pair: opp.pair,
            side: OrderSide::Sell,
            qty: opp.qty,
            limit_price: Some(opp.sell_vwap),
            order_type: LiveOrderType::LimitIoc,
        };

        let (buy_res, sell_res) = if settings.hard_leg_first {
            self.execute_hard_leg_first(
                opp,
                buy_venue.clone(),
                sell_venue.clone(),
                buy_req,
                sell_req,
                ctx,
            )
            .await
        } else {
            let buy_fut = place_with_timeout(buy_venue.clone(), buy_req);
            let sell_fut = place_with_timeout(sell_venue.clone(), sell_req);
            tokio::join!(buy_fut, sell_fut)
        };

        if let Ok(ack) = &buy_res {
            self.track_if_open(ack);
        }
        if let Ok(ack) = &sell_res {
            self.track_if_open(ack);
        }

        let buy_filled = buy_res.as_ref().map(|a| a.filled_qty).unwrap_or(0.0);
        let sell_filled = sell_res.as_ref().map(|a| a.filled_qty).unwrap_or(0.0);
        let buy_has = buy_filled > 1e-12;
        let sell_has = sell_filled > 1e-12;
        let matched_qty = buy_filled.min(sell_filled);
        let both_filled = if settings.hard_leg_first {
            buy_has
                && sell_has
                && (buy_filled - sell_filled).abs() <= matched_qty.max(1e-12) * 0.01 + 1e-12
        } else {
            buy_res.as_ref().map(|a| a.is_filled()).unwrap_or(false)
                && sell_res.as_ref().map(|a| a.is_filled()).unwrap_or(false)
        };

        let (outcome, error_detail) = if both_filled {
            (LiveOutcome::Filled, None)
        } else if settings.hard_leg_first && !buy_has && !sell_has {
            if buy_res.is_err() || sell_res.is_err() {
                (
                    LiveOutcome::Error,
                    Some(format!(
                        "hard-leg-first aborted with zero fill: buy={} sell={}",
                        err_text(&buy_res),
                        err_text(&sell_res)
                    )),
                )
            } else {
                (
                    LiveOutcome::SkippedNoFill,
                    Some("hard-leg-first IOC filled 0; second leg not sent".into()),
                )
            }
        } else if buy_has ^ sell_has || (buy_has && sell_has && !both_filled) {
            (
                LiveOutcome::UnhedgedLeg,
                Some(format!(
                    "unhedged: buy_filled={buy_filled} sell_filled={sell_filled} buy_err={} sell_err={}",
                    err_text(&buy_res),
                    err_text(&sell_res)
                )),
            )
        } else if buy_res.is_err() || sell_res.is_err() {
            (
                LiveOutcome::Error,
                Some(format!(
                    "buy={} sell={}",
                    err_text(&buy_res),
                    err_text(&sell_res)
                )),
            )
        } else {
            (
                LiveOutcome::Rejected,
                Some(format!(
                    "buy_status={} sell_status={}",
                    buy_res.as_ref().map(|a| a.status.as_str()).unwrap_or("ERR"),
                    sell_res
                        .as_ref()
                        .map(|a| a.status.as_str())
                        .unwrap_or("ERR")
                )),
            )
        };

        let buy_avg = buy_res.as_ref().map(|a| a.avg_price).unwrap_or(0.0);
        let sell_avg = sell_res.as_ref().map(|a| a.avg_price).unwrap_or(0.0);
        let pnl = if outcome == LiveOutcome::Filled {
            matched_qty * sell_avg - matched_qty * buy_avg
        } else {
            0.0
        };

        LiveExecution {
            id,
            ts,
            pair: opp.pair,
            buy_exchange: opp.buy_exchange,
            sell_exchange: opp.sell_exchange,
            requested_qty: opp.qty,
            buy_order_id: buy_res.as_ref().ok().map(|a| a.order_id.clone()),
            sell_order_id: sell_res.as_ref().ok().map(|a| a.order_id.clone()),
            buy_status: buy_res
                .as_ref()
                .map(|a| a.status.clone())
                .unwrap_or_else(|_| "ERROR".into()),
            sell_status: sell_res
                .as_ref()
                .map(|a| a.status.clone())
                .unwrap_or_else(|_| "ERROR".into()),
            buy_filled_qty: buy_filled,
            sell_filled_qty: sell_filled,
            buy_avg_price: buy_avg,
            sell_avg_price: sell_avg,
            realized_pnl_jpy: pnl,
            outcome,
            error_detail: error_detail.map(|s| sanitize_error(&s)),
        }
    }

    async fn record_execution(
        &self,
        execution: &LiveExecution,
        settings: &RuntimeSettings,
    ) -> Result<()> {
        self.inner.store.insert_live_execution(execution)?;
        {
            let mut recent = self.inner.recent.write();
            recent.insert(0, execution.clone());
            recent.truncate(40);
        }

        match execution.outcome {
            LiveOutcome::Filled => {
                self.inner.consecutive_errors.store(0, Ordering::SeqCst);
                let mut pnl = self.inner.live_pnl.write();
                *pnl += execution.realized_pnl_jpy;
                let current = *pnl;
                drop(pnl);
                if let Some(cap) = settings.daily_max_loss_jpy {
                    if current <= -cap {
                        self.disarm(format!(
                            "daily max loss breached: live realized P&L ¥{current:.0} ≤ −¥{cap:.0}"
                        ));
                    }
                }
            }
            LiveOutcome::UnhedgedLeg => {
                let alert = format!(
                    "UNHEDGED LEG on {} {} → {}: buy filled {:.8} / sell filled {:.8}. Live trading auto-disarmed.",
                    execution.pair,
                    execution.buy_exchange.short_name(),
                    execution.sell_exchange.short_name(),
                    execution.buy_filled_qty,
                    execution.sell_filled_qty
                );
                *self.inner.unhedged_alert.write() = Some(alert.clone());
                self.disarm(alert);
            }
            LiveOutcome::SkippedNoFill => {
                // Zero fill on the first IOC is a clean skip: no unhedged risk
                // and no auto-disarm.
            }
            LiveOutcome::Rejected | LiveOutcome::Error => {
                let n = self.inner.consecutive_errors.fetch_add(1, Ordering::SeqCst) + 1;
                if n >= settings.max_consecutive_errors {
                    self.disarm(format!(
                        "circuit breaker: {n} consecutive exchange errors (limit {})",
                        settings.max_consecutive_errors
                    ));
                }
            }
        }
        Ok(())
    }

    fn track_if_open(&self, ack: &OrderAck) {
        if ack.is_filled() || ack.order_id.is_empty() || ack.status == "SKIPPED" {
            return;
        }
        self.inner.open_orders.write().push(TrackedOrder {
            exchange: ack.exchange,
            pair: ack.pair,
            order_id: ack.order_id.clone(),
        });
    }

    /// Remember a working order (tests / post-place tracking).
    pub fn track_order(&self, order: TrackedOrder) {
        self.inner.open_orders.write().push(order);
    }

    async fn cancel_tracked_orders(&self) {
        let orders = {
            let mut open = self.inner.open_orders.write();
            std::mem::take(&mut *open)
        };
        for order in orders {
            if let Some(venue) = self.inner.venues.get(&order.exchange) {
                if let Err(err) = venue.cancel_order(order.pair, &order.order_id).await {
                    warn!(
                        exchange = %order.exchange,
                        order_id = %order.order_id,
                        error = %err,
                        "kill-switch cancel failed"
                    );
                }
            }
        }
    }

    /// Force a balance snapshot (tests).
    pub fn inject_balances(&self, balances: VenueBalances) {
        let mut status = self.inner.status.write();
        if let Some(row) = status.get_mut(&balances.exchange) {
            row.configured = true;
            row.last_sync = Some(Utc::now());
            row.balances = Some(balances);
            row.last_error = None;
        }
    }

    /// Apply daily-loss check against current live P&L (tests / settings updates).
    pub fn check_daily_loss(&self, settings: &RuntimeSettings) {
        let pnl = *self.inner.live_pnl.read();
        if let Some(cap) = settings.daily_max_loss_jpy {
            if self.is_armed() && pnl <= -cap {
                self.disarm(format!(
                    "daily max loss breached: live realized P&L ¥{pnl:.0}"
                ));
            }
        }
    }

    /// Override live P&L (tests).
    pub fn set_live_pnl(&self, pnl: f64) {
        *self.inner.live_pnl.write() = pnl;
    }

    /// Snapshot of last synced venue balances for inventory skew.
    pub fn inventory_balances(&self) -> HashMap<Exchange, VenueBalances> {
        self.inner
            .status
            .read()
            .iter()
            .filter_map(|(ex, row)| row.balances.clone().map(|b| (*ex, b)))
            .collect()
    }

    async fn execute_hard_leg_first(
        &self,
        opp: &SpreadOpportunity,
        buy_venue: Arc<dyn ExecutionVenue>,
        sell_venue: Arc<dyn ExecutionVenue>,
        buy_req: OrderRequest,
        sell_req: OrderRequest,
        ctx: Option<&LiveExecContext>,
    ) -> (Result<OrderAck>, Result<OrderAck>) {
        let buy_first = harder_leg_is_buy(opp, ctx);
        if buy_first {
            let buy_res = place_with_timeout(buy_venue, buy_req).await;
            let filled = buy_res.as_ref().map(|a| a.filled_qty).unwrap_or(0.0);
            if filled <= 1e-12 {
                return (
                    buy_res,
                    Ok(skipped_ack(opp.sell_exchange, opp, OrderSide::Sell)),
                );
            }
            let mut hedge = sell_req;
            hedge.qty = filled;
            let sell_res = place_with_timeout(sell_venue, hedge).await;
            (buy_res, sell_res)
        } else {
            let sell_res = place_with_timeout(sell_venue, sell_req).await;
            let filled = sell_res.as_ref().map(|a| a.filled_qty).unwrap_or(0.0);
            if filled <= 1e-12 {
                return (
                    Ok(skipped_ack(opp.buy_exchange, opp, OrderSide::Buy)),
                    sell_res,
                );
            }
            let mut hedge = buy_req;
            hedge.qty = filled;
            let buy_res = place_with_timeout(buy_venue, hedge).await;
            (buy_res, sell_res)
        }
    }
}

fn harder_leg_is_buy(opp: &SpreadOpportunity, ctx: Option<&LiveExecContext>) -> bool {
    let (buy_score, sell_score) = match ctx {
        Some(ctx) => (
            leg_hardness(
                ctx.books
                    .get(&(opp.buy_exchange, opp.pair))
                    .map(|b| b.as_ref()),
                true,
                opp.qty,
                ctx.latency_ms.get(&opp.buy_exchange).copied().unwrap_or(0),
            ),
            leg_hardness(
                ctx.books
                    .get(&(opp.sell_exchange, opp.pair))
                    .map(|b| b.as_ref()),
                false,
                opp.qty,
                ctx.latency_ms.get(&opp.sell_exchange).copied().unwrap_or(0),
            ),
        ),
        None => (1.0, 1.0),
    };
    buy_score + 1e-12 >= sell_score
}

fn leg_hardness(book: Option<&OrderBook>, buy: bool, qty: f64, latency_ms: u64) -> f64 {
    let visible = book
        .map(|b| {
            if buy {
                visible_qty(&b.asks, qty)
            } else {
                visible_qty(&b.bids, qty)
            }
        })
        .unwrap_or(qty);
    let ratio = if qty > 0.0 {
        (visible / qty).max(0.01)
    } else {
        1.0
    };
    (1.0 / ratio) + (latency_ms as f64 / 50.0)
}

fn skipped_ack(exchange: Exchange, opp: &SpreadOpportunity, side: OrderSide) -> OrderAck {
    OrderAck {
        exchange,
        order_id: String::new(),
        pair: opp.pair,
        side,
        status: "SKIPPED".into(),
        requested_qty: opp.qty,
        filled_qty: 0.0,
        avg_price: 0.0,
    }
}

async fn place_with_timeout(venue: Arc<dyn ExecutionVenue>, req: OrderRequest) -> Result<OrderAck> {
    match tokio::time::timeout(LEG_TIMEOUT, venue.place_order(&req)).await {
        Ok(result) => result,
        Err(_) => Err(anyhow!(
            "{} order timed out after {}s",
            venue.exchange(),
            LEG_TIMEOUT.as_secs()
        )),
    }
}

fn err_text(result: &Result<OrderAck>) -> String {
    match result {
        Ok(ack) => ack.status.clone(),
        Err(err) => sanitize_error(&err.to_string()),
    }
}

fn sanitize_error(msg: &str) -> String {
    let lower = msg.to_ascii_lowercase();
    if lower.contains("secret") || lower.contains("api_key") || lower.contains("apikey") {
        "exchange error (details redacted)".into()
    } else {
        msg.chars().take(400).collect()
    }
}

/// JSON body for `POST /api/live/arm`.
#[derive(Debug, Deserialize)]
pub struct ArmBody {
    /// Must equal [`ARM_CONFIRM_TOKEN`].
    pub confirm: String,
}

/// Optional JSON body for kill / disarm.
#[derive(Debug, Default, Deserialize)]
pub struct KillBody {
    /// Operator-supplied reason.
    pub reason: Option<String>,
}
