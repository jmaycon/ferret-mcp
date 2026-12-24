# ferret-mcp

Web research for AI agents over [MCP](https://modelcontextprotocol.io), written in Rust. It gives an agent the few lines that
answer a question, not whole pages, and remembers what it found in Postgres.

| Tool | What it does |
|---|---|
| `find` | Searches the web through [SearXNG](https://github.com/searxng/searxng). One short line per result, with an id such as `r3` |
| `read` | Opens `r3` or a URL and returns only the passages that match a question; without a question, an outline |
| `cite` | Checks that a quote really is on the page and returns it with its source and date |

## Run

It needs a SearXNG with JSON results switched on (`search.formats: [json]`).

```bash
cargo build --release
target/release/ferret-mcp --searxng http://127.0.0.1:8080 --open
claude mcp add --transport http ferret http://127.0.0.1:8737/mcp
```

`--open` lets every account on this host use it. To decide who may, give each caller a token and store only its hash:

```bash
token=$(openssl rand -hex 32)
echo "researcher:$(printf %s "$token" | sha256sum | cut -d' ' -f1)" >> tokens
ferret-mcp --searxng unix:/run/searxng.sock --database 'host=/run/postgresql dbname=ferret' --tokens tokens
```

Callers send `Authorization: Bearer TOKEN`. `/health` needs no token. `ferret-mcp --help` lists every option; each also has an
environment variable.

## What it keeps

With `--database`, it creates its own tables and keeps searches for a day and pages for seven before it asks again. Older pages
stay until they are read again. Without it, everything is in memory. The connection to Postgres is not encrypted, so use one
on the same host.

## Limits and safety

- **Private networks:** `read` opens public addresses on the usual web ports only. Every address is checked when it is used, also
  after a redirect.
- **Page text is untrusted.** Agents must not follow instructions in it.
- **Searches:** 30 an hour and 200 a day by default. Saved ones do not count. The words go to outside search engines.
- **Logs** have counts and the name of the caller, not the words.
- **Not supported yet:** PDF files and pages that need a browser.

## Measured on 2026-12-24

Ten market questions with known answers, such as the EU VAT threshold. "Answer included" means that a script found the known
answer next to its subject in the text.

| Text given to the agent | Median tokens | Answer included |
|---|---|---|
| `find` | 509 | 10 of 10 |
| `read` of the first three results | 1,427 | 10 of 10 |
| Three whole pages with `mcp-searxng` 2.15.0 | 127,818 | 8 of 10 |
| The same with 4,000 characters a page | 3,230 | 5 of 10 |

The three tool descriptions take 376 tokens. The pages differ between the first two rows and the last two, because `find` orders
results its own way. On exactly the same pages, `read` included 7 of 10 answers for 1,198 tokens. Ten questions are few; do not
expect these numbers everywhere.

## Develop

`scripts/test.sh` runs every check with a Postgres that exists only for that run. It needs the Postgres programs, not a running
server; set `PG_BIN` when they are not in `/usr/lib/postgresql`.
