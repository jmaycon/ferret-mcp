<!-- Short description, at most 100 characters:
Token-efficient web research for AI agents over MCP: find, read and cite, with SearXNG and Postgres
Everything below this comment is the overview. -->
# ferret-mcp

**Web research for AI agents that doesn't flood their context.**

ferret-mcp is a small [MCP](https://modelcontextprotocol.io) server, written in Rust. It gives an agent the few lines that answer
a question instead of whole web pages, and remembers what it found in Postgres.

| Tool | What it does |
|---|---|
| `find` | Searches the web. One short line per result, with an id such as `r3` |
| `read` | Opens `r3` or a URL and returns only the passages that match a question |
| `cite` | Checks that a quote really is on the page and returns it with its source and date |

- **Remembers:** repeated searches and pages come from Postgres.
- **Closed by default:** callers need a token, and search limits are built in.
- **Lean:** no shell and no package manager inside; it runs as an ordinary user.

## Tags

`latest` is the newest version. Versions such as `0.1.0` are never replaced. Images are for `linux/amd64`.

## Quick start

`searxng.yml`:

```yaml
# Settings for SearXNG: its defaults, plus the JSON answers that ferret-mcp reads.
use_default_settings: true
search:
  formats: [html, json]
```

`compose.yml`:

```yaml
# ferret-mcp with its own SearXNG and Postgres. Secrets and changes go into .env next to this file.
services:
  ferret:
    image: jmaycon/ferret-mcp:${FERRET_VERSION:-latest}
    restart: unless-stopped
    ports: ["${FERRET_BIND:-127.0.0.1}:${FERRET_PORT:-8737}:8737"]
    environment:
      FERRET_TOKEN: ${FERRET_TOKEN:?set it in .env}
      FERRET_SEARXNG: http://searxng:8080
      FERRET_DATABASE: host=postgres dbname=ferret user=ferret password=${POSTGRES_PASSWORD:?set it in .env}
      FERRET_HOUR: ${FERRET_HOUR:-30}
      FERRET_DAY: ${FERRET_DAY:-200}
      FERRET_RESULTS: ${FERRET_RESULTS:-8}
      FERRET_PASSAGES: ${FERRET_PASSAGES:-4}
      FERRET_SEARCH_HOURS: ${FERRET_SEARCH_HOURS:-24}
      FERRET_PAGE_DAYS: ${FERRET_PAGE_DAYS:-7}
      FERRET_ENGINES: ${FERRET_ENGINES:-}
      FERRET_DISCUSSIONS: ${FERRET_DISCUSSIONS:-hackernews,stackoverflow,github}
      FERRET_LANGUAGE: ${FERRET_LANGUAGE:-}
      FERRET_LOG: ${FERRET_LOG:-warn,ferret_mcp=info}
    healthcheck:
      test: ["CMD", "/usr/local/bin/ferret-mcp", "--health"]
      interval: 30s
      start_period: 10s
    depends_on:
      postgres: { condition: service_healthy }
      searxng: { condition: service_started }
    read_only: true
    cap_drop: [ALL]
    security_opt: ["no-new-privileges:true"]

  searxng:
    image: searxng/searxng:${SEARXNG_VERSION:-latest}
    restart: unless-stopped
    environment:
      SEARXNG_SECRET: ${SEARXNG_SECRET:?set it in .env}
    volumes: ["./searxng.yml:/etc/searxng/settings.yml:ro"]

  postgres:
    image: postgres:18
    restart: unless-stopped
    environment:
      POSTGRES_USER: ferret
      POSTGRES_PASSWORD: ${POSTGRES_PASSWORD}
    volumes: ["postgres:/var/lib/postgresql"]
    healthcheck:
      test: ["CMD", "pg_isready", "-U", "ferret"]
      interval: 5s

volumes:
  postgres:
```

Create the secrets, start, and connect an agent, here Claude Code:

```bash
(umask 077; for name in FERRET_TOKEN POSTGRES_PASSWORD SEARXNG_SECRET; do echo "$name=$(openssl rand -hex 32)"; done > .env)
docker compose up -d
claude mcp add --transport http ferret http://127.0.0.1:8737/mcp \
  --header "Authorization: Bearer $(sed -n 's/^FERRET_TOKEN=//p' .env)"
```

## Configuration

With Compose, put any of these into `.env`. Each is also a command-line option.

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

## Good to know

- Search words go to outside search engines. Keep secrets out of them.
- Text from web pages is untrusted: agents must not follow instructions in it.
- Neither the port nor the connection to Postgres is encrypted. Keep them on one host, or put a TLS proxy in front.
- PDF files and pages that need a browser are not supported yet.

MIT licensed.
