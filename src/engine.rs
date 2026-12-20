//! Tokio orchestration: feeds → scanner → paper trader → SQLite → broadcast.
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

use crate::arb::{
    best_opportunity, classify_net, merge_opportunities, scan_opportunities_for, SpreadClass,
};
use crate::config::Config;
use crate::credentials::CredentialStore;
use crate::exchanges::binance::BinanceFeed;
use crate::exchanges::bitbank::BitbankFeed;
use crate::exchanges::coincheck::CoincheckFeed;
use crate::exchanges::demo::DemoFeed;
use crate::exchanges::gmo::GmoFeed;
use crate::exchanges::{run_with_reconnect, BookSink, ExchangeFeed};
use crate::execution::ExecutionVenue;
use crate::live::{LiveController, LiveExecContext, LiveExecution};
use crate::paper::{
    daily_max_loss_reason, fallback_marks, manual_pause_reason, marks_from_books, PaperEngine,
};
use crate::settings::{resolve_startup_settings, CliOverrides, RuntimeSettings, SettingsErrors};
use crate::storage::Store;
use crate::types::{
    BookQuote, DashboardState, EngineHealth, Exchange, FeeMode, InventoryView, LogEntry, Pair,
    PaperTrade, SpreadOpportunity, TopOfBook,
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
    settings: RwLock<RuntimeSettings>,
    pause_reason: RwLock<Option<String>>,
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
    live: LiveController,
}

impl AppState {
    /// Construct state, open SQLite, and seed paper inventory with fallback marks.
    pub fn new(config: Config) -> Result<Self> {
        Self::from_cli(config, CliOverrides::default())
    }

    /// Construct state, applying SQLite persistence and explicit CLI overrides.
    /// Live trading always boots **DISARMED**.
    pub fn from_cli(config: Config, overrides: CliOverrides) -> Result<Self> {
        let store = Store::open(&config.db_path)?;
        let live = LiveController::from_env(config.live, store.clone());
        Self::from_parts(config, overrides, store, live)
    }

    /// Test constructor with injected credentials / venues. Still boots disarmed.
    pub fn with_live(
        config: Config,
        credentials: CredentialStore,
        venues: HashMap<Exchange, Arc<dyn ExecutionVenue>>,
    ) -> Result<Self> {
        let store = Store::open(&config.db_path)?;
        let live = LiveController::new(config.live, credentials, venues, store.clone());
        Self::from_parts(config, CliOverrides::default(), store, live)
    }

    fn from_parts(
        config: Config,
        overrides: CliOverrides,
        store: Store,
        live: LiveController,
    ) -> Result<Self> {
        let persisted = store.load_runtime_settings()?;
        let persisted_settings = persisted.as_ref().and_then(|row| {
            if row.settings.validate().is_ok() {
                Some(row.settings.clone())
            } else {
                warn!("ignoring invalid persisted runtime settings");
                None
            }
        });
        let mut settings = resolve_startup_settings(&config, persisted_settings, &overrides);
        if settings.validate().is_err() {
            warn!("resolved runtime settings failed validation; falling back to defaults");
            settings = RuntimeSettings::from_config(&config);
            settings.apply_cli_overrides(&config, &overrides);
        }
        let mut pause_reason = persisted.and_then(|row| row.pause_reason);
        if !settings.paper_paused {
            pause_reason = None;
        } else if pause_reason.is_none() {
            pause_reason = Some(manual_pause_reason());
        }
        store.save_runtime_settings(&settings, pause_reason.as_deref())?;

        let mut paper = PaperEngine::new(&settings);
        paper.seed_inventory(&fallback_marks());
        let (tx, _) = broadcast::channel(32);
        Ok(Self {
            inner: Arc::new(AppStateInner {
                config: RwLock::new(config),
                sink: BookSink::new(),
                paper: Mutex::new(paper),
                store,
                settings: RwLock::new(settings),
                pause_reason: RwLock::new(pause_reason),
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

    /// Live runtime settings.
    pub fn settings(&self) -> RuntimeSettings {
        self.inner.settings.read().clone()
    }

    /// Why paper trading is paused, if it is.
    pub fn pause_reason(&self) -> Option<String> {
        self.inner.pause_reason.read().clone()
    }

    /// Toggle fee mode from the dashboard and persist it.
    pub fn set_fee_mode(&self, mode: FeeMode) -> Result<()> {
        let mut settings = self.settings();
        settings.fee_mode = mode;
        self.commit_settings(settings, self.pause_reason())?;
        Ok(())
    }

    /// Active fee mode.
    pub fn fee_mode(&self) -> FeeMode {
        self.inner.settings.read().fee_mode
    }

    /// Validate, persist, and hot-reload runtime settings.
    pub fn apply_settings(
        &self,
        settings: RuntimeSettings,
    ) -> Result<RuntimeSettings, ApplySettingsError> {
        settings.validate().map_err(ApplySettingsError::Invalid)?;
        let previous = self.settings();
        let mut reason = self.pause_reason();
        if settings.paper_paused && !previous.paper_paused {
            reason = Some(manual_pause_reason());
        } else if !settings.paper_paused {
            reason = None;
        } else if reason.is_none() {
            reason = Some(manual_pause_reason());
        }
        self.commit_settings(settings.clone(), reason)
            .map_err(|err| ApplySettingsError::Persist(err.to_string()))?;
        self.inner.live.check_daily_loss(&settings);
        Ok(settings)
    }

    /// Restore factory defaults, persist, and broadcast.
    pub fn reset_settings(&self) -> Result<RuntimeSettings> {
        let settings = RuntimeSettings::default();
        self.commit_settings(settings.clone(), None)?;
        Ok(settings)
    }

    /// Pause or resume paper trading from the kill switch.
    pub fn set_paper_paused(&self, paused: bool) -> Result<RuntimeSettings> {
        let mut settings = self.settings();
        settings.paper_paused = paused;
        let reason = if paused {
            Some(self.pause_reason().unwrap_or_else(manual_pause_reason))
        } else {
            None
        };
        self.commit_settings(settings.clone(), reason)?;
        Ok(settings)
    }

    fn commit_settings(
        &self,
        settings: RuntimeSettings,
        pause_reason: Option<String>,
    ) -> Result<()> {
        self.inner
            .store
            .save_runtime_settings(&settings, pause_reason.as_deref())?;
        *self.inner.settings.write() = settings;
        *self.inner.pause_reason.write() = pause_reason;
        Ok(())
    }

    /// Reset paper balances and in-memory trade log using live start-capital settings.
    pub async fn reset_paper(&self) {
        let settings = self.settings();
        let books = self.inner.sink.snapshot_books();
        let marks = marks_from_books(&books);
        let mut paper = self.inner.paper.lock().await;
        paper.reset(&settings, &marks);
        drop(paper);
        self.inner.trades.write().clear();
        self.inner.log.write().clear();
        if !settings.paper_paused {
            let _ = self.commit_settings(settings, None);
        }
    }

    /// Rebuild the dashboard snapshot and push it to `/ws` subscribers immediately.
    pub async fn publish_now(&self) {
        let snap = self.build_dashboard().await;
        *self.inner.latest.write() = Some(snap.clone());
        let _ = self.inner.tx.send(snap);
    }

    /// SQLite handle (tests / diagnostics).
    pub fn store(&self) -> Store {
        self.inner.store.clone()
    }

    /// Live controller.
    pub fn live(&self) -> &LiveController {
        &self.inner.live
    }

    /// Recent live executions.
    pub fn live_orders(&self) -> Vec<LiveExecution> {
        self.inner.live.recent_orders()
    }

    /// Record that a Tokio task was spawned (health strip).
    pub fn note_task(&self) {
        self.inner.spawned_tasks.fetch_add(1, Ordering::Relaxed);
    }

    async fn build_dashboard(&self) -> DashboardState {
        let now = Utc::now();
        self.inner.sink.refresh_latency(now);
        let settings = self.settings();
        let books = self.inner.sink.snapshot_books();
        let opps = self.inner.opportunities.read().clone();
        let best = best_opportunity(&opps);
        let mut paper = self.inner.paper.lock().await;
        let daily_realized_pnl_jpy = paper.daily_realized_pnl_jpy(now);
        let portfolio = paper.snapshot(settings.trade_size_jpy);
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
                        age > settings.stale_secs * 1000,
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
            fee_mode: settings.fee_mode,
            trade_size_jpy: settings.trade_size_jpy,
            min_net_pct: settings.min_net_pct(),
            best,
            opportunities: opps,
            books: quotes,
            portfolio,
            log: self.inner.log.read().iter().cloned().collect(),
            trades: self.inner.trades.read().clone(),
            settings,
            pause_reason: self.pause_reason(),
            daily_realized_pnl_jpy,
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
            _ = interval.tick() => {
                if let Err(err) = scan_once(&state).await {
                    warn!(error = %err, "scan failed");
                }
            }
            changed = rx.changed() => {
                if changed.is_err() {
                    break;
                }
                if let Err(err) = scan_dirty(&state).await {
                    warn!(error = %err, "dirty scan failed");
                }
            }
        }
    }
}

/// Run one full scanner + paper-trader cycle. Used by the live loop and tests.
pub async fn scan_once(state: &AppState) -> Result<()> {
    scan_with_pairs(state, None).await
}

/// Scan only pairs dirtied since the last take, merging into the previous matrix.
pub async fn scan_dirty(state: &AppState) -> Result<()> {
    let dirty = state.sink().take_dirty_pairs();
    if dirty.is_empty() {
        return Ok(());
    }
    scan_with_pairs(state, Some(dirty)).await
}

async fn scan_with_pairs(
    state: &AppState,
    dirty: Option<std::collections::HashSet<Pair>>,
) -> Result<()> {
    let started = Instant::now();
    let now = Utc::now();
    let books = state.sink().snapshot_books();
    if books.is_empty() {
        return Ok(());
    }

    {
        let mut paper = state.inner.paper.lock().await;
        paper.set_marks(marks_from_books(&books));
        paper.seed_inventory(&marks_from_books(&books));
    }

    maybe_auto_pause_daily_loss(state, now).await?;

    let settings = state.settings();
    let inventory = current_inventory(state, &books).await;
    let scanned = scan_opportunities_for(&books, &settings, now, dirty.as_ref(), Some(&inventory));
    let opps = if let Some(dirty_pairs) = dirty.as_ref() {
        let previous = state.inner.opportunities.read().clone();
        merge_opportunities(&previous, scanned, dirty_pairs)
    } else {
        scanned
    };
    *state.inner.opportunities.write() = opps.clone();

    if let Some(best) = best_live_route(&opps, &settings) {
        let ctx = live_exec_context(state, &books);
        match state
            .live()
            .try_execute_with(&best, &settings, Some(&ctx))
            .await
        {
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
                        size_jpy: Some(live_fill_size_jpy(&exec, &best)),
                        qty: Some(live_fill_qty(&exec, &best)),
                        dynamically_sized: best.dynamically_sized,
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
        if let Some(trade) = paper.try_execute(&best, &settings, now) {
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
                    size_jpy: Some(trade.buy_jpy),
                    qty: Some(trade.qty),
                    dynamically_sized: best.dynamically_sized,
                },
            );
            drop(paper);
            maybe_auto_pause_daily_loss(state, now).await?;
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

async fn maybe_auto_pause_daily_loss(state: &AppState, now: chrono::DateTime<Utc>) -> Result<()> {
    let settings = state.settings();
    let Some(cap) = settings.daily_max_loss_jpy else {
        return Ok(());
    };
    let mut paper = state.inner.paper.lock().await;
    let daily = paper.daily_realized_pnl_jpy(now);
    let breached = paper.daily_loss_breached(cap, now);
    drop(paper);
    if !breached {
        return Ok(());
    }
    if settings.paper_paused
        && state
            .pause_reason()
            .as_deref()
            .is_some_and(|r| r.starts_with("Daily max loss"))
    {
        return Ok(());
    }
    let mut paused = settings;
    paused.paper_paused = true;
    let reason = daily_max_loss_reason(daily, cap);
    warn!(
        daily_pnl = daily,
        cap, "daily max loss reached; pausing paper trading"
    );
    state.commit_settings(paused, Some(reason))?;
    state.publish_now().await;
    Ok(())
}

/// Error returned when applying runtime settings.
#[derive(Debug)]
pub enum ApplySettingsError {
    /// One or more fields failed validation.
    Invalid(SettingsErrors),
    /// SQLite persist failed.
    Persist(String),
}

fn best_live_route(
    opps: &[SpreadOpportunity],
    settings: &RuntimeSettings,
) -> Option<SpreadOpportunity> {
    opps.iter()
        .filter(|o| {
            let hurdle =
                (settings.min_net_bps + o.book_age_buffer_bps - o.rebalance_bonus_bps) / 100.0;
            o.depth_ok
                && o.clip_jpy() + 1e-6 >= settings.min_clip_jpy()
                && o.net_pct + 1e-12 >= hurdle
        })
        .max_by(|a, b| {
            a.net_pct
                .partial_cmp(&b.net_pct)
                .unwrap_or(std::cmp::Ordering::Equal)
        })
        .cloned()
}

async fn current_inventory(
    state: &AppState,
    books: &HashMap<(Exchange, Pair), std::sync::Arc<crate::types::OrderBook>>,
) -> InventoryView {
    let marks = marks_from_books(books);
    if state.live().is_armed() {
        let bals = state.live().inventory_balances();
        if !bals.is_empty() {
            let mut view = InventoryView {
                marks,
                ..InventoryView::default()
            };
            for (ex, bal) in bals {
                view.jpy.insert(ex, bal.jpy_free);
                for pair in Pair::ALL {
                    view.coins.insert((ex, pair), bal.free_coin(pair.base()));
                }
            }
            return view;
        }
    }
    let paper = state.inner.paper.lock().await;
    let mut view = paper.inventory_view();
    view.marks = marks;
    view
}

fn live_exec_context(
    state: &AppState,
    books: &HashMap<(Exchange, Pair), std::sync::Arc<crate::types::OrderBook>>,
) -> LiveExecContext {
    let mut latency_ms = HashMap::new();
    for row in state.sink().health_rows() {
        latency_ms.insert(row.exchange, row.latency_ms);
    }
    LiveExecContext {
        books: books.clone(),
        latency_ms,
    }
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
        size_jpy: Some(opp.clip_jpy()),
        qty: Some(opp.qty),
        dynamically_sized: opp.dynamically_sized,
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

fn live_fill_qty(exec: &crate::live::LiveExecution, opp: &SpreadOpportunity) -> f64 {
    if exec.buy_filled_qty > 0.0 {
        exec.buy_filled_qty
    } else if exec.requested_qty > 0.0 {
        exec.requested_qty
    } else {
        opp.qty
    }
}

fn live_fill_size_jpy(exec: &crate::live::LiveExecution, opp: &SpreadOpportunity) -> f64 {
    if exec.buy_filled_qty > 0.0 && exec.buy_avg_price > 0.0 {
        exec.buy_filled_qty * exec.buy_avg_price
    } else {
        opp.clip_jpy()
    }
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::CliOverrides;
    use crate::types::{OrderBook, PriceLevel};

    fn test_config(db: &std::path::Path) -> Config {
        Config {
            port: 0,
            bind: "127.0.0.1".into(),
            trade_size_jpy: 50_000.0,
            min_net_bps: 0.0,
            demo: true,
            db_path: db.to_path_buf(),
            start_jpy_per_exchange: 500_000.0,
            start_coin_jpy_per_exchange: 1_000_000.0,
            binance_bnb_discount: false,
            fee_mode: "TakerTaker".into(),
            stale_secs: 10,
            cooldown_ms: 2_500,
            live: false,
        }
    }

    fn book(exchange: Exchange, pair: Pair, bid: f64, ask: f64) -> OrderBook {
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
            updated_at: Utc::now(),
            sequence: None,
        }
    }

    fn publish_cross(state: &AppState, buy_ask: f64, sell_bid: f64) {
        state.sink().publish_book(book(
            Exchange::Coincheck,
            Pair::EthJpy,
            buy_ask - 100.0,
            buy_ask,
        ));
        state.sink().publish_book(book(
            Exchange::GmoCoin,
            Pair::EthJpy,
            sell_bid,
            sell_bid + 100.0,
        ));
    }

    #[tokio::test]
    async fn settings_survive_appstate_reopen() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("engine-settings.sqlite");
        {
            let state = AppState::new(test_config(&db)).unwrap();
            let mut settings = state.settings();
            settings.trade_size_jpy = 77_000.0;
            settings.min_net_bps = 3.5;
            settings.fee_mode = FeeMode::MakerTaker;
            state.apply_settings(settings).unwrap();
        }
        let state = AppState::new(test_config(&db)).unwrap();
        let loaded = state.settings();
        assert!((loaded.trade_size_jpy - 77_000.0).abs() < 1e-9);
        assert!((loaded.min_net_bps - 3.5).abs() < 1e-9);
        assert_eq!(loaded.fee_mode, FeeMode::MakerTaker);
    }

    #[tokio::test]
    async fn cli_override_overlays_persisted_without_wiping() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("cli-override.sqlite");
        {
            let state = AppState::new(test_config(&db)).unwrap();
            let mut settings = state.settings();
            settings.trade_size_jpy = 80_000.0;
            settings.min_net_bps = 6.0;
            settings.cooldown_ms = 1_111;
            state.apply_settings(settings).unwrap();
        }
        let mut config = test_config(&db);
        config.trade_size_jpy = 125_000.0;
        let overrides = CliOverrides {
            trade_size_jpy: true,
            ..CliOverrides::default()
        };
        let state = AppState::from_cli(config, overrides).unwrap();
        let loaded = state.settings();
        assert!((loaded.trade_size_jpy - 125_000.0).abs() < 1e-9);
        assert!((loaded.min_net_bps - 6.0).abs() < 1e-9);
        assert_eq!(loaded.cooldown_ms, 1_111);
    }

    #[tokio::test]
    async fn scanner_hot_reloads_trade_size() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("hot-reload.sqlite");
        let state = AppState::new(test_config(&db)).unwrap();
        publish_cross(&state, 250_000.0, 251_000.0);
        scan_once(&state).await.unwrap();
        let first = state
            .opportunities()
            .into_iter()
            .find(|o| o.buy_exchange == Exchange::Coincheck && o.sell_exchange == Exchange::GmoCoin)
            .unwrap();
        assert!((first.trade_size_jpy - 50_000.0).abs() < 1e-9);

        let mut settings = state.settings();
        settings.trade_size_jpy = 90_000.0;
        state.apply_settings(settings).unwrap();
        scan_once(&state).await.unwrap();
        let second = state
            .opportunities()
            .into_iter()
            .find(|o| o.buy_exchange == Exchange::Coincheck && o.sell_exchange == Exchange::GmoCoin)
            .unwrap();
        assert!((second.trade_size_jpy - 90_000.0).abs() < 1e-9);
        assert!(second.qty > first.qty);
    }

    #[tokio::test]
    async fn dirty_pair_scan_rescans_only_updated_pair() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("dirty.sqlite");
        let state = AppState::new(test_config(&db)).unwrap();
        let mut settings = state.settings();
        // ADA top-of-book qty=50 is only ~¥1,065, below the default ¥1,500 floor.
        settings.min_trade_jpy = 100.0;
        state.apply_settings(settings).unwrap();
        publish_cross(&state, 250_000.0, 251_000.0);
        state
            .sink()
            .publish_book(book(Exchange::GmoCoin, Pair::AdaJpy, 21.2, 21.3));
        state
            .sink()
            .publish_book(book(Exchange::Bitbank, Pair::AdaJpy, 21.6, 21.7));
        let _ = state.sink().take_dirty_pairs();
        scan_once(&state).await.unwrap();
        let before = state.opportunities();
        assert!(before.iter().any(|o| o.pair == Pair::EthJpy));
        assert!(before.iter().any(|o| o.pair == Pair::AdaJpy));

        state.sink().publish_book(book(
            Exchange::Coincheck,
            Pair::EthJpy,
            249_000.0,
            250_000.0,
        ));
        scan_dirty(&state).await.unwrap();
        let after = state.opportunities();
        assert!(after.iter().any(|o| o.pair == Pair::EthJpy));
        assert!(after.iter().any(|o| o.pair == Pair::AdaJpy));
        let first = state.sink().snapshot_books();
        let second = state.sink().snapshot_books();
        let a = first.get(&(Exchange::Coincheck, Pair::EthJpy)).unwrap();
        let b = second.get(&(Exchange::Coincheck, Pair::EthJpy)).unwrap();
        assert!(std::sync::Arc::ptr_eq(a, b));
    }

    #[tokio::test]
    async fn paper_pause_blocks_engine_fills() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("pause.sqlite");
        let state = AppState::new(test_config(&db)).unwrap();
        state.set_paper_paused(true).unwrap();
        publish_cross(&state, 250_000.0, 252_000.0);
        scan_once(&state).await.unwrap();
        assert!(state.trades().is_empty());
        state.set_paper_paused(false).unwrap();
        scan_once(&state).await.unwrap();
        assert!(!state.trades().is_empty());
    }

    #[tokio::test]
    async fn daily_max_loss_auto_pauses_and_persists() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("max-loss.sqlite");
        let state = AppState::new(test_config(&db)).unwrap();
        let mut settings = state.settings();
        settings.min_net_bps = -100.0;
        settings.cooldown_ms = 0;
        settings.daily_max_loss_jpy = Some(50.0);
        state.apply_settings(settings).unwrap();

        // Both directions lose, so the best executable route still prints a
        // realized loss larger than the ¥50 daily cap.
        state.sink().publish_book(book(
            Exchange::Coincheck,
            Pair::EthJpy,
            249_000.0,
            250_000.0,
        ));
        state
            .sink()
            .publish_book(book(Exchange::GmoCoin, Pair::EthJpy, 248_000.0, 251_000.0));
        scan_once(&state).await.unwrap();
        assert!(
            !state.trades().is_empty(),
            "expected a losing paper fill before the daily cap check"
        );

        let live = state.settings();
        assert!(live.paper_paused);
        let reason = state.pause_reason().unwrap();
        assert!(reason.starts_with("Daily max loss"), "{reason}");

        let dash = state.dashboard_state().await;
        assert!(dash.settings.paper_paused);
        assert!(dash.pause_reason.unwrap().starts_with("Daily max loss"));

        drop(state);
        let reopened = AppState::new(test_config(&db)).unwrap();
        assert!(reopened.settings().paper_paused);
        assert!(reopened
            .pause_reason()
            .unwrap()
            .starts_with("Daily max loss"));
    }

    #[tokio::test]
    async fn paper_reset_uses_live_start_capital() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("reset-capital.sqlite");
        let state = AppState::new(test_config(&db)).unwrap();
        let mut settings = state.settings();
        settings.start_jpy_per_exchange = 123_000.0;
        settings.start_coin_jpy_per_exchange = 50_000.0;
        state.apply_settings(settings).unwrap();
        state.reset_paper().await;
        let dash = state.dashboard_state().await;
        let jpy: f64 = dash.portfolio.exchanges.iter().map(|e| e.jpy).sum();
        assert!((jpy - 492_000.0).abs() < 1.0);
    }

    fn thin_eth_book(exchange: Exchange, bid: f64, ask: f64, top_qty: f64) -> OrderBook {
        OrderBook {
            exchange,
            pair: Pair::EthJpy,
            bids: vec![
                PriceLevel {
                    price: bid,
                    qty: top_qty,
                },
                PriceLevel {
                    price: bid - 15_000.0,
                    qty: 10.0,
                },
            ],
            asks: vec![
                PriceLevel {
                    price: ask,
                    qty: top_qty,
                },
                PriceLevel {
                    price: ask + 10_000.0,
                    qty: 10.0,
                },
            ],
            updated_at: Utc::now(),
            sequence: None,
        }
    }

    #[tokio::test]
    async fn engine_skips_tiny_dynamic_clip_below_min_trade_jpy() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("min-trade.sqlite");
        let state = AppState::new(test_config(&db)).unwrap();
        let mut settings = state.settings();
        settings.dynamic_sizing = true;
        settings.min_trade_jpy = 1_500.0;
        settings.cooldown_ms = 0;
        state.apply_settings(settings).unwrap();

        // ¥155 of profitable top-of-book depth on ETH/JPY.
        state.sink().publish_book(thin_eth_book(
            Exchange::Coincheck,
            249_000.0,
            250_000.0,
            0.00062,
        ));
        state.sink().publish_book(thin_eth_book(
            Exchange::GmoCoin,
            255_000.0,
            256_000.0,
            0.00062,
        ));
        scan_once(&state).await.unwrap();
        assert!(
            state.opportunities().iter().all(|o| {
                !(o.buy_exchange == Exchange::Coincheck && o.sell_exchange == Exchange::GmoCoin)
            }),
            "engine should skip a ¥155 clip when min_trade_jpy = 1500"
        );
        assert!(state.trades().is_empty());

        let mut lowered = state.settings();
        lowered.min_trade_jpy = 100.0;
        state.apply_settings(lowered).unwrap();
        scan_once(&state).await.unwrap();
        let route = state
            .opportunities()
            .into_iter()
            .find(|o| o.buy_exchange == Exchange::Coincheck && o.sell_exchange == Exchange::GmoCoin)
            .expect("¥155 clip should be quoted when min_trade_jpy = 100");
        assert!(route.trade_size_jpy + 1e-6 >= 100.0);
        assert!(route.trade_size_jpy < 1_500.0);
        assert!(!state.trades().is_empty());
    }

    #[tokio::test]
    async fn log_entries_include_size_jpy_for_fills_and_opportunities() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("log-size.sqlite");
        let state = AppState::new(test_config(&db)).unwrap();
        state.set_paper_paused(true).unwrap();
        publish_cross(&state, 250_000.0, 252_000.0);
        scan_once(&state).await.unwrap();

        let paused = state.dashboard_state().await;
        let watch = paused
            .log
            .iter()
            .find(|e| e.result == "WATCH" || e.result == "BELOW FEES")
            .expect("paused scan should still log the opportunity");
        let quoted = paused
            .opportunities
            .iter()
            .find(|o| o.buy_exchange == Exchange::Coincheck && o.sell_exchange == Exchange::GmoCoin)
            .expect("quoted ETH route");
        let watch_size = watch.size_jpy.expect("opportunity log size_jpy");
        assert!((watch_size - quoted.clip_jpy()).abs() < 1.0);
        assert!((watch.qty.expect("opportunity qty") - quoted.qty).abs() < 1e-9);
        assert_eq!(watch.dynamically_sized, quoted.dynamically_sized);

        state.set_paper_paused(false).unwrap();
        scan_once(&state).await.unwrap();
        let dash = state.dashboard_state().await;
        let fill = dash
            .log
            .iter()
            .find(|e| e.result == "PAPER FILL")
            .expect("paper fill log row");
        let trade = dash.trades.last().expect("paper trade");
        let fill_size = fill.size_jpy.expect("paper fill size_jpy");
        assert!((fill_size - trade.buy_jpy).abs() < 1e-6);
        assert!((fill.qty.expect("paper fill qty") - trade.qty).abs() < 1e-9);
        assert!(fill_size > 0.0);
    }
}
