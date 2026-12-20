# Learning guide: M³ (Money Making Machine)

This guide is written for a senior engineer who already ships production systems, but is new to **either** crypto market microstructure **or** Rust. **M³ (Money Making Machine)** is the worked example: a Japan crypto arbitrage scanner whose crate remains `jp-arb-rust`. Every type and task mentioned here exists under `src/`.

---

## Part 1 — Crypto arbitrage mechanics

### 1.1 What “cross-exchange arb” actually is

The textbook picture is: BTC is ¥7,550,000 on venue A and ¥7,560,000 on venue B, so you buy A and sell B and pocket the difference.

The executable picture is stricter:

1. You must **lift asks** on A (you pay the ask, not the mid).
2. You must **hit bids** on B (you receive the bid).
3. Both books have **finite size**. A ¥50,000 clip may walk several levels.
4. Both venues charge **fees**. Some maker fees are **negative** (rebates).
5. The two legs have to complete **while the gap still exists**.

If any of those five is ignored, a “0.13% spread” on a ticker page is usually a loss after you trade.

### 1.2 Pre-funded inventory vs transfers

Japan spot venues do not share a matching engine. Moving BTC from GMO to bitbank means:

- withdraw on GMO,
- wait for confirmations,
- deposit on bitbank,
- hope the spread still exists (it will not).

Phase 1 therefore models the only latency-realistic path: **pre-funded inventory**.

Each paper exchange starts with:

- virtual JPY cash (default ¥500,000),
- virtual coin inventory marked at roughly another ¥500,000.

A fill is simultaneous:

- Buy venue: JPY down, coin up.
- Sell venue: coin down, JPY up.

No chain transfer is simulated, because a transfer is a different trade (and a slower one). After many fills, one venue runs out of JPY and another runs out of coin. The dashboard flags `rebalance` when that happens. Real desks periodically rebalance inventory; they do not pretend the inventory is infinite.

### 1.3 Fee hurdles and maker rebates

A round trip pays two fees. On a taker-taker path that is often ~0.10% + ~0.10% = 0.20% before you have earned a yen. That is why the matrix is painted **net of fees**, not gross.

Phase 1 fee schedule (fractions of notional):

| Venue | Pair | Maker | Taker |
| --- | --- | --- | --- |
| Binance Japan | all | 0.100% (0.075% with `--binance-bnb-discount`) | same |
| GMO Coin | BTC/ETH/XRP | **−0.01% rebate** | 0.05% |
| GMO Coin | SOL/DOGE | **−0.03% rebate** | 0.09% |
| bitbank | BTC/JPY | 0.00% | 0.10% |
| bitbank | other JPY | **−0.02% rebate** | 0.12% |
| Coincheck | BTC/ETH/XRP/SOL/DOGE | 0.00% | 0.00% |

Sign convention in `src/config.rs`:

```text
buy_cash_out  = notional * (1 + buy_fee)   // rebate reduces cash spent
sell_cash_in  = notional * (1 - sell_fee)  // rebate increases cash received
```

If you `abs()` the maker fee “because fees are costs”, you will hide real edge on GMO and bitbank. The tests lock the sign.

**Taker-taker** means both legs take liquidity (lift ask, hit bid).  
**Maker-taker** in this scanner means: buy as maker (post a bid, pay maker / earn rebate), sell as taker. Maker fills are **not guaranteed** in live markets; Phase 1 paper-fills them anyway so you can see how much the rebate moves the hurdle. Treat maker-taker paper P&L as an upper bound.

### 1.4 Order-book depth and slippage

Top of book is one price and one size. VWAP walks the book:

```text
buy 2.0 ETH with asks 1.0 @ 101 and 2.0 @ 102
  → 1.0*101 + 1.0*102 = 203 JPY notional
  → VWAP = 101.5   (worse than the displayed 101 ask)
```

`src/orderbook.rs` implements:

- `effective_buy_price(qty)` — walk asks,
- `effective_sell_price(qty)` — walk bids,
- `buy_for_jpy(budget)` — spend a JPY clip, return the base quantity.

The scanner spends `--trade-size-jpy` on the buy venue, then sells **that same quantity** on the sell venue. If either book cannot fill the clip, `depth_ok = false` and the paper trader refuses the route. A fat top-of-book spread with 0.001 BTC of size is not a ¥50,000 opportunity.

### 1.5 Staleness

A frozen book is more dangerous than a missing book: it prints phantom arbs against a live venue. Every snapshot carries `updated_at`. `src/arb.rs` drops any route whose buy or sell book is older than the live `stale_secs` setting (CLI default 10). Changing that value in the Command Deck takes effect on the next scan.

### 1.6 Why paper P&L is not “free money”

Even with zero fees (Coincheck), you still face:

- inventory drift (you accumulate coin on the cheap venue),
- clip size vs depth,
- last-look / matching latency (not modelled in Phase 1),
- the fact that a public book is not a firm quote.

Paper mode exists so you can watch those effects without sending an order.

---

## Part 2 — Rust architecture of this crate

### 2.1 Why Rust for market data

A scanner is a classic low-latency pipeline: parse JSON, update a book, quote N² routes, decide. Rust helps because:

- **No GC pauses** on the book-update path.
- **Ownership** makes it obvious who may mutate a book.
- **Tokio** gives you thousands of cheap tasks (four sockets + scanner + publisher + N browsers) on a handful of OS threads.
- A single static binary serves the UI (`include_str!`), so deployment is `scp` + run.

You do not need unsafe code for this. The hot path is ordinary safe Rust.

### 2.2 Crate layout

`src/main.rs` is thin: parse `Config`, inspect which flags were passed on the command line, build `AppState` (SQLite settings + CLI overlays), `Engine::spawn()`, `web::serve()`.

Library modules are documented with `//!` (module) and `///` (item) comments. `cargo doc --open` is a reasonable way to read the crate.

### 2.3 Ownership and the shared book map

Live books live in `BookSink`:

```rust
books: RwLock<HashMap<(Exchange, Pair), OrderBookEngine>>
```

- Feed tasks **write** after each snapshot/diff.
- The scanner **reads**, clones snapshots, and drops the lock before doing VWAP math.

`parking_lot::RwLock` is used because it is simple and fast; `std::sync::RwLock` would also work. The important rule: **do not hold the lock across `.await`**. The scanner copies the map, then computes.

`AppState` is `Clone` because it is an `Arc` inside. Axum handlers, feed tasks, and the publisher all own a clone of the same state. That is shared ownership, not a global.

### 2.4 Tokio tasks

`Engine::spawn` starts:

| Task | Job |
| --- | --- |
| 4× `run_with_reconnect` (or 1× demo) | Own a venue socket |
| scanner | Quote routes, maybe paper-trade |
| publisher | Broadcast dashboard JSON every 300 ms |
| Axum | HTTP + `/ws` |

Each feed is isolated. A Coincheck parse error cannot poison the GMO book. Reconnect uses exponential backoff (1s, 2s, … 30s).

### 2.5 `watch` vs `broadcast`

Two channel types, two jobs:

- `tokio::sync::watch` — **latest** book generation. The scanner only cares that *something* changed. Slow consumers skip intermediate ticks. Perfect for “books updated”.
- `tokio::sync::broadcast` — **every** dashboard frame. Each browser `/ws` session holds a receiver. A lagged browser skips frames rather than stalling the publisher.

If you used `mpsc` from every feed into the scanner, you would have to merge four producers and handle back-pressure. `watch` on a generation counter is the smaller design.

### 2.6 Traits without extra crates (feeds) and `async-trait` (execution)

`ExchangeFeed` is a trait so the engine can spawn `Arc<dyn ExchangeFeed>`:

```rust
fn run<'a>(&'a self, sink: BookSink)
    -> Pin<Box<dyn Future<Output = Result<()>> + Send + 'a>>;
```

That boxed future is what the `async-trait` crate would generate. Writing it by hand keeps the market-data path explicit.

Phase 2's `ExecutionVenue` uses `#[async_trait]` because the private REST surface has several async methods (`fetch_balances`, `place_order`, `cancel_order`, `fetch_order`). The macro rewrites each `async fn` into the same `Pin<Box<dyn Future + Send>>` shape, which is what lets the live executor hold `HashMap<Exchange, Arc<dyn ExecutionVenue>>` and swap in `MockExecutionVenue` for tests.

Demo mode does **not** go through the feed trait; `DemoFeed::run` is a single task that publishes all venues. Same `BookSink`, same scanner.

### 2.7 The order book as a sorted map

Prices are stored as integer ticks (`price * 1_000_000`) in a `BTreeMap`. Floats do not implement `Ord` (NaN), and integer keys make best-bid / best-ask iteration trivial:

- asks: `map.iter()` (lowest first),
- bids: `map.iter().rev()` (highest first).

Diffs with quantity `0` delete a level — that is Coincheck’s wire format.

### 2.8 Paper trader invariants

`PaperEngine::try_execute`:

1. Reject incomplete depth or net below `--min-net-bps`.
2. Enforce a per-route cooldown so one lingering tick is not counted 20 times.
3. Check JPY on the buy venue and coin on the sell venue.
4. Apply fee-aware cash legs.
5. Record realized P&L as `sell_cash_in - buy_cash_out`.

If marks have not moved, mark-to-market equity change equals realized P&L. The unit test asserts that conservation property.

### 2.9 SQLite with zero system libraries

```toml
rusqlite = { version = "0.32", features = ["bundled"] }
```

`bundled` compiles the SQLite C amalgamation into the crate. Windows and Linux CI boxes do not need `libsqlite3-dev`. The `Store` wraps `Connection` in a `Mutex` because rusqlite connections are `Send` but not `Sync`.

Opportunities are rate-limited (one insert per route per 2 seconds). Snapshots of the full matrix land every 5 seconds so you can study multi-day spread history later.

The same database also stores a single `runtime_settings` row: JSON for the live controls plus `updated_at_ms`. On startup the engine loads that row when it exists, otherwise it uses CLI defaults. An explicit command-line flag (`clap` `ValueSource::CommandLine`) overlays only that field and is saved back, so operators can still bump `--trade-size-jpy` without wiping a persisted fee mode or daily loss cap.

### 2.10 Serving the UI from the binary

```rust
const INDEX_HTML: &str = include_str!("static/index.html");
```

Axum serves `/`, `/styles.css`, `/i18n.js`, `/app.js`, REST, and `/ws`. The browser paints from WebSocket frames; `/api/state` is the same JSON for curl and tests. UI language is chosen in the browser (`ja` when the first preferred language is Japanese) and does not change API field names.

Bind address defaults to `0.0.0.0` so the dashboard is reachable in containers; the port defaults to 8080.

### 2.11 How to read the code in order

1. `src/types.rs` — vocabulary.
2. `src/orderbook.rs` + its tests — VWAP.
3. `src/config.rs` — fees and rebates.
4. `src/settings.rs` — live controls, validation, CLI overlay.
5. `src/arb.rs` — one route quote.
6. `src/paper.rs` — inventory accounting.
7. `src/exchanges/demo.rs` — books without the network.
8. `src/engine.rs` — how tasks meet, and how settings hot-reload.
9. `src/web/mod.rs` — how the browser meets the engine.
10. Live feeds last: each venue is a different wire protocol around the same `BookSink`.
11. `src/credentials.rs` + `src/execution/` — env keys and HMAC adapters.
12. `src/live.rs` — arming, kill switch, concurrent legs, unhedged halt.

### 2.12 HMAC request signing

Every private venue in this crate authenticates with **HMAC-SHA256** and a hex digest. The shared primitive is `execution::sign::hmac_sha256_hex`. The *message* is venue-specific:

| Venue | Signed payload | Auth headers |
| --- | --- | --- |
| Binance Japan | query string including `timestamp` and `recvWindow` | `X-MBX-APIKEY` + `signature=` |
| GMO Coin | `timestamp + METHOD + path + body` | `API-KEY`, `API-TIMESTAMP`, `API-SIGN` |
| bitbank | GET: `nonce + /v1/path?query` · POST: `nonce + json_body` | `ACCESS-KEY`, `ACCESS-NONCE`, `ACCESS-SIGNATURE` |
| Coincheck | `nonce + full_url + body` | `ACCESS-KEY`, `ACCESS-NONCE`, `ACCESS-SIGNATURE` |

Two rules keep signatures valid:

1. **Sign the exact bytes you send.** GMO, bitbank, and Coincheck POST a JSON string that was serialized once; the same string is both the HMAC body and the HTTP body.
2. **Never log the secret.** Credential `Debug` impls redact keys.

Each adapter accepts an injectable `base_url`, so unit tests point at a local Axum mock and recompute the expected HMAC from the captured timestamp/nonce.

### 2.13 Double-lock arming and the kill switch

`--live` is necessary but not sufficient. The process always boots with `live_armed = false`. Arming requires the `--live` flag, `POST /api/live/arm` with `{ "confirm": "ARM_LIVE" }`, and at least two venues with configured keys. `live_armed` is **never** written to SQLite.

`POST /api/live/kill` clears the arm bit, records a `kill_reason`, and best-effort cancels every tracked working order.

### 2.14 Leg-risk engineering

The live executor submits both legs with `tokio::join!` and a 5-second per-leg timeout. If one side fills and the other rejects, times out, or under-fills, the outcome is `UNHEDGED_LEG`. The engine **auto-disarms**, writes the exact fill quantities to `live_executions`, and raises a persistent red banner.

A consecutive-error counter trips at `max_consecutive_errors`. When `daily_max_loss_jpy` is set, live realized P&L is checked against that cap as well.

### 2.15 Exercises

1. Change trade size from ¥50,000 to ¥500,000 in **Settings** (or `--trade-size-jpy`) and watch `depth_ok` flip on thinner books.
2. Toggle Maker-Taker on the dashboard and compare GMO buy routes — the rebate should lift net %.
3. Run `--demo`, wait for a paper fill, then `POST /api/paper/reset` and confirm equity returns to start.
4. Stop your network, restart without `--demo`, and watch feeds go red and reconnect with backoff.
5. Open `jp-arb.sqlite` and `SELECT pair, net_pct, ts FROM spread_snapshots ORDER BY id DESC LIMIT 20`.
6. Pause paper from the top bar, confirm fills stop, then `SELECT settings_json FROM runtime_settings` and restart — the pause should still be on.
7. Set a tiny daily max-loss cap, force a losing paper clip in `--demo` with a negative `min_net_bps`, and watch the deck auto-pause with a `pause_reason`.
8. Start with `--live` and no keys, try Arm Live, and confirm the API rejects the request.
9. Run `cargo test unhedged_leg_auto_disarms_and_alerts` and inspect the `UNHEDGED_LEG` row.

Phase 2 can place real orders. Treat every arm as a production change: trade-only keys, small `max_trade_jpy`, and the kill switch within reach.
