# `rust-wa` Live End-to-End Verification Guide

This guide walks an operator through building `rust-wa`, pairing real WhatsApp accounts via both **QR Code** and **Phone Pairing Code**, sending text and media messages, verifying dual **HMAC-SHA256** webhook deliveries from incoming messages, testing the **MCP** server and **embedded Svelte 5 Dashboard**, confirming **SQLite session persistence across restarts**, and executing a **CSV Blast** campaign.

---

## 1. Prerequisites

Ensure the following tools and accounts are available on your workstation:

- **Rust Toolchain:** `rustc` and `cargo` `1.95+` (workspace uses Rust `2024` edition; verified with `1.100.1`).
- **Node.js & npm:** Node.js `20+` (verified with `v22.22.3`) and `npm` `10+` to compile `frontend/` before building `rust-wa-server`.
- **CLI Utilities:** `curl`, `jq` (optional, for inspecting JSON), and `base64` (standard on macOS/Linux).
- **Local Webhook Listener Runtime:** `python3` (stdlib only) or `node` (`>=18`) to run the HMAC-verifying webhook receiver below.
- **Optional Tunnel:** `ngrok` or `cloudflared` (only needed if testing external HTTPS webhook targets instead of a local listener with `ALLOW_PRIVATE_URLS=true`).
- **WhatsApp Mobile Accounts:**
  - At least **one WhatsApp account** on your phone to pair as a Linked Device (two accounts if testing concurrent multi-account switching).
  - A **second phone / WhatsApp account** to send incoming messages and trigger real webhook deliveries.

---

## 2. Configuration Reference (CLI Flags & Environment Variables)

All options below are defined in `crates/rust-wa-core/src/config.rs` (`Config`):

| CLI Flag | Environment Variable | Default | Purpose |
|---|---|---|---|
| `--host` | `APP_HOST` | `127.0.0.1` | Bind address. Non-loopback binds abort startup unless `APP_BASIC_AUTH` is set or `--allow-unauthenticated` is passed. |
| `--port` | `APP_PORT` | `3000` | HTTP server port. |
| `--basic-auth` | `APP_BASIC_AUTH` | *(none)* | Comma-separated `user:pass` pairs for HTTP Basic Auth across REST, Swagger, `/mcp`, `/ws`, and UI. |
| `--allow-unauthenticated` | `APP_ALLOW_UNAUTHENTICATED` | `false` | Explicitly allow non-loopback binds without `APP_BASIC_AUTH`. |
| `--database-url` | `DATABASE_URL` | *(none)* | SQLite connection string (takes priority over `DB_PATH`). |
| `--db-path` | `DB_PATH` | *(none)* | SQLite file path fallback; defaults to `./data/rust-wa.db` if neither `DATABASE_URL` nor `DB_PATH` is set. |
| `--storage-dir` | `STORAGE_DIR` | `./data/storage` | Base storage directory; per-device `whatsapp-rust` session DBs live under `<STORAGE_DIR>/sessions/<device_id>.db`. |
| `--max-file-size` | `MAX_FILE_SIZE` | `52428800` (50 MiB) | Maximum upload / remote media fetch size in bytes. |
| `--webhook` | `WHATSAPP_WEBHOOK` | *(none)* | Comma-separated global webhook target URL(s). |
| `--webhook-secret` | `WHATSAPP_WEBHOOK_SECRET` | `""` | Global HMAC-SHA256 signing secret. |
| `--webhook-events` | `WHATSAPP_WEBHOOK_EVENTS` | `""` | Comma-separated event allow-list (empty = all non-ephemeral events). |
| `--webhook-ignore-jids` | `WHATSAPP_WEBHOOK_IGNORE_JIDS` | `""` | Comma-separated ignore rules (`@g.us`, `@s.whatsapp.net`, `@lid`, or exact JID). |
| `--webhook-max-retries` | `WEBHOOK_MAX_RETRIES` | `5` | Maximum webhook delivery attempts before marking `failed`. |
| `--allow-private-urls` | `ALLOW_PRIVATE_URLS` | `false` | SSRF guard override; set `true` when pointing webhooks or media URLs at `127.0.0.1` / private LAN listeners. |
| `--rust-log` | `RUST_LOG` | `info` | `tracing_subscriber` filter level (all logs emit to `stderr`). |
| `--mcp-stdio` | *(CLI only)* | `false` | Run MCP server over `stdin`/`stdout` instead of starting the HTTP server. |

---

## 3. Build Frontend & Start `rust-wa`

`crates/rust-wa-server/build.rs` verifies `frontend/dist/index.html` exists at compile time because `rust-embed` bundles `frontend/dist` directly into the `rust-wa` binary.

### Step 3.1: Typecheck & Build the Svelte 5 Dashboard
From the repository root (`/Users/andaniom/Documents/Martin/rust-wa`):

```bash
npm --prefix frontend install
npm --prefix frontend run check && npm --prefix frontend run build
```

### Step 3.2: Build the Release Binary
```bash
cargo build --release -p rust-wa-server
```

### Step 3.3: Start the Local Webhook Listener (in Terminal 1)
Before starting `rust-wa` with `WHATSAPP_WEBHOOK=http://127.0.0.1:9090/webhook`, start a local listener that verifies **both** `X-Hub-Signature-256` and `X-Webhook-Signature-256` (see Section 7 for both Python and Node.js snippets).

Using Python 3:
```bash
export WEBHOOK_SECRET="super-secret-live-key"
python3 - <<'PY'
import hashlib, hmac, http.server, json, os

SECRET = os.environ["WEBHOOK_SECRET"].encode("utf-8")

class Handler(http.server.BaseHTTPRequestHandler):
    def do_POST(self):
        length = int(self.headers.get("Content-Length", "0"))
        raw_body = self.rfile.read(length)
        ts = self.headers.get("X-Webhook-Timestamp", "")
        hub_sig = self.headers.get("X-Hub-Signature-256", "")
        wh_sig = self.headers.get("X-Webhook-Signature-256", "")
        req_id = self.headers.get("X-Webhook-Request-Id", "")
        attempt = self.headers.get("X-Webhook-Attempt", "")

        expected_hub = "sha256=" + hmac.new(SECRET, raw_body, hashlib.sha256).hexdigest()
        signed_payload = f"{ts}.".encode("utf-8") + raw_body
        expected_wh = "sha256=" + hmac.new(SECRET, signed_payload, hashlib.sha256).hexdigest()

        hub_ok = hmac.compare_digest(hub_sig.lower(), expected_hub.lower())
        wh_ok = hmac.compare_digest(wh_sig.lower(), expected_wh.lower())

        print(f"\n=== Webhook Received (id={req_id}, attempt={attempt}) ===")
        print(f"X-Hub-Signature-256 valid:     {hub_ok}")
        print(f"X-Webhook-Signature-256 valid: {wh_ok}")
        try:
            print(json.dumps(json.loads(raw_body.decode("utf-8")), indent=2))
        except Exception:
            print(raw_body.decode("utf-8", errors="replace"))

        if not (hub_ok and wh_ok):
            self.send_response(401)
            self.end_headers()
            self.wfile.write(b"invalid signature")
            return

        self.send_response(200)
        self.end_headers()
        self.wfile.write(b"ok")

    def log_message(self, format, *args):
        pass

print("Listening on http://127.0.0.1:9090/webhook ...")
http.server.HTTPServer(("127.0.0.1", 9090), Handler).serve_forever()
PY
```

### Step 3.4: Start `rust-wa` (in Terminal 2)
```bash
export APP_HOST=127.0.0.1
export APP_PORT=3000
export APP_BASIC_AUTH="admin:changeme"
export DATABASE_URL="sqlite://./data/rust-wa.db"
export STORAGE_DIR="./data/storage"
export WHATSAPP_WEBHOOK="http://127.0.0.1:9090/webhook"
export WHATSAPP_WEBHOOK_SECRET="super-secret-live-key"
export WHATSAPP_WEBHOOK_EVENTS="message,message.reaction,message.ack,device.paired,device.connected,device.disconnected,webhook.test"
export ALLOW_PRIVATE_URLS=true
export RUST_LOG=info

./target/release/rust-wa
```

*(Note: Setting `ALLOW_PRIVATE_URLS=true` is required only when sending webhooks or fetching media from `127.0.0.1` / private RFC1918 addresses. Leave `ALLOW_PRIVATE_URLS=false` in production.)*

---

## 4. Verify Core Endpoints: Health, Embedded UI, Swagger, Metrics & MCP

Open **Terminal 3** and run the following checks:

### 4.1 Health Check (Unauthenticated)
```bash
curl -sS http://127.0.0.1:3000/health | jq .
```
Expected: `200 OK` with `"code": "SUCCESS"` and `results.status == "ok"`.

### 4.2 Basic Auth Enforcement & Embedded Svelte Dashboard (`/`)
Verify unauthenticated requests are rejected with `401 UNAUTHORIZED`, and authenticated `GET /` returns `200 OK` with `text/html` and `ETag`:
```bash
# Should return 401
curl -s -o /dev/null -w "%{http_code}\n" http://127.0.0.1:3000/

# Should return 200 and HTML
curl -s -u admin:changeme -D - http://127.0.0.1:3000/ -o /dev/null | head -n 10
```
Open `http://127.0.0.1:3000/` in your browser and sign in with `admin` / `changeme`. Confirm the **rust-wa Operations Console** renders with:
- **Multi-Account Fleet & Stream Strip** (sticky `56px` top bar): active WhatsApp device slot `<select>` switcher, `sender_ref` badge, fleet health pills (`Total`, `Connected`, `Pending Pair`), live **`/ws Connected`** stream pill with event counter and reconnect button, plus **Swagger** (`/swagger-ui`) and **`/metrics`** quick links (and mobile navigation toggle below `1024px`).
- **Left Navigation Rail** (hash-routed views that never collide with top-level REST paths):
  - **Devices** (`#/devices` — *Account Fleet & Pairing*)
  - **Chats** (`#/chats` — *Live Inbox & Message Inspector*)
  - **Send Studio** (`#/send` — *Dispatch Studio & Recurrence Composer*)
  - **Groups & Directory** (`#/groups` — *Groups, Directory & Channels*)
  - **Blast & Schedules** (`#/blast` — *Blast Campaigns & Scheduler*)
  - **Webhooks & Stream** (`#/webhooks` — *Webhook Telemetry & Live Stream*)

### 4.3 OpenAPI Spec & Swagger UI
```bash
curl -s -u admin:changeme http://127.0.0.1:3000/openapi.json | jq '.info, (.paths | keys | length)'
curl -s -o /dev/null -w "%{http_code}\n" -u admin:changeme http://127.0.0.1:3000/swagger-ui/
```
Browse `http://127.0.0.1:3000/swagger-ui/` to inspect the interactive OpenAPI 3.1 documentation.

### 4.4 Application Info & Prometheus Metrics
```bash
curl -s -u admin:changeme http://127.0.0.1:3000/app/info | jq .
curl -s -u admin:changeme http://127.0.0.1:3000/app/metrics | jq .
curl -s -u admin:changeme http://127.0.0.1:3000/metrics | grep -E "rustwa_(uptime_seconds|messages_sent_total|media_downloads_total)"
```
Confirm `/app/metrics` includes `media_downloads_total` and `/metrics` exports `rustwa_media_downloads_total`.

### 4.5 MCP Server Verification (Streamable HTTP & `--mcp-stdio`)
1. **Streamable HTTP (`POST /mcp`):**
   ```bash
   curl -sS -u admin:changeme \
     -H "Content-Type: application/json" \
     -H "Accept: application/json, text/event-stream" \
     -d '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26","capabilities":{},"clientInfo":{"name":"curl-check","version":"1.0"}}}' \
     http://127.0.0.1:3000/mcp
   ```
2. **Stdio Mode (`--mcp-stdio`):**
   (Run against a separate DB/storage path or after stopping the HTTP server so SQLite session files aren't held simultaneously):
   ```bash
   printf '%s\n%s\n' \
     '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26","capabilities":{},"clientInfo":{"name":"stdio-check","version":"1.0"}}}' \
     '{"jsonrpc":"2.0","method":"notifications/initialized"}' \
     | ./target/release/rust-wa --mcp-stdio --database-url "sqlite://./data/mcp-check.db" --storage-dir "./data/mcp-storage"
   ```
   Verify `stdout` emits only valid JSON-RPC frames while `tracing` logs appear solely on `stderr`.

---

## 5. Create Device & Pair Real WhatsApp Account (QR Code & Pairing Code)

### 5.1 Create a Device Slot
Via REST:
```bash
curl -sS -u admin:changeme -X POST http://127.0.0.1:3000/devices \
  -H "Content-Type: application/json" \
  -d '{
    "device_id": "primary",
    "display_name": "Primary WhatsApp"
  }' | jq .
```
*(Or click **New Device Slot** in the **Devices** view at `#/devices` in the Svelte UI.)*

### 5.2 Method A: Pair via QR Code
1. Request a QR code from the API (or click **Pair Device** on the slot card in `#/devices` to scroll to the inline **Live Pairing & Per-Device Webhook Configuration** workbench with **QR Code** selected):
   ```bash
   curl -sS -u admin:changeme http://127.0.0.1:3000/devices/primary/login > /tmp/qr.json
   jq '{device_id: .results.device_id, qr_duration: .results.qr_duration, qr_code_len: (.results.qr_code | length)}' /tmp/qr.json
   ```
   To save the PNG locally if pairing from CLI:
   ```bash
   jq -r '.results.qr_image_base64' /tmp/qr.json | sed 's|^data:image/png;base64,||' | base64 -d > /tmp/wa-qr.png
   open /tmp/wa-qr.png   # macOS (or xdg-open on Linux)
   ```
2. On your phone: open **WhatsApp** -> **Settings** (or **⋮**) -> **Linked Devices** -> **Link a Device** -> scan the QR code shown in the **Device Pairing** workbench (`Expires in ...s` / **Refresh QR**, with live `device.qr` rotations arriving over `/ws`) or `/tmp/wa-qr.png`.
3. Confirm pairing succeeded:
   ```bash
   curl -sS -u admin:changeme http://127.0.0.1:3000/devices/primary/status | jq .
   ```
   Verify `results.is_connected == true`, `results.is_logged_in == true`, and `results.jid` shows your WhatsApp JID (e.g., `15551234567@s.whatsapp.net`). Also confirm Terminal 1 received a signed `device.paired` / `device.connected` webhook.

### 5.3 Method B: Pair via 8-Character Phone Pairing Code
Create a second device slot (or use a fresh slot) and pair using a phone number in international digits (no `+`, spaces, or dashes):

```bash
curl -sS -u admin:changeme -X POST http://127.0.0.1:3000/devices \
  -H "Content-Type: application/json" \
  -d '{"device_id": "secondary", "display_name": "Secondary Account"}' | jq .

curl -sS -u admin:changeme -X POST http://127.0.0.1:3000/devices/secondary/login/code \
  -H "Content-Type: application/json" \
  -d '{"phone": "15559876543"}' | jq .
```
1. The response returns `"pair_code": "XXXX-XXXX"` (or 8 alphanumeric characters; also available in the **Device Pairing** workbench -> **8-Char Phone Code** -> **Get Code** with one-click **Copy**).
2. On the target phone: **WhatsApp** -> **Linked Devices** -> **Link a Device** -> **Link with phone number instead** -> enter the 8-character pairing code.
3. Verify status:
   ```bash
   curl -sS -u admin:changeme http://127.0.0.1:3000/devices/secondary/status | jq .
   ```
4. *(Optional UI check)*: In `#/devices`, click **Webhook** on either device card to inspect or update its **Per-Device Webhook** override (Target URL, HMAC Signing Secret, Event Filters checkboxes, Custom Headers `webhook_header_names` badges with **Clear Saved** / **+ Add Header**, TLS verification toggle, **Send Test Ping**, **Save Webhook**). For already-paired slots, verify the **Paired** badge (`Logout to Re-pair` guidance), **Live Status** check, **Account Push Name**, and **Profile Avatar Image** upload controls.

---

## 6. Send Real Text & Media Messages, Multi-Account Switching & Groups

Set a target recipient phone number (international format, e.g., `15550001111`):
```bash
export TARGET_PHONE="15550001111"
```

### 6.1 Send Text Message (`POST /send/message`)
Use `X-Device-Id` and `Idempotency-Key`:
```bash
curl -sS -u admin:changeme -X POST http://127.0.0.1:3000/send/message \
  -H "Content-Type: application/json" \
  -H "X-Device-Id: primary" \
  -H "Idempotency-Key: live-verify-msg-001" \
  -d "{
    \"phone\": \"$TARGET_PHONE\",
    \"message\": \"Hello from rust-wa live verification!\"
  }" | jq .
```
Re-run the exact same `curl` command with the same `Idempotency-Key` and verify it replays the cached response without sending a duplicate WhatsApp message.

### 6.2 Send Image (`POST /send/image`)
Prepare a sample PNG or JPEG (e.g., `/tmp/wa-qr.png` or any test image):
```bash
curl -sS -u admin:changeme -X POST http://127.0.0.1:3000/send/image \
  -H "X-Device-Id: primary" \
  -F "phone=$TARGET_PHONE" \
  -F "caption=Image sent via rust-wa multipart" \
  -F "image=@/tmp/wa-qr.png;type=image/png" | jq .
```
*(JSON `{"phone":"...","image_url":"https://...","caption":"..."}` is also supported on `POST /send/image`.)*

### 6.3 Send Document (`POST /send/file`)
```bash
printf 'rust-wa live verification document\n' > /tmp/rust-wa-sample.txt

curl -sS -u admin:changeme -X POST http://127.0.0.1:3000/send/file \
  -H "X-Device-Id: primary" \
  -F "phone=$TARGET_PHONE" \
  -F "caption=Document sent via rust-wa" \
  -F "filename=rust-wa-sample.txt" \
  -F "file=@/tmp/rust-wa-sample.txt;type=text/plain" | jq .
```

### 6.4 Multi-Account Switching, Send Studio, Groups & Directory
- **Multi-Account Switching:**
  - Via REST: pass `-H "X-Device-Id: secondary"` (or `?device_id=secondary`) to `/send/message` and verify the message arrives from your secondary WhatsApp number.
  - Via Svelte UI: switch the active device slot `<select>` in the top **Multi-Account Fleet & Stream Strip** (`Header`) between `primary` and `secondary` (which automatically updates `X-Device-Id` and reconnects `/ws`), then open **Send Studio** (`#/send`).
- **Send Studio (`#/send` — *Dispatch Studio & Recurrence Composer*):**
  - Switch across all 12 payload tabs (`Text`, `Image`, `Video`, `Audio`, `File`, `Sticker`, `Contact`, `Link`, `Location`, `Poll`, `Interactive`, `Presence`), verify recipient registration inline with **Check WhatsApp**, configure `mentions`, ephemeral `duration`, and audio/video `media_duration`, toggle **File** vs **URL** vs **Base64** (`content_base64`, `filename`, `mime_type`) and **Compress Media** / **View Once** / **Voice Note (PTT)** in **Media & Flag Options**, add carousel cards with optional `image_url`, configure **Schedule & Recurrence** (`once`, `daily`, `weekly` weekdays, `monthly` day of month, `End At`, `Occurrence Limit`, IANA `timezone`) and **Idempotency-Key** (**Generate UUID**), and inspect the response in the **Live JSON Outcome Inspector**.
- **Groups, Directory & Channels (`#/groups`):**
  ```bash
  # List joined groups for primary device
  curl -sS -u admin:changeme -H "X-Device-Id: primary" \
    "http://127.0.0.1:3000/user/my/groups?limit=10" | jq .

  # Export participants CSV for a group JID (replace <GROUP_JID>)
  curl -sS -u admin:changeme -H "X-Device-Id: primary" \
    "http://127.0.0.1:3000/group/participants/export?group_id=<GROUP_JID>"
  ```
  - In **Groups & Roster** (`#/groups`), create groups (**Create Group**), inspect/join invite links (**Join / Inspect Invite Link**), toggle **Group Lock** / **Announce**, edit subject/topic, upload or remove **Group Photo** (`POST /group/photo`), manage **Participant Roster** (**Add** / **Promote** / **Demote** / **Remove** / **CSV Export**), and **Approve** / **Reject** pending join requests.
  - Switch to the **Directory & Channels** sub-tab to run **Phone Number WhatsApp Check** + **User Info** (with avatar, business profile, and **Subscribe Presence**), search **Detailed Contacts**, inspect **Account Privacy & Blocklist**, and browse/follow/unfollow **Followed Newsletters** and **Recent Channel Messages**.

---

## 7. Verify Incoming Messages & Webhook HMAC Signatures

### 7.1 Trigger a Signed Test Webhook
```bash
curl -sS -u admin:changeme -X POST http://127.0.0.1:3000/webhooks/test \
  -H "Content-Type: application/json" \
  -H "X-Device-Id: primary" \
  -d '{}' | jq .
```
Confirm Terminal 1 prints `X-Hub-Signature-256 valid: True` and `X-Webhook-Signature-256 valid: True` for `"event": "webhook.test"`.

### 7.2 Send a Real Incoming Message & Verify Delivery
1. From your **second phone**, send a WhatsApp text message (e.g., `"Ping from mobile"`) and an image to the paired `primary` WhatsApp number.
2. **Check Terminal 1 (Webhook Listener):** Confirm `"event": "message"` arrives with:
   - Valid `X-Hub-Signature-256` (`HMAC-SHA256(secret, raw_body)`)
   - Valid `X-Webhook-Signature-256` (`HMAC-SHA256(secret, "{X-Webhook-Timestamp}.{raw_body}")`)
   - Envelope `{ event, device_id: "primary", device_jid, timestamp, payload: { id, chat_id, from, from_name, body, ... } }`
3. **Check Delivery Audit Log (`GET /webhooks/deliveries`):**
   ```bash
   curl -sS -u admin:changeme "http://127.0.0.1:3000/webhooks/deliveries?device_id=primary&limit=10" | jq .
   ```
   Verify `status == "delivered"`, `http_status == 200`, and `attempts == 1`.
4. **Check Svelte UI:**
   - Open **Chats** (`#/chats` — *Live Inbox & Message Inspector*) to see the incoming message appear in real time over `/ws`, alongside live `message.ack` delivery/read ticks and `chat_presence`/`presence` indicators. Test thread controls (**Disappearing: Off / 24h / 7d / 90d**, **Mark Read** / **Mark Unread**, **Pin**, **Archive**, **Backfill History**, **Media Only** filter) and the keyboard/touch-accessible `⋯` (**Open message actions**) menu (Reply, React, Edit, Star, Pin, Forward with optional `Force re-upload`, Mark Read, Mark Played on audio/PTT, Download, Revoke, Delete).
   - Open **Webhooks & Stream** (`#/webhooks` — *Webhook Telemetry & Live Stream*) to check the **Compact Gateway Telemetry Strip** (including `media downloads`), send a test event with **Send Signed Test**, filter the **Delivery Audit** table (`All`, `Delivered`, `Pending`, `Failed`, or active-device scope), click **Inspect** or **Replay**, and switch between **Delivery Inspector** and **Live /ws Stream**.

### Alternative Node.js Webhook Listener Snippet
If you prefer Node.js (`>=18`) instead of Python for Terminal 1:
```bash
WEBHOOK_SECRET="super-secret-live-key" node -e '
const http = require("http");
const crypto = require("crypto");
const secret = process.env.WEBHOOK_SECRET;

function safeEq(a, b) {
  const ab = Buffer.from(a.toLowerCase(), "utf8");
  const bb = Buffer.from(b.toLowerCase(), "utf8");
  return ab.length === bb.length && crypto.timingSafeEqual(ab, bb);
}

http.createServer((req, res) => {
  const chunks = [];
  req.on("data", c => chunks.push(c));
  req.on("end", () => {
    const raw = Buffer.concat(chunks);
    const ts = req.headers["x-webhook-timestamp"] || "";
    const hub = req.headers["x-hub-signature-256"] || "";
    const wh = req.headers["x-webhook-signature-256"] || "";

    const expHub = "sha256=" + crypto.createHmac("sha256", secret).update(raw).digest("hex");
    const expWh = "sha256=" + crypto.createHmac("sha256", secret)
      .update(Buffer.concat([Buffer.from(`${ts}.`, "utf8"), raw])).digest("hex");

    const ok = safeEq(hub, expHub) && safeEq(wh, expWh);
    console.log({ id: req.headers["x-webhook-request-id"], hubOk: safeEq(hub, expHub), whOk: safeEq(wh, expWh) });
    console.log(raw.toString("utf8"));
    res.writeHead(ok ? 200 : 401);
    res.end(ok ? "ok" : "invalid signature");
  });
}).listen(9090, "127.0.0.1", () => console.log("Listening on http://127.0.0.1:9090/webhook"));
'
```

---

## 8. Verify SQLite Persistence Across Server Restart & Blast CSV Execution

### 8.1 Persistence & Auto-Reconnect Across Restart
1. In **Terminal 2**, stop `rust-wa` gracefully with `Ctrl+C` (`SIGINT`).
2. Confirm clean shutdown logs (`rust-wa shutdown complete`).
3. Re-launch `./target/release/rust-wa` using the **same** `DATABASE_URL` and `STORAGE_DIR` environment variables.
4. Wait ~3–5 seconds and check device status without re-scanning any QR code:
   ```bash
   curl -sS -u admin:changeme http://127.0.0.1:3000/devices/primary/status | jq .
   ```
   Verify `is_connected == true` and `is_logged_in == true`.
5. Confirm persisted chat and message history survived the restart:
   ```bash
   curl -sS -u admin:changeme -H "X-Device-Id: primary" "http://127.0.0.1:3000/chats?limit=10" | jq .
   ```

### 8.2 Blast CSV Preview & Rate-Limited Execution
1. Create a small UTF-8 CSV file (include a duplicate row to verify automatic JID deduplication):
   ```bash
   cat <<EOF > /tmp/blast_test.csv
   phone,name,code
   $TARGET_PHONE,Alice,VIP-101
   +$TARGET_PHONE,Alice Duplicate,VIP-101
   EOF
   ```
2. Preview the Blast (`POST /send/blasts/preview`) and capture `sender_ref`:
   ```bash
   curl -sS -u admin:changeme -X POST http://127.0.0.1:3000/send/blasts/preview \
     -H "X-Device-Id: primary" \
     -F "recipients_csv=@/tmp/blast_test.csv;type=text/csv" \
     -F "name=Live Verification Blast" \
     -F "message_type=text" \
     -F "template=Hi {{name}}, your verification code is {{code}}." > /tmp/blast_preview.json

   jq . /tmp/blast_preview.json
   ```
   Confirm `results.total_recipients == 1`, `results.skipped_duplicates == 1`, and `results.preview[0].rendered_message == "Hi Alice, your verification code is VIP-101."`.
3. Launch the Blast (`POST /send/blasts`) with `interval_seconds=3` and the returned `sender_ref`:
   ```bash
   export SENDER_REF=$(jq -r '.results.sender_ref' /tmp/blast_preview.json)

   curl -sS -u admin:changeme -X POST http://127.0.0.1:3000/send/blasts \
     -H "X-Device-Id: primary" \
     -H "Idempotency-Key: live-blast-001" \
     -F "recipients_csv=@/tmp/blast_test.csv;type=text/csv" \
     -F "name=Live Verification Blast" \
     -F "message_type=text" \
     -F "template=Hi {{name}}, your verification code is {{code}}." \
     -F "interval_seconds=3" \
     -F "sender_ref=$SENDER_REF" > /tmp/blast_created.json

   jq . /tmp/blast_created.json
   ```
4. Poll progress (`GET /send/blasts/{id}` and `/recipients`) or watch live updates in **Blast & Schedules** (`#/blast` — *Blast Campaigns & Scheduler* -> **Blast Campaigns** sub-tab for the **Two-Step CSV Blast Wizard**, **Active Campaigns & Progress** bars with `last_error` surfacing and **Pause** / **Resume** / **Cancel**, and **Recipient Drill-down**, plus **Scheduled Queue** with `last_error` and **Inspect** detail drawer via `GET /send/schedules/{id}`):
   ```bash
   export BLAST_ID=$(jq -r '.results.id' /tmp/blast_created.json)
   sleep 5
   curl -sS -u admin:changeme -H "X-Device-Id: primary" "http://127.0.0.1:3000/send/blasts/$BLAST_ID" | jq .
   curl -sS -u admin:changeme -H "X-Device-Id: primary" "http://127.0.0.1:3000/send/blasts/$BLAST_ID/recipients" | jq .
   ```
   Confirm `status == "completed"`, `sent == 1`, `pending == 0`, and the recipient phone receives the rendered message.

---

## 9. Cleanup (Optional)
To cleanly unlink a paired device from WhatsApp and delete its local session database:
```bash
curl -sS -u admin:changeme -X DELETE http://127.0.0.1:3000/devices/primary | jq .
curl -sS -u admin:changeme -X DELETE http://127.0.0.1:3000/devices/secondary | jq .
```
