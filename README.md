# rust-wa

[![CI](https://github.com/andaniom/rust-wa/actions/workflows/ci.yml/badge.svg)](https://github.com/andaniom/rust-wa/actions/workflows/ci.yml)
[![License: MIT](https://img.shields.io/badge/License-MIT-blue.svg)](LICENSE)

Self-hosted, multi-device **WhatsApp Web Gateway, REST API, Blast/Schedule Engine, MCP Server, and Svelte 5 Operations Console** written in **Rust**.

Inspired by [go-whatsapp-web-multidevice (GOWA)](https://github.com/aldinokemal/go-whatsapp-web-multidevice), `rust-wa` is built from the ground up with `axum`, `whatsapp-rust`, `sqlx` (SQLite WAL), `utoipa` (OpenAPI 3.1 + Swagger UI), `rmcp` (Model Context Protocol), and an embedded Svelte 5 dashboard (`rust-embed`).

---

## Features

- **Multi-Account / Multi-Device Management**
  - Concurrent WhatsApp Web sessions with QR code (PNG / data URL) and phone-number pairing code authentication.
  - Persistent SQLite session and message/chat/contact storage (`sqlx` with WAL mode and `BEGIN IMMEDIATE`).
  - Automatic session restore on startup and clean teardown on logout/delete.
- **Comprehensive REST API & OpenAPI 3.1**
  - Text, image, video, audio/PTT, document, location, contact, poll, link preview, and interactive card messaging.
  - Message actions: reply/quote, react, edit, delete, revoke, star, pin, mark read/played, and media download.
  - Group management, newsletter/channel inspection, user avatar/profile/check, and chat listing/pagination/disappearing timers.
  - Interactive Swagger UI at `/swagger-ui/` and OpenAPI 3.1 spec at `/openapi.json`.
  - `Idempotency-Key` support and consistent `{ code, message, results }` JSON response envelopes.
- **Async Webhook Dispatcher**
  - Real-time event delivery with dual HMAC-SHA256 signatures, per-device webhook overrides, custom headers, event/JID filtering, exponential backoff retries, and SSRF protection (DNS pinning, private/loopback/link-local/NAT64/Teredo blocking).
- **Blast & Recurring Schedule Engine**
  - CSV bulk messaging with `{{variable}}` template rendering, validation/preview, per-account single-flight locking, cooldowns, and pause/resume/cancel controls.
  - One-shot and recurring schedules (`daily`, `weekly`, `monthly`) with IANA timezone & DST wall-clock preservation.
- **Embedded Svelte 5 Operations Console**
  - Single-binary deployment via `rust-embed` served at `/`.
  - Real-time WebSocket event stream for QR codes, pairing status, and device state updates.
- **Model Context Protocol (MCP) Server**
  - 9 consolidated MCP tools exposed over Streamable HTTP (`/mcp`) and `--mcp-stdio` for AI agent integration.

---

## Architecture

```
rust-wa/
├── crates/
│   ├── rust-wa-core/       # Domain models, Config, SSRF guard, SQLite repos & migrations
│   ├── rust-wa-whatsapp/   # WhatsAppBackend trait, WhatsAppRustBackend, MockWhatsAppBackend, DeviceManager
│   ├── rust-wa-workers/    # WebhookDispatcher, BlastWorker, ScheduleWorker, IdempotencyPruner, WsHub
│   └── rust-wa-server/     # Axum REST API, OpenAPI/Swagger, MCP server, rust-embed Svelte UI, main binary
├── frontend/               # Svelte 5 + Vite + Tailwind CSS v4 Operations Console
└── docs/                   # Workflow breakdown & live verification guide
```

---

## Prerequisites

- **Rust** `1.95+` (Edition 2024)
- **Node.js** `20+` & `npm` (only required if modifying `frontend/`)

---

## Quick Start

### 1. Build & Run

If you are building from source after modifying `frontend/`, build the frontend bundle first (embedded at compile time by `crates/rust-wa-server/build.rs`):

```bash
npm --prefix frontend ci
npm --prefix frontend run build
```

Run the server with Basic Auth enabled (recommended):

```bash
cargo run --bin rust-wa -- --basic-auth admin:changeme --host 127.0.0.1 --port 3000
```

Or for local unauthenticated development:

```bash
cargo run --bin rust-wa -- --allow-unauthenticated --host 127.0.0.1 --port 3000
```

> **Fail-Closed Auth:** By default, `rust-wa` refuses to start unless `--basic-auth <USER:PASS>` (or `APP_BASIC_AUTH`) is configured or `--allow-unauthenticated` (or `APP_ALLOW_UNAUTHENTICATED=true`) is explicitly passed. `/health` remains unauthenticated for liveness probes.

### 2. Access the Endpoints

- **Operations Console (UI):** `http://127.0.0.1:3000/`
- **Swagger UI:** `http://127.0.0.1:3000/swagger-ui/`
- **OpenAPI 3.1 JSON:** `http://127.0.0.1:3000/openapi.json`
- **Health Check:** `http://127.0.0.1:3000/health`
- **Prometheus Metrics:** `http://127.0.0.1:3000/metrics`
- **MCP HTTP Endpoint:** `http://127.0.0.1:3000/mcp`

### 3. Run with Docker Compose

```bash
APP_BASIC_AUTH=admin:changeme docker compose up -d --build
```

Session SQLite databases and media storage are persisted in `./data/`.

### 4. Run in MCP Stdio Mode

```bash
cargo run --bin rust-wa -- --mcp-stdio --allow-unauthenticated
```

---

## Configuration

All options can be passed via CLI flags or environment variables:

| CLI Flag | Environment Variable | Default | Description |
|---|---|---|---|
| `--host` | `APP_HOST` | `127.0.0.1` | Bind address |
| `--port` | `APP_PORT` | `3000` | Listen port |
| `--basic-auth` | `APP_BASIC_AUTH` | *(none)* | `user:password` for HTTP Basic Auth |
| `--allow-unauthenticated` | `APP_ALLOW_UNAUTHENTICATED` | `false` | Explicitly allow running without Basic Auth |
| `--database-url` | `DATABASE_URL` | *(none)* | SQLite connection URL |
| `--db-path` | `DB_PATH` | *(none)* | SQLite database file path |
| `--storage-dir` | `STORAGE_DIR` | `./data/storage` | Directory for device session DBs and media |
| `--max-file-size` | `MAX_FILE_SIZE` | `52428800` | Max upload/download size in bytes (50 MiB) |
| `--webhook` | `WHATSAPP_WEBHOOK` | *(none)* | Global webhook URL |
| `--webhook-secret` | `WHATSAPP_WEBHOOK_SECRET` | `""` | HMAC-SHA256 signing secret |
| `--webhook-events` | `WHATSAPP_WEBHOOK_EVENTS` | `""` | Comma-separated event filter |
| `--webhook-ignore-jids` | `WHATSAPP_WEBHOOK_IGNORE_JIDS` | `""` | Comma-separated JIDs to ignore |
| `--webhook-max-retries` | `WEBHOOK_MAX_RETRIES` | `5` | Max webhook delivery retry attempts |
| `--allow-private-urls` | `ALLOW_PRIVATE_URLS` | `false` | Allow private/loopback webhook & media URLs |
| `--rust-log` | `RUST_LOG` | `info` | Tracing log filter |
| `--mcp-stdio` | — | `false` | Run as an MCP stdio server instead of HTTP |

---

## Development & Testing

```bash
# Run all workspace unit and integration tests
cargo test --workspace --all-targets

# Run Clippy lints
cargo clippy --workspace --all-targets -- -D warnings

# Typecheck and build the Svelte 5 frontend
npm --prefix frontend run check
npm --prefix frontend run build
```

See [docs/WORKFLOW_AND_TASKS.md](docs/WORKFLOW_AND_TASKS.md) for the multi-phase architecture breakdown and [docs/LIVE_VERIFICATION_GUIDE.md](docs/LIVE_VERIFICATION_GUIDE.md) for manual end-to-end verification with a live WhatsApp account.

---

## Acknowledgements & Tech Stack

- **Reference & Inspiration:** [aldinokemal/go-whatsapp-web-multidevice (GOWA)](https://github.com/aldinokemal/go-whatsapp-web-multidevice)
- **WhatsApp Web Multi-Device Protocol:** [oxidezap/whatsapp-rust](https://github.com/oxidezap/whatsapp-rust) (`v0.8.0` — `whatsapp-rust`, `whatsapp-rust-sqlite-storage`, `whatsapp-rust-tokio-transport`, `whatsapp-rust-ureq-http-client`)
- **Backend & Storage:** `axum`, `tokio`, `sqlx` (SQLite WAL), `utoipa` / `utoipa-swagger-ui`, `rmcp`, `rust-embed`
- **Frontend:** Svelte 5, Vite, Tailwind CSS v4

---

## Disclaimer

This project is an independent open-source implementation built on unofficial WhatsApp Web Multi-Device protocol libraries (`whatsapp-rust`) and is not affiliated with, endorsed by, or supported by WhatsApp or Meta. Use responsibly and in accordance with WhatsApp's Terms of Service.

## License

Licensed under the [MIT License](LICENSE).
