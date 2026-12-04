//! `nestris-hs`: the NESTris highscore station app.
//!
//! One process: ingest from the local nestris-station (MQTT + NGF upload),
//! SQLite store, check-in logic (`hs-core`), host sync and the Slint touch
//! UI. See `docs/ARCHITECTURE.md`.
//!
//! Threads: `mqtt` (subscriber), `ngf-http` (recording endpoint), `core`
//! (state machine + DB writes + view updates). The main thread runs the
//! Slint event loop (or just waits with `--headless`).

// Store/core API used by the UI (phases 3-4) is not called yet.

mod app;
mod board;
mod clock;
mod config;
mod ingest;
mod pin;
mod replay;
mod sim;
mod store;
mod sysinfo;
mod ui;
mod view;

use std::path::PathBuf;
use std::sync::mpsc;

use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use tracing_subscriber::EnvFilter;

use crate::config::Config;

#[derive(Parser, Debug)]
#[command(name = "nestris-hs", version, about)]
struct Cli {
    /// Config file (default: /etc/nestris-hs/config.toml if present).
    #[arg(long, global = true)]
    config: Option<PathBuf>,
    /// Override one setting, e.g. `--set host.url=http://10.0.0.5:7990`.
    #[arg(long = "set", global = true, value_name = "SECTION.KEY=VALUE")]
    sets: Vec<String>,
    /// Run in a window instead of full screen (dev PC); same as `--set ui.fullscreen=false`.
    #[arg(long, global = true)]
    windowed: bool,
    /// No UI at all (server-style test runs; the core still records games).
    #[arg(long, global = true)]
    headless: bool,
    #[command(subcommand)]
    cmd: Option<Cmd>,
}

#[derive(Subcommand, Debug)]
enum Cmd {
    /// Start the station app (default).
    Run,
    /// Print the effective configuration as TOML and exit.
    Config,
    /// Pretend to be nestris-station: publish games to the broker and upload
    /// their recordings (for development without capture hardware).
    Sim {
        /// Number of games.
        #[arg(long, default_value_t = 1)]
        games: u32,
        /// Length of each game in seconds.
        #[arg(long, default_value_t = 10)]
        seconds: u32,
        /// Simulate a card on the reader: `UID` or `UID:NAME`.
        #[arg(long)]
        card: Option<String>,
        /// Report a Select score cheat halfway through each game.
        #[arg(long)]
        cheat: bool,
    },
    /// Forgotten PIN: remove it; the next 5 taps on the logo ask for a new one.
    PinReset,
}

fn main() -> Result<()> {
    // journald picks up stderr under systemd; RUST_LOG overrides the level.
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")))
        .with_writer(std::io::stderr)
        .without_time() // journald adds timestamps
        .init();

    let cli = Cli::parse();
    let mut sets = cli.sets.clone();
    if cli.windowed {
        sets.push("ui.fullscreen=false".into());
    }
    let cfg = Config::load(cli.config.as_deref(), &sets)?;

    match cli.cmd.unwrap_or(Cmd::Run) {
        Cmd::Config => {
            print!("{}", toml::to_string_pretty(&cfg)?);
            Ok(())
        }
        Cmd::Sim { games, seconds, card, cheat } => {
            sim::run(&cfg, &sim::SimOpts { games, seconds, card, cheat })
        }
        Cmd::Run => run(cfg, cli.headless),
        Cmd::PinReset => {
            let mut store =
                store::Store::open(&cfg.state_dir().join("hs.db")).context("opening the database")?;
            if store.delete_setting(pin::KEY)? {
                println!("PIN removed. Tap the logo 5 times to set a new one.");
            } else {
                println!("No PIN was set.");
            }
            Ok(())
        }
    }
}

fn run(cfg: Config, headless: bool) -> Result<()> {
    let state_dir = cfg.state_dir();
    tracing::info!(
        version = env!("CARGO_PKG_VERSION"),
        station = %cfg.station.id,
        state_dir = %state_dir.display(),
        "nestris-hs starting"
    );
    let session_cfg = cfg.session.to_core();
    let mut store = store::Store::open(&state_dir.join("hs.db")).context("opening the database")?;
    store.recover_after_restart(clock::now_ms(), session_cfg.claim_window_ms)?;
    let store = store::Shared::new(store);

    let (tx, rx) = mpsc::channel();
    let ep = ingest::ngf_http::NgfEndpoint {
        station: cfg.station.id.clone(),
        dir: state_dir.join("ngf"),
        max_bytes: cfg.ingest.max_ngf_mb as usize * 1024 * 1024,
        store: store.clone(),
        tx: Some(tx.clone()),
    };
    ingest::ngf_http::spawn(&cfg.ingest.listen, ep)?;
    ingest::mqtt::spawn(&cfg, tx.clone())?;

    let session = hs_core::session::Session::new(session_cfg);
    if headless {
        let core = app::Core::new(store, session, Box::new(view::LogSink), cfg.ui.live_hz);
        let core_thread =
            std::thread::Builder::new().name("core".into()).spawn(move || app::run(core, rx))?;
        drop(tx);
        tracing::info!("running headless; Ctrl+C to stop");
        core_thread.join().map_err(|_| anyhow::anyhow!("core thread panicked"))?;
        return Ok(());
    }

    // The window lives on the main thread; the core gets a handle to it.
    ui::select_backend(&cfg.ui)?;
    let window = ui::create(&cfg.ui, &cfg.station.name, store.clone(), tx.clone())?;
    let sink = ui::SlintSink { weak: slint::ComponentHandle::as_weak(&window) };
    let core = app::Core::new(store, session, Box::new(sink), cfg.ui.live_hz);
    let core_thread = std::thread::Builder::new().name("core".into()).spawn(move || app::run(core, rx))?;

    slint::ComponentHandle::run(&window).map_err(|e| anyhow::anyhow!("UI: {e}"))?;
    tracing::info!("window closed, stopping");
    let _ = tx.send(app::AppMsg::Shutdown);
    let _ = core_thread.join();
    Ok(())
}
