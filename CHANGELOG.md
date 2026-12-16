# Changelog

All notable changes to this project will be documented in this file.

## [0.1.0] - 2026-12-16

### Added
- Multi-crate Rust workspace (`rust-wa-core`, `rust-wa-whatsapp`, `rust-wa-workers`, `rust-wa-server`) inspired by `aldinokemal/go-whatsapp-web-multidevice` and powered by `whatsapp-rust`.
- Multi-account WhatsApp Web Multi-Device session management (QR code and pairing code login, SQLite session persistence, automatic restore on startup).
- Axum REST API with OpenAPI 3.1 specification (`/openapi.json`) and Swagger UI (`/swagger-ui/`).
- Messaging support for text, media (image, video, audio/PTT, document), location, contact, poll, link preview, interactive cards, and message actions (react, edit, delete, revoke, star, pin, read/played).
- Group, newsletter, chat, and directory management endpoints.
- Asynchronous Webhook Dispatcher with dual HMAC-SHA256 signatures, exponential backoff retries, and SSRF protection.
- CSV Blast Engine and Recurring Schedule Worker with IANA timezone/DST support and per-account cooldowns.
- Embedded Svelte 5 Operations Console (`rust-embed`) with live WebSocket event streaming.
- Model Context Protocol (MCP) server over Streamable HTTP (`/mcp`) and `--mcp-stdio`.
- Docker, Docker Compose, and GitHub Actions CI setup.
