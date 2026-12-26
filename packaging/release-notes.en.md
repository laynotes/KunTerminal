### AI background SSH session reuse, stage visibility, and tool-call reliability

- Reuse the same authenticated SSH connection across multiple command executions and health checks within a single AI turn instead of reconnecting each time; automatically rebuild it when routing, credentials, or bastion settings change. Reconnect-and-retry only happens before a command is dispatched, preventing duplicate execution, and connections are released when the turn ends or is stopped.
- Added live stage indicators for background command execution (connecting via SSH, reusing background connection, switching execution account, command sent and awaiting output) before switching to the scrubbed live output preview.
- Local CLI providers now retry once with a format-correction prompt when tool-call JSON is mixed with prose, falling back safely without executing malformed calls.

### AI Markdown rendering and gpui-kit 1.1.0 upgrade

- Normalized CommonMark emphasis boundaries for Chinese text followed immediately by closing punctuation and another CJK character (e.g. `**…）**汉字`) so bold renders reliably while leaving code blocks, inline code, escapes, and copied source text untouched.
- Upgraded UI components to `gpui-kit 1.1.0` (keeping GPUI `0.3.0`): Markdown code blocks only scroll horizontally when wider than the pane, improved text selection, notifications and popups stay above dialogs, Enter goes to the focused control first, IME composition commits on blur, and table/dropdown polish.

### MCP active-status popover navigation and update preflight improvements

- Fixed the sidebar MCP popover footer buttons ("MCP settings" and "Call logs"): they now open the corresponding Settings or Diagnostics page first and then dismiss the popover instead of only closing the popover.
- Refined online update pre-install checks and removed false blockers: stale unsaved drafts in closed command drawers, unconfirmed or paused historical plan cards, and unexecuted approval prompts no longer block updates. Genuine blockers now show specific bilingual reasons (running AI task, open connection editor, SSH connecting or reconnecting, etc.).
