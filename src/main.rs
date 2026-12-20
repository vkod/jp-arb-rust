//! Binary entry point: parse CLI flags, start the engine, serve the dashboard.
//!
//! One compiled binary owns market-data tasks, the paper trader, SQLite, and
//! the Command Deck HTTP/WebSocket server. Open `http://localhost:8080`.

use anyhow::Result;
use clap::{CommandFactory, FromArgMatches};
use jp_arb_rust::config::Config;
use jp_arb_rust::engine::{AppState, Engine};
use jp_arb_rust::settings::CliOverrides;
use jp_arb_rust::web;
use tracing::info;
use tracing_subscriber::EnvFilter;

#[tokio::main]
async fn main() -> Result<()> {
    // rustls 0.23 requires a process-wide crypto provider before any TLS socket.
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();

    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .init();

    jp_arb_rust::credentials::load_dotenv();

    let matches = Config::command().get_matches();
    let config = Config::from_arg_matches(&matches).unwrap_or_else(|err| err.exit());
    let overrides = CliOverrides::from_matches(&matches);
    info!(
        port = config.port,
        demo = config.demo,
        live_flag = config.live,
        trade_size_jpy = config.trade_size_jpy,
        db = %config.db_path.display(),
        cli_overrides = overrides.any(),
        "starting M³ (Money Making Machine) (boots DISARMED / paper; live requires --live + ARM_LIVE)"
    );

    let state = AppState::from_cli(config, overrides)?;
    let engine = Engine::new(state.clone());
    engine.spawn();
    state.note_task(); // axum accept loop

    web::serve(state).await
}
