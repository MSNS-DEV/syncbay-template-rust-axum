# Changelog

All notable changes to this project are documented here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and the project uses
[Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [1.0.0] - 2026-11-27

### Added

- Paste creation from the web form and `POST /api/pastes`: title, language label, expiry
  (10 minutes, 1 hour, 1 day, 1 week, never), burn after reading, argon2id password, public or
  unlisted, up to 512 KiB.
- HTML view with line numbers, raw view (`/raw/:id`) and JSON read (`GET /api/pastes/:id`);
  `410 Gone` for expired and burned pastes.
- Deletion with the one-time delete token (form or `DELETE /api/pastes/:id` with a Bearer token).
- Background expiry sweeper that scrubs expired content and removes old tombstones.
- Per-IP rate limits for creation, password attempts and deletes.
- `/health`, JSON request logs, graceful shutdown, embedded startup migrations, demo seed data.
- Static musl binary in a `scratch` image with a built-in `--healthcheck`.
- Unit, integration (real PostgreSQL) and Playwright end-to-end tests; GitHub Actions CI.
