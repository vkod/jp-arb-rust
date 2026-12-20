//! SQLite persistence for opportunities, paper trades, spread snapshots, and
//! live runtime settings.
//!
//! `rusqlite` is compiled with the `bundled` feature, so Windows and Linux
//! builds do **not** need a system `libsqlite3`. The database file is local
//! (`--db-path`); treat it as research history, not as a source of truth for
//! live trading — Phase 1 never talks to a private exchange API.

use crate::live::LiveExecution;
use crate::settings::{PersistedRuntime, RuntimeSettings};
use crate::types::{FeeMode, PaperTrade, SpreadOpportunity};
use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
use parking_lot::Mutex;
use rusqlite::{params, Connection, OptionalExtension};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

/// How often the background writer flushes a batch.
const WRITER_FLUSH_MS: u64 = 250;
/// Flush early once this many queued rows accumulate.
const WRITER_BATCH_ROWS: usize = 32;

enum WriteOp {
    Opportunity(SpreadOpportunity),
    Snapshot(SpreadOpportunity),
    Flush(Sender<()>),
    Shutdown,
}

struct WriterHandle {
    tx: Sender<WriteOp>,
    join: Mutex<Option<JoinHandle<()>>>,
}

impl WriterHandle {
    fn spawn(path: PathBuf) -> Result<Self> {
        let (tx, rx) = mpsc::channel();
        let join = thread::Builder::new()
            .name("sqlite-writer".into())
            .spawn(move || writer_loop(path, rx))
            .context("spawning sqlite writer thread")?;
        Ok(Self {
            tx,
            join: Mutex::new(Some(join)),
        })
    }

    fn send(&self, op: WriteOp) {
        let _ = self.tx.send(op);
    }

    fn flush(&self) {
        let (ack_tx, ack_rx) = mpsc::channel();
        if self.tx.send(WriteOp::Flush(ack_tx)).is_ok() {
            let _ = ack_rx.recv_timeout(Duration::from_secs(5));
        }
    }

    fn shutdown(&self) {
        self.flush();
        let _ = self.tx.send(WriteOp::Shutdown);
        if let Some(handle) = self.join.lock().take() {
            let _ = handle.join();
        }
    }
}

impl Drop for WriterHandle {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// Thread-safe SQLite handle. rusqlite connections are `Send` but not `Sync`.
#[derive(Clone)]
pub struct Store {
    conn: Arc<Mutex<Connection>>,
    writer: Arc<WriterHandle>,
}

impl Store {
    /// Open (or create) the database and apply the schema.
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        let conn = Connection::open(path.as_ref())
            .with_context(|| format!("opening sqlite db {}", path.as_ref().display()))?;
        conn.execute_batch(
            "
            PRAGMA journal_mode = WAL;
            PRAGMA synchronous = NORMAL;
            CREATE TABLE IF NOT EXISTS opportunities (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                ts TEXT NOT NULL,
                pair TEXT NOT NULL,
                buy_exchange TEXT NOT NULL,
                sell_exchange TEXT NOT NULL,
                trade_size_jpy REAL NOT NULL,
                qty REAL NOT NULL,
                buy_vwap REAL NOT NULL,
                sell_vwap REAL NOT NULL,
                gross_pct REAL NOT NULL,
                fee_pct REAL NOT NULL,
                net_pct REAL NOT NULL,
                net_jpy REAL NOT NULL,
                fee_mode TEXT NOT NULL,
                depth_ok INTEGER NOT NULL
            );
            CREATE TABLE IF NOT EXISTS paper_trades (
                id TEXT PRIMARY KEY,
                ts TEXT NOT NULL,
                pair TEXT NOT NULL,
                buy_exchange TEXT NOT NULL,
                sell_exchange TEXT NOT NULL,
                qty REAL NOT NULL,
                buy_vwap REAL NOT NULL,
                sell_vwap REAL NOT NULL,
                buy_jpy REAL NOT NULL,
                sell_jpy REAL NOT NULL,
                pnl_jpy REAL NOT NULL,
                net_pct REAL NOT NULL,
                fee_mode TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS spread_snapshots (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                ts TEXT NOT NULL,
                pair TEXT NOT NULL,
                buy_exchange TEXT NOT NULL,
                sell_exchange TEXT NOT NULL,
                gross_pct REAL NOT NULL,
                net_pct REAL NOT NULL,
                net_jpy REAL NOT NULL,
                fee_mode TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS runtime_settings (
                id INTEGER PRIMARY KEY CHECK (id = 1),
                settings_json TEXT NOT NULL,
                updated_at_ms INTEGER NOT NULL
            );
            CREATE TABLE IF NOT EXISTS live_executions (
                id TEXT PRIMARY KEY,
                ts TEXT NOT NULL,
                pair TEXT NOT NULL,
                buy_exchange TEXT NOT NULL,
                sell_exchange TEXT NOT NULL,
                requested_qty REAL NOT NULL,
                buy_order_id TEXT,
                sell_order_id TEXT,
                buy_status TEXT NOT NULL,
                sell_status TEXT NOT NULL,
                buy_filled_qty REAL NOT NULL,
                sell_filled_qty REAL NOT NULL,
                buy_avg_price REAL NOT NULL,
                sell_avg_price REAL NOT NULL,
                realized_pnl_jpy REAL NOT NULL,
                outcome TEXT NOT NULL,
                error_detail TEXT
            );
            CREATE INDEX IF NOT EXISTS idx_opp_ts ON opportunities(ts);
            CREATE INDEX IF NOT EXISTS idx_trade_ts ON paper_trades(ts);
            CREATE INDEX IF NOT EXISTS idx_snap_ts ON spread_snapshots(ts);
            CREATE INDEX IF NOT EXISTS idx_live_ts ON live_executions(ts);
            ",
        )?;
        Ok(Self {
            conn: Arc::new(Mutex::new(conn)),
            writer: Arc::new(WriterHandle::spawn(path.as_ref().to_path_buf())?),
        })
    }

    /// Queue a detected opportunity for the batched background writer.
    pub fn insert_opportunity(&self, opp: &SpreadOpportunity) -> Result<()> {
        self.writer.send(WriteOp::Opportunity(opp.clone()));
        Ok(())
    }

    /// Persist a detected opportunity on the caller thread (tests / fallback).
    pub fn insert_opportunity_sync(&self, opp: &SpreadOpportunity) -> Result<()> {
        let conn = self.conn.lock();
        conn.execute(
            "INSERT INTO opportunities (
                ts, pair, buy_exchange, sell_exchange, trade_size_jpy, qty,
                buy_vwap, sell_vwap, gross_pct, fee_pct, net_pct, net_jpy, fee_mode, depth_ok
            ) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14)",
            params![
                opp.ts.to_rfc3339(),
                opp.pair.as_str(),
                opp.buy_exchange.display_name(),
                opp.sell_exchange.display_name(),
                opp.trade_size_jpy,
                opp.qty,
                opp.buy_vwap,
                opp.sell_vwap,
                opp.gross_pct,
                opp.fee_pct,
                opp.net_pct,
                opp.net_jpy,
                opp.fee_mode.as_str(),
                opp.depth_ok as i64,
            ],
        )?;
        Ok(())
    }

    /// Persist a paper fill.
    pub fn insert_trade(&self, trade: &PaperTrade) -> Result<()> {
        let conn = self.conn.lock();
        conn.execute(
            "INSERT OR REPLACE INTO paper_trades (
                id, ts, pair, buy_exchange, sell_exchange, qty, buy_vwap, sell_vwap,
                buy_jpy, sell_jpy, pnl_jpy, net_pct, fee_mode
            ) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13)",
            params![
                trade.id,
                trade.ts.to_rfc3339(),
                trade.pair.as_str(),
                trade.buy_exchange.display_name(),
                trade.sell_exchange.display_name(),
                trade.qty,
                trade.buy_vwap,
                trade.sell_vwap,
                trade.buy_jpy,
                trade.sell_jpy,
                trade.pnl_jpy,
                trade.net_pct,
                trade.fee_mode.as_str(),
            ],
        )?;
        Ok(())
    }

    /// Queue one matrix cell for the batched background writer.
    pub fn insert_snapshot(&self, opp: &SpreadOpportunity) -> Result<()> {
        self.writer.send(WriteOp::Snapshot(opp.clone()));
        Ok(())
    }

    /// Persist one snapshot on the caller thread (tests / fallback).
    pub fn insert_snapshot_sync(&self, opp: &SpreadOpportunity) -> Result<()> {
        let conn = self.conn.lock();
        conn.execute(
            "INSERT INTO spread_snapshots (
                ts, pair, buy_exchange, sell_exchange, gross_pct, net_pct, net_jpy, fee_mode
            ) VALUES (?1,?2,?3,?4,?5,?6,?7,?8)",
            params![
                opp.ts.to_rfc3339(),
                opp.pair.as_str(),
                opp.buy_exchange.display_name(),
                opp.sell_exchange.display_name(),
                opp.gross_pct,
                opp.net_pct,
                opp.net_jpy,
                opp.fee_mode.as_str(),
            ],
        )?;
        Ok(())
    }

    /// Flush queued opportunity / snapshot writes and wait for the writer.
    pub fn flush(&self) -> Result<()> {
        self.writer.flush();
        Ok(())
    }

    /// Load the most recent opportunities (newest first).
    pub fn recent_opportunities(&self, limit: usize) -> Result<Vec<SpreadOpportunity>> {
        self.flush()?;
        let conn = self.conn.lock();
        let mut stmt = conn.prepare(
            "SELECT ts, pair, buy_exchange, sell_exchange, trade_size_jpy, qty,
                    buy_vwap, sell_vwap, gross_pct, fee_pct, net_pct, net_jpy, fee_mode, depth_ok
             FROM opportunities ORDER BY id DESC LIMIT ?1",
        )?;
        let rows = stmt.query_map(params![limit as i64], |row| {
            Ok(SpreadOpportunity {
                ts: parse_ts(&row.get::<_, String>(0)?),
                pair: crate::types::Pair::parse_label(&row.get::<_, String>(1)?)
                    .unwrap_or(crate::types::Pair::BtcJpy),
                buy_exchange: row
                    .get::<_, String>(2)?
                    .parse()
                    .unwrap_or(crate::types::Exchange::BinanceJapan),
                sell_exchange: row
                    .get::<_, String>(3)?
                    .parse()
                    .unwrap_or(crate::types::Exchange::GmoCoin),
                trade_size_jpy: row.get(4)?,
                qty: row.get(5)?,
                buy_vwap: row.get(6)?,
                sell_vwap: row.get(7)?,
                gross_pct: row.get(8)?,
                fee_pct: row.get(9)?,
                net_pct: row.get(10)?,
                net_jpy: row.get(11)?,
                fee_mode: FeeMode::parse_label(&row.get::<_, String>(12)?)
                    .unwrap_or(FeeMode::TakerTaker),
                depth_ok: row.get::<_, i64>(13)? != 0,
                effective_trade_size_jpy: row.get(4)?,
                dynamically_sized: false,
                rebalance_bonus_bps: 0.0,
                book_age_buffer_bps: 0.0,
                effective_min_net_bps: 0.0,
            })
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    /// Load the most recent paper trades (newest first).
    pub fn recent_trades(&self, limit: usize) -> Result<Vec<PaperTrade>> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare(
            "SELECT id, ts, pair, buy_exchange, sell_exchange, qty, buy_vwap, sell_vwap,
                    buy_jpy, sell_jpy, pnl_jpy, net_pct, fee_mode
             FROM paper_trades ORDER BY ts DESC LIMIT ?1",
        )?;
        let rows = stmt.query_map(params![limit as i64], |row| {
            Ok(PaperTrade {
                id: row.get(0)?,
                ts: parse_ts(&row.get::<_, String>(1)?),
                pair: crate::types::Pair::parse_label(&row.get::<_, String>(2)?)
                    .unwrap_or(crate::types::Pair::BtcJpy),
                buy_exchange: row
                    .get::<_, String>(3)?
                    .parse()
                    .unwrap_or(crate::types::Exchange::BinanceJapan),
                sell_exchange: row
                    .get::<_, String>(4)?
                    .parse()
                    .unwrap_or(crate::types::Exchange::GmoCoin),
                qty: row.get(5)?,
                buy_vwap: row.get(6)?,
                sell_vwap: row.get(7)?,
                buy_jpy: row.get(8)?,
                sell_jpy: row.get(9)?,
                pnl_jpy: row.get(10)?,
                net_pct: row.get(11)?,
                fee_mode: FeeMode::parse_label(&row.get::<_, String>(12)?)
                    .unwrap_or(FeeMode::TakerTaker),
            })
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    /// Count rows in `spread_snapshots` (used by tests).
    pub fn snapshot_count(&self) -> Result<i64> {
        self.flush()?;
        let conn = self.conn.lock();
        let n: i64 = conn.query_row("SELECT COUNT(*) FROM spread_snapshots", [], |r| r.get(0))?;
        Ok(n)
    }

    /// Load persisted runtime settings, if a row exists.
    pub fn load_runtime_settings(&self) -> Result<Option<PersistedRuntime>> {
        let conn = self.conn.lock();
        let json: Option<String> = conn
            .query_row(
                "SELECT settings_json FROM runtime_settings WHERE id = 1",
                [],
                |row| row.get(0),
            )
            .optional()?;
        match json {
            Some(text) => {
                let parsed: PersistedRuntime =
                    serde_json::from_str(&text).context("decoding runtime_settings JSON")?;
                Ok(Some(parsed))
            }
            None => Ok(None),
        }
    }

    /// Upsert the single runtime-settings row.
    pub fn save_runtime_settings(
        &self,
        settings: &RuntimeSettings,
        pause_reason: Option<&str>,
    ) -> Result<()> {
        let payload = PersistedRuntime {
            settings: settings.clone(),
            pause_reason: pause_reason.map(str::to_string),
        };
        let json = serde_json::to_string(&payload)?;
        let now_ms = Utc::now().timestamp_millis();
        let conn = self.conn.lock();
        conn.execute(
            "INSERT INTO runtime_settings (id, settings_json, updated_at_ms)
             VALUES (1, ?1, ?2)
             ON CONFLICT(id) DO UPDATE SET
                settings_json = excluded.settings_json,
                updated_at_ms = excluded.updated_at_ms",
            params![json, now_ms],
        )?;
        Ok(())
    }

    /// Persist one live round-trip attempt. Never stores API keys.
    pub fn insert_live_execution(&self, row: &LiveExecution) -> Result<()> {
        let conn = self.conn.lock();
        conn.execute(
            "INSERT OR REPLACE INTO live_executions (
                id, ts, pair, buy_exchange, sell_exchange, requested_qty,
                buy_order_id, sell_order_id, buy_status, sell_status,
                buy_filled_qty, sell_filled_qty, buy_avg_price, sell_avg_price,
                realized_pnl_jpy, outcome, error_detail
            ) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17)",
            params![
                row.id,
                row.ts.to_rfc3339(),
                row.pair.as_str(),
                row.buy_exchange.display_name(),
                row.sell_exchange.display_name(),
                row.requested_qty,
                row.buy_order_id,
                row.sell_order_id,
                row.buy_status,
                row.sell_status,
                row.buy_filled_qty,
                row.sell_filled_qty,
                row.buy_avg_price,
                row.sell_avg_price,
                row.realized_pnl_jpy,
                row.outcome.as_str(),
                row.error_detail,
            ],
        )?;
        Ok(())
    }

    /// Load recent live executions (newest first).
    pub fn recent_live_executions(&self, limit: usize) -> Result<Vec<LiveExecution>> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare(
            "SELECT id, ts, pair, buy_exchange, sell_exchange, requested_qty,
                    buy_order_id, sell_order_id, buy_status, sell_status,
                    buy_filled_qty, sell_filled_qty, buy_avg_price, sell_avg_price,
                    realized_pnl_jpy, outcome, error_detail
             FROM live_executions ORDER BY ts DESC LIMIT ?1",
        )?;
        let rows = stmt.query_map(params![limit as i64], |row| {
            Ok(LiveExecution {
                id: row.get(0)?,
                ts: parse_ts(&row.get::<_, String>(1)?),
                pair: crate::types::Pair::parse_label(&row.get::<_, String>(2)?)
                    .unwrap_or(crate::types::Pair::BtcJpy),
                buy_exchange: row
                    .get::<_, String>(3)?
                    .parse()
                    .unwrap_or(crate::types::Exchange::BinanceJapan),
                sell_exchange: row
                    .get::<_, String>(4)?
                    .parse()
                    .unwrap_or(crate::types::Exchange::GmoCoin),
                requested_qty: row.get(5)?,
                buy_order_id: row.get(6)?,
                sell_order_id: row.get(7)?,
                buy_status: row.get(8)?,
                sell_status: row.get(9)?,
                buy_filled_qty: row.get(10)?,
                sell_filled_qty: row.get(11)?,
                buy_avg_price: row.get(12)?,
                sell_avg_price: row.get(13)?,
                realized_pnl_jpy: row.get(14)?,
                outcome: crate::live::LiveOutcome::parse(&row.get::<_, String>(15)?),
                error_detail: row.get(16)?,
            })
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    /// `updated_at_ms` of the persisted settings row, if any (tests).
    pub fn runtime_settings_updated_at_ms(&self) -> Result<Option<i64>> {
        let conn = self.conn.lock();
        let ts: Option<i64> = conn
            .query_row(
                "SELECT updated_at_ms FROM runtime_settings WHERE id = 1",
                [],
                |row| row.get(0),
            )
            .optional()?;
        Ok(ts)
    }
}

fn parse_ts(s: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(s)
        .map(|d| d.with_timezone(&Utc))
        .unwrap_or_else(|_| Utc::now())
}

fn writer_loop(path: PathBuf, rx: Receiver<WriteOp>) {
    let conn = match Connection::open(&path) {
        Ok(conn) => conn,
        Err(_) => return,
    };
    let _ = conn.execute_batch("PRAGMA journal_mode = WAL; PRAGMA synchronous = NORMAL;");
    let mut batch: Vec<WriteOp> = Vec::new();
    let mut last_flush = Instant::now();
    loop {
        let timeout = Duration::from_millis(WRITER_FLUSH_MS)
            .saturating_sub(last_flush.elapsed())
            .max(Duration::from_millis(5));
        match rx.recv_timeout(timeout) {
            Ok(WriteOp::Shutdown) => {
                let _ = flush_batch(&conn, &mut batch);
                break;
            }
            Ok(WriteOp::Flush(ack)) => {
                let _ = flush_batch(&conn, &mut batch);
                last_flush = Instant::now();
                let _ = ack.send(());
            }
            Ok(op) => {
                batch.push(op);
                if batch.len() >= WRITER_BATCH_ROWS {
                    let _ = flush_batch(&conn, &mut batch);
                    last_flush = Instant::now();
                }
            }
            Err(RecvTimeoutError::Timeout) => {
                if !batch.is_empty() {
                    let _ = flush_batch(&conn, &mut batch);
                }
                last_flush = Instant::now();
            }
            Err(RecvTimeoutError::Disconnected) => {
                let _ = flush_batch(&conn, &mut batch);
                break;
            }
        }
    }
}

fn flush_batch(conn: &Connection, batch: &mut Vec<WriteOp>) -> Result<()> {
    if batch.is_empty() {
        return Ok(());
    }
    let tx = conn.unchecked_transaction()?;
    for op in batch.drain(..) {
        match op {
            WriteOp::Opportunity(opp) => {
                tx.execute(
                    "INSERT INTO opportunities (
                        ts, pair, buy_exchange, sell_exchange, trade_size_jpy, qty,
                        buy_vwap, sell_vwap, gross_pct, fee_pct, net_pct, net_jpy, fee_mode, depth_ok
                    ) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14)",
                    params![
                        opp.ts.to_rfc3339(),
                        opp.pair.as_str(),
                        opp.buy_exchange.display_name(),
                        opp.sell_exchange.display_name(),
                        opp.trade_size_jpy,
                        opp.qty,
                        opp.buy_vwap,
                        opp.sell_vwap,
                        opp.gross_pct,
                        opp.fee_pct,
                        opp.net_pct,
                        opp.net_jpy,
                        opp.fee_mode.as_str(),
                        opp.depth_ok as i64,
                    ],
                )?;
            }
            WriteOp::Snapshot(opp) => {
                tx.execute(
                    "INSERT INTO spread_snapshots (
                        ts, pair, buy_exchange, sell_exchange, gross_pct, net_pct, net_jpy, fee_mode
                    ) VALUES (?1,?2,?3,?4,?5,?6,?7,?8)",
                    params![
                        opp.ts.to_rfc3339(),
                        opp.pair.as_str(),
                        opp.buy_exchange.display_name(),
                        opp.sell_exchange.display_name(),
                        opp.gross_pct,
                        opp.net_pct,
                        opp.net_jpy,
                        opp.fee_mode.as_str(),
                    ],
                )?;
            }
            WriteOp::Flush(_) | WriteOp::Shutdown => {}
        }
    }
    tx.commit()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{Exchange, Pair};

    fn sample_opp() -> SpreadOpportunity {
        SpreadOpportunity {
            ts: Utc::now(),
            pair: Pair::EthJpy,
            buy_exchange: Exchange::GmoCoin,
            sell_exchange: Exchange::Bitbank,
            trade_size_jpy: 50_000.0,
            qty: 0.2,
            buy_vwap: 250_000.0,
            sell_vwap: 250_400.0,
            gross_pct: 0.16,
            fee_pct: 0.15,
            net_pct: 0.01,
            net_jpy: 5.0,
            fee_mode: FeeMode::TakerTaker,
            depth_ok: true,
            effective_trade_size_jpy: 50_000.0,
            dynamically_sized: false,
            rebalance_bonus_bps: 0.0,
            book_age_buffer_bps: 0.0,
            effective_min_net_bps: 0.0,
        }
    }

    fn sample_trade() -> PaperTrade {
        PaperTrade {
            id: "pt-test-1".into(),
            ts: Utc::now(),
            pair: Pair::EthJpy,
            buy_exchange: Exchange::GmoCoin,
            sell_exchange: Exchange::Bitbank,
            qty: 0.2,
            buy_vwap: 250_000.0,
            sell_vwap: 250_400.0,
            buy_jpy: 50_025.0,
            sell_jpy: 50_030.0,
            pnl_jpy: 5.0,
            net_pct: 0.01,
            fee_mode: FeeMode::TakerTaker,
        }
    }

    #[test]
    fn sqlite_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("roundtrip.sqlite");
        let store = Store::open(&path).unwrap();
        let opp = sample_opp();
        let trade = sample_trade();
        store.insert_opportunity(&opp).unwrap();
        store.insert_trade(&trade).unwrap();
        store.insert_snapshot(&opp).unwrap();

        let opps = store.recent_opportunities(10).unwrap();
        assert_eq!(opps.len(), 1);
        assert_eq!(opps[0].pair, Pair::EthJpy);
        assert!((opps[0].net_jpy - 5.0).abs() < 1e-9);

        let trades = store.recent_trades(10).unwrap();
        assert_eq!(trades.len(), 1);
        assert_eq!(trades[0].id, "pt-test-1");
        assert!((trades[0].pnl_jpy - 5.0).abs() < 1e-9);
        assert_eq!(store.snapshot_count().unwrap(), 1);
    }

    #[test]
    fn batched_writer_flushes_opportunities_and_snapshots() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("batch.sqlite");
        let store = Store::open(&path).unwrap();
        let opp = sample_opp();
        for _ in 0..5 {
            store.insert_opportunity(&opp).unwrap();
            store.insert_snapshot(&opp).unwrap();
        }
        store.flush().unwrap();
        assert_eq!(store.recent_opportunities(10).unwrap().len(), 5);
        assert_eq!(store.snapshot_count().unwrap(), 5);
        drop(store);
        let reopened = Store::open(&path).unwrap();
        assert_eq!(reopened.recent_opportunities(10).unwrap().len(), 5);
        assert_eq!(reopened.snapshot_count().unwrap(), 5);
    }

    #[test]
    fn runtime_settings_survive_reopen() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.sqlite");
        let settings = RuntimeSettings {
            trade_size_jpy: 75_000.0,
            min_net_bps: 4.0,
            fee_mode: FeeMode::MakerTaker,
            binance_bnb_discount: true,
            cooldown_ms: 1_250,
            stale_secs: 7,
            paper_paused: true,
            daily_max_loss_jpy: Some(12_000.0),
            start_jpy_per_exchange: 250_000.0,
            start_coin_jpy_per_exchange: 300_000.0,
            max_trade_jpy: 40_000.0,
            max_consecutive_errors: 4,
            dynamic_sizing: true,
            rebalance_skew_bps: 5.0,
            hard_leg_first: true,
            book_age_buffer_bps_per_100ms: 0.5,
            min_trade_jpy: 2_000.0,
        };
        {
            let store = Store::open(&path).unwrap();
            assert!(store.load_runtime_settings().unwrap().is_none());
            store
                .save_runtime_settings(&settings, Some("Paused by operator"))
                .unwrap();
            assert!(store.runtime_settings_updated_at_ms().unwrap().is_some());
        }
        let store = Store::open(&path).unwrap();
        let loaded = store.load_runtime_settings().unwrap().unwrap();
        assert_eq!(loaded.settings, settings);
        assert_eq!(loaded.pause_reason.as_deref(), Some("Paused by operator"));
        assert!((loaded.settings.min_trade_jpy - 2_000.0).abs() < 1e-9);
    }

    #[test]
    fn legacy_runtime_settings_json_defaults_min_trade_jpy() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("legacy-settings.sqlite");
        {
            let store = Store::open(&path).unwrap();
            drop(store);
        }
        {
            let conn = rusqlite::Connection::open(&path).unwrap();
            conn.execute(
                "INSERT INTO runtime_settings (id, settings_json, updated_at_ms)
                 VALUES (1, ?1, 1)",
                rusqlite::params![
                    r#"{
                    "trade_size_jpy": 50000.0,
                    "min_net_bps": 0.0,
                    "fee_mode": "TakerTaker",
                    "binance_bnb_discount": false,
                    "cooldown_ms": 2500,
                    "stale_secs": 10,
                    "paper_paused": false,
                    "daily_max_loss_jpy": null,
                    "start_jpy_per_exchange": 500000.0,
                    "start_coin_jpy_per_exchange": 500000.0
                }"#
                ],
            )
            .unwrap();
        }
        let store = Store::open(&path).unwrap();
        let loaded = store.load_runtime_settings().unwrap().unwrap();
        assert_eq!(loaded.settings.min_trade_jpy, 1_500.0);
        loaded.settings.validate().unwrap();
    }
}
