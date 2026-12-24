### Unified AI and MCP call logs in Diagnostics

- AI ops and MCP call logs are now stored in separate rotating JSONL files (`logs/ai/*.jsonl` and `logs/mcp/*.jsonl`) with shared retention days and max file size settings, viewable under **Settings → Diagnostics**.
- Filter by host or keyword, paginate, expand call details, and inspect single-channel trace timelines (mapped to Task ID for AI ops and Session ID for MCP calls). Timeline nodes and success statuses follow the active theme accent color.
- MCP IPC now records client names and trace IDs, and MCP call logs moved from MCP settings into Diagnostics.

### Settings and AI approval layout

- Reordered Settings tabs and inlined the AI approval policy directly below the context limits for quicker configuration.

### Windows installer, updater, and shell fixes

- Windows in-app updates now overwrite in-place and relaunch automatically via NSIS progress mode (`/P /R`). Manual upgrades and same-version reinstalls overwrite directly without prompting to uninstall first, with Chinese and English installer UI.
- Path- and command-line-aware process checks fix false "background service still running" errors, daemon shutdown races, and lingering tray icons. Same-directory `--mcp-stdio` processes are closed automatically during installation without blocking prompts, leaving instances in other folders untouched.
- Hidden PowerShell and CMD alias setup echoes using OSC 777 markers.
