### AI Copilot streaming compatibility, context slider, and custom providers

- Hardened OpenAI-compatible SSE stream decoding to tolerate gateways that emit intermediate `finish_reason: "stop"`, trailing zero-value `function_call` stubs, empty continuation `tool.type` fields, `end_turn` / `tool_use` / `eos` / `message_stop` / `response.completed` markers, and standalone trailing usage chunks—while staying fail-closed on late tool calls.
- Rendered partial streaming output after an interruption or error as read-only Markdown (omitting executable code actions) for cleaner readability.
- Added a quick context-window slider (`64K`–`1M`) and `K` / `M` suffix parsing (`64k`, `128K`, `1.5M`) in the API Provider editor; custom providers now keep their dedicated custom initial badge across the provider list and model picker instead of being overridden by model or proxy URL heuristics.

### MCP client presence, custom naming, and call log improvements

- Added `stdio` presence tracking and active disconnect controls alongside custom client naming via `--client-name`, `KUN_MCP_CLIENT_NAME`, or HTTP `?client=`, showing live active/idle client state in both MCP Settings and the sidebar MCP popover.
- Added a Client column and trace-timeline client badges to Diagnostics MCP call logs with client-name filtering, compact icon copy actions for trace IDs/commands/summaries, and live language-switch placeholder sync.

### Website Scenarios page and 7 interactive guide scenarios

- Added a bilingual **Scenarios** page (`/scenarios/`) featuring a Before/After toolchain comparison and 5 interactive 3-step workflow previews covering Shortcuts & Aliases, AI Knowledge & Skills, MCP External Agents, Dual-Pane SFTP/FTP, and Cloud IDE.
- Expanded the online interactive guide from 3 to 7 guided scenarios, adding interactive flows for auto-applied aliases, AI knowledge base & skill templates, cross-protocol SFTP/FTP transfers with conflict resolution, and Cloud IDE identity switching with Ask AI.
