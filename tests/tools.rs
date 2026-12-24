//! The server as an agent uses it: over HTTP, with a stand-in for SearXNG and for the web.
//! With FERRET_TEST_DATABASE set, everything runs against that Postgres as well.

use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering::SeqCst},
};

use axum::{
    Json, Router,
    extract::{Query, State},
    http::{StatusCode, header},
    response::{Html, Redirect},
    routing::get,
};
use ferret_mcp::{
    fetch::Fetcher,
    now,
    page::Page,
    search::{Choice, Searxng},
    server::{Ferret, Inner, Shape, Tokens, router},
    store::{Limits, Store},
};
use serde_json::{Value, json};
use tokio::{net::TcpListener, sync::Semaphore};
use tokio_util::sync::CancellationToken;

const TOKEN: &str = "secret";
const HASH: &str = "me:2bb80d537b1da3e38bd30361aa855686bde0eacd7162fef6a25fe97bf527a25b";

#[derive(Default)]
struct Web {
    searches: AtomicUsize,
    reads: AtomicUsize,
    base: std::sync::OnceLock<String>,
}

async fn serve(app: Router) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    base
}

async fn web() -> (Arc<Web>, String) {
    let web = Arc::new(Web::default());
    let app = Router::new()
        .route("/search", get(|State(web): State<Arc<Web>>, Query(q): Query<std::collections::HashMap<String, String>>| async move {
            web.searches.fetch_add(1, SeqCst);
            assert_eq!(q["format"], "json");
            let base = web.base.get().unwrap();
            let results = if q["q"].contains("nothing") { json!([]) } else {
                json!([{"url": format!("{base}/fees#x"), "title": if q.contains_key("engines") { "Forum" } else { "Late fees" }, "content": "About late fees"}])
            };
            Json(json!({"results": results, "unresponsive_engines": [["yahoo", "CAPTCHA"]], "suggestions": ["late fees law"]}))
        }))
        .route("/fees", get(|State(web): State<Arc<Web>>| async move {
            web.reads.fetch_add(1, SeqCst);
            let filler = "Lorem ipsum dolor sit amet. ".repeat(200);
            Html(format!("<title>Late fees</title><main><h1>Intro</h1><p>{filler}</p><h2>Limits</h2><p>Businesses must pay within 60 days.</p><h2>End</h2><p>{filler}</p></main>"))
        }))
        .route("/moved", get(|| async { Redirect::temporary("/fees") }))
        .route("/loop", get(|| async { Redirect::temporary("/loop") }))
        .route("/empty", get(|| async { Html("<script>app()</script>") }))
        .route("/image", get(|| async { ([(header::CONTENT_TYPE, "image/png")], "x") }))
        .route("/large", get(|| async { Html("x".repeat(6 << 20)) }))
        .route("/gone", get(|| async { StatusCode::GONE }))
        .with_state(web.clone());
    let base = serve(app).await;
    web.base.set(base.clone()).unwrap();
    (web, base)
}

struct Agent {
    url: String,
    client: reqwest::Client,
}

impl Agent {
    async fn new(store: Store, base: &str, hour: i64) -> Self {
        let ferret = Ferret(Arc::new(Inner {
            shape: Shape::default(),
            store,
            searxng: Searxng::new(base, Choice { discussions: "forum".into(), ..Default::default() }).unwrap(),
            fetcher: Fetcher::allowing_private().unwrap(),
            limits: Limits { hour, day: 100 },
            readers: Semaphore::new(2),
        }));
        let url = serve(router(ferret, Some(Tokens::parse(HASH).unwrap()), CancellationToken::new())).await;
        Self { url, client: reqwest::Client::new() }
    }

    async fn send(&self, method: &str, params: Value) -> Value {
        let body = json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params});
        let answer = self
            .client
            .post(format!("{}/mcp", self.url))
            .bearer_auth(TOKEN)
            .header("accept", "application/json, text/event-stream")
            .header("mcp-protocol-version", "2025-06-18")
            .json(&body)
            .send()
            .await
            .unwrap();
        let (status, text) = (answer.status(), answer.text().await.unwrap());
        serde_json::from_str(&text).unwrap_or_else(|_| panic!("{status} {text}"))
    }

    /// The text, or the text of the refusal.
    async fn use_(&self, tool: &str, arguments: Value) -> Result<String, String> {
        let answer = self.send("tools/call", json!({"name": tool, "arguments": arguments})).await;
        let text = answer["result"]["content"][0]["text"].as_str().unwrap_or_else(|| panic!("{answer}")).to_string();
        if answer["result"]["isError"] == json!(true) { Err(text) } else { Ok(text) }
    }
}

async fn research(store: Store) {
    let (web, base) = web().await;
    let agent = Agent::new(store, &base, 5).await;

    let found = agent.use_("find", json!({"query": "late  fees"})).await.unwrap();
    let id = found.split(' ').next().unwrap().to_string();
    assert!(id.starts_with('r') && found.contains("Late fees (127.0.0.1") && found.contains("Engines that failed: yahoo (CAPTCHA)"), "{found}");
    assert!(found.contains("Try: late fees law"));
    assert_eq!(agent.use_("find", json!({"query": "Late fees"})).await.unwrap(), found); // saved, same id
    assert_eq!(web.searches.load(SeqCst), 1);
    assert!(agent.use_("find", json!({"query": "late fees", "kind": "discussions"})).await.unwrap().contains("Forum"));
    agent.use_("find", json!({"query": "late fees", "fresh": true})).await.unwrap();
    assert_eq!(web.searches.load(SeqCst), 3);

    let read = agent.use_("read", json!({"page": id, "question": "within how many days must businesses pay?"})).await.unwrap();
    assert!(read.contains("# Limits") && read.contains("within 60 days") && !read.contains("Lorem"), "{read}");
    let outline = agent.use_("read", json!({"page": id})).await.unwrap();
    assert!(outline.contains("Headings: Intro; Limits; End") && outline.len() < 2000, "{outline}");
    assert!(agent.use_("read", json!({"page": id, "question": "zebra"})).await.unwrap().contains("No passage has these words"));

    let cited = agent.use_("cite", json!({"page": id, "quote": "must pay  within 60 days"})).await.unwrap();
    assert!(cited.starts_with("\"must pay within 60 days\"\nLate fees\n") && cited.contains("/fees\nread 20"), "{cited}");
    let wrong = agent.use_("cite", json!({"page": id, "quote": "must pay within 30 days"})).await.unwrap_err();
    assert!(wrong.starts_with("NOT on the page.") && wrong.contains("60 days"), "{wrong}");
    assert_eq!(web.reads.load(SeqCst), 1); // one download for all of it

    assert!(agent.use_("read", json!({"page": format!("{base}/moved"), "question": "days"})).await.unwrap().contains("60 days"));
    for (path, why) in [("loop", "too many redirects"), ("empty", "no text"), ("image", "cannot read image/png"), ("large", "larger"), ("gone", "410")] {
        let error = agent.use_("read", json!({"page": format!("{base}/{path}")})).await.unwrap_err();
        assert!(error.contains(why), "{path}: {error}");
    }
    for page in ["r999999999", "r-1", "nonsense", "file:///etc/passwd"] {
        assert!(agent.use_("read", json!({"page": page})).await.is_err(), "{page}");
    }
    for query in ["", "!!g x", "x :de"] {
        assert!(agent.use_("find", json!({"query": query})).await.is_err(), "{query}");
    }
    // Three searches were made; an empty answer is not saved, so it counts each time, and the sixth is refused.
    for _ in 0..2 {
        assert!(agent.use_("find", json!({"query": "nothing"})).await.unwrap().starts_with("Nothing found."));
    }
    assert!(agent.use_("find", json!({"query": "another"})).await.unwrap_err().starts_with("limit reached"));
    assert!(agent.use_("find", json!({"query": "late fees"})).await.unwrap().contains(&id)); // saved ones still work
}

async fn database() -> Option<String> {
    let Ok(url) = std::env::var("FERRET_TEST_DATABASE") else {
        eprintln!("SKIPPED: FERRET_TEST_DATABASE is not set");
        return None;
    };
    Some(url)
}

#[tokio::test]
async fn research_in_memory() {
    research(Store::memory()).await;
}

#[tokio::test]
async fn research_in_postgres_and_after_a_restart() {
    let Some(url) = database().await else { return };
    // Two programs may start at the same moment.
    let (one, two) = tokio::join!(Store::postgres(&url), Store::postgres(&url));
    drop(two.unwrap());
    research(one.unwrap()).await;

    let store = Store::postgres(&url).await.unwrap();
    let address = "https://example.org/kept";
    let link = store.link(address).await.unwrap();
    let page = Page { url: address.into(), title: "é".into(), text: "kept".into(), fetched: now() };
    store.save_page(link, &page).await.unwrap();
    drop(store);
    let store = Store::postgres(&url).await.unwrap();
    assert_eq!(store.link(address).await.unwrap(), link);
    assert_eq!(store.url(link).await.unwrap().as_deref(), Some(address));
    assert_eq!(store.page(link, 0).await.unwrap(), Some(page));
    assert_eq!(store.page(link, now() + 9).await.unwrap(), None); // too old

    // Calls at the same moment get one number, and never pass the limit together.
    let all = futures(12, || async { store.link("https://example.org/race").await.unwrap() }).await;
    assert!(all.iter().all(|id| *id == all[0]));
    let later = now() + 200_000; // a day without searches
    let limits = Limits { hour: 5, day: 100 };
    let ok = futures(12, || async { store.count(limits, later).await.unwrap() }).await;
    assert_eq!(ok.into_iter().filter(|ok| *ok).count(), 5);
}

async fn futures<T, F: Future<Output = T>>(n: usize, make: impl Fn() -> F) -> Vec<T> {
    let mut all: Vec<_> = (0..n).map(|_| Some(Box::pin(make()))).collect();
    let mut done: Vec<T> = Vec::new();
    std::future::poll_fn(|context| {
        for slot in &mut all {
            if let Some(work) = slot
                && let std::task::Poll::Ready(value) = work.as_mut().poll(context)
            {
                done.push(value);
                *slot = None;
            }
        }
        if all.iter().all(Option::is_none) { std::task::Poll::Ready(()) } else { std::task::Poll::Pending }
    })
    .await;
    done
}

#[tokio::test]
async fn only_a_known_token_gets_in_and_the_tools_stay_small() {
    let (_, base) = web().await;
    let agent = Agent::new(Store::memory(), &base, 5).await;
    for token in ["", "Secret", HASH] {
        let answer = agent.client.post(format!("{}/mcp", agent.url)).bearer_auth(token).json(&json!({})).send().await.unwrap();
        assert_eq!(answer.status(), 401);
    }
    assert_eq!(agent.client.get(format!("{}/health", agent.url)).send().await.unwrap().status(), 200);
    let start = agent.send("initialize", json!({"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "t", "version": "0"}})).await;
    assert_eq!(start["result"]["serverInfo"]["name"], "ferret");
    let tools = agent.send("tools/list", json!({})).await["result"]["tools"].clone();
    let names: Vec<&str> = tools.as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["cite", "find", "read"]);
    let size = tools.to_string().len();
    assert!(size < 2200, "every agent pays for these {size} characters in every session: {tools}");
}

#[tokio::test]
async fn other_host_names_work_with_tokens_only() {
    let (_, base) = web().await;
    let body = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": {}});
    for (tokens, expected) in [(Some(Tokens::parse(HASH).unwrap()), 200), (None, 403)] {
        let ferret = Ferret(Arc::new(Inner {
            shape: Shape::default(),
            store: Store::memory(),
            searxng: Searxng::new(&base, Choice { discussions: "forum".into(), ..Default::default() }).unwrap(),
            fetcher: Fetcher::new().unwrap(),
            limits: Limits { hour: 1, day: 1 },
            readers: Semaphore::new(1),
        }));
        let url = serve(router(ferret, tokens, CancellationToken::new())).await;
        let request = reqwest::Client::new().post(format!("{url}/mcp")).bearer_auth(TOKEN).header("host", "ferret:8737");
        let answer = request.header("accept", "application/json, text/event-stream").header("mcp-protocol-version", "2025-06-18").json(&body);
        assert_eq!(answer.send().await.unwrap().status(), expected);
    }
}
