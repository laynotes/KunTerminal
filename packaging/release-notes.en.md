### v1.0.20 re-release

If you installed the earlier v1.0.20 build, download the installer here and install it over your current copy. The updater only offers newer version numbers.

- Click the send icon on a queued message to add instructions to the current task with its context intact. A running command finishes first. Pending approvals and unexecuted steps from the old plan are withdrawn.
- Right-click selected text to copy it or add it to the chat. Quotes follow the theme and display up to two lines while retaining the full text. Hover over action icons for tooltips.
- Pasted images are numbered in order. Click to preview them in the composer or sent messages. Chats restored from disk retain only filenames.
- Command approval preserves line breaks in scripts. The assistant continues analyzing available results after an ordinary script exits with a nonzero code or a local background command times out. Failed high-risk operations and uncertain outcomes still pause the task.

### Continue AI chats after a restart

- AI Copilot now saves chats automatically and restores the latest chat when you reopen it. Click the clock icon in the upper right to search titles, messages and tool output, rename or delete chats, or reopen a conversation and ask a follow-up.
- Terminal and Cloud IDE share history for each saved SSH connection. Local panes share this computer’s history. The first local pane in each window restores the latest local chat by default. **Restoring a chat never reruns commands or reinstates approvals.**
- KunTerminal redacts and encrypts chat records on this device. Original images, editor attachments, queued messages and temporary approvals are excluded. Local history and each SSH connection keep the latest 100 chats by default. Under **Settings → AI → Context & chats**, change the limit or turn off saving and restoration independently.

### Manage context per model

- Click the ring beside the model name to see estimated usage for the next request. The previous response’s measured usage appears separately when available.
- Set a context window per model or let Copilot estimate it from the model name. Model settings take priority over the global default. Models with the same name share a setting across providers. If your endpoint enforces a different limit, enter it here.
- The tool output budget and the number of previous turns adjust to the window size by default. You can set both manually and choose how many terminal lines to include. The default is 120 lines.
- Copilot automatically compacts history at 80% estimated usage by default. You can also compact it from the ring menu. **Original redacted tool output stays in the chat by default** so you can review the logs later.

### Task approvals and production protection

- **Confirmation for production changes and elevation defaults to off in Open mode and on in Standard mode.** The modes remember separate choices. Existing connections keep their saved choice for the current mode. Review the switches in the permission menu below the input.
- Eligible requests offer one-time or task approval. Standard can remember an exact command for the task. In Open mode with production protection enabled, you can approve other routine commands, including changes, on the same host under the same account.
- Elevated read approvals apply only to the same switch-user action. High-risk commands and built-in file writes still require individual review. Task approvals expire when the task ends. Revoke them sooner from the permission menu.
