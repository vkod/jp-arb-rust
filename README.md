# M³ (Money Making Machine)

**M³ (Money Making Machine)** is a Japan crypto arbitrage scanner, paper trader, and live **Command Deck** dashboard — all in one Rust binary (`jp-arb-rust`).

Phase 1 streams **public** order books from four FSA-registered Japanese exchanges, walks real depth (VWAP) for a configurable JPY clip, subtracts exact maker/taker fees (including negative maker rebates), and paper-trades any route that clears the hurdle.

Phase 2 adds **authenticated** balance polling and optional live IOC/market execution for Binance Japan, GMO Coin, bitbank, and Coincheck. Live routing is behind a **double-lock**: the process must be started with `--live`, and the operator must still arm trading from the UI (`ARM_LIVE`). Every boot starts **DISARMED**.

## Quickstart

### Linux / macOS

```bash
# Live public feeds (needs outbound HTTPS/WSS)
cargo run --release

# Offline deterministic demo (always works, even without exchange reachability)
cargo run --release -- --demo

# Live-capable process (still boots DISARMED / paper until you arm from the UI)
cp .env.example .env   # then fill in keys for ≥2 venues
cargo run --release -- --live
```

Open [http://localhost:8080](http://localhost:8080).

### Windows (PowerShell)

```powershell
cargo run --release
# or
cargo run --release -- --demo
```

Then open [http://localhost:8080](http://localhost:8080).

Requires **Rust 1.85+** (`rustc --version`). SQLite is compiled in (`rusqlite` + `bundled`), so you do **not** need a system `libsqlite3` on Windows or Linux. You do need a C compiler (`build-essential` on Debian/Ubuntu, Visual Studio Build Tools on Windows) because the bundled SQLite amalgamation is C.

### Useful flags

| Flag | Default | Meaning |
| --- | --- | --- |
| `--port` | `8080` (or `PORT`) | Dashboard / API port |
| `--trade-size-jpy` | `50000` | Clip size used to walk both books (runtime floor ¥100) |
| `--min-net-bps` | `0` | Paper-trade hurdle in basis points (`1 bp = 0.01%`) |
| `--demo` | off | Synthetic books, no exchange sockets |
| `--live` | off | Load the live executor. Process still boots **DISARMED** |
| `--db-path` | `jp-arb.sqlite` | Opportunity / trade / snapshot / live-execution history |
| `--binance-bnb-discount` | off | Use Binance 0.075% instead of 0.100% |
| `--fee-mode` | `TakerTaker` | `TakerTaker` or `MakerTaker` |
| `--cooldown-ms` | `2500` | Per-route paper-trade cooldown |
| `--stale-secs` | `10` | Drop books older than this many seconds |
| `--start-jpy-per-exchange` | `500000` | Starting paper JPY cash per venue |
| `--start-coin-jpy-per-exchange` | `500000` | Starting paper coin value per venue |

```bash
cargo run --release -- --demo --port 8080 --trade-size-jpy 50000 --min-net-bps 0 --db-path jp-arb.sqlite
```

Runtime flags seed the process. After the first start, the Command Deck **Live Controls** persist in SQLite and hot-reload without a restart. An explicit CLI flag on a later start still overrides that one field and is written back, leaving the other persisted values intact.

## Credentials (env only)

Copy [`.env.example`](.env.example) to `.env`. The optional file is loaded at startup. Keys are **never** written to SQLite, never returned by `/api/*` or `/ws`, and never logged (`Debug` redacts secrets).

| Variable | Required for live venue | Default / notes |
| --- | --- | --- |
| `BINANCE_API_KEY` / `BINANCE_API_SECRET` | Binance Japan | optional `BINANCE_BASE_URL` (default `https://api.binance.com`) |
| `GMO_API_KEY` / `GMO_API_SECRET` | GMO Coin | optional `GMO_BASE_URL` (default `https://api.coin.z.com/private`) |
| `BITBANK_API_KEY` / `BITBANK_API_SECRET` | bitbank | optional `BITBANK_BASE_URL` (default `https://api.bitbank.cc`) |
| `COINCHECK_API_KEY` / `COINCHECK_API_SECRET` | Coincheck | optional `COINCHECK_BASE_URL` (default `https://coincheck.com`) |

Authenticated balance polling starts when a venue's keys are present. Live orders fire only after `--live` **and** a successful arm.

## What you get

- Live L2 books for `BTC/JPY`, `ETH/JPY`, `XRP/JPY`, `SOL/JPY`, `DOGE/JPY`, `ADA/JPY`, `LINK/JPY`, `AVAX/JPY`, `LTC/JPY`, and `SUI/JPY` on Binance Japan, GMO Coin, bitbank, and Coincheck. Each feed subscribes only to pairs that venue actually lists.
- Cross-exchange **Buy(ExA) → Sell(ExB)** matrix, colour-coded after fees.
- Paper portfolio pre-funded with virtual JPY + coin on every venue.
- Command Deck UI served by Axum, with `/ws` snapshots every ~300 ms. Japanese UI loads automatically when the browser's first preferred language is Japanese (`?lang=ja` / `?lang=en` or the EN / 日本語 toggle also work).
- Live **Settings** drawer and **Pause / Resume Paper** kill switch. Trade size, hurdle, fee mode, BNB discount, cooldown, staleness, daily max-loss cap, and paper start capital apply immediately and survive restarts.
- REST: `/api/state`, `/api/opportunities`, `/api/trades`, `/api/health`, `POST /api/paper/reset`, `GET/PUT/POST /api/settings`, `POST /api/settings/reset`, `POST /api/paper/pause`.
- Live: `POST /api/live/arm`, `POST /api/live/disarm`, `POST /api/live/kill`, `GET /api/live/orders`, `POST /api/live/sync-balances`.

## Live controls

Open the dashboard and click **Settings**. The slide-over is grouped into:

| Section | Controls |
| --- | --- |
| Execution | Trade size ¥, min net spread (bps), fee mode, Binance BNB 25% discount |
| Timing & Safety | Paper pause/resume, daily max loss cap ¥, max trade ¥, max consecutive errors, cooldown ms, stale book timeout |
| Paper Capital | Starting JPY / exchange and starting coin value / exchange (applied on **Reset paper**) |

**Apply & Save** validates in the browser and on the server, writes `runtime_settings` in SQLite, and broadcasts the new values over `/ws` so every open tab stays in sync. If today's realized paper P&L (JST calendar day) falls to `-daily_max_loss_jpy` or below, the engine pauses paper trading, persists the pause, and shows the `pause_reason` on the Command Deck.

## Architecture

```
exchanges/*  --books-->  BookSink (RwLock)
                            |
                         arb scanner  --opps-->  paper trader
                            |                       |
                         SQLite <-------------------+
                            |
                      dashboard snapshot --broadcast--> /ws + /api/state
```

| Path | Role |
| --- | --- |
| `src/config.rs` | CLI + fee schedule |
| `src/settings.rs` | Live runtime controls + validation |
| `src/types.rs` | Domain types |
| `src/orderbook.rs` | Sorted books + VWAP fills |
| `src/exchanges/` | Venue feeds + `--demo` |
| `src/credentials.rs` | Env-only API keys |
| `src/execution/` | HMAC-signed private REST + mock venue |
| `src/arb.rs` | Route scanner + live staleness guard |
| `src/paper.rs` | Pre-funded inventory simulator |
| `src/live.rs` | Double-lock arming, kill switch, leg-risk |
| `src/storage.rs` | SQLite history + persisted runtime settings + `live_executions` |
| `src/engine.rs` | Tokio tasks + hot-reload |
| `src/web/` | Axum + embedded Command Deck |

Read [`docs/LEARNING_GUIDE.md`](docs/LEARNING_GUIDE.md) for the arbitrage mechanics and the Rust concurrency model. Tokyo deploys: [`docs/DEPLOY_AWS_TOKYO.md`](docs/DEPLOY_AWS_TOKYO.md).

## Public endpoints (no keys)

| Venue | WebSocket | REST bootstrap |
| --- | --- | --- |
| Binance Japan | `wss://stream.binance.com:9443/stream?streams=…@depth20@100ms` (falls back to `data-stream.binance.vision`, then REST) | `https://data-api.binance.vision/api/v3/depth` |
| GMO Coin | `wss://api.coin.z.com/ws/public/v1` | `https://api.coin.z.com/public/v1/orderbooks?symbol=BTC_JPY` |
| bitbank | Socket.IO v4 `wss://stream.bitbank.cc/socket.io/?EIO=4&transport=websocket` | `https://public.bitbank.cc/btc_jpy/depth` |
| Coincheck | Tries `wss://stream.coincheck.com`, then public `wss://ws-api.coincheck.com/` | `https://coincheck.com/api/order_books?pair=btc_jpy` |

## Safety notice

**Without `--live`, this process never submits an order.** Even with `--live`, it boots in **PAPER MODE / DISARMED**. Arming requires typing `ARM_LIVE` in the Command Deck (or `POST /api/live/arm` with `{ "confirm": "ARM_LIVE" }`) and at least two venues with keys. `live_armed` is never restored across restarts.

The red **KILL SWITCH** immediately disarms, records a reason, and best-effort cancels tracked open orders. An unhedged leg, `max_consecutive_errors` exchange failures, or a breach of `daily_max_loss_jpy` also auto-disarms and raises a loud banner. Live clip size is checked against `max_trade_jpy` (default ¥50,000).

This is real-money software. Cross-exchange arb still carries inventory, operational, latency, and venue risk. Partial fills can leave you long or short a coin. Use trade-only API keys, IP allow-lists, and size you can afford to lose. Spreads on screen are research output, not trade advice. Do not treat paper P&L as a forecast.

## Tests

```bash
cargo test
cargo clippy --all-targets -- -D warnings
cargo build --release
```
