//! Runtime-tunable trading and risk controls.
//!
//! CLI flags still seed the process, but once the Command Deck is up the
//! operator can change these values from the browser. The engine reads the
//! live copy on every scan, so a save takes effect without a restart.
//!
//! Persistence lives in SQLite (`runtime_settings`). Explicit command-line
//! flags still win on the next start and are written back so a later restart
//! without those flags keeps the override.

use crate::config::{fee_schedule, Config, FeeSchedule};
use crate::types::{Exchange, FeeMode, Pair};
use clap::parser::ValueSource;
use clap::ArgMatches;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::fmt;

/// Inclusive validation bounds for numeric runtime settings.
pub const TRADE_SIZE_JPY_MIN: f64 = 100.0;
/// Maximum clip size accepted by the live controls.
pub const TRADE_SIZE_JPY_MAX: f64 = 10_000_000.0;
/// Smallest clip the dynamic sizer will emit.
pub const MIN_CLIP_JPY: f64 = 100.0;
/// Default minimum notional floor applied after dynamic sizing.
pub const DEFAULT_MIN_TRADE_JPY: f64 = 1_500.0;
/// Lowest paper-trade hurdle, in basis points.
pub const MIN_NET_BPS_MIN: f64 = -100.0;
/// Highest paper-trade hurdle, in basis points.
pub const MIN_NET_BPS_MAX: f64 = 1_000.0;
/// Longest per-route cooldown accepted by the live controls.
pub const COOLDOWN_MS_MAX: u64 = 600_000;
/// Shortest staleness window.
pub const STALE_SECS_MIN: u64 = 1;
/// Longest staleness window.
pub const STALE_SECS_MAX: u64 = 300;
/// Maximum starting cash or coin mark per exchange.
pub const START_CAPITAL_MAX: f64 = 100_000_000.0;
/// Hard floor for the live per-trade JPY cap.
pub const MAX_TRADE_JPY_MIN: f64 = 100.0;
/// Hard ceiling for the live per-trade JPY cap.
pub const MAX_TRADE_JPY_MAX: f64 = 5_000_000.0;
/// Lowest daily max-loss cap when a cap is set.
pub const DAILY_MAX_LOSS_JPY_MIN: f64 = 10.0;
/// Highest daily max-loss cap when a cap is set.
pub const DAILY_MAX_LOSS_JPY_MAX: f64 = 100_000_000.0;
/// Lowest inventory-skew relaxation.
pub const REBALANCE_SKEW_BPS_MIN: f64 = 0.0;
/// Highest inventory-skew relaxation.
pub const REBALANCE_SKEW_BPS_MAX: f64 = 50.0;
/// Lowest book-age safety buffer.
pub const BOOK_AGE_BUFFER_BPS_MIN: f64 = 0.0;
/// Highest book-age safety buffer.
pub const BOOK_AGE_BUFFER_BPS_MAX: f64 = 20.0;
/// Lowest consecutive-error circuit-breaker threshold.
pub const MAX_CONSECUTIVE_ERRORS_MIN: u32 = 1;
/// Highest consecutive-error circuit-breaker threshold.
pub const MAX_CONSECUTIVE_ERRORS_MAX: u32 = 20;

fn default_max_trade_jpy() -> f64 {
    50_000.0
}

fn default_max_consecutive_errors() -> u32 {
    3
}

fn default_dynamic_sizing() -> bool {
    true
}

fn default_rebalance_skew_bps() -> f64 {
    5.0
}

fn default_hard_leg_first() -> bool {
    true
}

fn default_book_age_buffer_bps_per_100ms() -> f64 {
    0.5
}

fn default_min_trade_jpy() -> f64 {
    DEFAULT_MIN_TRADE_JPY
}

/// Live trading / risk parameters shared by the scanner, paper trader, and UI.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RuntimeSettings {
    /// Target notional in JPY used to walk both books.
    pub trade_size_jpy: f64,
    /// Minimum net spread in basis points required to paper-trade.
    pub min_net_bps: f64,
    /// Fee legs applied by the scanner and paper trader.
    pub fee_mode: FeeMode,
    /// Use Binance's optional 0.075% BNB fee instead of 0.100%.
    pub binance_bnb_discount: bool,
    /// Per-route paper-trade cooldown in milliseconds.
    pub cooldown_ms: u64,
    /// Ignore books older than this many seconds.
    pub stale_secs: u64,
    /// Kill switch: when `true`, the paper trader does not fire.
    pub paper_paused: bool,
    /// Optional daily realized-loss cap in JPY. `None` means unlimited.
    pub daily_max_loss_jpy: Option<f64>,
    /// Starting JPY cash per exchange, applied on Reset Paper.
    pub start_jpy_per_exchange: f64,
    /// Starting coin inventory value in JPY per exchange, applied on Reset Paper.
    pub start_coin_jpy_per_exchange: f64,
    /// Hard per-trade live notional cap.
    #[serde(default = "default_max_trade_jpy")]
    pub max_trade_jpy: f64,
    /// Consecutive exchange-error circuit breaker for live execution.
    #[serde(default = "default_max_consecutive_errors")]
    pub max_consecutive_errors: u32,
    /// Walk books for an optimal clip up to `trade_size_jpy`.
    #[serde(default = "default_dynamic_sizing")]
    pub dynamic_sizing: bool,
    /// Max hurdle relaxation (bps) when a route rebalances inventory. `0` disables skew.
    #[serde(default = "default_rebalance_skew_bps")]
    pub rebalance_skew_bps: f64,
    /// Submit the thinner / slower live leg first as IOC.
    #[serde(default = "default_hard_leg_first")]
    pub hard_leg_first: bool,
    /// Extra hurdle in bps for every 100 ms of book age.
    #[serde(default = "default_book_age_buffer_bps_per_100ms")]
    pub book_age_buffer_bps_per_100ms: f64,
    /// Minimum JPY notional the scanner will quote or execute.
    /// Dynamic sizing skips clips below this floor so live venues do not
    /// reject undersized lots. Existing SQLite JSON without this field
    /// deserializes as [`DEFAULT_MIN_TRADE_JPY`].
    #[serde(default = "default_min_trade_jpy")]
    pub min_trade_jpy: f64,
}

impl Default for RuntimeSettings {
    fn default() -> Self {
        Self {
            trade_size_jpy: 50_000.0,
            min_net_bps: 0.0,
            fee_mode: FeeMode::TakerTaker,
            binance_bnb_discount: false,
            cooldown_ms: 2_500,
            stale_secs: 10,
            paper_paused: false,
            daily_max_loss_jpy: None,
            start_jpy_per_exchange: 500_000.0,
            start_coin_jpy_per_exchange: 500_000.0,
            max_trade_jpy: 50_000.0,
            max_consecutive_errors: 3,
            dynamic_sizing: true,
            rebalance_skew_bps: 5.0,
            hard_leg_first: true,
            book_age_buffer_bps_per_100ms: 0.5,
            min_trade_jpy: DEFAULT_MIN_TRADE_JPY,
        }
    }
}

impl RuntimeSettings {
    /// Seed runtime settings from parsed CLI flags.
    pub fn from_config(config: &Config) -> Self {
        Self {
            trade_size_jpy: config.trade_size_jpy,
            min_net_bps: config.min_net_bps,
            fee_mode: config.fee_mode(),
            binance_bnb_discount: config.binance_bnb_discount,
            cooldown_ms: config.cooldown_ms,
            stale_secs: config.stale_secs,
            paper_paused: false,
            daily_max_loss_jpy: None,
            start_jpy_per_exchange: config.start_jpy_per_exchange,
            start_coin_jpy_per_exchange: config.start_coin_jpy_per_exchange,
            max_trade_jpy: 50_000.0,
            max_consecutive_errors: 3,
            dynamic_sizing: true,
            rebalance_skew_bps: 5.0,
            hard_leg_first: true,
            book_age_buffer_bps_per_100ms: 0.5,
            min_trade_jpy: DEFAULT_MIN_TRADE_JPY,
        }
    }

    /// Effective clip floor: the user minimum, never below [`MIN_CLIP_JPY`].
    pub fn min_clip_jpy(&self) -> f64 {
        if self.min_trade_jpy.is_finite() {
            self.min_trade_jpy.max(MIN_CLIP_JPY)
        } else {
            MIN_CLIP_JPY
        }
    }

    /// Live clip: never larger than the hard cap.
    pub fn live_trade_size_jpy(&self) -> f64 {
        self.trade_size_jpy.min(self.max_trade_jpy)
    }

    /// Minimum net spread as a percent (`min_net_bps / 100`).
    pub fn min_net_pct(&self) -> f64 {
        self.min_net_bps / 100.0
    }

    /// Maker/taker fee fractions for `exchange` × `pair`.
    pub fn fees(&self, exchange: Exchange, pair: Pair) -> FeeSchedule {
        fee_schedule(exchange, pair, self.binance_bnb_discount)
    }

    /// Overlay only the fields the operator passed on the command line.
    pub fn apply_cli_overrides(&mut self, config: &Config, overrides: &CliOverrides) {
        if overrides.trade_size_jpy {
            self.trade_size_jpy = config.trade_size_jpy;
        }
        if overrides.min_net_bps {
            self.min_net_bps = config.min_net_bps;
        }
        if overrides.fee_mode {
            self.fee_mode = config.fee_mode();
        }
        if overrides.binance_bnb_discount {
            self.binance_bnb_discount = config.binance_bnb_discount;
        }
        if overrides.cooldown_ms {
            self.cooldown_ms = config.cooldown_ms;
        }
        if overrides.stale_secs {
            self.stale_secs = config.stale_secs;
        }
        if overrides.start_jpy_per_exchange {
            self.start_jpy_per_exchange = config.start_jpy_per_exchange;
        }
        if overrides.start_coin_jpy_per_exchange {
            self.start_coin_jpy_per_exchange = config.start_coin_jpy_per_exchange;
        }
    }

    /// Validate every field. Returns all problems so the UI can highlight them.
    pub fn validate(&self) -> Result<(), SettingsErrors> {
        let mut errors = SettingsErrors::default();
        check_f64(
            &mut errors,
            "trade_size_jpy",
            self.trade_size_jpy,
            TRADE_SIZE_JPY_MIN,
            TRADE_SIZE_JPY_MAX,
        );
        check_f64(
            &mut errors,
            "min_net_bps",
            self.min_net_bps,
            MIN_NET_BPS_MIN,
            MIN_NET_BPS_MAX,
        );
        if self.cooldown_ms > COOLDOWN_MS_MAX {
            errors.push(
                "cooldown_ms",
                format!("must be between 0 and {COOLDOWN_MS_MAX}"),
            );
        }
        if self.stale_secs < STALE_SECS_MIN || self.stale_secs > STALE_SECS_MAX {
            errors.push(
                "stale_secs",
                format!("must be between {STALE_SECS_MIN} and {STALE_SECS_MAX}"),
            );
        }
        check_f64(
            &mut errors,
            "start_jpy_per_exchange",
            self.start_jpy_per_exchange,
            0.0,
            START_CAPITAL_MAX,
        );
        check_f64(
            &mut errors,
            "start_coin_jpy_per_exchange",
            self.start_coin_jpy_per_exchange,
            0.0,
            START_CAPITAL_MAX,
        );
        if let Some(cap) = self.daily_max_loss_jpy {
            check_f64(
                &mut errors,
                "daily_max_loss_jpy",
                cap,
                DAILY_MAX_LOSS_JPY_MIN,
                DAILY_MAX_LOSS_JPY_MAX,
            );
        }
        check_f64(
            &mut errors,
            "max_trade_jpy",
            self.max_trade_jpy,
            MAX_TRADE_JPY_MIN,
            MAX_TRADE_JPY_MAX,
        );
        if self.max_consecutive_errors < MAX_CONSECUTIVE_ERRORS_MIN
            || self.max_consecutive_errors > MAX_CONSECUTIVE_ERRORS_MAX
        {
            errors.push(
                "max_consecutive_errors",
                format!(
                    "must be between {MAX_CONSECUTIVE_ERRORS_MIN} and {MAX_CONSECUTIVE_ERRORS_MAX}"
                ),
            );
        }
        check_f64(
            &mut errors,
            "rebalance_skew_bps",
            self.rebalance_skew_bps,
            REBALANCE_SKEW_BPS_MIN,
            REBALANCE_SKEW_BPS_MAX,
        );
        check_f64(
            &mut errors,
            "book_age_buffer_bps_per_100ms",
            self.book_age_buffer_bps_per_100ms,
            BOOK_AGE_BUFFER_BPS_MIN,
            BOOK_AGE_BUFFER_BPS_MAX,
        );
        check_f64(
            &mut errors,
            "min_trade_jpy",
            self.min_trade_jpy,
            MIN_CLIP_JPY,
            TRADE_SIZE_JPY_MAX,
        );
        if self.min_trade_jpy.is_finite()
            && self.trade_size_jpy.is_finite()
            && self.min_trade_jpy > self.trade_size_jpy
        {
            errors.push(
                "min_trade_jpy",
                format!(
                    "must be less than or equal to trade_size_jpy ({})",
                    self.trade_size_jpy
                ),
            );
        }
        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors)
        }
    }
}

/// Which runtime flags were passed explicitly on the command line.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CliOverrides {
    /// `--trade-size-jpy` was passed.
    pub trade_size_jpy: bool,
    /// `--min-net-bps` was passed.
    pub min_net_bps: bool,
    /// `--fee-mode` was passed.
    pub fee_mode: bool,
    /// `--binance-bnb-discount` was passed.
    pub binance_bnb_discount: bool,
    /// `--cooldown-ms` was passed.
    pub cooldown_ms: bool,
    /// `--stale-secs` was passed.
    pub stale_secs: bool,
    /// `--start-jpy-per-exchange` was passed.
    pub start_jpy_per_exchange: bool,
    /// `--start-coin-jpy-per-exchange` was passed.
    pub start_coin_jpy_per_exchange: bool,
}

impl CliOverrides {
    /// Inspect clap value sources. Only `CommandLine` counts as an override.
    pub fn from_matches(matches: &ArgMatches) -> Self {
        Self {
            trade_size_jpy: is_cli(matches, "trade_size_jpy"),
            min_net_bps: is_cli(matches, "min_net_bps"),
            fee_mode: is_cli(matches, "fee_mode"),
            binance_bnb_discount: is_cli(matches, "binance_bnb_discount"),
            cooldown_ms: is_cli(matches, "cooldown_ms"),
            stale_secs: is_cli(matches, "stale_secs"),
            start_jpy_per_exchange: is_cli(matches, "start_jpy_per_exchange"),
            start_coin_jpy_per_exchange: is_cli(matches, "start_coin_jpy_per_exchange"),
        }
    }

    /// `true` when at least one runtime flag was passed on the command line.
    pub fn any(&self) -> bool {
        self.trade_size_jpy
            || self.min_net_bps
            || self.fee_mode
            || self.binance_bnb_discount
            || self.cooldown_ms
            || self.stale_secs
            || self.start_jpy_per_exchange
            || self.start_coin_jpy_per_exchange
    }
}

fn is_cli(matches: &ArgMatches, id: &str) -> bool {
    matches.value_source(id) == Some(ValueSource::CommandLine)
}

/// Resolve startup settings: SQLite row, else CLI/config defaults, then CLI overlays.
pub fn resolve_startup_settings(
    config: &Config,
    persisted: Option<RuntimeSettings>,
    overrides: &CliOverrides,
) -> RuntimeSettings {
    let mut settings = persisted.unwrap_or_else(|| RuntimeSettings::from_config(config));
    settings.apply_cli_overrides(config, overrides);
    settings
}

/// One field-level validation problem.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FieldError {
    /// JSON field name.
    pub field: String,
    /// Human-readable reason.
    pub message: String,
}

/// Collection of validation problems returned as HTTP 400 JSON.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SettingsErrors {
    /// Always `false` on the error path.
    pub ok: bool,
    /// Field-level problems.
    pub errors: Vec<FieldError>,
}

impl SettingsErrors {
    fn push(&mut self, field: &str, message: String) {
        self.errors.push(FieldError {
            field: field.to_string(),
            message,
        });
    }

    /// `true` when no problems were recorded.
    pub fn is_empty(&self) -> bool {
        self.errors.is_empty()
    }
}

impl fmt::Display for SettingsErrors {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let joined = self
            .errors
            .iter()
            .map(|e| format!("{}: {}", e.field, e.message))
            .collect::<Vec<_>>()
            .join("; ");
        f.write_str(&joined)
    }
}

impl std::error::Error for SettingsErrors {}

/// Parse a settings JSON object, accepting either a full document or a patch
/// merged onto `current`. Unknown `fee_mode` labels become field errors.
pub fn parse_settings_update(
    body: &Value,
    current: &RuntimeSettings,
) -> Result<RuntimeSettings, SettingsErrors> {
    let mut errors = SettingsErrors::default();
    let obj = match body {
        Value::Object(map) => {
            if let Some(Value::Object(inner)) = map.get("settings") {
                inner
            } else {
                map
            }
        }
        _ => {
            errors.push("body", "expected a JSON object".into());
            return Err(errors);
        }
    };

    let mut next = current.clone();

    if let Some(v) = obj.get("trade_size_jpy") {
        match as_f64(v) {
            Some(n) => next.trade_size_jpy = n,
            None => errors.push("trade_size_jpy", "must be a number".into()),
        }
    }
    if let Some(v) = obj.get("min_net_bps") {
        match as_f64(v) {
            Some(n) => next.min_net_bps = n,
            None => errors.push("min_net_bps", "must be a number".into()),
        }
    }
    if let Some(v) = obj.get("fee_mode") {
        match v.as_str().and_then(FeeMode::parse_label) {
            Some(mode) => next.fee_mode = mode,
            None => errors.push("fee_mode", "must be TakerTaker or MakerTaker".into()),
        }
    }
    if let Some(v) = obj.get("binance_bnb_discount") {
        match v.as_bool() {
            Some(b) => next.binance_bnb_discount = b,
            None => errors.push("binance_bnb_discount", "must be a boolean".into()),
        }
    }
    if let Some(v) = obj.get("cooldown_ms") {
        match as_u64(v) {
            Some(n) => next.cooldown_ms = n,
            None => errors.push("cooldown_ms", "must be a non-negative integer".into()),
        }
    }
    if let Some(v) = obj.get("stale_secs") {
        match as_u64(v) {
            Some(n) => next.stale_secs = n,
            None => errors.push("stale_secs", "must be a positive integer".into()),
        }
    }
    if let Some(v) = obj.get("paper_paused") {
        match v.as_bool() {
            Some(b) => next.paper_paused = b,
            None => errors.push("paper_paused", "must be a boolean".into()),
        }
    }
    if let Some(v) = obj.get("daily_max_loss_jpy") {
        if v.is_null() {
            next.daily_max_loss_jpy = None;
        } else if let Some(n) = as_f64(v) {
            next.daily_max_loss_jpy = Some(n);
        } else {
            errors.push(
                "daily_max_loss_jpy",
                "must be null or a positive number".into(),
            );
        }
    }
    if let Some(v) = obj.get("start_jpy_per_exchange") {
        match as_f64(v) {
            Some(n) => next.start_jpy_per_exchange = n,
            None => errors.push("start_jpy_per_exchange", "must be a number".into()),
        }
    }
    if let Some(v) = obj.get("start_coin_jpy_per_exchange") {
        match as_f64(v) {
            Some(n) => next.start_coin_jpy_per_exchange = n,
            None => errors.push("start_coin_jpy_per_exchange", "must be a number".into()),
        }
    }
    if let Some(v) = obj.get("max_trade_jpy") {
        match as_f64(v) {
            Some(n) => next.max_trade_jpy = n,
            None => errors.push("max_trade_jpy", "must be a number".into()),
        }
    }
    if let Some(v) = obj.get("max_consecutive_errors") {
        match as_u64(v).and_then(|n| u32::try_from(n).ok()) {
            Some(n) => next.max_consecutive_errors = n,
            None => errors.push(
                "max_consecutive_errors",
                "must be a positive integer".into(),
            ),
        }
    }
    if let Some(v) = obj.get("dynamic_sizing") {
        match v.as_bool() {
            Some(b) => next.dynamic_sizing = b,
            None => errors.push("dynamic_sizing", "must be a boolean".into()),
        }
    }
    if let Some(v) = obj.get("rebalance_skew_bps") {
        match as_f64(v) {
            Some(n) => next.rebalance_skew_bps = n,
            None => errors.push("rebalance_skew_bps", "must be a number".into()),
        }
    }
    if let Some(v) = obj.get("hard_leg_first") {
        match v.as_bool() {
            Some(b) => next.hard_leg_first = b,
            None => errors.push("hard_leg_first", "must be a boolean".into()),
        }
    }
    if let Some(v) = obj.get("book_age_buffer_bps_per_100ms") {
        match as_f64(v) {
            Some(n) => next.book_age_buffer_bps_per_100ms = n,
            None => errors.push("book_age_buffer_bps_per_100ms", "must be a number".into()),
        }
    }
    if let Some(v) = obj.get("min_trade_jpy") {
        match as_f64(v) {
            Some(n) => next.min_trade_jpy = n,
            None => errors.push("min_trade_jpy", "must be a number".into()),
        }
    }

    if !errors.is_empty() {
        return Err(errors);
    }
    next.validate()?;
    Ok(next)
}

fn as_f64(v: &Value) -> Option<f64> {
    v.as_f64()
        .or_else(|| v.as_i64().map(|n| n as f64))
        .or_else(|| v.as_u64().map(|n| n as f64))
}

fn as_u64(v: &Value) -> Option<u64> {
    if let Some(n) = v.as_u64() {
        return Some(n);
    }
    if let Some(n) = v.as_i64() {
        return u64::try_from(n).ok();
    }
    v.as_f64().and_then(|n| {
        if n.is_finite() && n >= 0.0 && n.fract() == 0.0 && n <= u64::MAX as f64 {
            Some(n as u64)
        } else {
            None
        }
    })
}

fn check_f64(errors: &mut SettingsErrors, field: &str, value: f64, min: f64, max: f64) {
    if !value.is_finite() || value < min || value > max {
        errors.push(field, format!("must be between {min} and {max}"));
    }
}

/// JSON payload persisted in SQLite, including the pause reason.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PersistedRuntime {
    /// Tunable settings.
    #[serde(flatten)]
    pub settings: RuntimeSettings,
    /// Why paper trading is paused, if it is.
    #[serde(default)]
    pub pause_reason: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn defaults_match_phase1_cli() {
        let d = RuntimeSettings::default();
        assert_eq!(d.trade_size_jpy, 50_000.0);
        assert_eq!(d.min_net_bps, 0.0);
        assert_eq!(d.fee_mode, FeeMode::TakerTaker);
        assert!(!d.binance_bnb_discount);
        assert_eq!(d.cooldown_ms, 2_500);
        assert_eq!(d.stale_secs, 10);
        assert!(!d.paper_paused);
        assert_eq!(d.daily_max_loss_jpy, None);
        assert_eq!(d.start_jpy_per_exchange, 500_000.0);
        assert_eq!(d.start_coin_jpy_per_exchange, 500_000.0);
        assert_eq!(d.max_trade_jpy, 50_000.0);
        assert_eq!(d.max_consecutive_errors, 3);
        assert!(d.dynamic_sizing);
        assert_eq!(d.rebalance_skew_bps, 5.0);
        assert!(d.hard_leg_first);
        assert_eq!(d.book_age_buffer_bps_per_100ms, 0.5);
        assert_eq!(d.min_trade_jpy, 1_500.0);
        d.validate().unwrap();
    }

    #[test]
    fn missing_min_trade_jpy_deserializes_to_default() {
        let json = json!({
            "trade_size_jpy": 50_000.0,
            "min_net_bps": 0.0,
            "fee_mode": "TakerTaker",
            "binance_bnb_discount": false,
            "cooldown_ms": 2500,
            "stale_secs": 10,
            "paper_paused": false,
            "daily_max_loss_jpy": null,
            "start_jpy_per_exchange": 500_000.0,
            "start_coin_jpy_per_exchange": 500_000.0
        });
        let parsed: RuntimeSettings = serde_json::from_value(json).unwrap();
        assert_eq!(parsed.min_trade_jpy, 1_500.0);
        parsed.validate().unwrap();
    }

    #[test]
    fn rejects_min_trade_jpy_below_floor_or_above_trade_size() {
        let too_small = RuntimeSettings {
            min_trade_jpy: 99.0,
            ..RuntimeSettings::default()
        };
        let err = too_small.validate().unwrap_err();
        assert!(err.errors.iter().any(|e| e.field == "min_trade_jpy"));

        let nan = RuntimeSettings {
            min_trade_jpy: f64::NAN,
            ..RuntimeSettings::default()
        };
        assert!(nan.validate().is_err());

        let above_clip = RuntimeSettings {
            trade_size_jpy: 1_000.0,
            min_trade_jpy: 1_500.0,
            ..RuntimeSettings::default()
        };
        let err = above_clip.validate().unwrap_err();
        assert!(err
            .errors
            .iter()
            .any(|e| { e.field == "min_trade_jpy" && e.message.contains("trade_size_jpy") }));

        let ok = RuntimeSettings {
            trade_size_jpy: 1_500.0,
            min_trade_jpy: 1_500.0,
            ..RuntimeSettings::default()
        };
        ok.validate().unwrap();

        let floor = RuntimeSettings {
            trade_size_jpy: 100.0,
            min_trade_jpy: 100.0,
            max_trade_jpy: 100.0,
            ..RuntimeSettings::default()
        };
        floor.validate().unwrap();
    }

    #[test]
    fn rejects_out_of_range_trade_size() {
        let s = RuntimeSettings {
            trade_size_jpy: 10.0,
            ..RuntimeSettings::default()
        };
        let err = s.validate().unwrap_err();
        assert!(err.errors.iter().any(|e| e.field == "trade_size_jpy"));
    }

    #[test]
    fn accepts_yen_100_clips_and_rejects_yen_99() {
        let ok = RuntimeSettings {
            trade_size_jpy: 100.0,
            min_trade_jpy: 100.0,
            max_trade_jpy: 100.0,
            start_jpy_per_exchange: 100.0,
            start_coin_jpy_per_exchange: 1_000.0,
            daily_max_loss_jpy: Some(10.0),
            ..RuntimeSettings::default()
        };
        ok.validate().unwrap();

        let too_small = RuntimeSettings {
            trade_size_jpy: 99.0,
            ..RuntimeSettings::default()
        };
        let err = too_small.validate().unwrap_err();
        assert!(err.errors.iter().any(|e| e.field == "trade_size_jpy"));

        let max_too_small = RuntimeSettings {
            max_trade_jpy: 99.0,
            ..RuntimeSettings::default()
        };
        let err = max_too_small.validate().unwrap_err();
        assert!(err.errors.iter().any(|e| e.field == "max_trade_jpy"));
    }

    #[test]
    fn rejects_non_positive_daily_cap() {
        let zero = RuntimeSettings {
            daily_max_loss_jpy: Some(0.0),
            ..RuntimeSettings::default()
        };
        assert!(zero.validate().is_err());
        let too_small = RuntimeSettings {
            daily_max_loss_jpy: Some(9.0),
            ..RuntimeSettings::default()
        };
        assert!(too_small.validate().is_err());
        let negative = RuntimeSettings {
            daily_max_loss_jpy: Some(-5.0),
            ..RuntimeSettings::default()
        };
        assert!(negative.validate().is_err());
        let ok = RuntimeSettings {
            daily_max_loss_jpy: Some(10_000.0),
            ..RuntimeSettings::default()
        };
        ok.validate().unwrap();
        let floor = RuntimeSettings {
            daily_max_loss_jpy: Some(10.0),
            ..RuntimeSettings::default()
        };
        floor.validate().unwrap();
    }

    #[test]
    fn rejects_out_of_range_phase3_controls() {
        let skew = RuntimeSettings {
            rebalance_skew_bps: 51.0,
            ..RuntimeSettings::default()
        };
        assert!(skew.validate().is_err());
        let buffer = RuntimeSettings {
            book_age_buffer_bps_per_100ms: 21.0,
            ..RuntimeSettings::default()
        };
        assert!(buffer.validate().is_err());
        let ok = RuntimeSettings {
            rebalance_skew_bps: 0.0,
            book_age_buffer_bps_per_100ms: 0.0,
            dynamic_sizing: false,
            hard_leg_first: false,
            ..RuntimeSettings::default()
        };
        ok.validate().unwrap();
    }

    #[test]
    fn cli_override_does_not_wipe_other_persisted_fields() {
        let persisted = RuntimeSettings {
            trade_size_jpy: 80_000.0,
            min_net_bps: 5.0,
            cooldown_ms: 1_000,
            ..RuntimeSettings::default()
        };
        let mut config = crate::config::Config {
            port: 8080,
            bind: "127.0.0.1".into(),
            trade_size_jpy: 120_000.0,
            min_net_bps: 0.0,
            demo: true,
            db_path: "x.sqlite".into(),
            start_jpy_per_exchange: 500_000.0,
            start_coin_jpy_per_exchange: 500_000.0,
            binance_bnb_discount: false,
            fee_mode: "TakerTaker".into(),
            stale_secs: 10,
            cooldown_ms: 2_500,
            live: false,
        };
        let overrides = CliOverrides {
            trade_size_jpy: true,
            ..CliOverrides::default()
        };
        let resolved = resolve_startup_settings(&config, Some(persisted), &overrides);
        assert_eq!(resolved.trade_size_jpy, 120_000.0);
        assert_eq!(resolved.min_net_bps, 5.0);
        assert_eq!(resolved.cooldown_ms, 1_000);
        config.trade_size_jpy = 50_000.0;
        let no_cli =
            resolve_startup_settings(&config, Some(resolved.clone()), &CliOverrides::default());
        assert_eq!(no_cli.trade_size_jpy, 120_000.0);
    }

    #[test]
    fn parse_update_rejects_unknown_fee_mode() {
        let current = RuntimeSettings::default();
        let err = parse_settings_update(&json!({"fee_mode": "Nope"}), &current).unwrap_err();
        assert_eq!(err.errors[0].field, "fee_mode");
    }

    #[test]
    fn parse_update_merges_partial_patch() {
        let current = RuntimeSettings::default();
        let next = parse_settings_update(
            &json!({"min_net_bps": 12.5, "paper_paused": true}),
            &current,
        )
        .unwrap();
        assert_eq!(next.min_net_bps, 12.5);
        assert!(next.paper_paused);
        assert_eq!(next.trade_size_jpy, current.trade_size_jpy);
        assert_eq!(next.min_trade_jpy, current.min_trade_jpy);
    }

    #[test]
    fn parse_update_rejects_min_trade_above_clip() {
        let current = RuntimeSettings::default();
        let err = parse_settings_update(
            &json!({"trade_size_jpy": 1_000.0, "min_trade_jpy": 1_500.0}),
            &current,
        )
        .unwrap_err();
        assert!(err.errors.iter().any(|e| e.field == "min_trade_jpy"));

        let err = parse_settings_update(&json!({"min_trade_jpy": 50.0}), &current).unwrap_err();
        assert!(err.errors.iter().any(|e| e.field == "min_trade_jpy"));
    }
}
