# `rust-wa` — Research, Architecture, and 8-Phase Development Workflow

**Reference Baseline:** [`aldinokemal/go-whatsapp-web-multidevice`](https://github.com/aldinokemal/go-whatsapp-web-multidevice) (GOWA v10.x)  
**Target Workspace:** `/Users/andaniom/Documents/Martin/rust-wa`  
**Toolchain:** Rust `1.95+` (2024 edition; verified with `1.100.1`), Node.js `22+`, npm `11+`

---

## 1. Deep Research Summary: `go-whatsapp-web-multidevice` (GOWA v10.x)

Analysis of GOWA's REST routing (`src/cmd/rest.go`, `src/ui/rest/*`), OpenAPI specification (`docs/openapi.yaml`), webhook schema (`docs/webhook-payload.md`), MCP tools (`src/ui/mcp/*`), and SQLite migrations (`src/infrastructure/chatstorage/sqlite_repository_migrations.go`) establishes the behavioral contract duplicated and hardened in `rust-wa`:

### 1.1 Multi-Device & Multi-Account Architecture
- **Concurrent Device Slots:** Independent WhatsApp Web Multi-Device sessions are registered in a persistent `devices` table and managed concurrently by a central manager (`DeviceManager`). Each device owns an isolated Signal/WhatsApp protocol session database (`<storage_dir>/sessions/<device_id>.db`) alongside shared application storage (`chats`, `messages`, `message_reactions`, `message_edits`, `contacts`, `blasts`, `blast_recipients`, `blast_cooldowns`, `scheduled_sends`, `webhook_deliveries`, `idempotency_keys`).
- **Device Routing Precedence:**
  - Lifecycle and configuration endpoints (`/devices`, `/devices/{device_id}/login`, `/devices/{device_id}/login/code`, `/devices/{device_id}/logout`, `/devices/{device_id}/reconnect`, `/devices/{device_id}/status`, `/devices/{device_id}/webhook`) take `{device_id}` in the URL path.
  - Device-scoped messaging, chat, user, group, newsletter, schedule, and blast endpoints resolve the target slot in order:
    1. `X-Device-Id` HTTP header (percent-decoded for `%XX` sequences while preserving literal `+` characters, matching GOWA's header semantics).
    2. `?device_id=` query parameter.
    3. Single-device convenience fallback when **exactly one** device slot is registered (`0` or `>1` registered devices without an explicit ID returns `400 DEVICE_ID_REQUIRED`).
- **Account Identity Keying (`account`):** For rate-limited features (Blast cooldowns and Scheduled Sends), locks and cooldowns are keyed by the paired WhatsApp account JID (`devices.jid`, or `slot:<device_id>` fallback if created prior to pairing) and enforced across both `BlastRepo::claim_next_due` and `ScheduleRepo::claim_due_one` (sharing `blast_cooldowns`) so multiple device slots sharing the same phone number cannot bypass rate limits concurrently.

### 1.2 Unified REST Envelopes & Error Semantics
- **Success Envelope (`ApiResponse<T>`):**
  ```json
  {
    "code": "SUCCESS",
    "message": "Human readable status",
    "results": { }
  }
  ```
- **Paginated Envelope (`Paginated<T>` inside `results`):**
  ```json
  {
    "data": [],
    "pagination": { "limit": 20, "offset": 0, "total": 42 }
  }
  ```
- **Error Envelope (`ErrorResponseBody`):** `{ "code": "<ERROR_CODE>", "message": "<detail>" }` mapped to deterministic HTTP status codes:
  - `INVALID_REQUEST` (`400`), `DEVICE_ID_REQUIRED` (`400`), `UNAUTHORIZED` (`401`), `AVATAR_HIDDEN` (`403`), `DEVICE_NOT_FOUND` (`404`), `NOT_FOUND` (`404`), `AVATAR_NOT_SET` (`404`), `IDEMPOTENCY_KEY_REUSED` / `IDEMPOTENCY_IN_FLIGHT` (`409`), `DEVICE_NOT_LOGGED_IN` (`409`), `PAYLOAD_TOO_LARGE` (`413`), `INTERNAL_ERROR` (`500`).

### 1.3 Complete WhatsApp Functional Surface
- **Device Lifecycle & Auth:** Create/list/get/delete device slots, QR login (`GET /devices/{id}/login` returning both raw `qr_code` and base64 PNG `qr_image_base64`), 8-character phone pairing code (`POST /devices/{id}/login/code`), reconnect, ordered logout/teardown, live status, and per-device webhook overrides (`GET`/`PATCH /devices/{id}/webhook`).
- **Send APIs:** Text (with reply/quote, mentions, forwarded flag, disappearing duration), dual `multipart/form-data` + `application/json` (`*_url` / `media_url` / `content_base64`) media endpoints for image, video, audio/PTT, file/document, and sticker, plus contact card, link preview, location, poll, interactive buttons/cards, global presence (`available`/`unavailable`), and chat presence (`start`/`stop` typing).
- **Message Actions:** Revoke, delete, react, edit (`update`), read receipt, voice/video `played` receipt, star/unstar, pin/unpin, forward, and encrypted media download (`GET /message/{id}/download` supporting `?raw=true` binary streaming or JSON base64).
- **User, Chat, Group & Newsletter APIs:** User info, avatar get/set, push name, privacy settings, phone check (`GET /user/check`), business profile, contacts, block/unblock/blocklist, presence subscribe; chat list/messages with rich filters, history sync request, pin, archive, disappearing timer, mark read; full group lifecycle (info, create, participants list/CSV export with formula-injection sanitization, add/remove/promote/demote, join-with-link, info-from-link, join requests list/approve/reject, leave, photo, name, topic, locked, announce, invite link); newsletter follow/unfollow/info/messages.

### 1.4 Webhook Payload, Dual HMAC-SHA256 Signing & Delivery Reliability
- **Canonical Envelope:** `{ "event": "...", "device_id": "...", "device_jid": "...", "timestamp": "RFC3339-UTC", "payload": { ... } }` across 20 event types (`message`, `message.reaction`, `message.revoked`, `message.edited`, `message.ack`, `message.deleted`, `chat_presence`, `presence`, `group.participants`, `group.info`, `group.joined`, `device.paired`, `device.connected`, `device.disconnected`, `device.logged_out`, `call.offer`, `newsletter.joined`, `newsletter.left`, `newsletter.message`, `webhook.test`), while ephemeral auth events (`device.qr`, `device.pair_code`) stream over WebSocket (`/ws`) only.
- **Dual HMAC-SHA256 Security Headers:**
  - `X-Hub-Signature-256: sha256=<hex(HMAC-SHA256(secret, raw_body))>`
  - `X-Webhook-Signature-256: sha256=<hex(HMAC-SHA256(secret, "{timestamp}.{raw_body}"))>`
  - `X-Webhook-Request-Id: <uuid>`, `X-Webhook-Attempt: <1..N>`, `X-Webhook-Timestamp: <unix_seconds>`
- **Hardening & Persistence:** SSRF validation with DNS resolution and IP pinning (`ALLOW_PRIVATE_URLS=false` by default), custom header injection validation forbidding reserved headers, event allow-list & JID ignore patterns (`@g.us`, `@s.whatsapp.net`, `@lid`, exact JID), bounded concurrency (`Semaphore` of 32, 10s timeout), exponential backoff (`1s, 4s, 16s, 64s, 256s` ±20% jitter), 8 KiB UTF-8-safe response body capture, persistent `webhook_deliveries` audit table with background DB recovery poller, and `POST /webhooks/test` + `POST /webhooks/deliveries/{id}/replay`.

### 1.5 Blast Campaigns, Scheduled Sends & Idempotency
- **CSV Blast Engine:** Validates UTF-8 (no NUL bytes), parses CSV with required `phone` column and arbitrary `{{var}}` placeholders, deduplicates normalized `resolved_jid` recipients, binds `sender_ref = sha256(device_id:created_at:jid)`, enforces `interval_seconds` (`2..=60`) with bounded jitter, enforces single-flight per `account` (`idx_blasts_sending` + `blast_cooldowns`), updates recipient status and campaign counters inside a single SQLite transaction, supports pause/resume/cancel, and recovers in-flight `sending` rows to `unknown` on startup to prevent duplicate sends.
- **Scheduled Sends:** Supports `once`, `daily`, `weekly`, `monthly` (with month-end clamping, e.g., day 31 -> 28/29 in Feb) and IANA timezones (`chrono-tz`) with deterministic DST gap/fold handling (preserving original wall-clock anchor time across spring-forward gaps), `pending_message_id` reuse end-to-end across retries via `Send*Cmd.message_id` (max 3), shared per-account locking/cooldowns with Blasts, and startup recovery for `running` rows.
- **Idempotency:** `Idempotency-Key` header reserves `(scope, key)` atomically in `idempotency_keys` (24-hour TTL pruned periodically), returning `409 IDEMPOTENCY_IN_FLIGHT` on concurrent duplicates, `409 IDEMPOTENCY_KEY_REUSED` on payload hash mismatch, or replaying the cached JSON response.

### 1.6 MCP Server & Embedded Web Dashboard
- **MCP (`rmcp`):** Consolidated schema-validated tools (`whatsapp_app`, `whatsapp_send`, `whatsapp_schedule`, `whatsapp_blast`, `whatsapp_message`, `whatsapp_chat`, `whatsapp_group`, `whatsapp_user`, `whatsapp_newsletter`) sharing the exact backend `AppState`, exposed both over Streamable HTTP (`/mcp`) and stdio (`--mcp-stdio`, with all `tracing` logs routed strictly to `stderr`).
- **Svelte Web UI:** Single-binary embedded SPA (`rust-embed`, Stitch + `impeccable` `Operate` console documented in `PRODUCT.md` & `DESIGN.md`) using hash routing (`#/devices`, `#/chats`, `#/send`, `#/groups`, `#/blast`, `#/webhooks`) with a persistent **Multi-Account Fleet & Stream Strip** across **Account Fleet & Pairing**, **Live Inbox & Message Inspector**, **Dispatch Studio & Recurrence Composer**, **Groups, Directory & Channels**, **Blast Campaigns & Scheduler**, and **Webhook Telemetry & Live Stream** (hydrated from SQLite + WebSocket via single-use `/ws/ticket`).

---

## 2. Rust & Frontend Crate Evaluation & Selections

| Domain | Evaluated Options | Selected Stack | Technical Rationale |
|---|---|---|---|
| **WhatsApp Web MD** | `whatsapp-rust 0.8.0` (`oxidezap/whatsapp-rust`) vs `wa-rs 0.2.0` (`homunbot/wa-rs`) | **`whatsapp-rust = "0.8.0"`** + `whatsapp-rust-sqlite-storage = "0.8.0"` + `whatsapp-rust-tokio-transport = "0.8.0"` + `whatsapp-rust-ureq-http-client = "0.8.0"` | `whatsapp-rust 0.8.0` is the active upstream Rust 2024 implementation (MSRV `1.95`). It provides full Signal E2EE, `Bot::builder()`, QR (`Event::PairingQrCode`) & pairing code (`pair_with_code`), media upload/download, `groups()`, `polls()`, `reaction()`, `message_edit()`, `presence()`, `chatstate()`, `contacts()`, `blocking()`, `profile()`, `pictures()`, `chat_actions()`, and `newsletter()`. `wa-rs 0.2.0` is an older fork lacking current protocol coverage. |
| **SQLite Persistence** | `sqlx 0.9` vs `rusqlite 0.44` | **`sqlx = "0.9"`** (`sqlite`, `runtime-tokio`, `migrate`, `chrono`, `json`) | **Native link unification:** `whatsapp-rust-sqlite-storage 0.8.0` depends on `diesel 2.4.0` + `libsqlite3-sys 0.40.0` (`bundled`). `sqlx 0.9` accepts `libsqlite3-sys >=0.30.1, <0.41.0`, allowing Cargo to unify cleanly on **`libsqlite3-sys 0.40.0`**. `rusqlite 0.44` requires `libsqlite3-sys 0.41.0` (`links = "sqlite3"`), which fails Cargo linking. Using runtime `sqlx::query`/`query_as` + embedded `sqlx::migrate!("./migrations")` also enables offline compilation without `DATABASE_URL` or `.sqlx/` caches. |
| **HTTP & WebSocket** | `axum 0.8`, `actix-web`, `poem` | **`axum = "0.8"`** (`ws`, `multipart`, `macros`) + **`tower-http = "0.7"`** (`cors`, `trace`) | First-class Tokio/Tower composability, native WebSocket upgrade (`axum::extract::ws`), multipart streaming with `DefaultBodyLimit`, and seamless `.nest_service("/mcp", ...)` + `.merge(SwaggerUi::...)`. |
| **OpenAPI / Swagger** | `utoipa 6.0` + `utoipa-swagger-ui 10.0` | **`utoipa = "6.0"`** (`axum_extras`, `chrono`, `uuid`) + **`utoipa-swagger-ui = "10.0"`** (`axum`, `vendored`) | Compile-time OpenAPI 3.1 schema derivation directly from Axum handlers and domain structs; `vendored` embeds Swagger UI assets offline without network access in `build.rs`. |
| **MCP Server** | `rmcp 3.14` + `schemars 1.2` | **`rmcp = "3.14"`** (`server`, `macros`, `transport-io`, `transport-streamable-http-server`) + **`schemars = "1.2"`** (`chrono04`) | Official Rust MCP SDK providing `#[tool_router]`, `#[tool]`, `#[tool_handler]`, `StreamableHttpService` (mounted at `/mcp`), and `transport::stdio()` (`--mcp-stdio`). |
| **Embedded Frontend** | `rust-embed 8.14` + `mime_guess 2.0` | **`rust-embed = "8.14"`** + **`mime_guess = "2.0"`** | Compiles `frontend/dist` directly into the `rust-wa` binary with SHA-256 `ETag` (`304 Not Modified`), `Cache-Control`, MIME detection, and extensionless SPA fallback. |
| **Crypto / QR / CSV / TZ** | — | `hmac = "0.13"`, `sha2 = "0.11"`, `hex = "0.4"`, `subtle = "2.6"`, `base64 = "0.23"`, `reqwest = "0.13"`, `qrcode = "0.15"`, `image = "0.25"`, `csv = "1.4"`, `chrono = "0.4"`, `chrono-tz = "0.10"`, `clap = "4"`, `url = "2"` | Version-pinned to share `digest`, `reqwest`, and TLS dependency trees with `whatsapp-rust 0.8.0`, `rmcp 3.14`, and `utoipa-swagger-ui 10.0`. `subtle 2.6` enforces constant-time Basic Auth and HMAC verification. |
| **Frontend UI** | Svelte 5 + Vite + Tailwind | **`svelte ^5.22.0`**, **`vite ^6.2.0`**, **`@tailwindcss/vite ^4.0.9`**, **`typescript ^5.7.3`**, **`qrcode ^1.5.4`**, **`@fontsource/public-sans ^5.3.1`**, **`@fontsource/jetbrains-mono ^5.3.1`** | Modern Svelte 5 runes (`$state`, `$derived`, `$effect`), zero-runtime-bloat Tailwind CSS v4 bundle, offline-bundled `Public Sans` & `JetBrains Mono` fonts, hash-based SPA routing (`#/...`), and client-side QR canvas fallback alongside server-rendered PNGs. |

---

## 3. 8-Phase Development Workflow & Task Breakdown

### Phase 1: Workspace Architecture, Configuration, Security Guards & Domain Contracts
- **P1.1 Workspace & Dependency Unification:** Define the 4-crate Cargo workspace (`rust-wa-core`, `rust-wa-whatsapp`, `rust-wa-workers`, `rust-wa-server`) in root `Cargo.toml` with aligned transitive versions (`libsqlite3-sys 0.40.0`, `hmac 0.13`, `sha2 0.11`, `reqwest 0.13`).
- **P1.2 CLI, Environment Config & Fail-Closed Auth:** Implement `clap` CLI + env parsing (`Config`), constant-time `APP_BASIC_AUTH` parsing/verification (`subtle`), and fail-closed startup validation prohibiting non-loopback binds without authentication unless `APP_ALLOW_UNAUTHENTICATED=true`.
- **P1.3 SSRF & Header Injection Guards:** Implement DNS-resolving `validate_outbound_url` (blocking loopback, RFC1918, link-local/metadata, CGNAT, unspecified, and IPv4-mapped IPv6 targets unless `ALLOW_PRIVATE_URLS=true`) and `validate_webhook_headers` (blocking CRLF/NUL and reserved headers).
- **P1.4 Domain DTOs, Errors & Backend Trait Boundaries:** Define GOWA envelopes (`ApiResponse`, `Paginated`), `AppError` -> HTTP status/code mapping, JID normalization (`normalize_jid`) and strict `device_id` regex (`^[a-zA-Z0-9._-]{1,64}$`), all 22 `BackendEvent` variants + `to_envelope()`, and the async `WhatsAppBackend` / `DeviceClient` traits decoupling upper layers from `whatsapp-rust`.

### Phase 2: SQLite Persistence, Migrations & Transactional Repositories (`sqlx`)
- **P2.1 Pool Configuration & Pragmas:** Configure `SqliteConnectOptions` with WAL journal mode, `foreign_keys = ON`, `busy_timeout = 5000ms`, `synchronous = NORMAL`, and bounded `SqlitePool` (`max_connections = 8` on disk, `1` for `:memory:`) plus embedded `sqlx::migrate!("./migrations")`.
- **P2.2 Relational Schema (`0001_initial_schema.sql` & `0002_schema_hardening.sql`):** Author all core tables and supporting partial/covering indexes (`devices`, `chats`, `messages`, `message_reactions`, `message_edits`, `contacts`, `scheduled_sends`, `blasts`, `blast_recipients`, `blast_cooldowns`, `webhook_deliveries`, `idempotency_keys`), including `chat_jid`-scoped reaction/edit composite PKs and covering indexes (`0002_schema_hardening.sql`).
- **P2.3 Core & Messaging Repositories:** Implement runtime-bound `sqlx::query`/`query_as` repos (`DeviceRepo`, `ChatRepo`, `MessageRepo`) with paginated filtering, reaction/edit persistence, and `MessageStats`.
- **P2.4 Blast, Schedule, Webhook & Idempotency Repositories:** Implement atomic SQLite transactions for Blast recipient claiming (`idx_blasts_sending`) and counter updates, Schedule due polling, Webhook delivery tracking with UTF-8-safe 8 KiB body truncation, and atomic `IdempotencyRepo` reserve/replay/prune.

### Phase 3: WhatsApp Web Multi-Device Engine & Deterministic Mock Backend
- **P3.1 JID & QR Code Utilities:** Implement WhatsApp JID conversions (`to_wa_jid`, `strip_wa_ad`, group/newsletter invite extractors) and QR code PNG base64 rendering (`qrcode` + `image`).
- **P3.2 Real WhatsApp Backend (`WhatsAppRustBackend`):** Wrap `whatsapp-rust` `Bot::builder()`, per-device `whatsapp-rust-sqlite-storage::SqliteStore`, `TokioWebSocketTransportFactory`, `UreqHttpClient`, QR/pairing code auth, messaging/media/group/user/chat/newsletter operations, and event bridge mapping `wacore::types::events::Event` to `BackendEvent`.
- **P3.3 Deterministic Mock Backend (`MockWhatsAppBackend`):** Implement in-memory `DeviceClient` simulator supporting `simulate_qr_scan`, `simulate_pair_code_complete`, `inject_incoming_event`, sent-message inspection, and group/chat state mutations for fast deterministic tests.
- **P3.4 Multi-Account `DeviceManager` & Ordered Teardown:** Implement device slot registry (`HashMap<String, DeviceSlot>`), boot-time session restoration, central `broadcast::Sender<BackendEvent>` + SQLite persistence bridge, `X-Device-Id` / `?device_id=` / single-device resolution, and safe teardown ordering (cancel blasts/schedules -> logout -> shutdown -> await bridge -> remove `.db*` files).

### Phase 4: Asynchronous Webhook Dispatcher & WebSocket Hub
- **P4.1 Event Serialization & Filtering:** Map `BackendEvent` to canonical GOWA JSON envelopes, build `webhook.test` payloads, and evaluate per-device/global event allow-lists and JID ignore rules (`@g.us`, `@s.whatsapp.net`, `@lid`, exact JID).
- **P4.2 Dual HMAC-SHA256 Signing:** Implement `X-Hub-Signature-256` and `X-Webhook-Signature-256` signing and constant-time verification helpers (`hmac` + `sha2` + `subtle`).
- **P4.3 SSRF-Safe Dispatcher & DB Recovery Poller:** Build `WebhookDispatcher` with `Semaphore(32)` concurrency limit, 10s timeout, DNS IP pinning (`resolve_to_addrs`), redirect suppression, exponential backoff (`1s, 4s, 16s, 64s, 256s` ±20% jitter), 2s DB recovery poller, and `replay_delivery`.
- **P4.4 WebSocket Hub & Single-Use Tickets:** Build `WsHub` with in-memory 60s single-use `WsTicket` issuance/consumption and per-device filtered live event fanout.

### Phase 5: Blast Engine, Scheduled Sends & Idempotency Pruner
- **P5.1 CSV Validation, Templating & `sender_ref`:** Implement UTF-8/NUL validation, `{{var}}` placeholder substitution, normalized JID deduplication, and `compute_device_sender_ref` / `verify_sender_ref`.
- **P5.2 Blast Worker (`BlastWorker`):** Implement rate-limited (`2..=60s` + jitter) sequential dispatch, per-account single-flight lock + `blast_cooldowns`, pause/resume/cancel state machine, and `recover_on_startup()` transitioning interrupted `sending` rows to `unknown`.
- **P5.3 Schedule Worker (`ScheduleWorker`) & Idempotency Pruner:** Implement `once`/`daily`/`weekly`/`monthly` (month-end clamping) recurrence computation, IANA TZ + DST gap/fold resolution, retry reuse of `pending_message_id` (max 3 attempts), startup recovery of `running` rows, and 15-minute `IdempotencyPruner`.

### Phase 6: REST API Surface, Middleware & OpenAPI/Swagger
- **P6.1 Router, Security Middleware & Body Limits:** Assemble Axum router with `TraceLayer`, `CorsLayer`, `metrics_middleware`, `basic_auth_middleware`, percent-decoding `X-Device-Id` resolver, `Idempotency-Key` guard, SSRF-safe `fetch_remote_media`, and `DefaultBodyLimit::max(max_file_size)` on upload/send routes.
- **P6.2 Complete REST Handlers:** Implement all route modules covering Health/Meta (`/health`, `/app/info`, `/app/metrics`, `/metrics`), Devices (`/devices/**`), Send (`/send/**`), Schedules (`/send/schedules/**`), Blasts (`/send/blasts/**`), Message Actions (`/message/**`), User (`/user/**`), Chat (`/chats`, `/chat/**`), Group (`/group/**`), Newsletter (`/newsletter/**`), Webhooks Ops (`/webhooks/**`), and WebSocket (`/ws/ticket`, `/ws`).
- **P6.3 OpenAPI 3.1 & Vendored Swagger UI:** Wire `utoipa::OpenApi` (`ApiDoc`) across all routes, schemas, and `basic_auth` security scheme, serving `/openapi.json` and `/swagger-ui`.

### Phase 7: MCP Server (`rmcp`) & Embedded Svelte 5 Web Dashboard
- **P7.1 Consolidated MCP Tooling (`WhatsAppMcpServer`):** Implement all 9 `#[tool]` handlers (`whatsapp_app`, `whatsapp_send`, `whatsapp_schedule`, `whatsapp_blast`, `whatsapp_message`, `whatsapp_chat`, `whatsapp_group`, `whatsapp_user`, `whatsapp_newsletter`) with `schemars::JsonSchema` parameters.
- **P7.2 Dual MCP Transports:** Expose Streamable HTTP at `/mcp` (`StreamableHttpService` with `LocalSessionManager`) and CLI `--mcp-stdio` mode with `tracing_subscriber` forced to `std::io::stderr`.
- **P7.3 Redesigned Svelte 5 Web Dashboard (`frontend/`, Stitch + `impeccable`):** Author `PRODUCT.md` and `DESIGN.md` using Stitch Project `5023668808342008148` (Design System `assets/14760805024992115281`; Screens `33a3e164fb88469798b3802e899ee8ea`, `f7cc8406c73244a09c63d6184d18dbf4`, `ae423ba10cdf4aaab3dbc3c600b73fcd`, `576f03f257a44affb2215489c8f5d03b`, `5a316b8a03214be99dc133dd062142b9`). Build the responsive warm-stone & deep-pine Tailwind v4 SPA (`App.svelte`, `Sidebar` with mobile drawer, `Header` Multi-Account Fleet & Stream Strip, `Icon` `1.5px` stroke SVGs, `CreateDeviceModal`, `ToastContainer`, and 6 views: `DevicesView`, `ChatsView`, `SendView`, `GroupsView` with `Groups & Roster` + `Directory & Channels`, `BlastView`, `WebhooksView`) with offline `@fontsource` fonts (`Public Sans`, `JetBrains Mono`), hash-based SPA navigation (`#/devices`, `#/chats`, `#/send`, `#/groups`, `#/blast`, `#/webhooks`) avoiding `API_PREFIXES` collisions, full DTO/multipart/schedule/disappearing/newsletter parity in `api.ts` & `types.ts`, and keyboard/touch-accessible `⋯` message actions.
- **P7.4 Single-Binary Embedding (`rust-embed`):** Enforce `frontend/dist/index.html` existence in `crates/rust-wa-server/build.rs` and serve assets with `mime_guess`, SHA-256 `ETag` / `304`, `Cache-Control`, extensionless SPA fallback, and JSON `404 NOT_FOUND` on unknown API/asset routes in `ui_embed.rs`.

### Phase 8: End-to-End Integration, Stabilization, Verification & Documentation
- **P8.1 Unit, Component & Workspace Hygiene:** Verify core DB/SSRF/JID logic (`rust-wa-core`), multi-device lifecycle (`rust-wa-whatsapp`), Blast/Schedule/Webhook/WS workers (`rust-wa-workers`), and remove unused `[workspace.dependencies]` (`rust-wa-server`) in root `Cargo.toml` so builds and `clippy -D warnings` emit zero manifest warnings.
- **P8.2 Full-Stack Server E2E & Deterministic Pairing Sync:** Exercise REST routes, OpenAPI schema parity, auth/SSRF enforcement, Blast/Schedule flows, deterministic `create_and_pair_device` event synchronization (`tests/common/mod.rs` subscribing to `device_manager.subscribe_events()` before `simulate_qr_scan` and awaiting `DevicePaired` + `DeviceConnected`, paired with deterministic webhook assertions in `tests/webhook_dispatcher.rs`), MCP Streamable HTTP/tools, and embedded UI HTTP checks (`embedded_svelte_ui_assets_etag_spa_fallback_and_api_404`) against `MockWhatsAppBackend`.
- **P8.3 Design System, Workflow Traceability & Live Verification Docs:** Deliver finalized `PRODUCT.md`, `DESIGN.md`, `docs/WORKFLOW_AND_TASKS.md` (this document), and `docs/LIVE_VERIFICATION_GUIDE.md` aligned 1:1 with the redesigned Svelte UI, CLI/REST/HMAC/MCP flows, and SQLite session persistence.

---

## 4. 1:1 Traceability Matrix (Phases & Tasks -> Delivered Artifacts)

| Task | Description | Delivered Crates & Modules | Frontend / Migrations / Docs | Automated Tests & Verification Commands |
|---|---|---|---|---|
| **P1.1** | Workspace & crate unification (clean manifest) | `Cargo.toml`, `crates/rust-wa-{core,whatsapp,workers,server}/Cargo.toml` | — | `cargo clippy --workspace --all-targets -- -D warnings` |
| **P1.2** | CLI, env config & fail-closed auth | `crates/rust-wa-core/src/config.rs` | — | `crates/rust-wa-core/tests/core_unit_tests.rs` (`cargo test -p rust-wa-core`) |
| **P1.3** | SSRF & webhook header guards | `crates/rust-wa-core/src/ssrf.rs` | — | `crates/rust-wa-core/tests/core_unit_tests.rs` (`cargo test -p rust-wa-core`) |
| **P1.4** | Domain DTOs, errors, JID & traits | `crates/rust-wa-core/src/{lib,error,traits}.rs`, `crates/rust-wa-core/src/domain/{mod,blast,chat,device,envelope,events,group,jid,messaging,newsletter,schedule,user,webhook}.rs` | — | `crates/rust-wa-core/tests/core_unit_tests.rs` (`cargo test -p rust-wa-core`) |
| **P2.1** | SQLite pool, WAL pragmas & migrator | `crates/rust-wa-core/src/db/{mod,pool}.rs` | — | `crates/rust-wa-core/tests/core_unit_tests.rs` (`cargo test -p rust-wa-core`) |
| **P2.2** | 12-table SQLite schema & covering indexes | — | `crates/rust-wa-core/migrations/0001_initial_schema.sql`, `0002_schema_hardening.sql` | Applied automatically by `create_in_memory_pool()` in all DB tests |
| **P2.3** | Device, chat & message repositories | `crates/rust-wa-core/src/db/{devices,chats,messages}.rs` | — | `crates/rust-wa-core/tests/core_unit_tests.rs` |
| **P2.4** | Blast, schedule, webhook & idempotency repos | `crates/rust-wa-core/src/db/{blasts,schedules,webhooks,idempotency}.rs` | — | `crates/rust-wa-core/tests/core_unit_tests.rs`, `crates/rust-wa-workers/tests/{blast_tests,schedule_tests,webhook_tests}.rs` |
| **P3.1** | WA JID helpers & QR PNG encoder | `crates/rust-wa-whatsapp/src/{lib,jid,qr}.rs` | — | `crates/rust-wa-whatsapp/src/qr.rs` unit tests (`cargo test -p rust-wa-whatsapp`) |
| **P3.2** | Real `whatsapp-rust 0.8.0` backend | `crates/rust-wa-whatsapp/src/real_backend.rs` | — | `crates/rust-wa-whatsapp/tests/real_backend_tests.rs` + unit tests (`cargo test -p rust-wa-whatsapp`) + `docs/LIVE_VERIFICATION_GUIDE.md` |
| **P3.3** | Deterministic `MockWhatsAppBackend` | `crates/rust-wa-whatsapp/src/mock_backend.rs` | — | `crates/rust-wa-whatsapp/tests/device_manager_tests.rs` |
| **P3.4** | Multi-account `DeviceManager` & teardown | `crates/rust-wa-whatsapp/src/manager.rs` | — | `crates/rust-wa-whatsapp/tests/device_manager_tests.rs` (`cargo test -p rust-wa-whatsapp`) |
| **P4.1** | Webhook envelope builder & JID/event filter | `crates/rust-wa-workers/src/webhook/{mod,payload,filter}.rs` | — | `crates/rust-wa-workers/tests/webhook_tests.rs` |
| **P4.2** | Dual HMAC-SHA256 signing & verification | `crates/rust-wa-workers/src/webhook/signer.rs` | — | `crates/rust-wa-workers/tests/webhook_tests.rs` |
| **P4.3** | SSRF-safe dispatcher, backoff & DB poller | `crates/rust-wa-workers/src/webhook/dispatcher.rs` | — | `crates/rust-wa-workers/tests/webhook_tests.rs` (`cargo test -p rust-wa-workers --test webhook_tests`) |
| **P4.4** | WebSocket hub & single-use `/ws/ticket` | `crates/rust-wa-workers/src/ws/{mod,hub}.rs` | — | `crates/rust-wa-workers/tests/ws_hub_tests.rs` (`cargo test -p rust-wa-workers --test ws_hub_tests`) |
| **P5.1** | CSV parser, `{{var}}` templating & `sender_ref` | `crates/rust-wa-workers/src/worker/{mod,csv_template}.rs` | — | `crates/rust-wa-workers/tests/blast_tests.rs` |
| **P5.2** | Rate-limited `BlastWorker` & startup recovery | `crates/rust-wa-workers/src/worker/blast.rs` | — | `crates/rust-wa-workers/tests/blast_tests.rs` (`cargo test -p rust-wa-workers --test blast_tests`) |
| **P5.3** | `ScheduleWorker` (TZ/DST) & `IdempotencyPruner` | `crates/rust-wa-workers/src/worker/schedule.rs`, `crates/rust-wa-workers/src/worker/mod.rs` | — | `crates/rust-wa-workers/tests/schedule_tests.rs` (`cargo test -p rust-wa-workers --test schedule_tests`) |
| **P6.1** | Axum router, Basic Auth, `X-Device-Id`, limits | `crates/rust-wa-server/src/{lib,main,state}.rs`, `crates/rust-wa-server/src/api/{mod,middleware,response}.rs` | — | `cargo test -p rust-wa-server` |
| **P6.2** | Complete REST route handlers (GOWA v10 parity) | `crates/rust-wa-server/src/api/routes/{mod,health,devices,send,schedule,blast,message,user,chat,group,newsletter,webhook,ws}.rs` | — | `cargo test -p rust-wa-server` |
| **P6.3** | OpenAPI 3.1 & vendored Swagger UI | `crates/rust-wa-server/src/api/openapi.rs` | — | `GET /openapi.json`, `GET /swagger-ui` |
| **P7.1** | 9 consolidated MCP tools & JSON schemas | `crates/rust-wa-server/src/mcp/{tools,schemas}.rs` | — | `cargo test -p rust-wa-server` |
| **P7.2** | MCP Streamable HTTP (`/mcp`) & `--mcp-stdio` | `crates/rust-wa-server/src/mcp/mod.rs`, `crates/rust-wa-server/src/main.rs` | — | `cargo test -p rust-wa-server` |
| **P7.3** | Redesigned Svelte 5 + Vite 6 + Tailwind v4 SPA (Stitch + `impeccable`) | — | `PRODUCT.md`, `DESIGN.md`, `frontend/package.json`, `frontend/vite.config.ts`, `frontend/index.html`, `frontend/src/{main.ts,app.css,App.svelte}`, `frontend/src/lib/{api,format,store.svelte,types}.ts`, `frontend/src/components/{CreateDeviceModal,Header,Icon,Sidebar,ToastContainer}.svelte`, `frontend/src/views/{BlastView,ChatsView,DevicesView,GroupsView,SendView,WebhooksView}.svelte` | `npm --prefix frontend run check && npm --prefix frontend run build` |
| **P7.4** | `rust-embed` asset server & build check | `crates/rust-wa-server/build.rs`, `crates/rust-wa-server/src/ui_embed.rs`, `crates/rust-wa-server/tests/ui_embed.rs` | `frontend/dist/**` | `cargo test --workspace --all-targets -- embedded_svelte_ui_assets_etag_spa_fallback_and_api_404` |
| **P8.1** | Per-crate automated verification & manifest cleanup | `Cargo.toml`, `crates/rust-wa-{core,whatsapp,workers}/tests/*.rs` | — | `cargo test --workspace --all-targets` |
| **P8.2** | Full-stack E2E, deterministic pairing sync & workspace lint | `crates/rust-wa-server/tests/{common/mod,api_integration,blast_schedule,challenger_protocol_parity,challenger_security_workers,mcp_server,security_ssrf_auth,ui_embed,webhook_dispatcher}.rs` | — | `cargo test --workspace --all-targets` and `cargo clippy --workspace --all-targets -- -D warnings` |
| **P8.3** | Design system, workflow & live verification docs | — | `PRODUCT.md`, `DESIGN.md`, `docs/WORKFLOW_AND_TASKS.md`, `docs/LIVE_VERIFICATION_GUIDE.md` | Manual live verification per `docs/LIVE_VERIFICATION_GUIDE.md` |
