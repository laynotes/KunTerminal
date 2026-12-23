### Terminal panes and connection sorting

- Drag a terminal tab to any edge of a pane to merge it into the split, or move a pane back to its own tab without disconnecting. Use keyboard shortcuts to switch, zoom or restore panes. Double-click a divider to equalize the two sides.
- Open a connection in a right or bottom split from the picker. Use a pane title to switch servers or open a local terminal in place. This replaces that pane’s session, so finish any running work there first. Other panes stay in place.
- All Connections, Favorites, Connected and each group remember their own sort order. All Connections and groups put pins first, then favorites, with the most recent connections first within each tier. Connected sorts by pin and recency.

### AI chat and Cloud IDE

- Copy, quote, branch or resend a question from the controls below it. Press Enter during a task to queue the next message in that conversation. Models with image support accept pasted screenshots, up to four per message and 5 MiB each.
- Fixed arrow-key navigation in the `@` and `/` menus. Use the arrows to select, Enter to confirm and Esc to dismiss.
- Fixed **Ask AI → Attach selection** in the editor. Click the attachment to preview up to 8 KiB of text with line numbers. Attaching a selection preserves the draft and waits for you to send it.

### Investigation progress and file recovery

- View the execution channel, account, elevation path, approval, elapsed time and recent redacted output. The progress bar follows known tasks. The tool step limit still applies in the background.
- Pause after a step, then resume or skip the next step. A failed change, uncertain outcome or rejected action pauses subsequent operations. Choose **Summarize only** or **Replan**. Replanning requires approval for each subsequent operation.
- Fixed false response-size errors caused by streaming overhead. Interrupted replies retain the text already received. **Retry answer** reuses available tool results without repeating commands.
- During the current app session, preview and confirm a restore after the built-in file tool replaces an existing file and creates a backup. KunTerminal rechecks the host, account, file and backup, then saves the current version before restoring. This option does not cover new files or changes made by shell commands.

### Review AI permissions after upgrading

- **Built-in AI now has its own approval policy and defaults to Standard.** Local CLIs need no MCP setup. External MCP settings stay unchanged. Check the mode, channel, elevation and production protection in the permission menu below the input. KunTerminal remembers these four settings locally for each saved SSH connection.
- Standard mode can run recognized read-only pipelines and line-limited log queries automatically. Unknown commands, redirections and sensitive paths still require approval. Temporary permission for elevated reads applies only to the same switch action in the current turn.
