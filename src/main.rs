use std::{
    io::IsTerminal,
    net::{Ipv4Addr, Ipv6Addr, SocketAddr},
    sync::Arc,
    time::Duration,
};

use anyhow::{Context, ensure};
use clap::{Parser, value_parser};
use ferret_mcp::{
    fetch::Fetcher,
    search::{Choice, KEEP, Searxng},
    server::{Ferret, Inner, Shape, Tokens, router},
    store::{Limits, Store},
};
use tokio::{
    net::TcpListener,
    signal::unix::{SignalKind, signal},
    sync::Semaphore,
};
use tokio_util::sync::CancellationToken;
use tracing::{info, warn};

/// Web research for AI agents over MCP. Every option can also be set with its environment variable.
#[derive(Parser)]
#[command(version)]
struct Options {
    /// Where to listen; the tools are at /mcp
    #[arg(long, env = "FERRET_LISTEN", default_value = "127.0.0.1:8737")]
    listen: SocketAddr,
    /// SearXNG with JSON results: http://… or unix:/path/to/socket
    #[arg(long, env = "FERRET_SEARXNG")]
    searxng: String,

    /// The token that callers must send, at least 16 characters
    #[arg(long, env = "FERRET_TOKEN", hide_env_values = true, default_value = "", hide_default_value = true)]
    token: String,
    /// For several callers: a file with one name:sha256-of-token per line
    #[arg(long, env = "FERRET_TOKENS", default_value = "", hide_default_value = true)]
    tokens: String,
    /// No token: everybody who reaches the port may use it, on this host only
    #[arg(long, env = "FERRET_OPEN")]
    open: bool,

    /// Postgres, for example "host=/run/postgresql dbname=ferret". Without it, everything is forgotten at the end
    #[arg(long, env = "FERRET_DATABASE", hide_env_values = true, default_value = "", hide_default_value = true)]
    database: String,
    /// File with the password for Postgres
    #[arg(long, env = "FERRET_DATABASE_PASSWORD_FILE", default_value = "", hide_default_value = true)]
    database_password_file: String,

    /// SearXNG engines for normal searches, such as bing,mojeek. Empty: SearXNG decides
    #[arg(long, env = "FERRET_ENGINES", default_value = "", hide_default_value = true)]
    engines: String,
    /// SearXNG engines for kind "discussions"
    #[arg(long, env = "FERRET_DISCUSSIONS", default_value = "hackernews,stackoverflow,github")]
    discussions: String,
    /// Language of the results, such as en or pt-BR. Empty: SearXNG decides
    #[arg(long, env = "FERRET_LANGUAGE", default_value = "", hide_default_value = true)]
    language: String,

    /// Searches an hour that may leave this host
    #[arg(long, env = "FERRET_HOUR", default_value_t = 30, value_parser = value_parser!(i64).range(0..=1_000_000))]
    hour: i64,
    /// Searches a day that may leave this host
    #[arg(long, env = "FERRET_DAY", default_value_t = 200, value_parser = value_parser!(i64).range(0..=1_000_000))]
    day: i64,
    /// Results that find shows
    #[arg(long, env = "FERRET_RESULTS", default_value_t = 8, value_parser = value_parser!(u8).range(1..=KEEP as i64))]
    results: u8,
    /// Passages that read shows
    #[arg(long, env = "FERRET_PASSAGES", default_value_t = 4, value_parser = value_parser!(u8).range(1..=20))]
    passages: u8,
    /// Hours until a saved search is asked again
    #[arg(long, env = "FERRET_SEARCH_HOURS", default_value_t = 24, value_parser = value_parser!(i64).range(0..=87_600))]
    search_hours: i64,
    /// Days until a saved page is read again
    #[arg(long, env = "FERRET_PAGE_DAYS", default_value_t = 7, value_parser = value_parser!(i64).range(0..=3_650))]
    page_days: i64,

    /// What to log: error, warn, info or debug
    #[arg(long, env = "FERRET_LOG", default_value = "warn,ferret_mcp=info")]
    log: String,
    /// Ask the server that runs with these settings whether it is well, then stop. For health checks of containers
    #[arg(long)]
    health: bool,
}

/// Exits with an error unless the running server answers.
async fn health(mut address: SocketAddr) -> anyhow::Result<()> {
    if address.ip().is_unspecified() {
        address.set_ip(if address.is_ipv4() { Ipv4Addr::LOCALHOST.into() } else { Ipv6Addr::LOCALHOST.into() });
    }
    let client = reqwest::Client::builder().no_proxy().timeout(Duration::from_secs(3)).build()?;
    client.get(format!("http://{address}/health")).send().await?.error_for_status()?;
    Ok(())
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let options = Options::parse();
    if options.health {
        return health(options.listen).await;
    }
    let filter = tracing_subscriber::EnvFilter::try_new(&options.log).context("the log setting is not valid")?;
    tracing_subscriber::fmt().with_writer(std::io::stderr).with_ansi(std::io::stderr().is_terminal()).with_env_filter(filter).init();

    let mut tokens = Tokens::default();
    if !options.tokens.is_empty() {
        tokens = Tokens::parse(&read(&options.tokens)?)?;
    }
    if !options.token.is_empty() {
        tokens = tokens.with("default", &options.token)?;
    }
    if options.open {
        ensure!(tokens.is_empty(), "choose a token or --open, not both");
        ensure!(options.listen.ip().is_loopback(), "--open works only on a loopback address; set FERRET_TOKEN instead");
    } else {
        ensure!(!tokens.is_empty(), "set FERRET_TOKEN, or FERRET_TOKENS for several callers, or use --open on this host only");
    }
    let store = if options.database.is_empty() {
        warn!("no database: everything is forgotten at the end");
        Store::memory()
    } else {
        let mut config: tokio_postgres::Config = options.database.parse().context("the database address is not valid")?;
        if !options.database_password_file.is_empty() {
            config.password(read(&options.database_password_file)?.trim_end_matches(['\r', '\n']));
        }
        Store::connect(config).await?
    };
    let choice = Choice { engines: options.engines, discussions: options.discussions, language: options.language };
    let ferret = Ferret(Arc::new(Inner {
        shape: Shape {
            results: options.results.into(),
            passages: options.passages.into(),
            search_age: options.search_hours * 3600,
            page_age: options.page_days * 86400,
        },
        store,
        searxng: Searxng::new(&options.searxng, choice)?,
        fetcher: Fetcher::new()?,
        limits: Limits { hour: options.hour, day: options.day },
        readers: Semaphore::new(4),
    }));
    let stop = CancellationToken::new();
    let app = router(ferret, (!options.open).then_some(tokens), stop.child_token());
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

fn read(path: &str) -> anyhow::Result<String> {
    std::fs::read_to_string(path).with_context(|| format!("cannot read {path}"))
}
