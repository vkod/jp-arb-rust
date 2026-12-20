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

```bash
cargo run --release -- --demo --port 8080 --trade-size-jpy 50000 --min-net-bps 0 --db-path jp-arb.sqlite
```

## What you get

- Live L2 books for `BTC/JPY`, `ETH/JPY`, `XRP/JPY`, `SOL/JPY`, `DOGE/JPY` on Binance Japan, GMO Coin, bitbank, and Coincheck.
- Cross-exchange **Buy(ExA) → Sell(ExB)** matrix, colour-coded after fees.
- Paper portfolio pre-funded with virtual JPY + coin on every venue.
- Command Deck UI served by Axum, with `/ws` snapshots every ~300 ms.
- REST: `/api/state`, `/api/opportunities`, `/api/trades`, `/api/health`, `POST /api/paper/reset`.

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
| `src/types.rs` | Domain types |
| `src/orderbook.rs` | Sorted books + VWAP fills |
| `src/exchanges/` | Venue feeds + `--demo` |
| `src/arb.rs` | Route scanner + 10s staleness guard |
| `src/paper.rs` | Pre-funded inventory simulator |
| `src/storage.rs` | SQLite history |
| `src/engine.rs` | Tokio tasks |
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

**Phase 1 is paper-only.** The process never loads exchange API keys, never signs a request, and never submits an order. Spreads on screen are research output, not trade advice. Live books can be stale, crossed during circuit-break, or unreachable from your network; the scanner drops books older than 10 seconds, and `--demo` exists so you can still exercise the UI.

Crypto trading can lose money. Pre-funded cross-exchange arb still carries inventory, operational, and venue risk. Do not treat paper P&L as a forecast.

## Tests

```bash
cargo test
cargo clippy --all-targets -- -D warnings
cargo build --release
```
