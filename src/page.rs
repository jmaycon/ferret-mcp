//! Take the readable text out of a page and split it into passages.

use scraper::{ElementRef, Html, Node, Selector};
use serde::{Deserialize, Serialize};

/// Text in reading order. A heading starts with '#'.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Page {
    pub url: String,
    pub title: String,
    pub text: String,
    pub fetched: i64,
}

#[derive(Debug, PartialEq)]
pub struct Passage {
    pub heading: String,
    pub text: String,
}

const SKIP: [&str; 15] =
    ["script", "style", "noscript", "template", "svg", "nav", "footer", "aside", "form", "button", "select", "iframe", "head", "dialog", "canvas"];
const BLOCKS: [&str; 24] = [
    "p",
    "div",
    "li",
    "ul",
    "ol",
    "tr",
    "table",
    "section",
    "article",
    "main",
    "header",
    "blockquote",
    "pre",
    "dl",
    "dt",
    "dd",
    "br",
    "hr",
    "figure",
    "figcaption",
    "address",
    "details",
    "summary",
    "tbody",
];
/// Words in a passage. Small enough to be cheap, large enough to make sense alone.
const WORDS: usize = 110;

/// How deep the tags nest that must be closed by hand. Reading a page takes time that grows with the square of this,
/// so a hostile page could keep a processor busy for hours.
fn depth(body: &str) -> usize {
    const LOOSE: [&str; 30] = [
        "area", "base", "body", "br", "col", "colgroup", "dd", "dt", "embed", "head", "hr", "html", "img", "input", "li", "link", "meta", "option", "optgroup",
        "p", "param", "source", "tbody", "td", "tfoot", "th", "thead", "tr", "track", "wbr",
    ];
    let (mut now, mut most) = (0usize, 0);
    for part in body.split('<').skip(1) {
        let (closes, rest) = part.strip_prefix('/').map_or((false, part), |rest| (true, rest));
        let name: String = rest.chars().take_while(char::is_ascii_alphanumeric).take(12).collect::<String>().to_ascii_lowercase();
        if name.is_empty() || LOOSE.contains(&name.as_str()) {
            continue;
        }
        now = if closes { now.saturating_sub(1) } else { now + 1 };
        most = most.max(now);
    }
    most
}

const DEEPEST: usize = 2000;

pub fn from_html(url: &str, body: &str, fetched: i64) -> Result<Page, String> {
    if depth(body) > DEEPEST {
        return Err("the page is nested too deeply".into());
    }
    let html = Html::parse_document(body);
    let first = |css: &str| html.select(&Selector::parse(css).expect("a valid selector")).next();
    let title = first("title").or_else(|| first("h1")).map(|e| squeeze(&e.text().collect::<String>())).unwrap_or_default();
    let mut text = String::new();
    // Prefer the part the page itself marks as its content, unless that is nearly empty.
    for css in ["main", "article", "body"] {
        text.clear();
        if let Some(root) = first(css) {
            walk(root, &mut text);
        }
        text = tidy(&text);
        if text.len() > 600 {
            break;
        }
    }
    Ok(Page { url: url.into(), title, text, fetched })
}

pub fn from_text(url: &str, body: &str, fetched: i64) -> Page {
    Page { url: url.into(), title: String::new(), text: tidy(body), fetched }
}

fn walk(element: ElementRef, out: &mut String) {
    // An explicit stack: a page can nest deeper than the program's own stack allows.
    enum Step<'a> {
        Open(ElementRef<'a>),
        Text(&'a str),
        Close(&'static str),
    }
    let mut steps = vec![Step::Open(element)];
    while let Some(step) = steps.pop() {
        match step {
            Step::Text(text) => out.push_str(&text.replace(['\n', '\r', '\t'], " ")),
            Step::Close(end) => out.push_str(end),
            Step::Open(element) => {
                let (name, value) = (element.value().name(), element.value());
                if SKIP.contains(&name) || value.attr("hidden").is_some() || value.attr("aria-hidden") == Some("true") {
                    continue;
                }
                let end = match name {
                    "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                        out.push_str("\n# ");
                        "\n"
                    }
                    "td" | "th" => " | ",
                    _ if BLOCKS.contains(&name) => {
                        out.push('\n');
                        "\n"
                    }
                    _ => "",
                };
                steps.push(Step::Close(end));
                for child in element.children().rev() {
                    match child.value() {
                        Node::Text(text) => steps.push(Step::Text(text)),
                        Node::Element(_) => steps.extend(ElementRef::wrap(child).map(Step::Open)),
                        _ => {}
                    }
                }
            }
        }
    }
}

fn squeeze(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn tidy(text: &str) -> String {
    let mut lines: Vec<String> = Vec::new();
    for line in text.lines() {
        let line = squeeze(line).trim_end_matches(" |").to_string();
        if !matches!(line.as_str(), "" | "#" | "|") && lines.last() != Some(&line) {
            lines.push(line);
        }
    }
    lines.join("\n")
}

impl Page {
    pub fn headings(&self) -> impl Iterator<Item = &str> {
        self.text.lines().filter_map(|line| line.strip_prefix("# "))
    }

    pub fn passages(&self) -> Vec<Passage> {
        let (mut all, mut heading, mut words) = (Vec::new(), String::new(), Vec::<&str>::new());
        let flush = |heading: &str, words: &mut Vec<&str>, all: &mut Vec<Passage>| {
            if !words.is_empty() {
                all.push(Passage { heading: heading.into(), text: words.join(" ") });
                words.clear();
            }
        };
        for line in self.text.lines() {
            if let Some(next) = line.strip_prefix("# ") {
                flush(&heading, &mut words, &mut all);
                heading = next.into();
                continue;
            }
            let next: Vec<&str> = line.split(' ').collect();
            if words.len() + next.len() > WORDS {
                flush(&heading, &mut words, &mut all);
            }
            for part in next.chunks(WORDS) {
                if words.len() + part.len() > WORDS {
                    flush(&heading, &mut words, &mut all);
                }
                words.extend(part);
            }
        }
        flush(&heading, &mut words, &mut all);
        all
    }

    /// Find a quote, ignoring line breaks, spacing and the style of quotation marks and dashes. Letters must match.
    pub fn find_quote(&self, quote: &str) -> Option<String> {
        let wanted: Vec<char> = plain(quote).map(|(_, c)| c).collect();
        let wanted: String = wanted.into_iter().collect::<String>().trim().to_string();
        if wanted.is_empty() {
            return None;
        }
        let (places, text): (Vec<usize>, String) = plain(&self.text).unzip();
        let start = text.find(&wanted)?;
        let first = text[..start].chars().count();
        let last = first + wanted.chars().count() - 1;
        let end = places[last] + self.text[places[last]..].chars().next().map_or(0, char::len_utf8);
        Some(self.text[places[first]..end].replace("\n# ", " ").replace('\n', " "))
    }
}

/// Characters with one style of space, quote and dash, and where each came from. Heading marks are dropped.
fn plain(text: &str) -> impl Iterator<Item = (usize, char)> {
    let mut space = true;
    let mut line = true;
    text.char_indices().filter_map(move |(at, c)| {
        let heading = line && c == '#';
        line = c == '\n';
        let c = match c {
            c if c.is_whitespace() || heading => ' ',
            '“' | '”' | '„' | '«' | '»' => '"',
            '‘' | '’' => '\'',
            '–' | '—' | '‑' => '-',
            c => c,
        };
        let repeated = space && c == ' ';
        space = c == ' ';
        (!repeated).then_some((at, c))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const HTML: &str = r#"<html><head><title> Late
      fees </title><script>var x = "no";</script></head><body><nav>Menu</nav><main><h1>Fees</h1><p>Clients pay <b>late</b>,
      often.</p><h2>Rules</h2><table><tr><th>Country</th><th>Days</th></tr><tr><td>PT</td><td>60</td></tr></table>
      <div hidden>secret</div><p>He said “60 days – no more”.</p></main><footer>Imprint</footer></body></html>"#;

    #[test]
    fn only_readable_text_is_kept() {
        let page = from_html("u", HTML, 1).unwrap();
        assert_eq!(page.title, "Late fees");
        assert_eq!(page.text, "# Fees\nClients pay late, often.\n# Rules\nCountry | Days\nPT | 60\nHe said “60 days – no more”.");
        assert_eq!(page.headings().collect::<Vec<_>>(), ["Fees", "Rules"]);
    }

    #[test]
    fn passages_keep_their_heading_every_word_and_a_size() {
        let words: Vec<String> = (0..500).map(|i| format!("w{i}")).collect();
        let page = from_text("u", &format!("# A\n{}\n# B\nshort", words.join(" ")), 1);
        let all = page.passages();
        assert_eq!(all.last().unwrap(), &Passage { heading: "B".into(), text: "short".into() });
        let kept: Vec<&str> = all[..all.len() - 1].iter().flat_map(|p| p.text.split(' ')).collect();
        assert_eq!(kept, words);
        assert!(all.iter().all(|p| p.text.split(' ').count() <= WORDS));
    }

    #[test]
    fn a_quote_matches_across_lines_and_typography_but_not_across_words() {
        let page = from_html("u", HTML, 1).unwrap();
        assert_eq!(page.find_quote("\"60 days - no  more\"").unwrap(), "“60 days – no more”");
        assert_eq!(page.find_quote("often. Rules Country").unwrap(), "often. Rules Country");
        assert_eq!(page.find_quote("Clients pay early"), None);
        assert_eq!(page.find_quote("  "), None);
        assert_eq!(from_text("u", "ação é útil", 1).find_quote("é útil").unwrap(), "é útil");
    }

    #[test]
    fn deep_nesting_does_not_break_it() {
        let html = |n| format!("{}deep{}", "<div>".repeat(n), "</div>".repeat(n));
        assert!(from_html("u", &html(DEEPEST), 1).unwrap().text.contains("deep"));
        assert!(from_html("u", &html(500_000), 1).is_err());
        assert_eq!(depth(&"<p>a<br><li>b".repeat(9)), 0);
    }
}
