# Rust Axum Pastebin API

Share code and text with expiry, burn-after-read and password protection, through a JSON API or a small web UI. One static Rust binary in a 9 MB image that idles at about 2 MB of RAM. Built with Axum 0.8, Tokio, sqlx and PostgreSQL.

[![CI](https://github.com/MSNS-DEV/syncbay-template-rust-axum/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/MSNS-DEV/syncbay-template-rust-axum/actions/workflows/ci.yml)
[![Licence: MIT](https://img.shields.io/badge/licence-MIT-blue.svg)](LICENSE)
[![Release](https://img.shields.io/github/v/release/MSNS-DEV/syncbay-template-rust-axum)](https://github.com/MSNS-DEV/syncbay-template-rust-axum/releases)
[![GitHub stars](https://img.shields.io/github/stars/MSNS-DEV/syncbay-template-rust-axum?style=flat)](https://github.com/MSNS-DEV/syncbay-template-rust-axum/stargazers)
[![Discussions](https://img.shields.io/github/discussions/MSNS-DEV/syncbay-template-rust-axum)](https://github.com/MSNS-DEV/syncbay-template-rust-axum/discussions)

![Home page in light mode](docs/screenshots/home-light.png)

[![Deploy to Syncbay](https://syncbay.app/button.svg)](https://syncbay.app/new?template=MSNS-DEV/syncbay-template-rust-axum)

## Features

- **Pastes up to 512 KiB** with a title and a language label, shown in monospace with line numbers. Raw text at `/raw/:id`.
- **Expiry:** 10 minutes, 1 hour, 1 day, 1 week or never. Expired pastes answer `410 Gone`. A background sweeper clears their content and removes old tombstones.
- **Burn after reading.** Exactly one reader gets the content, even under concurrent reads, and everyone after gets `410`. The web page asks for a click first, so link previews can't burn a paste.
- **Password protection** with argon2id. Wrong passwords and deletes are rate limited per IP.
- **No accounts.** Creating a paste returns a one-time **delete token**. Only its SHA-256 hash is stored.
- **Public or unlisted.** Public pastes appear on the home page. Password-protected and burn-after-read pastes never do.
- **JSON API**: `POST /api/pastes`, `GET /api/pastes/:id`, `DELETE /api/pastes/:id`.
- **Production basics:** `/health`, JSON request logs, graceful shutdown, migrations embedded and run at startup, per-IP rate limits on creation, gzip, request timeout and body limit, CSP and security headers, non-root `scratch` image with a built-in health check.
- **Accessible UI** that works without JavaScript. It is responsive from 360 px, has a dark mode with a toggle, and takes your brand name, logo and colour from env vars.

| Paste view | Dark mode | Validation error |
| --- | --- | --- |
| ![Paste view](docs/screenshots/paste.png) | ![Home page in dark mode](docs/screenshots/home-dark.png) | ![Oversize paste rejected with an inline error](docs/screenshots/validation-error.png) |

## Quick start

```bash
docker compose up
```

Open <http://localhost:8080>. Set `APP_PORT=9000` to use another host port. Migrations run on start. With `SEED_DEMO_DATA=true` (the compose default), three public demo pastes are created in an empty database.

Try the API:

```bash
curl -s -X POST localhost:8080/api/pastes -H 'Content-Type: application/json' \
  -d '{"content":"hello","expires_in":"1h","burn_after_read":true}'
# → 201 {"id":"…","url":"…/p/…","raw_url":"…/raw/…","delete_token":"…", …}
curl -s localhost:8080/raw/<id>                          # hello
curl -s -o /dev/null -w '%{http_code}\n' localhost:8080/raw/<id>   # 410
curl -X DELETE localhost:8080/api/pastes/<id> -H "Authorization: Bearer <delete_token>"
```

Password-protected pastes take the password in the `X-Paste-Password` header on `GET /api/pastes/:id` and `/raw/:id`. A missing password answers `401`, a wrong one `403`. Errors are JSON: `{"error": "gone", "message": "…"}`.

## Local development without Docker

You need Rust 1.94+ and a PostgreSQL 16 database. The build does not need the database: queries are checked at runtime.

```bash
cp .env.example .env            # then point DATABASE_URL at your database
export $(grep -v '^#' .env | xargs)
cargo run --bin server
```

## Environment variables

| Variable | Default | Description |
| --- | --- | --- |
| `DATABASE_URL` | required | PostgreSQL connection string |
| `PORT` | `8080` | Listen port |
| `BASE_URL` | derived from the request | Public origin for links in API responses, for example `https://paste.example.com` |
| `SEED_DEMO_DATA` | `true` | Seed three demo pastes into an empty database |
| `RATE_LIMIT_PER_MINUTE` | `20` | Paste creations per client IP per minute |
| `PROXY_HEADER` | empty (`CF-Connecting-IP` on Syncbay) | Header that carries the client IP behind a trusted proxy, for example `CF-Connecting-IP`. Without it every visitor behind the proxy shares one rate-limit bucket; for `X-Forwarded-For` the last entry is used |
| `SWEEP_INTERVAL_SECS` | `60` | How often the expiry sweeper runs |
| `DATABASE_POOL_SIZE` | `5` | Size of the PostgreSQL pool |
| `LOG_LEVEL` | `info` | `tracing` filter: `error`, `warn`, `info`, `debug` |
| `BRAND_NAME` | `Syncbay` | Name in the header |
| `BRAND_LOGO_URL` | empty | Optional logo URL |
| `BRAND_PRIMARY` | `#06b6d4` | Accent colour (hex). Text on it switches between dark and white for contrast. |

A missing or invalid value stops the server at startup with a message naming the variable.

## Architecture

```mermaid
flowchart LR
  C[Browser / API client] --> T[tower-http: trace, headers, gzip, timeout, body limit]
  T --> R[Axum router]
  R -->|create: rate limit, validate, argon2id| P[(PostgreSQL)]
  R -->|read: burn with one atomic UPDATE … RETURNING| P
  S[expiry sweeper task] -->|scrub expired, delete tombstones| P
  SIG[SIGTERM / SIGINT] -.->|watch channel| S
  SIG -.->|graceful shutdown| R
```

- `src/main.rs`: config, logging, pool, migrations, seed, server, graceful shutdown and the `--healthcheck` probe used by the scratch image's `HEALTHCHECK`
- `src/paste.rs`: pure rules for validation, expiry options and the available / expired / burned states
- `src/id.rs`: 10-character base62 IDs and 256-bit delete tokens from the OS CSPRNG
- `src/password.rs`: argon2id hashing on a blocking thread
- `src/ratelimit.rs`: per-IP limits with `governor`
- `src/store.rs`: sqlx queries, embedded migrations (`migrations/`) and the demo seed
- `src/sweeper.rs`: the background expiry task
- `src/web/`: routes, JSON API, `maud` pages, error mapping and embedded static files (`static/`)

On SIGTERM the server stops accepting connections, gives in-flight requests up to 10 s, stops the sweeper, closes the pool and exits 0.

## Tests

```bash
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test                                              # unit tests
TEST_DATABASE_URL=postgres://user:pass@localhost:5432/test \
  cargo test                                            # + integration tests against real Postgres
docker compose up -d --wait
cd e2e && npm ci && npx playwright install chromium && E2E_BASE_URL=http://localhost:8080 npm test
```

Without `TEST_DATABASE_URL` the integration tests in `tests/api.rs` skip themselves. With it they cover the whole API, the HTML forms, burn-after-read under 12 concurrent readers, passwords, expiry and the sweeper, and rate limiting. The e2e tests run in a real browser: create, view, raw, wrong and right delete token then 404; burn after reading then 410; the password form; the JSON API; an oversize paste; dark mode; and the 360 px layout. They save the screenshots in `docs/screenshots/`.

## Measured footprint

Measured on 2026-11-28 with Docker 29 on Linux; the raw numbers are in [`docs/metrics.json`](docs/metrics.json). Your hardware will give different numbers.

| Metric | Value |
| --- | --- |
| Image size (`docker image inspect`) | 9.1 MB |
| Unpacked filesystem | 6.1 MB |
| Idle memory, app container | 1.6 MB |
| Cold start until `/health` answers 200 | 791 ms (0.8 s) |
| Base images | `rust:1.99.1-alpine`, `scratch`, `postgres:16-alpine` |

Image size is `docker image inspect --format '{{.Size}}'` divided by 10⁶. Idle memory is `docker stats --no-stream` for the app container after the stack is healthy, five requests and 60 s of idle time. Cold start is the time from `docker compose up -d app`, with the database services already healthy, until `/health` answers 200.

## Deploy on Syncbay

Click **Deploy to Syncbay** above. `syncbay.json` asks the platform for a PostgreSQL database (`DATABASE_URL`), port 8080 and the `/health` check. Set `BASE_URL` to the public URL once your domain is attached, so links in API responses use it.

## Community

- **Questions and ideas:** [Discussions](https://github.com/MSNS-DEV/syncbay-template-rust-axum/discussions). Ask in Q&A, and share what you built in Show and tell.
- **Bugs and feature requests:** [open an issue](https://github.com/MSNS-DEV/syncbay-template-rust-axum/issues/new/choose). New here? Try a [good first issue](https://github.com/MSNS-DEV/syncbay-template-rust-axum/labels/good%20first%20issue).
- **Contributing:** read [CONTRIBUTING.md](CONTRIBUTING.md) and the [Code of Conduct](CODE_OF_CONDUCT.md).
- **Security:** report vulnerabilities privately, as described in [SECURITY.md](SECURITY.md).

## License

[MIT](LICENSE)

---

Built by [MSNS-DEV](https://github.com/MSNS-DEV) · Deploy on [Syncbay](https://syncbay.app)
