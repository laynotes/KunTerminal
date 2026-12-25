### MCP Streamable HTTP transport, approval queue, and active connections popover

- Added Streamable HTTP transport (`/mcp`, default port `39178`) with an independent toggle alongside `--mcp-stdio`, supporting Bearer token (`kt_mcp_`) auth and rotation, strict Origin / Host allowlist checks (returning 401/403 and logging blocked requests), and SSE progress notifications.
- Upgraded approvals to a 16-slot concurrent queue (2-minute TTL per item) with multi-request tab switching, Deny All, a fail-closed primary Deny button, and minimize-to-sidebar into the bottom-left MCP icon (shown only while enabled with active clients or pending approvals, styled with the unified theme accent color).
- Added a scrollable active clients list inside the sidebar MCP popover displaying transport type, session ID, live status/progress, and per-client Disconnect controls, plus a dedicated Connected Clients card and slot counter in MCP Settings.

### Diagnostics AI and MCP trace timeline improvements

- Switched AI ops and MCP call log trace timelines to newest-first order (`#N → #1`).
- Added `HTTP` / `stdio` transport badges, approval queue wait times, and `HTTP_401_TOKEN` / `HTTP_403_ORIGIN` security block entries to MCP call logs.

### Product website and online interactive guide

- Added **Interactive Guide** entries (Help menu, About modal, Settings → About & Updates, and empty Connections state) and **Visit Website** entries (Help menu and Settings → About & Updates), automatically passing the active language and light/dark theme to the system browser.
- Added a bilingual product website and interactive demo configured for GitHub Pages deployment, with top-level links in both `README.md` and `README.en.md`.
