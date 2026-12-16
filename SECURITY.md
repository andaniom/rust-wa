# Security Policy

## Reporting a Vulnerability

If you discover a security vulnerability in `rust-wa` (for example, related to SSRF filtering, authentication bypass, webhook signature verification, or session storage isolation), please **do not open a public issue**.

Instead, report it privately via GitHub Security Advisories on the repository (`Security` -> `Advisories` -> `Report a vulnerability`) or contact the maintainer directly.

Please include:
- A clear description of the vulnerability and potential impact
- Steps to reproduce or a minimal proof of concept
- Affected version or commit hash

## Security Best Practices for Self-Hosting

- Always set `--basic-auth` / `APP_BASIC_AUTH` when exposing `rust-wa` beyond `127.0.0.1`.
- Leave `--allow-private-urls` disabled unless you explicitly trust internal webhook/media targets.
- Configure `WHATSAPP_WEBHOOK_SECRET` and verify the HMAC-SHA256 signatures on your webhook receiver.
- Protect `./data/` (contains SQLite session keys and message history).
