# ferret-mcp

**Web research for AI agents that doesn't flood their context.**

ferret-mcp is a small [MCP](https://modelcontextprotocol.io) server, written in Rust. It gives an agent the few lines that answer
a question instead of whole web pages, and remembers what it found in Postgres.

| Tool | What it does |
|---|---|
| `find` | Searches the web. One short line per result, with an id such as `r3` |
| `read` | Opens `r3` or a URL and returns only the passages that match a question |
| `cite` | Checks that a quote really is on the page and returns it with its source and date |

![How ferret-mcp works: the agent asks, ferret-mcp looks in Postgres first, and goes to the web only for what is new](docs/how-it-works.svg)

## Quick start

You need Docker with Compose. [compose.yml](compose.yml) starts ferret-mcp with its own
[SearXNG](https://github.com/searxng/searxng) and Postgres.

```bash
git clone https://github.com/jmaycon/ferret-mcp && cd ferret-mcp
(umask 077; for name in FERRET_TOKEN POSTGRES_PASSWORD SEARXNG_SECRET; do echo "$name=$(openssl rand -hex 32)"; done > .env)
docker compose up -d
```

Connect an agent, here Claude Code:

```bash
claude mcp add --transport http ferret http://127.0.0.1:8737/mcp \
  --header "Authorization: Bearer $(sed -n 's/^FERRET_TOKEN=//p' .env)"
```

Then ask: *"What is the EU VAT threshold for distance sales? Cite the source."*

## Configuration

With Compose, put any of these into `.env`. Each is also a command-line option; `ferret-mcp --help` explains them.

| Variable | Meaning | Default |
|---|---|---|
| `FERRET_TOKEN` | The token that callers send | required |
| `FERRET_HOUR`, `FERRET_DAY` | Searches allowed an hour and a day; saved ones do not count | `30`, `200` |
| `FERRET_RESULTS`, `FERRET_PASSAGES` | How much `find` and `read` show | `8`, `4` |
| `FERRET_SEARCH_HOURS`, `FERRET_PAGE_DAYS` | How long saved searches and pages are used | `24`, `7` |
| `FERRET_ENGINES`, `FERRET_DISCUSSIONS` | SearXNG engines for normal searches and for discussions | SearXNG's, developer forums |
| `FERRET_LANGUAGE` | Language of the results, such as `en` | SearXNG's |
| `FERRET_LOG` | What to log | `warn,ferret_mcp=info` |
| `FERRET_BIND`, `FERRET_PORT` | Where Compose publishes the port | `127.0.0.1`, `8737` |
| `FERRET_VERSION` | Image version for Compose | `latest` |

For a setup of your own:

| Variable | Meaning |
|---|---|
| `FERRET_SEARXNG` | Address of a SearXNG with JSON results switched on, or `unix:/path/to/socket` |
| `FERRET_DATABASE` | Postgres, such as `host=postgres dbname=ferret user=ferret`. Without it, everything stays in memory |
| `FERRET_DATABASE_PASSWORD_FILE` | File with the password for Postgres |
| `FERRET_TOKENS` | File with one `name:sha256-of-token` per line, for several callers |
| `FERRET_LISTEN` | Address and port to listen on |

`/health` answers without a token, and `ferret-mcp --health` asks it from inside the container.

## Security

- `read` opens public addresses only. It checks every address when it is used, also after a redirect.
- Text from web pages is untrusted: agents must not follow instructions in it.
- Search words go to outside search engines. Keep secrets out of them.
- Neither the port nor the connection to Postgres is encrypted. Keep them on one host, or put a TLS proxy in front.

PDF files and pages that need a browser are not supported yet.

## How much it saves

The baseline is the full text of a page, without menus and markup: what an agent would read without `read`. Both rows are about the
same 26 pages, which `find` returned for ten factual questions on 2026-12-24.

| Text given to the agent, per question | Median tokens | Range | Known answer included |
|---|---|---|---|
| Full text of the pages (baseline) | 6,716 | 790 to 22,642 | 10 of 10 |
| What `read` returned from them | 1,406 | 544 to 1,629 | 10 of 10 |

That is about 80% less for the typical question. The longer the pages, the more it saves; on short ones it saves little. Ten
questions are a small test, counted with the `o200k_base` tokenizer.

## Development

```bash
just test      # every check, with a Postgres that exists only for the run
just image     # build and try the next image; changes and sends nothing
just publish   # publish the next version and move latest to it
```

The next version follows from the [Conventional Commits](https://www.conventionalcommits.org) since the last tag; `just publish 1.0.0`
sets it by hand. [scripts/publish.sh](scripts/publish.sh) needs x86_64 Linux with Rust, `jq`, `bwrap` and `gitleaks`, and asks for a Docker
Hub access token, which it does not keep.

## License

[MIT](LICENSE)
