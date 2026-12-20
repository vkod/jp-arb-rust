//! # jp-arb-rust
//!
//! All-Rust Japan crypto arbitrage scanner. The crate:
//!
//! 1. Streams public order books from four FSA-registered Japanese exchanges.
//! 2. Walks real depth (VWAP) to price a configurable JPY trade size.
//! 3. Detects cross-exchange buy→sell routes after exact maker/taker fees.
//! 4. Paper-trades those routes against pre-funded virtual inventory.
//! 5. Optionally loads env API keys, polls real balances, and — only after
//!    `--live` plus an explicit `ARM_LIVE` confirmation — submits IOC/market
//!    orders behind a kill switch and leg-risk halt.
//! 6. Serves the Command Deck dashboard and JSON/WebSocket APIs from one binary.
//!
//! See `README.md` and `docs/LEARNING_GUIDE.md` for the operational and
//! educational overview. Live trading always boots **DISARMED**.
//!
//! ## Module map
//!
//! | Module | Role |
//! | --- | --- |
//! | [`config`] | CLI flags and the per-exchange fee schedule |
//! | [`settings`] | Live runtime controls persisted in SQLite |
//! | [`types`] | Shared domain types (`Exchange`, `Pair`, `OrderBook`, …) |
//! | [`orderbook`] | Sorted books plus depth-aware VWAP fills |
//! | [`exchanges`] | Live WebSocket feeds and the offline `--demo` generator |
//! | [`arb`] | Cross-exchange route scanner with a staleness guard |
//! | [`paper`] | Pre-funded paper-trading simulator |
//! | [`storage`] | SQLite persistence (`rusqlite` + `bundled`) |
//! | [`engine`] | Tokio orchestration: feeds → scanner → paper → broadcast |
//! | [`web`] | Axum dashboard, REST API, and `/ws` snapshots |
//! | [`credentials`] | Env-only API keys (never persisted, never logged) |
//! | [`execution`] | HMAC-signed private REST adapters + mock venue |
//! | [`live`] | Double-lock arming, kill switch, live executor |

pub mod arb;
pub mod config;
pub mod credentials;
pub mod engine;
pub mod exchanges;
pub mod execution;
pub mod live;
pub mod orderbook;
pub mod paper;
pub mod settings;
pub mod storage;
pub mod types;
pub mod web;

pub use config::Config;
pub use engine::Engine;
pub use settings::RuntimeSettings;
