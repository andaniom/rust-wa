---
name: rust-wa Operations Console
description: Warm-stone and deep-pine operational dashboard for multi-account WhatsApp Web gateway orchestration.
colors:
  pine-600: "#115E46"
  pine-700: "#0D4A37"
  pine-800: "#093829"
  pine-soft: "#E6F2ED"
  pine-border: "#B7DFC7"
  bg-canvas: "#F6F4EF"
  bg-chrome: "#ECE8DF"
  bg-surface: "#FFFFFF"
  bg-inset: "#F1EEE7"
  bg-hover: "#EAE6DC"
  border-hairline: "#DBD6CA"
  border-strong: "#C6BFB0"
  ink-primary: "#161A18"
  ink-secondary: "#545C58"
  ink-muted: "#737B76"
  ok-text: "#146C43"
  ok-bg: "#E6F4EC"
  ok-border: "#B7DFC7"
  warn-text: "#9A5B04"
  warn-bg: "#FEF4E1"
  warn-border: "#F4D59B"
  danger-text: "#B42318"
  danger-bg: "#FEECEB"
  danger-border: "#F6C1BC"
  info-text: "#1D4E89"
  info-bg: "#EBF3FC"
  info-border: "#C2D9F4"
  selection-bg: "#D5ECE1"
  selection-ink: "#093829"
typography:
  headline:
    fontFamily: "Public Sans, system-ui, -apple-system, BlinkMacSystemFont, Segoe UI, sans-serif"
    fontSize: "1.25rem"
    fontWeight: 600
    lineHeight: 1.3
    letterSpacing: "-0.015em"
  title:
    fontFamily: "Public Sans, system-ui, -apple-system, BlinkMacSystemFont, Segoe UI, sans-serif"
    fontSize: "0.9375rem"
    fontWeight: 600
    lineHeight: 1.35
  body:
    fontFamily: "Public Sans, system-ui, -apple-system, BlinkMacSystemFont, Segoe UI, sans-serif"
    fontSize: "0.875rem"
    fontWeight: 400
    lineHeight: 1.45
  label:
    fontFamily: "Public Sans, system-ui, -apple-system, BlinkMacSystemFont, Segoe UI, sans-serif"
    fontSize: "0.75rem"
    fontWeight: 500
    lineHeight: 1.35
  mono:
    fontFamily: "JetBrains Mono, ui-monospace, SFMono-Regular, Menlo, Monaco, Consolas, monospace"
    fontSize: "0.75rem"
    fontWeight: 400
    lineHeight: 1.4
rounded:
  control: "6px"
  surface: "8px"
  pill: "9999px"
spacing:
  xs: "4px"
  sm: "8px"
  md: "16px"
  lg: "20px"
  xl: "24px"
components:
  button-primary:
    backgroundColor: "{colors.pine-600}"
    textColor: "#FFFFFF"
    typography: "{typography.label}"
    rounded: "{rounded.control}"
    padding: "8px 16px"
  button-primary-hover:
    backgroundColor: "{colors.pine-700}"
    textColor: "#FFFFFF"
  button-primary-active:
    backgroundColor: "{colors.pine-800}"
    textColor: "#FFFFFF"
  button-secondary:
    backgroundColor: "{colors.bg-surface}"
    textColor: "{colors.ink-primary}"
    typography: "{typography.label}"
    rounded: "{rounded.control}"
    padding: "6px 12px"
  button-secondary-hover:
    backgroundColor: "{colors.bg-hover}"
    textColor: "{colors.ink-primary}"
  button-danger:
    backgroundColor: "{colors.danger-bg}"
    textColor: "{colors.danger-text}"
    typography: "{typography.label}"
    rounded: "{rounded.control}"
    padding: "6px 12px"
  surface-card:
    backgroundColor: "{colors.bg-surface}"
    textColor: "{colors.ink-primary}"
    rounded: "{rounded.surface}"
    padding: "20px"
  surface-inset:
    backgroundColor: "{colors.bg-inset}"
    textColor: "{colors.ink-primary}"
    rounded: "{rounded.control}"
    padding: "12px"
  field-control:
    backgroundColor: "{colors.bg-surface}"
    textColor: "{colors.ink-primary}"
    typography: "{typography.body}"
    rounded: "{rounded.control}"
    padding: "8px 12px"
  header-strip:
    backgroundColor: "{colors.bg-chrome}"
    textColor: "{colors.ink-primary}"
    height: "56px"
  sidebar-rail:
    backgroundColor: "{colors.bg-chrome}"
    textColor: "{colors.ink-secondary}"
    width: "232px"
---

# Design System: `rust-wa` Operations Console

## Overview

**Creative North Star: "Warm-Stone & Deep Pine Dispatch"**

The `rust-wa` Operations Console is a single-binary embedded Svelte 5 web dashboard (`Operate` surface mode) for administering multi-account WhatsApp Web gateways. Designed for bright daylight operational workflows, it replaces generic slate-and-emerald admin templates with archival warm-stone paper surfaces, crisp `1px` structural hairlines, tabular monospace telemetry, and deep pine reserved strictly for primary actions, active selections, and live session indicators.

Every surface, control, and data table is engineered for high-density scanability and zero dead controls: every input maps directly to a verified Rust DTO and REST/WebSocket endpoint, all fonts are bundled offline via `@fontsource` so the embedded `rust-embed` binary requires zero external network requests, and SPA navigation uses hash URLs (`#/...`) to avoid colliding with top-level REST/WebSocket API routes.

**Key Characteristics:**
- **Stitch by Google Project:** `rust-wa Operations Console` (Project ID `5023668808342008148`, Design System ID `assets/14760805024992115281`).
- **Signature Operational Move:** A persistent `56px` **Multi-Account Fleet & Stream Strip** anchored across every view showing the active `device_id` switcher, `sender_ref` preview, fleet health summary pills, and live `/ws` stream status with one-click reconnect.
- **Zero-Runtime-Network Bundling:** Self-hosted `@fontsource/public-sans` (`400`–`700`) and `@fontsource/jetbrains-mono` (`400`–`600`) imported in `frontend/src/main.ts` and compiled into `frontend/dist/`.
- **Verified Clean Craft Floor:** Verified with `impeccable detect frontend/src` across all 18 `.css`, `.svelte`, and `.ts` files.

### Stitch Screen Reference Registry

| # | Route Hash | View File | Stitch Screen ID | Screen Title |
|---|---|---|---|---|
| 1 | `#/devices` | `frontend/src/views/DevicesView.svelte` | `33a3e164fb88469798b3802e899ee8ea` | Account Fleet & Pairing Workspace |
| 2 | `#/chats` | `frontend/src/views/ChatsView.svelte` | `f7cc8406c73244a09c63d6184d18dbf4` | Live Inbox & Message Inspector |
| 3 | `#/send` | `frontend/src/views/SendView.svelte` | `ae423ba10cdf4aaab3dbc3c600b73fcd` | Dispatch Studio & Recurrence Composer |
| 4 | `#/blast`, `#/groups` | `frontend/src/views/BlastView.svelte`, `frontend/src/views/GroupsView.svelte` | `576f03f257a44affb2215489c8f5d03b` | Blast Campaigns, Scheduler & Directory |
| 5 | `#/webhooks` | `frontend/src/views/WebhooksView.svelte` | `5a316b8a03214be99dc133dd062142b9` | Webhook Telemetry & Live Stream |

---

## Colors

The palette is strictly **Restrained** (`frontend/src/app.css`). Warm stone neutrals carry structural hierarchy while semantic colors appear only where operational state demands immediate recognition.

### Primary
- **Deep Pine** (`--pine-600`): Primary action buttons, active navigation labels, active device card outlines, and `2px` `:focus-visible` outlines.
- **Deep Pine Hover** (`--pine-700`): Hover state for primary buttons, active badge text, and outgoing quote/sender accents.
- **Deep Pine Pressed** (`--pine-800`): Pressed state for primary buttons, pairing-code displays, and outgoing sender headers.
- **Pine Tint** (`--pine-soft`): Active list row fill (Chats, Groups, Blast selection, Delivery Audit selection), active device badge fill, and outgoing message bubble surface.
- **Pine Edge** (`--pine-border`): `1px` border framing pine-tinted badges, outgoing bubbles, and pairing-code callouts.

### Neutral
- **Warm Archival Stone** (`--bg-canvas`): Main workspace ground behind cards and chat message timelines.
- **Cool Stone Chrome** (`--bg-chrome`): Persistent `232px` left navigation rail, mobile navigation drawer, and sticky `56px` Fleet & Stream Strip.
- **Pure Paper** (`--bg-surface`): Elevated cards, tables, modals, form inputs, and incoming message bubbles.
- **Stone Inset** (`--bg-inset`): Subtle nested wells, table headers, JSON payload/response blocks, segmented control tracks, and revoked-message containers.
- **Stone Hover** (`--bg-hover`): Hover background on secondary buttons, sidebar links, and inline icon triggers.
- **Stone Hairline** (`--border-hairline`): Primary `1px` structural divider between surfaces, table rows, and pane boundaries.
- **Stone Strong** (`--border-strong`): `1px` border on interactive inputs, secondary buttons, and segmented controls.
- **Charcoal Ink** (`--ink-primary`): Headings, body copy, table cell values, and form text (17.4:1 contrast on pure paper, 15.9:1 on warm canvas).
- **Slate Moss** (`--ink-secondary`): Supporting descriptions, table headers, and secondary metadata (6.7:1 contrast on pure paper).
- **Muted Pebble** (`--ink-muted`): Placeholders, tertiary timestamps, and disabled-affordance captions.

### Semantic & Browser Tokens
- **Success (`--ok-text`, `--ok-bg`, `--ok-border`):** Connected device slots, delivered webhooks, WhatsApp-registered phone checks, and HTTP `< 400` badges.
- **Warning (`--warn-text`, `--warn-bg`, `--warn-border`):** Pending/paused blasts and schedules, pending `/ws` reconnection, reconnect-ready sessions, and group announcement mode.
- **Danger (`--danger-text`, `--danger-bg`, `--danger-border`):** Destructive actions (`Delete`, `Revoke`, `Leave Group`, `Cancel`, `Block`), failed deliveries, offline `/ws` state, and inline error callouts.
- **Info (`--info-text`, `--info-bg`, `--info-border`):** Active `running` / `sending` blast progress indicators.
- **Selection & Focus (`--selection-bg`, `--selection-ink`, `--focus-ring`):** Pine-tinted text selection and `3px` focus halo (`rgba(17, 94, 70, 0.35)`) on `.field-control:focus`.

### Named Rules
**The Restrained Pine Rule.** Use `--pine-600` only for primary calls to action, active navigation indicators, and live selection accents. Never paint large structural backgrounds or multiple competing buttons in saturated pine.

**The Semantic Honesty Rule.** Reserve `--ok-*`, `--warn-*`, `--danger-*`, and `--info-*` strictly for live operational status and destructive actions—never for decorative category tags.

---

## Typography

**UI & Body Font:** `Public Sans` (bundled via `@fontsource/public-sans` weights `400`, `500`, `600`, `700` with `system-ui, -apple-system, BlinkMacSystemFont, "Segoe UI", sans-serif` fallback).  
**Data & Code Font:** `JetBrains Mono` (bundled via `@fontsource/jetbrains-mono` weights `400`, `500`, `600` with `ui-monospace, SFMono-Regular, Menlo, Monaco, Consolas, monospace` fallback).

**Character:** Compact, geometric-neutral sans-serif paired with crisp monospace data formatting so phone numbers, WhatsApp JIDs (`@s.whatsapp.net`, `@g.us`, `@newsletter`), `sender_ref` hashes, timestamps, and HTTP statuses align cleanly in columns.

### Hierarchy
- **Headline (`h1`):** Weight `600`, `1.25rem` (`20px`), line-height `1.3`, tracking `-0.015em` (`tracking-tight`). Used once per view header.
- **Title (`h2` / `h3`):** Weight `600`, `0.9375rem` (`15px`) for panel headings and `0.875rem` (`14px`) for sub-cards, line-height `1.35`–`1.4`.
- **Body:** Weight `400`/`500`, `0.875rem` (`14px`) base (`html, body`) and `0.8125rem` (`13px`) dense console copy and chat bubbles, line-height `1.45`.
- **Label:** Weight `500`/`600`, `0.75rem` (`12px`) for form labels, table headers, and compact buttons; `0.6875rem` (`11px`) for micro status pills and metadata captions.
- **Monospace Data (`.mono-data`, `.tabular-nums`):** `JetBrains Mono` with `font-variant-numeric: tabular-nums` applied to all JIDs, counters, timestamps, byte sizes, durations, attempt fractions, and JSON inspectors.

### Named Rules
**The Fixed-Scale Rule.** Use fixed `rem`/`px` typography steps rather than fluid `clamp()` scaling so dense tables, sidebars, and split panes keep predictable alignment across desktop monitors.

---

## Layout

- **Desktop Shell (`>= 1024px` / `lg`):** Fixed `232px` sticky left navigation rail (`Sidebar.svelte`, `h-screen sticky top-0`) beside a fluid main column containing the sticky `56px` (`h-14`) **Multi-Account Fleet & Stream Strip** (`Header.svelte`) and scrollable workspace (`px-4 py-5 lg:px-6`, centered `max-w-[1600px]`).
- **Mobile & Tablet (`< 1024px`):** The left navigation rail collapses behind a menu toggle button in `Header.svelte` into a slide-over drawer (`max-w-[85vw]`, `w-[232px]`) with backdrop dismissal and `Escape`-key closing.
- **Responsive Split Panes:**
  - `ChatsView`: `12`-column split (`lg:col-span-4` master thread list + `lg:col-span-8` message timeline) with `mobileShowThread` toggling cleanly between list and thread on viewports below `lg`.
  - `DevicesView`: Responsive 1/2/3-column fleet card grid (`grid-cols-1 md:grid-cols-2 xl:grid-cols-3`) above a `12`-column Live Pairing & Per-Device Webhook workbench (`5` / `7` split).
  - `SendView`: `8` / `4` split (`lg:col-span-8` composer + `lg:col-span-4` Media & Flag Options and Live JSON Outcome Inspector).
  - `GroupsView`: `4` / `8` split for Groups & Roster; `6` / `6` split for Directory & Channels.
  - `BlastView`: `5` / `7` split (`xl:col-span-5` Two-Step CSV Blast Wizard + `xl:col-span-7` preview/progress/recipient drill-down).
  - `WebhooksView`: `6`-column compact telemetry strip above a `7` / `5` split (Delivery Audit table + Delivery Inspector / Live `/ws` Stream).
- **Hash-Based SPA Routing (`frontend/src/lib/store.svelte.ts`):** Navigation state binds to `#/devices`, `#/chats`, `#/send`, `#/groups`, `#/blast`, and `#/webhooks` (`hashchange` listener + `window.location.hash` updates). History-API pathname routes (`/devices`, `/chats`, `/send`, `/webhooks`) are strictly avoided because those prefixes are reserved REST/WebSocket endpoints in `crates/rust-wa-server/src/ui_embed.rs`.

---

## Elevation & Depth

Surfaces are **flat by default** and rely on tonal stepping (`--bg-chrome` -> `--bg-canvas` -> `--bg-surface` / `--bg-inset`) plus `1px solid var(--border-hairline)` boundaries rather than drop shadows.

- **Popover & Overlay Shadow (`.popover-shadow`):** `box-shadow: 0 8px 24px -4px rgba(22, 26, 24, 0.12)`. Applied exclusively to floating layers above the canvas: modal dialogs (`CreateDeviceModal`, forward/media-preview/group modals), mobile slide-over navigation drawer, and `ToastContainer`.
- **Prohibited Effects:** Zero backdrop-blur glassmorphism, zero gradient overlays, and zero hard-offset or colored glow shadows.

### Named Rules
**The Flat-By-Default Rule.** Cards, tables, and sidebars never cast shadows at rest; elevation is reserved strictly for modal dialogs, slide-over drawers, and transient toasts.

---

## Shapes

Corner geometry follows the Stitch **`ROUND_EIGHT`** system (`frontend/src/app.css`):
- **Cards, Containers, Modals & Message Bubbles (`8px` / `rounded-lg`):** `.surface-card` (`border-radius: 8px; border: 1px solid var(--border-hairline)`), chat message bubbles, and pairing QR frames.
- **Controls, Buttons, Inputs & Inset Wells (`6px` / `rounded-md`):** `.btn-primary`, `.btn-secondary`, `.btn-danger`, `.field-control`, `.surface-inset`, navigation rail items, and toolbar buttons.
- **Status Pills, Badges & Scrollbar Thumbs (`9999px` / `rounded-full`):** Connection dots, unread counters, HMAC status pills, and `6px` custom scrollbars.

---

## Components

All components live in `frontend/src/components/` and `frontend/src/views/`, implemented in Svelte 5 runes (`$state`, `$derived`, `$effect`) with uniform `1.5px`-stroke SVG icons (`frontend/src/components/Icon.svelte`).

### Buttons (`.btn-primary`, `.btn-secondary`, `.btn-danger`)
- **Shape:** Gently rounded (`6px` radius), `1px` border, `150ms ease` background/border transitions.
- **Primary (`.btn-primary`):** `--pine-600` fill, `#FFFFFF` text, `--pine-700` border; shifts to `--pine-700` on hover and `--pine-800` on active.
- **Secondary (`.btn-secondary`):** `--bg-surface` fill, `--ink-primary` text, `--border-strong` border; shifts to `--bg-hover` on hover.
- **Danger (`.btn-danger`):** `--danger-bg` fill, `--danger-text` text, `--danger-border` border; deepens to `#FCD9D6` on hover. Destructive card deletes require a two-step inline `Delete` -> `Confirm` / `Cancel` confirmation.
- **Disabled & Focus:** Disabled buttons drop to `opacity: 0.5; cursor: not-allowed`. Keyboard focus renders `2px solid var(--pine-600)` with `2px` offset (`:focus-visible`).

### Chips & Status Badges
- **Style:** `rounded-full` pills (`px-2 py-0.5 text-[11px] font-semibold border`) with semantic background/border/ink pairs (`--ok-*`, `--warn-*`, `--danger-*`, `--pine-soft`/`--pine-border`) or neutral inset badges (`--bg-inset`).
- **Usage:** Active slot badge, `HMAC Set` / `Webhook Set` / `Unpaired`, blast/schedule/delivery status, group role (`Super-Admin`, `Admin`), and WhatsApp registration check results.

### Cards & Containers (`.surface-card`, `.surface-inset`)
- **Corner Style:** `8px` for primary cards (`.surface-card`), `6px` for nested wells (`.surface-inset`).
- **Borders & Padding:** `1px solid var(--border-hairline)` everywhere; standard card padding `16px`–`20px` (`p-4`–`p-5`), nested well padding `12px`–`16px` (`p-3`–`p-4`), active device cards highlight with `border-color: var(--pine-600)`.

### Inputs & Fields (`.field-control`)
- **Style:** Pure paper surface (`--bg-surface`), `1px solid var(--border-strong)`, `6px` radius, `--ink-muted` placeholders.
- **Focus:** Suppresses browser default outline on `.field-control:focus` in favor of `border-color: var(--pine-600)` plus `box-shadow: 0 0 0 3px var(--focus-ring)`.

### Navigation (`Sidebar.svelte` & `Header.svelte`)
- **Left Navigation Rail (`Sidebar.svelte`):** `232px` desktop rail (`--bg-chrome`) with `rw` brand mark, 6 primary views (`Devices`, `Chats`, `Send Studio`, `Groups & Directory`, `Blast & Schedules`, `Webhooks & Stream`), live count badges for devices and `/ws` events, footer links to `/swagger-ui` and `/openapi.json`, and active slot/version footer.
- **Multi-Account Fleet & Stream Strip (`Header.svelte`):** Sticky `56px` bar (`--bg-chrome`) hosting the mobile menu trigger, active device `<select>` switcher + `sender_ref` pill, fleet health summary pills (`Total`, `Connected`, `Pending Pair`), `/ws` state pill (`Connected` / `Connecting` / `Offline` + event count + manual reconnect button), `Swagger` / `/metrics` external links, and fleet refresh button.

### Modals, Drawers & Toasts
- **Overlays:** `CreateDeviceModal.svelte`, plus inline dialogs in `ChatsView.svelte` (Forward Message, Image Media Preview) and `GroupsView.svelte` (Create Group, Join Group via Invite Link). All mount in `fixed inset-0 z-50` portals with `role="dialog" aria-modal="true"`, backdrop click dismissal, and `Escape` key closing.
- **Toasts (`ToastContainer.svelte`):** Bottom-right stack (max 5 visible, `4800ms` auto-dismiss) styled with semantic border accents and explicit dismiss buttons.

### Signature Interactive Patterns
- **Live Pairing & Webhook Workbench (`DevicesView.svelte`):** Combines QR polling + live `/ws` `device.qr` updates + `qrcode` canvas fallback + 8-character phone pairing code generation, paired status badge with `Logout to Re-pair` guidance, live status inspection, push name & avatar updates, alongside per-device webhook URL, HMAC secret, event checkboxes, `webhook_header_names` badges with explicit clear/replace, TLS verification toggle, and `Send Test Ping`.
- **Keyboard-Accessible Message Actions (`ChatsView.svelte`):** Quick Reply/React buttons reveal on hover and `group-focus-within`, paired with an always-visible `⋯` (`Open message actions`) button on every non-revoked message for keyboard and touch parity (Reply, React, Edit, Star, Pin, Forward with `force_reupload`, Mark Read, Mark Played on audio/PTT, Download, Revoke, Delete), plus live `message.ack` delivery ticks and `chat_presence`/`presence` header indicators.
- **Dispatch Studio (`SendView.svelte`):** Covers all 12 send types, `Check WhatsApp` phone verification, `mentions` and ephemeral `duration`, `File` / `URL` / `Base64` (`content_base64`, `filename`, `mime_type`) with explicit `compress` and `media_duration`, full recurrence options (`once`/`daily`/`weekly` weekdays/`monthly` `day_of_month`/`end_at`/`occurrence_limit` preserving naive wall-clock local time in the selected IANA timezone), `Idempotency-Key` generator, and interactive `buttons`/`cards` (including `image_url` on cards).
- **Directory & Channels (`GroupsView.svelte`):** Secondary sub-tab exposing `GET /user/check`, `GET /user/info`, `GET /user/avatar`, `GET /user/business-profile`, `POST /user/presence/subscribe`, `GET /user/my/contacts` & `GET /user/my/contacts/detailed`, `GET /user/my/privacy`, `GET/POST /user/my/blocklist` + `/user/block` + `/user/unblock`, and `/newsletter/*` channel inspection, follow/unfollow, and message feeds (alongside `POST /group/photo` in Groups & Roster).

---

## Do's and Don'ts

### Do:
- **Do** keep all navigation strictly in-memory or hash-based (`#/devices`, `#/chats`, `#/send`, `#/groups`, `#/blast`, `#/webhooks`) so paths never collide with `ui_embed.rs` `API_PREFIXES`.
- **Do** format every JID, ID, counter, byte size, duration, and timestamp with `.mono-data` / `.tabular-nums`.
- **Do** render uniform `1.5px` stroke SVGs through `Icon.svelte` for all UI iconography.
- **Do** ensure every dialog, drawer, and message popover supports `Escape` dismissal and keyboard focus visibility (`:focus-visible`).
- **Do** keep `overflow-x-auto` on audit/schedule tables and `overflow-x-auto whitespace-pre-wrap break-all` on JSON inspector wells so long payloads never clip actions.

### Don't:
- **Don't** add `border-l-*` or `border-r-*` accent bars thicker than `1px` on cards, tabs, quotes, or list items.
- **Don't** add eyebrows/kickers above headings, decorative `01`/`02` numbering, gradient text, or backdrop-blur glassmorphism.
- **Don't** use Unicode emoji characters in place of UI icons (emojis belong solely in WhatsApp message reaction choices/content).
- **Don't** expose dead frontend form fields that the Rust backend ignores (e.g., unimplemented protocol options).
- **Don't** commit `.impeccable/` config/notes or design-contract comments into `frontend/src/**` or `frontend/dist/**` (keep `impeccable detect frontend/src` at **0 findings**).
