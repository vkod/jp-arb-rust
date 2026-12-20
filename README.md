# jp-arb-rust

Japan crypto arbitrage scanner, paper trader, and live **Command Deck** dashboard — all in one Rust binary.

Phase 1 streams **public** order books from four FSA-registered Japanese exchanges, walks real depth (VWAP) for a configurable JPY clip, subtracts exact maker/taker fees (including negative maker rebates), and paper-trades any route that clears the hurdle. **No API keys. No real orders.**

## Quickstart

### Linux / macOS

```bash
# Live public feeds (needs outbound HTTPS/WSS)
cargo run --release

# Offline deterministic demo (always works, even without exchange reachability)
cargo run --release -- --demo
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
| `--trade-size-jpy` | `50000` | Clip size used to walk both books |
| `--min-net-bps` | `0` | Paper-trade hurdle in basis points (`1 bp = 0.01%`) |
| `--demo` | off | Synthetic books, no exchange sockets |
| `--db-path` | `jp-arb.sqlite` | Opportunity / trade / snapshot history |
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

## What you get

- Live L2 books for `BTC/JPY`, `ETH/JPY`, `XRP/JPY`, `SOL/JPY`, `DOGE/JPY` on Binance Japan, GMO Coin, bitbank, and Coincheck.
- Cross-exchange **Buy(ExA) → Sell(ExB)** matrix, colour-coded after fees.
- Paper portfolio pre-funded with virtual JPY + coin on every venue.
- Command Deck UI served by Axum, with `/ws` snapshots every ~300 ms.
- Live **Settings** drawer and **Pause / Resume Paper** kill switch. Trade size, hurdle, fee mode, BNB discount, cooldown, staleness, daily max-loss cap, and paper start capital apply immediately and survive restarts.
- REST: `/api/state`, `/api/opportunities`, `/api/trades`, `/api/health`, `POST /api/paper/reset`, `GET/PUT/POST /api/settings`, `POST /api/settings/reset`, `POST /api/paper/pause`.

## Live controls

Open the dashboard and click **Settings**. The slide-over is grouped into:

| Section | Controls |
| --- | --- |
| Execution | Trade size ¥, min net spread (bps), fee mode, Binance BNB 25% discount |
| Timing & Safety | Paper pause/resume, daily max loss cap ¥, cooldown ms, stale book timeout |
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
| `src/arb.rs` | Route scanner + live staleness guard |
| `src/paper.rs` | Pre-funded inventory simulator |
| `src/storage.rs` | SQLite history + persisted runtime settings |
| `src/engine.rs` | Tokio tasks + hot-reload |
| `src/web/` | Axum + embedded Command Deck |

Read [`docs/LEARNING_GUIDE.md`](docs/LEARNING_GUIDE.md) for the arbitrage mechanics and the Rust concurrency model.

## Public endpoints (no keys)

| Venue | WebSocket | REST bootstrap |
| --- | --- | --- |
| Binance Japan | `wss://stream.binance.com:9443/stream?streams=…@depth20@100ms` (falls back to `data-stream.binance.vision`, then REST) | `https://data-api.binance.vision/api/v3/depth` |
| GMO Coin | `wss://api.coin.z.com/ws/public/v1` | `https://api.coin.z.com/public/v1/orderbooks?symbol=BTC_JPY` |
| bitbank | Socket.IO v4 `wss://stream.bitbank.cc/socket.io/?EIO=4&transport=websocket` | `https://public.bitbank.cc/btc_jpy/depth` |
| Coincheck | Tries `wss://stream.coincheck.com`, then public `wss://ws-api.coincheck.com/` | `https://coincheck.com/api/order_books?pair=btc_jpy` |

## Safety notice

**Phase 1 is paper-only.** The process never loads exchange API keys, never signs a request, and never submits an order. Spreads on screen are research output, not trade advice. Live books can be stale, crossed during circuit-break, or unreachable from your network; the scanner drops books older than the live `stale_secs` window (default 10), and `--demo` exists so you can still exercise the UI.

Crypto trading can lose money. Pre-funded cross-exchange arb still carries inventory, operational, and venue risk. Do not treat paper P&L as a forecast.

## Tests

```bash
cargo test
cargo clippy --all-targets -- -D warnings
cargo build --release
```
