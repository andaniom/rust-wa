# Product

<!-- impeccable:product-schema 1 -->

## Platform

web

## Users

Backend engineers, messaging operations teams, and automation operators running self-hosted multi-account WhatsApp Web gateways. Users switch frequently between multiple paired WhatsApp device slots, inspect live conversations and media, dispatch structured or scheduled messages, monitor CSV bulk blasts, administer WhatsApp groups and newsletters, and audit signed outbound webhook deliveries.

## Product Purpose

`rust-wa` is a single-binary Rust and embedded Svelte 5 WhatsApp Web multi-device gateway (GOWA v10 API-compatible) backed by SQLite persistence, OpenAPI 3.1/Swagger documentation, Prometheus metrics, dual-HMAC webhook delivery, and an MCP server (`rmcp`). The embedded web console gives operators full interactive control over the gateway without requiring external dashboards or custom scripts.

## Positioning

A self-contained, single-binary Rust gateway where every device slot, chat timeline, scheduled recurrence, CSV blast campaign, group roster, newsletter feed, and webhook delivery audit is persisted in SQLite and observable in real time over a ticket-authenticated WebSocket stream (`/ws`) alongside 102 REST endpoints (across 98 paths, 104 HTTP+WS operations) and 9 MCP tools.

## Operating Context

- **Surface Mode:** `Operate` (authenticated multi-account operations console; clarity, scanability, tabular precision, and predictable standard controls outrank ornament).
- **Routing Constraint:** Served from the embedded Axum HTTP server via `rust-embed` (`crates/rust-wa-server/src/ui_embed.rs`). Top-level API prefixes (`/api`, `/devices`, `/send`, `/message`, `/user`, `/chat`, `/chats`, `/group`, `/newsletter`, `/webhooks`, `/swagger-ui`, `/openapi.json`, `/mcp`, `/ws`, `/health`, `/metrics`, `/app` — 17 prefixes total) are reserved REST/WS routes, so SPA view navigation must use in-memory tab state or hash URLs (`#/devices`, `#/chats`, `#/send`, `#/blast`, `#/groups`, `#/webhooks`), never History-API pathname routes.
- **Multi-Device Context:** Nearly all messaging, chat, group, newsletter, and user operations target an active `device_id` via `X-Device-Id` (or `?device_id=`), with `sender_ref` verification protecting bulk CSV blasts from accidental wrong-account dispatch.
- **Security & Auth:** Constant-time `APP_BASIC_AUTH` (fail-closed on non-loopback binds), single-use `/ws/ticket` upgrade tokens, SSRF-protected webhook URLs, `Idempotency-Key` deduplication on sends/blasts, and dual HMAC-SHA256 webhook signatures (`X-Hub-Signature-256` and `X-Webhook-Signature-256`).

## Capabilities and Constraints

- **Account Fleet & Pairing (`devices`):** Create/delete device slots, pair via live QR code (`GET /devices/{id}/login`) or 8-character phone pairing code (`POST /devices/{id}/login/code`), inspect live status (`GET /devices/{id}/status`), reconnect/logout (with explicit `Paired` / `Logout to Re-pair` guidance), update account push name (`POST /user/pushname`) and profile avatar (`POST /user/avatar`), inspect `sender_ref`, and configure per-device webhook URL, HMAC secret, event filters, custom headers (`webhook_header_names` badges with explicit clear/replace), and TLS skip-verify.
- **Live Inbox & Message Inspector (`chats`):** Filterable chat list (search, active vs. archived), chronological message timeline with live `message.ack` status ticks and `chat_presence`/`presence` indicators, history backfill (`oldest_from_me`), pin/archive/read/unread toggles, disappearing message timer (`0`, `24h`, `7d`, `90d`), inline text/media send, and keyboard/touch-accessible message actions (reply, react, edit, pin, star, forward with `force_reupload`, mark read, mark played on audio/PTT, revoke, delete, download/preview media).
- **Dispatch Studio (`send`):** Unified composer for text (with `mentions` and ephemeral `duration`), image, video, audio (incl. voice note PTT and `media_duration`), file, sticker, contact card, link preview, location, poll, interactive buttons/cards (with `image_url` on cards), and presence (`available`/`unavailable`, typing `start`/`stop`). Supports `Idempotency-Key`, media `File` upload, `URL`, or `Base64` (`content_base64`, `filename`, `mime_type`, `compress`, `duration`, `media_duration`), and one-time or recurring schedules (`once`, `daily`, `weekly` with `weekdays`, `monthly` with `day_of_month`, `end_at`, `occurrence_limit`, `timezone` preserving wall-clock local time).
- **Blast Campaigns & Scheduler (`blast`):** Two-step CSV blast workflow (`POST /send/blasts/preview` returning `total_recipients`, `skipped_duplicates`, and `sender_ref` lock -> `POST /send/blasts`) supporting `text`, `image`, `video`, and `file` payloads via upload, `media_url`, or `content_base64`, interval throttling (2–60s), live per-status recipient progress bars, error surfacing (`last_error`), pause/resume/cancel, recipient table drill-down, and scheduled-sends queue management with detail inspection (`GET /send/schedules/{id}`).
- **Groups, Contacts & Newsletters (`groups`):** Group list/search, create group, join via invite link + link preview, group photo upload/removal (`POST /group/photo`), participant roster (`display_name`, admin/super-admin roles), CSV participant export, add/remove/promote/demote, join-request approve/reject, lock/announce toggles, name/topic edits, invite link reset, plus integrated recipient phone check (`GET /user/check`), user info/avatar/business profile & presence subscribe (`GET /user/info`, `GET /user/avatar`, `GET /user/business-profile`, `POST /user/presence/subscribe`), contacts (`GET /user/my/contacts`, `GET /user/my/contacts/detailed`), privacy settings (`GET /user/my/privacy`), and followed newsletters (`GET /user/my/newsletters`, `/newsletter/*`).
- **Webhook Telemetry & Live Stream (`webhooks`):** Gateway metrics (`/app/metrics`, `/metrics`, including `media_downloads_total` / `rustwa_media_downloads_total`), delivery audit table with date+time timestamps and status/device filtering, payload & response body inspector, failed delivery replay (`POST /webhooks/deliveries/{id}/replay`), signed `webhook.test` trigger, and live `/ws` event stream console.

## Product Principles

1. **Multi-Account Clarity First:** The active WhatsApp slot, its connection/auth state, and the live WebSocket stream must always be unambiguous across every screen.
2. **Backend Parity Without Dead Controls:** Every visible field, toggle, and action maps directly to a real Rust DTO and REST endpoint; unimplemented options are omitted rather than exposed as no-ops.
3. **Safe Dispatch by Default:** Bulk blasts require CSV preview and `sender_ref` confirmation; mutating sends support `Idempotency-Key`; destructive actions require explicit confirmation.
4. **Accessible, High-Density Operations:** Message actions, tables, forms, and drawers work seamlessly via keyboard, touch, and mouse across desktop and mobile viewports.
