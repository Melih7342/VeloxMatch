use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;

use anyhow::{Context, Result};
use clap::Parser;
use tokio::net::TcpListener;
use tracing::info;
use velox_ingest::{WatchlistStore, generate_synthetic_entities};
use velox_server::{AppState, build_router};

#[derive(Debug, Parser)]
#[command(
    name = "veloxd",
    version,
    about = "VeloxMatch HTTP screening server with zero-downtime ArcSwap watchlist reloads"
)]
struct Args {
    /// Socket address to bind the HTTP server to
    #[arg(long, default_value = "127.0.0.1:8080")]
    bind: SocketAddr,

    /// Optional initial watchlist file path (EU CSV/XML or UN XML)
    #[arg(long)]
    list: Option<PathBuf>,

    /// Optional synthetic entity count to preload if --list is not specified
    #[arg(long)]
    synthetic: Option<usize>,

    /// Deterministic PRNG seed for --synthetic
    #[arg(long, default_value_t = 2026)]
    seed: u64,
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "veloxd=info,velox_server=info".into()),
        )
        .init();

    let args = Args::parse();

    let store = if let Some(ref path) = args.list {
        let s = WatchlistStore::from_path(path)
            .with_context(|| format!("failed to load initial watchlist '{}'", path.display()))?;
        Arc::new(s)
    } else if let Some(count) = args.synthetic {
        let entities = generate_synthetic_entities(count, args.seed);
        Arc::new(WatchlistStore::from_entities(
            entities,
            format!("synthetic:{count}:seed={}", args.seed),
        ))
    } else {
        Arc::new(WatchlistStore::new_empty())
    };

    let snap = store.load();
    info!(
        version = snap.metadata.version,
        entities = snap.metadata.stats.entity_count,
        names = snap.metadata.stats.name_count,
        source = %snap.metadata.source,
        "VeloxMatch watchlist snapshot active"
    );

    let state = Arc::new(AppState::new(store));
    let app = build_router(state);

    let listener = TcpListener::bind(args.bind)
        .await
        .with_context(|| format!("failed to bind to {}", args.bind))?;
    info!(addr = %args.bind, "veloxd listening");

    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown_signal())
        .await?;

    Ok(())
}

async fn shutdown_signal() {
    let _ = tokio::signal::ctrl_c().await;
    info!("shutdown signal received, stopping veloxd");
}
