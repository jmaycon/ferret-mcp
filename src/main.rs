use std::{net::SocketAddr, path::PathBuf, sync::Arc};

use anyhow::{Context, ensure};
use clap::Parser;
use ferret_mcp::{
    fetch::Fetcher,
    search::Searxng,
    server::{Ferret, Inner, Tokens, router},
    store::{Limits, Store},
};
use tokio::{
    net::TcpListener,
    signal::unix::{SignalKind, signal},
    sync::Semaphore,
};
use tokio_util::sync::CancellationToken;
use tracing::{info, warn};

/// Web research for AI agents over MCP.
#[derive(Parser)]
#[command(version)]
struct Options {
    /// Where to listen; the tools are at /mcp
    #[arg(long, env = "FERRET_LISTEN", default_value = "127.0.0.1:8737")]
    listen: SocketAddr,
    /// SearXNG with JSON results: http://… or unix:/path/to/socket
    #[arg(long, env = "FERRET_SEARXNG")]
    searxng: String,
    /// Engines for kind "discussions"
    #[arg(long, env = "FERRET_DISCUSSIONS", default_value = "hackernews,stackoverflow,github")]
    discussions: String,
    /// Postgres, for example "host=/run/postgresql dbname=ferret". Without it, everything is forgotten at the end
    #[arg(long, env = "FERRET_DATABASE", hide_env_values = true)]
    database: Option<String>,
    /// File with one name:sha256-of-token per line
    #[arg(long, env = "FERRET_TOKENS")]
    tokens: Option<PathBuf>,
    /// Let everybody who reaches the port use it, on this host only
    #[arg(long, env = "FERRET_OPEN", conflicts_with = "tokens")]
    open: bool,
    /// Searches an hour that leave this host
    #[arg(long, env = "FERRET_HOUR", default_value_t = 30)]
    hour: i64,
    /// Searches a day that leave this host
    #[arg(long, env = "FERRET_DAY", default_value_t = 200)]
    day: i64,
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let options = Options::parse();
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_env_filter(tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "warn,ferret_mcp=info".into()))
        .init();
    let tokens = match &options.tokens {
        Some(path) => Some(Tokens::parse(&std::fs::read_to_string(path).with_context(|| format!("cannot read {}", path.display()))?)?),
        None => {
            ensure!(options.open, "give --tokens FILE, or --open to let every account on this host use it");
            ensure!(options.listen.ip().is_loopback(), "--open works only on a loopback address");
            None
        }
    };
    let store = match &options.database {
        Some(url) => Store::postgres(url).await?,
        None => {
            warn!("no database: everything is forgotten at the end");
            Store::memory()
        }
    };
    let ferret = Ferret(Arc::new(Inner {
        store,
        searxng: Searxng::new(&options.searxng, options.discussions)?,
        fetcher: Fetcher::new()?,
        limits: Limits { hour: options.hour, day: options.day },
        readers: Semaphore::new(4),
    }));
    let stop = CancellationToken::new();
    let app = router(ferret, tokens, stop.child_token());
    let listener = TcpListener::bind(options.listen).await?;
    info!("listening on http://{}/mcp", listener.local_addr()?);
    let mut term = signal(SignalKind::terminate())?;
    axum::serve(listener, app)
        .with_graceful_shutdown(async move {
            tokio::select! { _ = term.recv() => {}, _ = tokio::signal::ctrl_c() => {} }
            stop.cancel();
        })
        .await?;
    Ok(())
}
