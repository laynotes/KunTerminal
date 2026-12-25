### MCP client presence, custom client naming, and connection management

- Added `stdio` presence tracking and active disconnect controls alongside custom client naming via `--client-name`, `KUN_MCP_CLIENT_NAME`, or HTTP `?client=`, reflected across MCP Settings and the sidebar MCP popover.
- Added a Client column and trace-timeline client badges to Diagnostics MCP call logs with client-name search, compact copy controls for trace IDs/commands/summaries, and live language-switch placeholder updates.

### AI provider context slider and streaming compatibility

- Added a quick context-window slider (`64K`–`1M`) in the API Provider editor and added support for `K` / `M` suffixes (e.g. `64k`, `128K`, `1.5M`) and digit separators in context-window inputs.
- Improved OpenAI-compatible SSE stream handling for `end_turn`, `tool_use`, `eos`, `message_stop`, `response.completed`, case-insensitive `[DONE]`, and trailing usage-only chunks.

### Website Scenarios page and 7 interactive guide scenarios

- Added a bilingual **Scenarios** page (`/scenarios/`) featuring a Before/After toolchain comparison and 5 interactive 3-step workflow previews.
- Expanded the online interactive guide from 3 to 7 guided scenarios, adding Shortcuts & Auto-Applied Aliases, AI Knowledge Base & Skill Templates, Dual-Pane SFTP/FTP Transfers & Conflicts, and Cloud IDE Identity Switching & Ask AI.
