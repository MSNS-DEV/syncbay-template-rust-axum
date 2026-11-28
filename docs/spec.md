# Rust Axum Pastebin API — architect spec

## Purpose

A small, production-shaped paste-sharing service written in Rust with Axum 0.8, Tokio and
PostgreSQL. It shows how a Rust service deploys on Syncbay: one static musl binary in a `scratch`
image (under 20 MB, under 20 MB of idle RAM), embedded startup migrations, a `/health` probe,
JSON request logs, a background task that stops cleanly, and a graceful shutdown.

## Features

- **Create a paste** (web form or `POST /api/pastes`):
  - `content`: required, not blank, at most 512 KiB (524 288 bytes) of UTF-8, no NUL characters.
  - `title`: optional, at most 120 characters, no control characters.
  - `language`: a label from a fixed list (`text`, `rust`, `python`, `javascript`, `typescript`,
    `go`, `java`, `c`, `cpp`, `csharp`, `php`, `ruby`, `sql`, `json`, `yaml`, `toml`, `html`,
    `css`, `markdown`, `bash`, `diff`); default `text`. It is a label only: no server-side
    highlighting. Pages show the content in monospace with line numbers.
  - `expires_in`: `10m`, `1h`, `1d`, `1w` or `never`; default `1d`.
  - `burn_after_read`: the first successful view returns the content and destroys it.
  - `password`: optional, 1–128 characters, hashed with argon2id (RustCrypto `argon2`, default
    OWASP parameters, random salt) on a blocking thread.
  - `visibility`: `unlisted` (default) or `public`. Public pastes appear in "Recent public pastes"
    on the home page. Password-protected and burn-after-read pastes are never listed.
  - IDs: 10 characters of base62 from the OS CSPRNG (`getrandom`), rejection sampling (no modulo
    bias), retried on collision.
  - Creation returns a random 256-bit **delete token** (hex), shown once. Only its SHA-256 hash is
    stored.
- **View a paste:** `GET /p/:id` (HTML) and `GET /raw/:id` (`text/plain; charset=utf-8`).
  - Unknown or deleted id → `404`. Expired or burned paste → `410 Gone`.
  - Password-protected: the HTML page shows a password form (`POST /p/:id`), the raw and JSON
    endpoints take the password in the `X-Paste-Password` header. Missing → `401`, wrong → `403`.
  - Burn-after-read: the view that wins an atomic
    `UPDATE … SET burned_at = now(), content = '' WHERE burned_at IS NULL … RETURNING content`
    gets the content; every later view gets `410`. Burned and expired rows are kept as content-free
    tombstones for 7 days (so the answer stays `410` rather than `404`), then deleted.
  - Each successful view increments `views`.
- **Delete:** form on the paste page (`POST /p/:id/delete` with the token) or
  `DELETE /api/pastes/:id` with `Authorization: Bearer <delete token>` → `204`. Missing token → `401`,
  wrong token → `403`, unknown id → `404`. Deleted pastes are removed from the database.
- **Expiry sweeper:** a Tokio task wakes every `SWEEP_INTERVAL_SECS` (default 60). It scrubs
  expired pastes (content and password hash cleared), deletes tombstones older than 7 days and
  prunes idle rate-limiter keys. It is cancelled through a `watch` channel on shutdown, before the
  pool closes.
- **Rate limiting** per client IP, in memory (`governor`, keyed):
  - creation (`POST /`, `POST /api/pastes`): `RATE_LIMIT_PER_MINUTE` (default 20);
  - password attempts and deletes: 30 per minute.
  - Over the limit → `429` with `Retry-After`. The client IP is the TCP peer, or the header named by
    `PROXY_HEADER` (e.g. `CF-Connecting-IP`) when set; for a list header such as `X-Forwarded-For`
    the last (proxy-appended) entry.
- **UI:** server-rendered with `maud`; static CSS/JS embedded in the binary. Works without
  JavaScript; a small script adds copy buttons, a live byte counter and the dark-mode toggle.
  Dark mode follows `prefers-color-scheme`, the toggle overrides it (`localStorage`). Branding:
  `BRAND_NAME`, `BRAND_LOGO_URL`, `BRAND_PRIMARY`, served as CSS variables `--brand-primary` /
  `--brand-name` from `/brand.css` (so the CSP needs no inline styles or scripts).
- **Demo data:** with `SEED_DEMO_DATA=true` and an empty table, three public pastes that never
  expire are inserted.

## Data model (PostgreSQL 16)

```sql
pastes (
  id                TEXT PRIMARY KEY,            -- 10-char base62
  title             TEXT NOT NULL DEFAULT '',
  language          TEXT NOT NULL DEFAULT 'text',
  content           TEXT NOT NULL,               -- '' once burned or expired
  size_bytes        INTEGER NOT NULL,
  visibility        TEXT NOT NULL DEFAULT 'unlisted',  -- 'public' | 'unlisted'
  burn_after_read   BOOLEAN NOT NULL DEFAULT false,
  password_hash     TEXT,                        -- argon2id PHC string, NULL = none
  delete_token_hash BYTEA NOT NULL,              -- sha256(delete token)
  views             BIGINT NOT NULL DEFAULT 0,
  created_at        TIMESTAMPTZ NOT NULL DEFAULT now(),
  expires_at        TIMESTAMPTZ,                 -- NULL = never
  burned_at         TIMESTAMPTZ
)
```

Indexes: partial on `expires_at` (sweeper), partial on `created_at DESC WHERE visibility = 'public'`
(home listing). Migrations live in `migrations/`, are embedded with `sqlx::migrate!` and run at
startup before the listener opens. Queries are runtime-checked (`sqlx::query_as`), so the build
needs no database.

## Routes

| Method | Path | Description |
| --- | --- | --- |
| GET | `/` | Create form + recent public pastes |
| POST | `/` | Create from the form (urlencoded), renders the "created" page with the delete token |
| GET | `/p/:id` | View (or password form) |
| POST | `/p/:id` | Unlock with `password` |
| POST | `/p/:id/delete` | Delete with `token` |
| GET | `/raw/:id` | Raw text (`X-Paste-Password` for protected pastes) |
| POST | `/api/pastes` | JSON create → `201 {id, url, raw_url, delete_token, expires_at, …}` |
| GET | `/api/pastes/:id` | JSON paste (`X-Paste-Password` for protected pastes) |
| DELETE | `/api/pastes/:id` | `Authorization: Bearer <delete token>` → `204` |
| GET | `/health` | `200 {"status":"ok","checks":{"db":"ok"}}` or `503` |
| GET | `/brand.css`, `/static/*` | Branding variables, embedded assets |

JSON errors: `{"error": "<code>", "message": "<human text>"}` with codes `validation`,
`not_found`, `gone`, `password_required`, `wrong_password`, `unauthorized`, `forbidden`,
`payload_too_large`, `rate_limited`, `internal`.

## Cross-cutting

- tower-http: `TraceLayer` (one JSON log line per request: method, path, status, duration in ms),
  gzip compression, 15 s request timeout (`408`), 2 MiB request body limit (form encoding can
  triple the size of 512 KiB of content), security headers: CSP
  (`default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self' https: data:;
  form-action 'self'; base-uri 'none'; frame-ancestors 'none'`), `X-Content-Type-Options: nosniff`,
  `Referrer-Policy: no-referrer` (paste URLs are capabilities), `X-Frame-Options: DENY`,
  `Permissions-Policy`. Paste responses and `/health` are `Cache-Control: no-store`.
- No cookies or sessions at all, so there is nothing for CSRF to ride on: every privileged action
  carries its own secret (delete token, password) in the request.
- Graceful shutdown: SIGTERM/SIGINT → stop accepting, wait up to 10 s for in-flight requests, stop
  the sweeper, close the pool, exit 0.
- `server --healthcheck` probes `http://127.0.0.1:$PORT/health` (exit 0/1) for the Docker
  `HEALTHCHECK` in the shell-less image.

## Environment

| Variable | Default | Description |
| --- | --- | --- |
| `DATABASE_URL` | — (required) | PostgreSQL connection string |
| `PORT` | `8080` | Listen port |
| `BASE_URL` | empty | Public origin for links in API responses; empty = from the request `Host` / `X-Forwarded-Proto` |
| `SEED_DEMO_DATA` | `true` | Seed three demo pastes into an empty database |
| `RATE_LIMIT_PER_MINUTE` | `20` | Paste creations per client IP per minute |
| `PROXY_HEADER` | empty | Header with the client IP behind a trusted proxy |
| `SWEEP_INTERVAL_SECS` | `60` | Expiry sweeper interval |
| `DATABASE_POOL_SIZE` | `5` | Max Postgres connections |
| `LOG_LEVEL` | `info` | `tracing` filter (`info`, `debug`, `warn`, …) |
| `BRAND_NAME` | `Syncbay` | Header name |
| `BRAND_LOGO_URL` | empty | Optional logo URL |
| `BRAND_PRIMARY` | `#06b6d4` | Accent colour (hex, validated at startup) |

## Services

PostgreSQL 16 (`postgres:16-alpine` in compose).

## Non-goals

User accounts, editing pastes, server-side syntax highlighting, file attachments, a Redis-backed
(multi-instance) rate limiter, end-to-end encryption in the browser.
