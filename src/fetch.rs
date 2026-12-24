//! Open public web pages, and never anything on this host or a private network.
//!
//! Every address is checked where it is used: a name when it is resolved, a number when it is written in the URL, and
//! both again after every redirect. The connection goes to the address that was checked, so a name that changes its
//! answer in between gains nothing.

use std::{
    net::{IpAddr, SocketAddr},
    sync::{Arc, LazyLock},
    time::Duration,
};

use ipnet::IpNet;
use reqwest::{
    Client,
    dns::{Addrs, Name, Resolve, Resolving},
    header,
    redirect::Policy,
};
use url::{Host, Url};

const MAX_BYTES: usize = 5 << 20;
const MAX_REDIRECTS: usize = 5;
const TIMEOUT: Duration = Duration::from_secs(15);

/// Everything that is not the public internet, including ways to write an IPv4 address as IPv6.
static PRIVATE: LazyLock<Vec<IpNet>> = LazyLock::new(|| {
    [
        "0.0.0.0/8",
        "10.0.0.0/8",
        "100.64.0.0/10",
        "127.0.0.0/8",
        "169.254.0.0/16",
        "172.16.0.0/12",
        "192.0.0.0/24",
        "192.0.2.0/24",
        "192.88.99.0/24",
        "192.168.0.0/16",
        "198.18.0.0/15",
        "198.51.100.0/24",
        "203.0.113.0/24",
        "224.0.0.0/4",
        "240.0.0.0/4",
        "::/96",
        "64:ff9b::/96",
        "64:ff9b:1::/48",
        "100::/64",
        "2001::/23",
        "2001:db8::/32",
        "2002::/16",
        "3fff::/20",
        "5f00::/16",
        "fc00::/7",
        "fe80::/10",
        "fec0::/10",
        "ff00::/8",
    ]
    .iter()
    .map(|net| net.parse().expect("a valid network"))
    .collect()
});

pub fn is_public(ip: IpAddr) -> bool {
    let ip = ip.to_canonical();
    !PRIVATE.iter().any(|net| net.contains(&ip))
}

struct PublicOnly;

impl Resolve for PublicOnly {
    fn resolve(&self, name: Name) -> Resolving {
        Box::pin(async move {
            let found: Vec<SocketAddr> = tokio::net::lookup_host((name.as_str(), 0)).await?.filter(|a| is_public(a.ip())).collect();
            if found.is_empty() {
                return Err("not a public address".into());
            }
            Ok(Box::new(found.into_iter()) as Addrs)
        })
    }
}

/// A downloaded page, before its text is taken out.
#[derive(Debug)]
pub struct Raw {
    pub url: Url,
    pub html: bool,
    pub body: String,
}

#[derive(Clone)]
pub struct Fetcher {
    client: Client,
    allow_private: bool,
}

impl Fetcher {
    pub fn new() -> anyhow::Result<Self> {
        Self::build(false)
    }

    /// For tests with a server on this host. The program has no option for it.
    #[doc(hidden)]
    pub fn allowing_private() -> anyhow::Result<Self> {
        Self::build(true)
    }

    fn build(allow_private: bool) -> anyhow::Result<Self> {
        let mut client = Client::builder().user_agent(concat!("ferret-mcp/", env!("CARGO_PKG_VERSION"))).redirect(Policy::none()).no_proxy().timeout(TIMEOUT);
        if !allow_private {
            client = client.dns_resolver(Arc::new(PublicOnly));
        }
        Ok(Self { client: client.build()?, allow_private })
    }

    fn check(&self, url: &Url) -> Result<(), String> {
        if !matches!(url.scheme(), "http" | "https") {
            return Err("only http and https pages can be read".into());
        }
        if !url.username().is_empty() || url.password().is_some() {
            return Err("addresses with a user name or password are refused".into());
        }
        if self.allow_private {
            return Ok(());
        }
        if !matches!(url.port_or_known_default(), Some(80 | 443)) {
            return Err("only the usual web ports can be read".into());
        }
        let public = match url.host() {
            Some(Host::Ipv4(ip)) => is_public(ip.into()),
            Some(Host::Ipv6(ip)) => is_public(ip.into()),
            Some(Host::Domain(_)) => true, // checked when it is resolved
            None => false,
        };
        if public { Ok(()) } else { Err("not a public address".into()) }
    }

    pub async fn get(&self, url: &Url) -> Result<Raw, String> {
        tokio::time::timeout(TIMEOUT * 2, self.follow(url.clone())).await.map_err(|_| "the page took too long".to_string())?
    }

    async fn follow(&self, mut url: Url) -> Result<Raw, String> {
        for _ in 0..=MAX_REDIRECTS {
            self.check(&url)?;
            let mut response = self
                .client
                .get(url.clone())
                .header(header::ACCEPT, "text/html,application/xhtml+xml,text/plain;q=0.9,*/*;q=0.1")
                .header(header::ACCEPT_LANGUAGE, "en,*;q=0.5")
                .send()
                .await
                .map_err(explain)?;
            let status = response.status();
            if status.is_redirection() {
                let to = response.headers().get(header::LOCATION).and_then(|v| v.to_str().ok()).ok_or("a redirect without a target")?;
                url = url.join(to).map_err(|_| "a redirect to an unusable address")?;
                continue;
            }
            if !status.is_success() {
                return Err(format!("the site answered {}", status.as_u16()));
            }
            let kind = response.headers().get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).unwrap_or("text/html").to_ascii_lowercase();
            let html = kind.starts_with("text/html") || kind.starts_with("application/xhtml");
            if !html && !kind.starts_with("text/") && !kind.contains("json") {
                return Err(format!("cannot read {}", kind.split(';').next().unwrap_or("this type")));
            }
            let mut bytes = Vec::new();
            while let Some(part) = response.chunk().await.map_err(explain)? {
                if bytes.len() + part.len() > MAX_BYTES {
                    return Err("the page is larger than 5 MB".into());
                }
                bytes.extend_from_slice(&part);
            }
            return Ok(Raw { url, html, body: decode(&bytes, &kind) });
        }
        Err("too many redirects".into())
    }
}

/// The reason without the address, which the caller knows already.
fn explain(error: reqwest::Error) -> String {
    let mut cause: &dyn std::error::Error = &error;
    while let Some(next) = cause.source() {
        cause = next;
    }
    if error.is_timeout() { "the page took too long".into() } else { format!("cannot open the page: {cause}") }
}

fn decode(bytes: &[u8], kind: &str) -> String {
    let label = |text: &str| {
        let rest = &text[text.find("charset=")? + 8..];
        let name: String = rest.trim_start_matches(['"', '\'']).chars().take_while(|c| c.is_ascii_alphanumeric() || "-_".contains(*c)).collect();
        encoding_rs::Encoding::for_label(name.as_bytes())
    };
    let head = String::from_utf8_lossy(&bytes[..bytes.len().min(2048)]).to_ascii_lowercase();
    label(kind).or_else(|| label(&head)).unwrap_or(encoding_rs::UTF_8).decode(bytes).0.into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn private_addresses_are_not_public_however_they_are_written() {
        for ip in [
            "127.0.0.1",
            "10.1.2.3",
            "172.31.0.1",
            "192.168.1.1",
            "100.100.100.100",
            "169.254.169.254",
            "0.0.0.0",
            "::1",
            "::",
            "::ffff:127.0.0.1",
            "64:ff9b::7f00:1",
            "2002:7f00:1::",
            "fd00::1",
            "fe80::1",
            "224.0.0.1",
            "255.255.255.255",
        ] {
            assert!(!is_public(ip.parse().unwrap()), "{ip}");
        }
        for ip in ["1.1.1.1", "93.184.215.14", "172.32.0.1", "2606:4700:4700::1111"] {
            assert!(is_public(ip.parse().unwrap()), "{ip}");
        }
    }

    #[tokio::test]
    async fn private_and_unusual_addresses_are_refused_before_a_connection() {
        let fetcher = Fetcher::new().unwrap();
        for url in [
            "http://127.0.0.1/",
            "http://2130706433/",
            "http://0x7f.1/",
            "http://[::1]/",
            "http://[::ffff:10.0.0.1]/",
            "http://localhost/",
            "http://169.254.169.254/latest",
            "file:///etc/passwd",
            "ftp://example.org/",
            "http://example.org:8080/",
            "http://u:p@example.org/",
        ] {
            assert!(fetcher.get(&url.parse().unwrap()).await.is_err(), "{url}");
        }
    }

    #[test]
    fn the_declared_encoding_is_used() {
        assert_eq!(decode(b"caf\xe9", "text/html; charset=iso-8859-1"), "café");
        assert_eq!(decode(b"<meta charset=\"windows-1252\">\x80", "text/html"), "<meta charset=\"windows-1252\">€");
        assert_eq!(decode("ação".as_bytes(), "text/html"), "ação");
    }
}
