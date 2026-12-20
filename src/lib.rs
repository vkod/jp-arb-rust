//! # jp-arb-rust
//!
//! Phase 1 of an all-Rust Japan crypto arbitrage scanner. The crate:
//!
//! 1. Streams public order books from four FSA-registered Japanese exchanges.
//! 2. Walks real depth (VWAP) to price a configurable JPY trade size.
//! 3. Detects cross-exchange buy→sell routes after exact maker/taker fees.
//! 4. Paper-trades those routes against pre-funded virtual inventory.
//! 5. Serves the Command Deck dashboard and JSON/WebSocket APIs from one binary.
//!
//! Nothing in Phase 1 places a real order or loads an API key. See `README.md`
//! and `docs/LEARNING_GUIDE.md` for the operational and educational overview.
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

pub mod arb;
pub mod config;
pub mod engine;
pub mod exchanges;
pub mod orderbook;
pub mod paper;
pub mod settings;
pub mod storage;
pub mod types;
pub mod web;

pub use config::Config;
pub use engine::Engine;
pub use settings::RuntimeSettings;
