---
name: rust-wa Operations Console
description: Warm-stone and deep-pine operational dashboard for multi-account WhatsApp Web gateway orchestration.
colors:
  pine-600: "#115E46"
  pine-700: "#0D4A37"
  pine-800: "#093829"
  pine-accent: "#115E46"
  pine-ink: "#0D4A37"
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
  ink-muted: "#616964"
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
  page-heading:
    fontFamily: "Public Sans, system-ui, -apple-system, BlinkMacSystemFont, Segoe UI, sans-serif"
    fontSize: "1.375rem"
    fontWeight: 600
    lineHeight: 1.28
    letterSpacing: "-0.02em"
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
    lineHeight: 1.55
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

<!-- impeccable:design-map -->
Name: rust-wa Operations Console
Colors: pine-600 #115E46, pine-700 #0D4A37, pine-800 #093829, pine-accent #115E46, pine-ink #0D4A37, pine-soft #E6F2ED, pine-border #B7DFC7, bg-canvas #F6F4EF, bg-chrome #ECE8DF, bg-surface #FFFFFF, bg-inset #F1EEE7, bg-hover #EAE6DC, border-hairline #DBD6CA (+18 more in the frontmatter)
Fonts: Public Sans (headline, title, body, label); JetBrains Mono (mono)
Type sizes: page-heading 1.375rem (22px), headline 1.25rem, title 0.9375rem, body 0.875rem (14px / 1.55), label 0.75rem, mono 0.75rem
Spacing: xs 4px, sm 8px, md 16px, lg 20px, xl 24px
Radius: control 6px, surface 8px, pill 9999px
North Star: "Warm-Stone & Deep Pine Dispatch"
Rules:
- The Restrained Pine Rule. Use `--pine-600` only for primary calls to action and progress bars, `--pine-accent` for focus rings, active tab/card borders, and checkboxes, and `--pine-ink` for pine text/icons on surface/inset/`--pine-soft`.
- The Semantic Honesty Rule. Reserve `--ok-*`, `--warn-*`, `--danger-*`, and `--info-*` strictly for live operational status and destructive actions—never for decorative category tags.
- The Fixed-Scale Rule. Use fixed `rem`/`px` typography steps rather than fluid `clamp()` scaling so dense tables, sidebars, and split panes keep predictable alignment across desktop monitors.
- The Flat-By-Default Rule. Cards, tables, and sidebars never cast shadows at rest; elevation is reserved strictly for modal dialogs, slide-over drawers, and transient toasts.
Elevation:
- Popover & Overlay Shadow (`.popover-shadow`): Light `0 8px 24px -4px rgba(22, 26, 24, 0.12)`; Dark `0 10px 28px -4px rgba(0, 0, 0, 0.5)`
- Prohibited Effects: Zero backdrop-blur glassmorphism, zero gradient overlays, and zero hard-offset or colored glow shadows.
Don't:
- Don't add `border-l-*` or `border-r-*` accent bars thicker than `1px` on cards, tabs, quotes, or list items.
- Don't add eyebrows/kickers above headings, decorative `01`/`02` numbering, gradient text, or backdrop-blur glassmorphism.
- Don't use Unicode emoji characters in place of UI icons (emojis belong solely in WhatsApp message reaction choices/content).
- Don't expose dead frontend form fields that the Rust backend ignores (e.g., unimplemented protocol options).
- Don't commit `.impeccable/` config/notes or design-contract comments into `frontend/src/` or `frontend/dist/` (keep `impeccable detect frontend/src` at 0 findings).
Do:
- Do keep all navigation strictly in-memory or hash-based (`#/devices`, `#/chats`, `#/send`, `#/groups`, `#/blast`, `#/webhooks`) so paths never collide with `ui_embed.rs` `API_PREFIXES`.
- (+4 more)
Components (1): Signature Interactive Patterns
Layout Utilities (`frontend/src/app.css`):
- `.page-shell`: Vertical view stack (`flex-direction: column; gap: 1.25rem`).
- `.page-header`: Top view bar (`flex-wrap: wrap; justify-content: space-between; gap: 0.75rem 1rem`), styling `h1` / `.page-title` at `1.375rem` (`22px`, `-0.02em` tracking) and `.page-header p` at `0.8125rem` (`13px`, `1.45` line-height, `--ink-secondary`).
- `.section-label`: Compact `0.75rem` (`12px`, `600` weight) panel/form section label in `--ink-secondary`.
- `.golden-split`: Responsive master-detail grid (`1fr` mobile, `38.2fr 61.8fr` on `lg:` / `≥1024px`, `gap: 1.25rem`) used by `Devices`, `Chats`, and `Groups`.
- `.golden-split-reverse`: Responsive composer-preview grid (`1fr` mobile, `61.8fr 38.2fr` on `lg:` / `≥1024px`, `gap: 1.25rem`) used by `Send`, `Blast`, and `Webhooks` (below a 4-metric telemetry strip).
Dark Mode (`:root[data-theme='dark']`):
- Surfaces: `--bg-canvas` `#111412`, `--bg-chrome` `#171B18`, `--bg-surface` `#1D221E`, `--bg-inset` `#151916`, `--bg-hover` `#252B27`.
- Borders & Ink: `--border-hairline` `#2C332E`, `--border-strong` `#3B443E`, `--ink-primary` `#ECEEEB`, `--ink-secondary` `#B4BCB7`, `--ink-muted` `#88918C`.
- Pine: `--pine-600` `#157354`, `--pine-700` `#126348`, `--pine-800` `#0E503A`, `--pine-accent` `#24A87D`, `--pine-ink` `#74DBA9`, `--pine-soft` `#162E25`, `--pine-border` `#285644`.
- Semantics & Overlays: `--ok-*` (`#6EE7B7` / `#132A21` / `#24523F`), `--warn-*` (`#FCD34D` / `#2B2212` / `#59451C`), `--danger-*` (`#FCA5A5` / `#2E1717` / `#5E2929`, hover `#3D1E1E`), `--info-*` (`#93C5FD` / `#162336` / `#284166`), `--selection-bg` `#1E4D3B`, `--selection-ink` `#E6F4EC`, `--focus-ring` `rgba(29, 138, 103, 0.4)`, and `--shadow-popover` `0 10px 28px -4px rgba(0, 0, 0, 0.5)`.
Stitch Project (`5023668808342008148`, Design System `assets/14760805024992115281`, 12 finalized Light & Dark screens):
- `Devices`: Light `ab696fad1bee479fa751098295109bae` | Dark `e8378d58cf124419bc79521b9588d436`
- `Chats`: Light `1a287a068b854232a8428daad8881c26` | Dark `24377a02aea8483ab7bc4684a6bcaeae`
- `Send`: Light `d51fbd6d353345bc8ad5fb700c2d02d5` | Dark `933498dd7ba44039a60e5c9592c3a6b0`
- `Groups`: Light `c42e0d9e89184080bbe26a5923753374` | Dark `a1ba06fdfc1845ca8d4b21840207222b`
- `Blast`: Light `dcb9a26311754915b4ce65905eb8e590` | Dark `4fbe107b42224fbc83bd7f44c83d4730`
- `Webhooks`: Light `de4248e4f0f34545bb387da44ea5e7ef` | Dark `7017db4a81b44f3ba2c9d9deee082cc9`
Map: frontend/src/main.ts
Map: frontend/dist/
Map: frontend/src/views/DevicesView.svelte
Map: frontend/src/views/ChatsView.svelte
Map: frontend/src/views/SendView.svelte
Map: frontend/src/views/BlastView.svelte
Map: frontend/src/views/GroupsView.svelte
Map: frontend/src/views/WebhooksView.svelte
Full: .impeccable/design-full.md (read a section when you need its detail)
