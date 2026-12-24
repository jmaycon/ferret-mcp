//! Ask SearXNG, clean the results and put the ones that match the question first.

use std::{collections::HashSet, path::Path, time::Duration};

use anyhow::Context;
use reqwest::{Client, Url};
use serde::{Deserialize, Serialize};

use crate::{rank, shorten};

/// How many results are kept for one search.
pub const KEEP: usize = 20;

#[derive(Clone, Copy, Debug, Default, PartialEq, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    #[default]
    Web,
    Discussions,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Hit {
    pub url: String,
    pub title: String,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Found {
    pub hits: Vec<Hit>,
    pub failed: Vec<String>,
    pub suggestions: Vec<String>,
    pub at: i64,
}

#[derive(Deserialize)]
struct Answer {
    results: Vec<Item>,
    #[serde(default)]
    unresponsive_engines: Vec<(String, String)>,
    #[serde(default)]
    suggestions: Vec<String>,
}

#[derive(Deserialize)]
struct Item {
    url: Option<String>,
    title: Option<String>,
    content: Option<String>,
}

/// What to ask SearXNG for. Empty means that SearXNG decides.
#[derive(Clone, Default)]
pub struct Choice {
    pub engines: String,
    pub discussions: String,
    pub language: String,
}

pub struct Searxng {
    client: Client,
    url: Url,
    choice: Choice,
}

impl Searxng {
    /// `address` is http://… or unix:/path/to/socket.
    pub fn new(address: &str, choice: Choice) -> anyhow::Result<Self> {
        let mut client = Client::builder().no_proxy().timeout(Duration::from_secs(30)).redirect(reqwest::redirect::Policy::none());
        let url = match address.strip_prefix("unix:") {
            Some(path) => {
                client = client.unix_socket(Path::new(path));
                "http://localhost/"
            }
            None => address,
        };
        let url: Url = format!("{}/", url.trim_end_matches('/')).parse().context("the SearXNG address is not valid")?;
        Ok(Self { client: client.build()?, url: url.join("search")?, choice })
    }

    pub async fn search(&self, query: &str, kind: Kind, now: i64) -> anyhow::Result<Found> {
        let mut request = self.client.get(self.url.clone()).query(&[("q", query), ("format", "json")]);
        let engines = if kind == Kind::Discussions { &self.choice.discussions } else { &self.choice.engines };
        for (name, value) in [("engines", engines), ("language", &self.choice.language)] {
            if !value.is_empty() {
                request = request.query(&[(name, value)]);
            }
        }
        let answer: Answer = request.send().await?.error_for_status()?.json().await?;
        Ok(clean(query, answer, now))
    }
}

fn clean(query: &str, answer: Answer, now: i64) -> Found {
    let mut seen = HashSet::new();
    let mut hits: Vec<(f64, Hit)> = Vec::new();
    for item in answer.results {
        let Some(url) = item.url.as_deref().and_then(tidy_url) else { continue };
        // The same page often comes with and without "www." or a last slash.
        if !seen.insert(url.trim_start_matches("https://").trim_start_matches("http://").trim_start_matches("www.").trim_end_matches('/').to_string()) {
            continue;
        }
        let line = |text: Option<String>, max| shorten(&text.unwrap_or_default().split_whitespace().collect::<Vec<_>>().join(" "), max);
        let hit = Hit { url, title: line(item.title, 120), text: line(item.content, 300) };
        // The engines' order counts, but a page that has few of the words asked for moves down.
        let place = 1.0 / (1.0 + hits.len() as f64 / 10.0);
        let match_ = rank::coverage(query, &format!("{} {} {}", hit.title, hit.text, hit.url));
        hits.push((place * (0.1 + match_), hit));
    }
    hits.sort_by(|a, b| b.0.total_cmp(&a.0));
    Found {
        hits: hits.into_iter().take(KEEP).map(|(_, hit)| hit).collect(),
        failed: answer.unresponsive_engines.into_iter().map(|(name, why)| format!("{name} ({why})")).collect(),
        suggestions: answer.suggestions.into_iter().take(3).map(|s| shorten(&s, 80)).collect(),
        at: now,
    }
}

/// Without the fragment and the parts that only track visitors.
pub fn tidy_url(url: &str) -> Option<String> {
    let mut url = Url::parse(url.trim()).ok().filter(|u| matches!(u.scheme(), "http" | "https") && u.as_str().len() <= 2000)?;
    url.set_fragment(None);
    let track = |name: &str| name.starts_with("utm_") || matches!(name, "gclid" | "fbclid" | "msclkid" | "msockid" | "mc_cid" | "mc_eid" | "igshid");
    if url.query_pairs().any(|(name, _)| track(&name)) {
        let kept: Vec<(String, String)> = url.query_pairs().filter(|(name, _)| !track(name)).map(|(n, v)| (n.into(), v.into())).collect();
        url.set_query(None);
        if !kept.is_empty() {
            url.query_pairs_mut().extend_pairs(kept);
        }
    }
    Some(url.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn results_are_cleaned_and_general_pages_move_down() {
        let item = |url: &str, title: &str| serde_json::json!({"url": url, "title": title, "content": null});
        let answer = serde_json::from_value(serde_json::json!({
            "results": [item("https://w.org/Brazil", "Brazil"), item("https://a.org/mei?utm_source=x&p=1#top", "Brazil MEI revenue limit"),
                        item("http://www.a.org/mei?p=1", "copy"), item("javascript:alert(1)", "bad"), {"url": null}],
            "unresponsive_engines": [["yahoo", "CAPTCHA"]], "suggestions": ["mei 2026"]
        }))
        .unwrap();
        let found = clean("Brazil MEI revenue limit", answer, 5);
        assert_eq!(found.hits.iter().map(|h| h.url.as_str()).collect::<Vec<_>>(), ["https://a.org/mei?p=1", "https://w.org/Brazil"]);
        assert_eq!((found.failed, found.suggestions, found.at), (vec!["yahoo (CAPTCHA)".to_string()], vec!["mei 2026".to_string()], 5));
    }
}
