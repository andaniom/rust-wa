# Contributing to rust-wa

Thank you for your interest in contributing to `rust-wa`!

## Development Setup

1. Install **Rust 1.95+** and **Node.js 20+**.
2. Install frontend dependencies and build the embedded UI bundle:
   ```bash
   npm --prefix frontend ci
   npm --prefix frontend run build
   ```
3. Run the backend test suite and linter:
   ```bash
   cargo test --workspace --all-targets
   cargo clippy --workspace --all-targets -- -D warnings
   ```
4. If editing `frontend/`, verify Svelte typechecking and production build:
   ```bash
   npm --prefix frontend run check
   npm --prefix frontend run build
   ```

## Guidelines

- Keep REST API handlers, `utoipa` OpenAPI schemas, and MCP tools aligned.
- Add unit or integration tests for new endpoints, worker behaviors, or database migrations.
- Never commit local SQLite databases (`data/`, `*.db*`), `.env` files, or build artifacts (`target/`).
