# Stage 1: Build Svelte 5 frontend
FROM node:22-alpine AS frontend-builder
WORKDIR /app/frontend
COPY frontend/package.json frontend/package-lock.json ./
RUN npm ci
COPY frontend/ ./
RUN npm run check && npm run build

# Stage 2: Build Rust binary (embeds frontend/dist via rust-embed)
FROM rust:1.100-bookworm AS rust-builder
WORKDIR /app
COPY Cargo.toml Cargo.lock ./
COPY crates/ ./crates/
COPY --from=frontend-builder /app/frontend/dist ./frontend/dist
RUN cargo build --release --bin rust-wa

# Stage 3: Minimal runtime image
FROM debian:bookworm-slim AS runtime
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates curl \
    && rm -rf /var/lib/apt/lists/* \
    && useradd --create-home --uid 10001 rustwa

WORKDIR /app
COPY --from=rust-builder /app/target/release/rust-wa /usr/local/bin/rust-wa
RUN mkdir -p /app/data/storage && chown -R rustwa:rustwa /app

USER rustwa
EXPOSE 3000

ENV APP_HOST=0.0.0.0 \
    APP_PORT=3000 \
    DB_PATH=/app/data/rust-wa.db \
    STORAGE_DIR=/app/data/storage \
    RUST_LOG=info

HEALTHCHECK --interval=30s --timeout=5s --start-period=10s --retries=3 \
    CMD curl -fsS http://127.0.0.1:${APP_PORT}/health || exit 1

ENTRYPOINT ["rust-wa"]
