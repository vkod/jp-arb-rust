//! Runtime settings for paper + live trading.
//!
//! Values live in memory, persist to SQLite, and are editable from the Command
//! Deck. `live_armed` is **never** stored: every process boot starts disarmed.

use crate::types::FeeMode;
use anyhow::{bail, Result};
use serde::{Deserialize, Serialize};

/// Hard floor / ceiling for the live per-trade JPY cap.
pub const MAX_TRADE_JPY_MIN: f64 = 1_000.0;
/// Hard ceiling for the live per-trade JPY cap.
pub const MAX_TRADE_JPY_MAX: f64 = 5_000_000.0;

/// Operator-tunable knobs shown in the Settings drawer.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RuntimeSettings {
    /// Clip size used to walk books and size live orders.
    pub trade_size_jpy: f64,
    /// Minimum net spread in basis points.
    pub min_net_bps: f64,
    /// Per-route cooldown in milliseconds.
    pub cooldown_ms: u64,
    /// Daily realized-loss halt (paper + live). Live auto-disarms when breached.
    pub daily_max_loss_jpy: f64,
    /// Hard per-trade live notional cap.
    pub max_trade_jpy: f64,
    /// Consecutive exchange-error circuit breaker.
    pub max_consecutive_errors: u32,
    /// Active fee mode label (`TakerTaker` / `MakerTaker`).
    pub fee_mode: String,
}

impl Default for RuntimeSettings {
    fn default() -> Self {
        Self {
            trade_size_jpy: 50_000.0,
            min_net_bps: 0.0,
            cooldown_ms: 2_500,
            daily_max_loss_jpy: 50_000.0,
            max_trade_jpy: 50_000.0,
            max_consecutive_errors: 3,
            fee_mode: FeeMode::TakerTaker.as_str().into(),
        }
    }
}

impl RuntimeSettings {
    /// Seed from CLI flags.
    pub fn from_cli(
        trade_size_jpy: f64,
        min_net_bps: f64,
        cooldown_ms: u64,
        fee_mode: FeeMode,
    ) -> Self {
        Self {
            trade_size_jpy,
            min_net_bps,
            cooldown_ms,
            fee_mode: fee_mode.as_str().into(),
            ..Self::default()
        }
    }

    /// Reject out-of-range values. Returns a human-readable error.
    pub fn validate(&self) -> Result<()> {
        if !(1_000.0..=10_000_000.0).contains(&self.trade_size_jpy) {
            bail!("trade_size_jpy must be between 1000 and 10000000");
        }
        if !(-100.0..=1_000.0).contains(&self.min_net_bps) {
            bail!("min_net_bps must be between -100 and 1000");
        }
        if !(100..=60_000).contains(&self.cooldown_ms) {
            bail!("cooldown_ms must be between 100 and 60000");
        }
        if !(1_000.0..=50_000_000.0).contains(&self.daily_max_loss_jpy) {
            bail!("daily_max_loss_jpy must be between 1000 and 50000000");
        }
        if !(MAX_TRADE_JPY_MIN..=MAX_TRADE_JPY_MAX).contains(&self.max_trade_jpy) {
            bail!("max_trade_jpy must be between 1000 and 5000000");
        }
        if !(1..=20).contains(&self.max_consecutive_errors) {
            bail!("max_consecutive_errors must be between 1 and 20");
        }
        if FeeMode::parse_label(&self.fee_mode).is_none() {
            bail!("unknown fee_mode");
        }
        Ok(())
    }

    /// Parsed fee mode, defaulting to taker-taker.
    pub fn fee_mode(&self) -> FeeMode {
        FeeMode::parse_label(&self.fee_mode).unwrap_or(FeeMode::TakerTaker)
    }

    /// Minimum net spread as a percent.
    pub fn min_net_pct(&self) -> f64 {
        self.min_net_bps / 100.0
    }

    /// Live clip: never larger than the hard cap.
    pub fn live_trade_size_jpy(&self) -> f64 {
        self.trade_size_jpy.min(self.max_trade_jpy)
    }
}

/// Partial update payload from `POST /api/settings`.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct SettingsPatch {
    /// Optional clip size.
    pub trade_size_jpy: Option<f64>,
    /// Optional hurdle in bps.
    pub min_net_bps: Option<f64>,
    /// Optional cooldown.
    pub cooldown_ms: Option<u64>,
    /// Optional daily loss halt.
    pub daily_max_loss_jpy: Option<f64>,
    /// Optional live per-trade cap.
    pub max_trade_jpy: Option<f64>,
    /// Optional circuit-breaker threshold.
    pub max_consecutive_errors: Option<u32>,
    /// Optional fee mode.
    pub fee_mode: Option<String>,
}

impl RuntimeSettings {
    /// Apply a patch and re-validate.
    pub fn apply_patch(&self, patch: &SettingsPatch) -> Result<Self> {
        let mut next = self.clone();
        if let Some(v) = patch.trade_size_jpy {
            next.trade_size_jpy = v;
        }
        if let Some(v) = patch.min_net_bps {
            next.min_net_bps = v;
        }
        if let Some(v) = patch.cooldown_ms {
            next.cooldown_ms = v;
        }
        if let Some(v) = patch.daily_max_loss_jpy {
            next.daily_max_loss_jpy = v;
        }
        if let Some(v) = patch.max_trade_jpy {
            next.max_trade_jpy = v;
        }
        if let Some(v) = patch.max_consecutive_errors {
            next.max_consecutive_errors = v;
        }
        if let Some(v) = &patch.fee_mode {
            next.fee_mode = v.clone();
        }
        next.validate()?;
        Ok(next)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_validate() {
        RuntimeSettings::default().validate().unwrap();
    }

    #[test]
    fn max_trade_jpy_bounds() {
        let s = RuntimeSettings {
            max_trade_jpy: 999.0,
            ..RuntimeSettings::default()
        };
        assert!(s.validate().is_err());
        let s = RuntimeSettings {
            max_trade_jpy: 5_000_001.0,
            ..RuntimeSettings::default()
        };
        assert!(s.validate().is_err());
        RuntimeSettings::default().validate().unwrap();
    }

    #[test]
    fn consecutive_error_bounds() {
        let s = RuntimeSettings {
            max_consecutive_errors: 0,
            ..RuntimeSettings::default()
        };
        assert!(s.validate().is_err());
        let s = RuntimeSettings {
            max_consecutive_errors: 21,
            ..RuntimeSettings::default()
        };
        assert!(s.validate().is_err());
        RuntimeSettings::default().validate().unwrap();
    }

    #[test]
    fn live_size_is_clamped_to_cap() {
        let s = RuntimeSettings {
            trade_size_jpy: 80_000.0,
            max_trade_jpy: 50_000.0,
            ..RuntimeSettings::default()
        };
        assert!((s.live_trade_size_jpy() - 50_000.0).abs() < 1e-9);
    }
}
