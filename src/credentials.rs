//! Environment-only exchange credentials.
//!
//! API keys and secrets are loaded from process environment variables (and an
//! optional `.env` file at startup). They are **never** written to SQLite,
//! never returned by `/api/*` or `/ws`, and [`Debug`] redacts every secret.

use crate::types::Exchange;
use std::collections::HashMap;
use std::env;
use std::fmt;

/// Default REST bases used when the optional `*_BASE_URL` override is absent.
pub const DEFAULT_BINANCE_BASE_URL: &str = "https://api.binance.com";
/// GMO Coin private REST root.
pub const DEFAULT_GMO_BASE_URL: &str = "https://api.coin.z.com/private";
/// bitbank private REST root.
pub const DEFAULT_BITBANK_BASE_URL: &str = "https://api.bitbank.cc";
/// Coincheck REST root.
pub const DEFAULT_COINCHECK_BASE_URL: &str = "https://coincheck.com";

/// Load `.env` if present. Missing file is not an error.
pub fn load_dotenv() {
    let _ = dotenvy::dotenv();
}

/// One venue's API credentials. Secrets must never be logged.
#[derive(Clone)]
pub struct ExchangeCredentials {
    /// Venue these keys belong to.
    pub exchange: Exchange,
    /// Public API key / access key.
    pub api_key: String,
    /// HMAC secret.
    pub api_secret: String,
    /// REST base URL (overrideable for mock servers).
    pub base_url: String,
}

impl fmt::Debug for ExchangeCredentials {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ExchangeCredentials")
            .field("exchange", &self.exchange)
            .field("api_key", &redact(&self.api_key))
            .field("api_secret", &"***")
            .field("base_url", &self.base_url)
            .finish()
    }
}

impl ExchangeCredentials {
    /// `true` when both key and secret are non-empty.
    pub fn is_complete(&self) -> bool {
        !self.api_key.trim().is_empty() && !self.api_secret.trim().is_empty()
    }
}

/// Per-venue credential map. Unconfigured venues are simply absent.
#[derive(Clone, Default)]
pub struct CredentialStore {
    inner: HashMap<Exchange, ExchangeCredentials>,
}

impl fmt::Debug for CredentialStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CredentialStore")
            .field("configured", &self.configured_exchanges())
            .finish()
    }
}

impl CredentialStore {
    /// Empty store (paper-only process).
    pub fn empty() -> Self {
        Self::default()
    }

    /// Read standard env vars for all four venues.
    pub fn from_env() -> Self {
        let mut store = Self::empty();
        store.insert_from_env(
            Exchange::BinanceJapan,
            "BINANCE_API_KEY",
            "BINANCE_API_SECRET",
            "BINANCE_BASE_URL",
            DEFAULT_BINANCE_BASE_URL,
        );
        store.insert_from_env(
            Exchange::GmoCoin,
            "GMO_API_KEY",
            "GMO_API_SECRET",
            "GMO_BASE_URL",
            DEFAULT_GMO_BASE_URL,
        );
        store.insert_from_env(
            Exchange::Bitbank,
            "BITBANK_API_KEY",
            "BITBANK_API_SECRET",
            "BITBANK_BASE_URL",
            DEFAULT_BITBANK_BASE_URL,
        );
        store.insert_from_env(
            Exchange::Coincheck,
            "COINCHECK_API_KEY",
            "COINCHECK_API_SECRET",
            "COINCHECK_BASE_URL",
            DEFAULT_COINCHECK_BASE_URL,
        );
        store
    }

    /// Insert credentials (used by tests and [`CredentialStore::from_env`]).
    pub fn insert(&mut self, creds: ExchangeCredentials) {
        if creds.is_complete() {
            self.inner.insert(creds.exchange, creds);
        }
    }

    /// Credentials for `exchange`, if configured.
    pub fn get(&self, exchange: Exchange) -> Option<&ExchangeCredentials> {
        self.inner.get(&exchange)
    }

    /// `true` when this venue has both key and secret.
    pub fn is_configured(&self, exchange: Exchange) -> bool {
        self.inner.contains_key(&exchange)
    }

    /// Venues with complete credentials, in dashboard order.
    pub fn configured_exchanges(&self) -> Vec<Exchange> {
        Exchange::ALL
            .iter()
            .copied()
            .filter(|ex| self.is_configured(*ex))
            .collect()
    }

    /// How many venues have keys.
    pub fn configured_count(&self) -> usize {
        self.inner.len()
    }

    fn insert_from_env(
        &mut self,
        exchange: Exchange,
        key_var: &str,
        secret_var: &str,
        base_var: &str,
        default_base: &str,
    ) {
        let api_key = env::var(key_var).unwrap_or_default();
        let api_secret = env::var(secret_var).unwrap_or_default();
        if api_key.trim().is_empty() || api_secret.trim().is_empty() {
            return;
        }
        let base_url = env::var(base_var)
            .ok()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| default_base.to_string());
        self.insert(ExchangeCredentials {
            exchange,
            api_key,
            api_secret,
            base_url: trim_slash(&base_url),
        });
    }
}

fn trim_slash(url: &str) -> String {
    url.trim().trim_end_matches('/').to_string()
}

fn redact(value: &str) -> String {
    if value.is_empty() {
        return String::new();
    }
    if value.len() <= 4 {
        return "***".into();
    }
    format!("{}…***", &value[..2])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debug_redacts_secrets() {
        let creds = ExchangeCredentials {
            exchange: Exchange::GmoCoin,
            api_key: "public-key-value".into(),
            api_secret: "super-secret-value".into(),
            base_url: DEFAULT_GMO_BASE_URL.into(),
        };
        let rendered = format!("{creds:?}");
        assert!(!rendered.contains("super-secret-value"));
        assert!(!rendered.contains("public-key-value"));
        assert!(rendered.contains("***"));
        let store = {
            let mut s = CredentialStore::empty();
            s.insert(creds);
            s
        };
        let rendered = format!("{store:?}");
        assert!(!rendered.contains("super-secret-value"));
    }

    #[test]
    fn incomplete_keys_are_ignored() {
        let mut store = CredentialStore::empty();
        store.insert(ExchangeCredentials {
            exchange: Exchange::Bitbank,
            api_key: "only-key".into(),
            api_secret: "".into(),
            base_url: DEFAULT_BITBANK_BASE_URL.into(),
        });
        assert_eq!(store.configured_count(), 0);
    }
}
