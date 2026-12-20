//! Deterministic in-process venue used by engine and leg-risk tests.
//!
//! No sockets, no HMAC. Behaviour is programmed per venue so a unit test can
//! fill leg 1 and fail leg 2 without racing a mock HTTP server.

use super::{ExecutionVenue, OrderAck, OrderRequest, VenueBalances};
use crate::types::{Exchange, Pair};
use anyhow::{anyhow, Result};
use async_trait::async_trait;
use parking_lot::Mutex;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

/// How the mock should answer `place_order`.
#[derive(Debug, Clone)]
pub enum MockPlaceBehavior {
    /// Fill the entire requested quantity at `price`.
    Fill {
        /// Average fill price.
        price: f64,
    },
    /// Fill `qty` then leave the rest unfilled.
    Partial {
        /// Filled quantity.
        qty: f64,
        /// Average fill price.
        price: f64,
    },
    /// Reject / error the order.
    Fail {
        /// Error message.
        message: String,
    },
    /// Sleep longer than the live timeout.
    Hang,
    /// IOC expired with a zero fill.
    ZeroFill,
}

/// Scriptable execution venue.
#[derive(Clone)]
pub struct MockExecutionVenue {
    inner: Arc<MockInner>,
}

struct MockInner {
    exchange: Exchange,
    balances: Mutex<VenueBalances>,
    behavior: Mutex<MockPlaceBehavior>,
    orders: Mutex<HashMap<String, OrderAck>>,
    placed: Mutex<Vec<OrderRequest>>,
    cancelled: Mutex<Vec<String>>,
    next_id: AtomicU64,
    fetch_error: Mutex<Option<String>>,
}

impl MockExecutionVenue {
    /// Funded mock that fills every order at `price`.
    pub fn filling(exchange: Exchange, jpy: f64, coins: HashMap<String, f64>, price: f64) -> Self {
        let mut balances = VenueBalances::empty(exchange);
        balances.jpy_free = jpy;
        balances.coins = coins;
        Self {
            inner: Arc::new(MockInner {
                exchange,
                balances: Mutex::new(balances),
                behavior: Mutex::new(MockPlaceBehavior::Fill { price }),
                orders: Mutex::new(HashMap::new()),
                placed: Mutex::new(Vec::new()),
                cancelled: Mutex::new(Vec::new()),
                next_id: AtomicU64::new(1),
                fetch_error: Mutex::new(None),
            }),
        }
    }

    /// Replace the next place-order behaviour.
    pub fn set_behavior(&self, behavior: MockPlaceBehavior) {
        *self.inner.behavior.lock() = behavior;
    }

    /// Force `fetch_balances` to fail.
    pub fn set_fetch_error(&self, message: Option<String>) {
        *self.inner.fetch_error.lock() = message;
    }

    /// Overwrite free balances.
    pub fn set_balances(&self, balances: VenueBalances) {
        *self.inner.balances.lock() = balances;
    }

    /// Orders submitted so far.
    pub fn placed(&self) -> Vec<OrderRequest> {
        self.inner.placed.lock().clone()
    }

    /// Order ids cancelled so far.
    pub fn cancelled(&self) -> Vec<String> {
        self.inner.cancelled.lock().clone()
    }

    /// Insert a working order so kill-switch tests have something to cancel.
    pub fn track_open_order(&self, ack: OrderAck) {
        self.inner.orders.lock().insert(ack.order_id.clone(), ack);
    }
}

#[async_trait]
impl ExecutionVenue for MockExecutionVenue {
    fn exchange(&self) -> Exchange {
        self.inner.exchange
    }

    async fn fetch_balances(&self) -> Result<VenueBalances> {
        if let Some(err) = self.inner.fetch_error.lock().clone() {
            return Err(anyhow!(err));
        }
        Ok(self.inner.balances.lock().clone())
    }

    async fn place_order(&self, req: &OrderRequest) -> Result<OrderAck> {
        self.inner.placed.lock().push(req.clone());
        let behavior = self.inner.behavior.lock().clone();
        match behavior {
            MockPlaceBehavior::Hang => {
                tokio::time::sleep(Duration::from_secs(30)).await;
                Err(anyhow!("mock hang"))
            }
            MockPlaceBehavior::Fail { message } => Err(anyhow!(message)),
            MockPlaceBehavior::ZeroFill => {
                let id = self.inner.next_id.fetch_add(1, Ordering::Relaxed);
                let ack = OrderAck {
                    exchange: self.inner.exchange,
                    order_id: format!("mock-{}-{id}", self.inner.exchange.short_name()),
                    pair: req.pair,
                    side: req.side,
                    status: "EXPIRED".into(),
                    requested_qty: req.qty,
                    filled_qty: 0.0,
                    avg_price: 0.0,
                };
                self.inner
                    .orders
                    .lock()
                    .insert(ack.order_id.clone(), ack.clone());
                Ok(ack)
            }
            MockPlaceBehavior::Fill { price } => {
                let id = self.inner.next_id.fetch_add(1, Ordering::Relaxed);
                let ack = OrderAck {
                    exchange: self.inner.exchange,
                    order_id: format!("mock-{}-{id}", self.inner.exchange.short_name()),
                    pair: req.pair,
                    side: req.side,
                    status: "FILLED".into(),
                    requested_qty: req.qty,
                    filled_qty: req.qty,
                    avg_price: price,
                };
                self.inner
                    .orders
                    .lock()
                    .insert(ack.order_id.clone(), ack.clone());
                Ok(ack)
            }
            MockPlaceBehavior::Partial { qty, price } => {
                let id = self.inner.next_id.fetch_add(1, Ordering::Relaxed);
                let ack = OrderAck {
                    exchange: self.inner.exchange,
                    order_id: format!("mock-{}-{id}", self.inner.exchange.short_name()),
                    pair: req.pair,
                    side: req.side,
                    status: "PARTIALLY_FILLED".into(),
                    requested_qty: req.qty,
                    filled_qty: qty,
                    avg_price: price,
                };
                self.inner
                    .orders
                    .lock()
                    .insert(ack.order_id.clone(), ack.clone());
                Ok(ack)
            }
        }
    }

    async fn cancel_order(&self, _pair: Pair, order_id: &str) -> Result<()> {
        self.inner.cancelled.lock().push(order_id.to_string());
        if let Some(order) = self.inner.orders.lock().get_mut(order_id) {
            order.status = "CANCELED".into();
        }
        Ok(())
    }

    async fn fetch_order(&self, pair: Pair, order_id: &str) -> Result<OrderAck> {
        self.inner
            .orders
            .lock()
            .get(order_id)
            .cloned()
            .ok_or_else(|| anyhow!("mock order {order_id} on {pair} not found"))
    }
}
