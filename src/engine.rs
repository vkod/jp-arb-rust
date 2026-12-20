//! Tokio orchestration: feeds → scanner → paper trader → optional live executor → SQLite → broadcast.
//!
//! Concurrency sketch:
//!
//! * One task per exchange feed writes books into [`BookSink`] (`RwLock` map).
//! * A scanner task wakes on book ticks (or a 150 ms timer), quotes every
//!   route, and maybe paper-trades.
//! * A publisher task snapshots dashboard state every 300 ms onto a
//!   `broadcast` channel that `/ws` clients listen to.
//! * Axum handlers read the latest snapshot; they never touch a socket.
//!
//! `watch` is "latest value" (book generation). `broadcast` is "every
//! dashboard frame". Mixing them keeps slow browsers from stalling feeds.

use crate::arb::{best_opportunity, classify_net, scan_opportunities, SpreadClass};
use crate::config::Config;
use crate::credentials::CredentialStore;
use crate::exchanges::binance::BinanceFeed;
use crate::exchanges::bitbank::BitbankFeed;
use crate::exchanges::coincheck::CoincheckFeed;
use crate::exchanges::demo::DemoFeed;
use crate::exchanges::gmo::GmoFeed;
use crate::exchanges::{run_with_reconnect, BookSink, ExchangeFeed};
use crate::execution::ExecutionVenue;
use crate::live::{LiveController, LiveExecution};
use crate::paper::{fallback_marks, marks_from_books, PaperEngine};
use crate::settings::{RuntimeSettings, SettingsPatch};
use crate::storage::Store;
use crate::types::{
    BookQuote, DashboardState, EngineHealth, Exchange, FeeMode, LogEntry, Pair, PaperTrade,
    SpreadOpportunity, TopOfBook,
};
use anyhow::Result;
use chrono::{FixedOffset, Utc};
use parking_lot::RwLock;
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::{broadcast, Mutex};
use tracing::{info, warn};

/// Shared process state used by the engine and the web layer.
#[derive(Clone)]
pub struct AppState {
    inner: Arc<AppStateInner>,
}

struct AppStateInner {
    config: RwLock<Config>,
    sink: BookSink,
    paper: Mutex<PaperEngine>,
    store: Store,
    fee_mode: RwLock<FeeMode>,
    opportunities: RwLock<Vec<SpreadOpportunity>>,
    trades: RwLock<Vec<PaperTrade>>,
    log: RwLock<VecDeque<LogEntry>>,
    latest: RwLock<Option<DashboardState>>,
    tx: broadcast::Sender<DashboardState>,
    started: Instant,
    started_utc: chrono::DateTime<Utc>,
    scan_latencies_ms: RwLock<VecDeque<u64>>,
    ticks_window: RwLock<VecDeque<(Instant, u64)>>,
    spawned_tasks: AtomicUsize,
    last_persist: RwLock<HashMap<String, Instant>>,
    last_snapshot: RwLock<Instant>,
    scans: AtomicU64,
    settings: RwLock<RuntimeSettings>,
    live: LiveController,
}

impl AppState {
    /// Construct state, open SQLite, and seed paper inventory with fallback marks.
    /// Live trading always boots **DISARMED**.
    pub fn new(config: Config) -> Result<Self> {
        let store = Store::open(&config.db_path)?;
        let live = LiveController::from_env(config.live, store.clone());
        Self::from_parts(config, store, live)
    }

    /// Test constructor with injected credentials / venues. Still boots disarmed.
    pub fn with_live(
        config: Config,
        credentials: CredentialStore,
        venues: HashMap<Exchange, Arc<dyn ExecutionVenue>>,
    ) -> Result<Self> {
        let store = Store::open(&config.db_path)?;
        let live = LiveController::new(config.live, credentials, venues, store.clone());
        Self::from_parts(config, store, live)
    }

    fn from_parts(config: Config, store: Store, live: LiveController) -> Result<Self> {
        let mut paper = PaperEngine::new(&config);
        paper.seed_inventory(&fallback_marks());
        let (tx, _) = broadcast::channel(32);
        let mut settings = store.load_settings()?.unwrap_or_else(|| {
            RuntimeSettings::from_cli(
                config.trade_size_jpy,
                config.min_net_bps,
                config.cooldown_ms,
                config.fee_mode(),
            )
        });
        if settings.validate().is_err() {
            settings = RuntimeSettings::from_cli(
                config.trade_size_jpy,
                config.min_net_bps,
                config.cooldown_ms,
                config.fee_mode(),
            );
        }
        let fee_mode = settings.fee_mode();
        let mut config = config;
        config.trade_size_jpy = settings.trade_size_jpy;
        config.min_net_bps = settings.min_net_bps;
        config.cooldown_ms = settings.cooldown_ms;
        config.fee_mode = settings.fee_mode.clone();
        Ok(Self {
            inner: Arc::new(AppStateInner {
                config: RwLock::new(config),
                sink: BookSink::new(),
                paper: Mutex::new(paper),
                store,
                fee_mode: RwLock::new(fee_mode),
                opportunities: RwLock::new(Vec::new()),
                trades: RwLock::new(Vec::new()),
                log: RwLock::new(VecDeque::new()),
                latest: RwLock::new(None),
                tx,
                started: Instant::now(),
                started_utc: Utc::now(),
                scan_latencies_ms: RwLock::new(VecDeque::new()),
                ticks_window: RwLock::new(VecDeque::new()),
                spawned_tasks: AtomicUsize::new(0),
                last_persist: RwLock::new(HashMap::new()),
                last_snapshot: RwLock::new(Instant::now() - Duration::from_secs(60)),
                scans: AtomicU64::new(0),
                settings: RwLock::new(settings),
                live,
            }),
        })
    }

    /// CLI / runtime config.
    pub fn config(&self) -> Config {
        self.inner.config.read().clone()
    }

    /// Book sink (feeds write here).
    pub fn sink(&self) -> BookSink {
        self.inner.sink.clone()
    }

    /// Subscribe to dashboard frames.
    pub fn subscribe_dashboard(&self) -> broadcast::Receiver<DashboardState> {
        self.inner.tx.subscribe()
    }

    /// Latest dashboard snapshot, building one if the publisher has not run yet.
    pub async fn dashboard_state(&self) -> DashboardState {
        if let Some(state) = self.inner.latest.read().clone() {
            return state;
        }
        self.build_dashboard().await
    }

    /// Current opportunities.
    pub fn opportunities(&self) -> Vec<SpreadOpportunity> {
        self.inner.opportunities.read().clone()
    }

    /// Current paper trades (newest last).
    pub fn trades(&self) -> Vec<PaperTrade> {
        self.inner.trades.read().clone()
    }

    /// Health payload.
    pub async fn health(&self) -> EngineHealth {
        self.dashboard_state().await.health
    }

    /// Toggle fee mode from the dashboard.
    pub fn set_fee_mode(&self, mode: FeeMode) {
        *self.inner.fee_mode.write() = mode;
        self.inner.settings.write().fee_mode = mode.as_str().into();
        let _ = self.inner.store.save_settings(&self.settings());
    }

    /// Current runtime settings.
    pub fn settings(&self) -> RuntimeSettings {
        self.inner.settings.read().clone()
    }

    /// Apply a settings patch, persist, and sync CLI-facing config.
    pub fn update_settings(&self, patch: &SettingsPatch) -> Result<RuntimeSettings> {
        let next = self.settings().apply_patch(patch)?;
        *self.inner.settings.write() = next.clone();
        {
            let mut cfg = self.inner.config.write();
            cfg.trade_size_jpy = next.trade_size_jpy;
            cfg.min_net_bps = next.min_net_bps;
            cfg.cooldown_ms = next.cooldown_ms;
            cfg.fee_mode = next.fee_mode.clone();
        }
        *self.inner.fee_mode.write() = next.fee_mode();
        self.inner.store.save_settings(&next)?;
        self.inner.live.check_daily_loss(&next);
        Ok(next)
    }

    /// Live controller.
    pub fn live(&self) -> &LiveController {
        &self.inner.live
    }

    /// Recent live executions.
    pub fn live_orders(&self) -> Vec<LiveExecution> {
        self.inner.live.recent_orders()
    }

    /// Active fee mode.
    pub fn fee_mode(&self) -> FeeMode {
        *self.inner.fee_mode.read()
    }

    /// Reset paper balances and in-memory trade log.
    pub async fn reset_paper(&self) {
        let config = self.config();
        let books = self.inner.sink.snapshot_books();
        let marks = marks_from_books(&books);
        let mut paper = self.inner.paper.lock().await;
        paper.reset(&config, &marks);
        self.inner.trades.write().clear();
        self.inner.log.write().clear();
    }

    /// Record that a Tokio task was spawned (health strip).
    pub fn note_task(&self) {
        self.inner.spawned_tasks.fetch_add(1, Ordering::Relaxed);
    }

    async fn build_dashboard(&self) -> DashboardState {
        let now = Utc::now();
        self.inner.sink.refresh_latency(now);
        let config = self.config();
        let books = self.inner.sink.snapshot_books();
        let opps = self.inner.opportunities.read().clone();
        let best = best_opportunity(&opps);
        let paper = self.inner.paper.lock().await;
        let portfolio = paper.snapshot(config.trade_size_jpy);
        drop(paper);

        let mut quotes = Vec::new();
        for pair in Pair::ALL {
            for ex in Exchange::ALL {
                let (bid, ask, age_ms, stale) = if let Some(book) = books.get(&(ex, pair)) {
                    let age = now
                        .signed_duration_since(book.updated_at)
                        .num_milliseconds()
                        .max(0) as u64;
                    (
                        book.best_bid(),
                        book.best_ask(),
                        age,
                        age > config.stale_secs * 1000,
                    )
                } else {
                    (None, None, 0, true)
                };
                quotes.push(BookQuote {
                    pair,
                    top: TopOfBook {
                        exchange: ex,
                        bid,
                        ask,
                        age_ms,
                        stale,
                    },
                });
            }
        }

        let health = self.build_health();
        let jst = FixedOffset::east_opt(9 * 3600).unwrap();
        let clock = now.with_timezone(&jst);
        DashboardState {
            ts: now,
            clock_jst: clock.format("%a %b %d, %Y · %H:%M:%S JST").to_string(),
            health,
            fee_mode: self.fee_mode(),
            trade_size_jpy: config.trade_size_jpy,
            min_net_pct: config.min_net_pct(),
            best,
            opportunities: opps,
            books: quotes,
            portfolio,
            log: self.inner.log.read().iter().cloned().collect(),
            trades: self.inner.trades.read().clone(),
            settings: self.settings(),
            live: self.inner.live.dashboard(),
        }
    }

    fn build_health(&self) -> EngineHealth {
        let config = self.config();
        let feeds = self.inner.sink.health_rows();
        let connected = feeds.iter().filter(|f| f.connected).count();
        let reconnects = feeds.iter().map(|f| f.reconnects).sum();
        let (median, p99) = latency_stats(&self.inner.scan_latencies_ms.read());
        let live = self.inner.live.dashboard();
        EngineHealth {
            mode: if live.live_armed {
                if config.demo {
                    "LIVE ARMED · DEMO FEEDS".into()
                } else {
                    "LIVE ARMED · LIVE FEEDS".into()
                }
            } else if config.demo {
                "PAPER MODE · DEMO FEEDS".into()
            } else {
                "PAPER MODE · LIVE FEEDS".into()
            },
            demo: config.demo,
            feeds,
            connected_feeds: connected,
            total_feeds: Exchange::ALL.len(),
            ticks_per_sec: self.ticks_per_sec(),
            decision_latency_ms: median,
            decision_latency_p99_ms: p99,
            tokio_tasks: self.inner.spawned_tasks.load(Ordering::Relaxed).max(1),
            workers: std::thread::available_parallelism()
                .map(|n| n.get())
                .unwrap_or(1),
            reconnects,
            mem_mb: resident_mem_mb(),
            uptime_secs: self.inner.started.elapsed().as_secs(),
        }
    }

    fn ticks_per_sec(&self) -> f64 {
        let window = self.inner.ticks_window.read();
        if window.len() < 2 {
            return 0.0;
        }
        let (t0, c0) = window.front().copied().unwrap();
        let (t1, c1) = window.back().copied().unwrap();
        let dt = t1.duration_since(t0).as_secs_f64();
        if dt <= 0.0 {
            0.0
        } else {
            (c1.saturating_sub(c0)) as f64 / dt
        }
    }
}

/// Running engine: owns feed tasks, scanner, publisher.
pub struct Engine {
    state: AppState,
}

impl Engine {
    /// Bind engine to already-constructed state.
    pub fn new(state: AppState) -> Self {
        Self { state }
    }

    /// Spawn feeds, scanner, persister, and dashboard publisher.
    pub fn spawn(&self) {
        let state = self.state.clone();
        if state.config().demo {
            let sink = state.sink();
            state.note_task();
            tokio::spawn(async move {
                DemoFeed::new(0).run(sink).await;
            });
        } else {
            spawn_feed(state.clone(), Arc::new(BinanceFeed));
            spawn_feed(state.clone(), Arc::new(GmoFeed));
            spawn_feed(state.clone(), Arc::new(BitbankFeed));
            spawn_feed(state.clone(), Arc::new(CoincheckFeed));
        }

        let scan_state = state.clone();
        state.note_task();
        tokio::spawn(async move { scanner_loop(scan_state).await });

        let pub_state = state.clone();
        state.note_task();
        tokio::spawn(async move { publisher_loop(pub_state).await });

        if state.live().configured_count() > 0 {
            let bal_state = state.clone();
            state.note_task();
            tokio::spawn(async move { balance_poll_loop(bal_state).await });
        }
    }
}

async fn balance_poll_loop(state: AppState) {
    // Immediate first sync, then every 12 seconds.
    state.live().sync_balances().await;
    let mut interval = tokio::time::interval(Duration::from_secs(12));
    loop {
        interval.tick().await;
        state.live().sync_balances().await;
    }
}

fn spawn_feed(state: AppState, feed: Arc<dyn ExchangeFeed>) {
    let sink = state.sink();
    state.note_task();
    tokio::spawn(async move {
        run_with_reconnect(feed, sink).await;
    });
}

async fn scanner_loop(state: AppState) {
    let mut rx = state.sink().subscribe();
    let mut interval = tokio::time::interval(Duration::from_millis(150));
    loop {
        tokio::select! {
            _ = interval.tick() => {}
            changed = rx.changed() => {
                if changed.is_err() {
                    break;
                }
            }
        }
        if let Err(err) = scan_once(&state).await {
            warn!(error = %err, "scan failed");
        }
    }
}

async fn scan_once(state: &AppState) -> Result<()> {
    let started = Instant::now();
    let now = Utc::now();
    let config = state.config();
    let books = state.sink().snapshot_books();
    if books.is_empty() {
        return Ok(());
    }

    {
        let mut paper = state.inner.paper.lock().await;
        paper.set_marks(marks_from_books(&books));
        paper.seed_inventory(&marks_from_books(&books));
    }

    let fee_mode = state.fee_mode();
    let settings = state.settings();
    let opps = scan_opportunities(&books, &config, fee_mode, now);
    *state.inner.opportunities.write() = opps.clone();

    if let Some(best) = best_live_route(&opps, &settings) {
        match state.live().try_execute(&best, &settings).await {
            Ok(Some(exec)) => {
                info!(
                    pair = %exec.pair,
                    outcome = exec.outcome.as_str(),
                    "live execution"
                );
                push_log(
                    state,
                    LogEntry {
                        ts: exec.ts,
                        pair: exec.pair.as_str().into(),
                        route: format!(
                            "{} → {}",
                            exec.buy_exchange.short_name(),
                            exec.sell_exchange.short_name()
                        ),
                        net_pct: best.net_pct,
                        result: format!("LIVE {}", exec.outcome.as_str()),
                        pnl_jpy: Some(exec.realized_pnl_jpy),
                    },
                );
            }
            Ok(None) => {}
            Err(err) => warn!(error = %err, "live execution failed"),
        }
    }

    // Paper-trade the best executable route that clears the hurdle.
    if let Some(best) = best_opportunity(&opps) {
        let mut paper = state.inner.paper.lock().await;
        if let Some(trade) = paper.try_execute(&best, &config, now) {
            info!(
                pair = %trade.pair,
                pnl = trade.pnl_jpy,
                "paper fill"
            );
            state.inner.store.insert_trade(&trade)?;
            state.inner.trades.write().push(trade.clone());
            push_log(
                state,
                LogEntry {
                    ts: trade.ts,
                    pair: trade.pair.as_str().into(),
                    route: format!(
                        "{} → {}",
                        trade.buy_exchange.short_name(),
                        trade.sell_exchange.short_name()
                    ),
                    net_pct: trade.net_pct,
                    result: "PAPER FILL".into(),
                    pnl_jpy: Some(trade.pnl_jpy),
                },
            );
        }
    }

    // Opportunity log + rate-limited persistence.
    if let Some(best) = best_opportunity(&opps) {
        maybe_log_opportunity(state, &best);
    }
    for opp in opps.iter().take(8) {
        maybe_persist_opportunity(state, opp)?;
    }
    maybe_persist_snapshots(state, &opps)?;

    let elapsed_ms = started.elapsed().as_millis() as u64;
    // Decision latency ≈ book age of the buy venue + scan time, using scan time
    // as the engine component and book freshness as the feed component.
    let feed_ms = best_opportunity(&opps)
        .and_then(|b| {
            books.get(&(b.buy_exchange, b.pair)).map(|book| {
                now.signed_duration_since(book.updated_at)
                    .num_milliseconds()
                    .max(0) as u64
            })
        })
        .unwrap_or(0);
    {
        let mut lat = state.inner.scan_latencies_ms.write();
        lat.push_back(feed_ms.saturating_add(elapsed_ms));
        while lat.len() > 256 {
            lat.pop_front();
        }
    }
    {
        let mut tw = state.inner.ticks_window.write();
        tw.push_back((Instant::now(), state.sink().total_ticks()));
        while tw.len() > 40 {
            tw.pop_front();
        }
    }
    state.inner.scans.fetch_add(1, Ordering::Relaxed);
    Ok(())
}

fn best_live_route(
    opps: &[SpreadOpportunity],
    settings: &RuntimeSettings,
) -> Option<SpreadOpportunity> {
    opps.iter()
        .filter(|o| o.depth_ok && o.net_pct + 1e-12 >= settings.min_net_pct())
        .max_by(|a, b| {
            a.net_pct
                .partial_cmp(&b.net_pct)
                .unwrap_or(std::cmp::Ordering::Equal)
        })
        .cloned()
}

fn maybe_log_opportunity(state: &AppState, opp: &SpreadOpportunity) {
    let class = classify_net(opp.net_pct);
    let result = match class {
        SpreadClass::Profitable => "WATCH",
        SpreadClass::NearHurdle => "WATCH",
        SpreadClass::BelowFees => "BELOW FEES",
    };
    // Don't spam the log with every below-fee route; keep near-hurdle and better.
    if matches!(class, SpreadClass::BelowFees) && opp.net_pct < -0.08 {
        return;
    }
    let entry = LogEntry {
        ts: opp.ts,
        pair: opp.pair.as_str().into(),
        route: format!(
            "{} → {}",
            opp.buy_exchange.short_name(),
            opp.sell_exchange.short_name()
        ),
        net_pct: opp.net_pct,
        result: result.into(),
        pnl_jpy: None,
    };
    // Dedupe identical route within the last few log rows.
    let log = state.inner.log.write();
    if log
        .iter()
        .rev()
        .take(6)
        .any(|e| e.pair == entry.pair && e.route == entry.route && e.result == entry.result)
    {
        return;
    }
    drop(log);
    push_log(state, entry);
}

fn push_log(state: &AppState, entry: LogEntry) {
    let mut log = state.inner.log.write();
    log.push_front(entry);
    while log.len() > 40 {
        log.pop_back();
    }
}

fn maybe_persist_opportunity(state: &AppState, opp: &SpreadOpportunity) -> Result<()> {
    let key = opp.route_key();
    let mut last = state.inner.last_persist.write();
    if let Some(prev) = last.get(&key) {
        if prev.elapsed() < Duration::from_secs(2) {
            return Ok(());
        }
    }
    last.insert(key, Instant::now());
    drop(last);
    state.inner.store.insert_opportunity(opp)?;
    Ok(())
}

fn maybe_persist_snapshots(state: &AppState, opps: &[SpreadOpportunity]) -> Result<()> {
    {
        let last = state.inner.last_snapshot.read();
        if last.elapsed() < Duration::from_secs(5) {
            return Ok(());
        }
    }
    *state.inner.last_snapshot.write() = Instant::now();
    for opp in opps {
        state.inner.store.insert_snapshot(opp)?;
    }
    Ok(())
}

async fn publisher_loop(state: AppState) {
    let mut interval = tokio::time::interval(Duration::from_millis(300));
    loop {
        interval.tick().await;
        let snap = state.build_dashboard().await;
        *state.inner.latest.write() = Some(snap.clone());
        let _ = state.inner.tx.send(snap);
    }
}

fn latency_stats(samples: &VecDeque<u64>) -> (u64, u64) {
    if samples.is_empty() {
        return (0, 0);
    }
    let mut v: Vec<u64> = samples.iter().copied().collect();
    v.sort_unstable();
    let median = v[v.len() / 2];
    let idx = ((v.len() as f64 - 1.0) * 0.99).round() as usize;
    (median, v[idx.min(v.len() - 1)])
}

fn resident_mem_mb() -> u64 {
    let Ok(status) = std::fs::read_to_string("/proc/self/status") else {
        return 0;
    };
    for line in status.lines() {
        if let Some(rest) = line.strip_prefix("VmRSS:") {
            let kb: u64 = rest
                .split_whitespace()
                .next()
                .and_then(|s| s.parse().ok())
                .unwrap_or(0);
            return kb / 1024;
        }
    }
    0
}

impl Clone for Engine {
    fn clone(&self) -> Self {
        Self {
            state: self.state.clone(),
        }
    }
}

/// Process start timestamp (UTC), kept for diagnostics / future API fields.
#[allow(dead_code)]
pub fn started_at(state: &AppState) -> chrono::DateTime<Utc> {
    state.inner.started_utc
}
