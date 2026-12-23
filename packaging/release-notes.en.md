### Start an investigation from terminal output

- Select output in Terminal or the embedded Cloud IDE terminal and click **Ask AI** to attach it to the current host’s draft. For shorter selections, press `⌘⇧L` on macOS or `Ctrl+Shift+L` on Windows or Linux. Press Enter to send. Selection still copies immediately, and right-click still pastes.
- Copilot can check host health, analyze logs, run commands, and work with remote files. Run commands over background SSH or in the current terminal. Review tool calls, approval requests, and results in the conversation.
- Terminal and Cloud IDE share conversations and host memory for the same SSH connection within a window. Each host keeps its own drafts, pending approvals, and running tasks.

### Edit files and switch accounts in Cloud IDE

- The file tree supports saved `sudo`, direct `su`, and two-step `su` through `root`. It prompts before discarding unsaved edits. The embedded terminal supports host aliases and can sync the file tree’s saved account and current directory on request.
- Choose **Ask AI** in the editor to explain code, diagnose a problem, or suggest changes. By default, the editor shares only the path and file account. Excerpts you attach include line numbers and up to 8 KiB of text.
- AI file tools use the login account or saved switch action selected at the start of the request. Temporary `sudo` credentials stay with the file tree. Writes require diff approval. Before replacing a file, the app rechecks the original and creates a full backup. Successful writes refresh files under the same account and preserve unsaved edits.

### Investigation settings and audit history

- Under **AI Settings → Channel & audit**, configure step limits, continuation steps, repetition detection, and the consecutive failure limit. Investigations default to 20 steps with 10 more on manual continuation. By default, Copilot pauses and summarizes before a third similar call in a row or after three consecutive failures.
- Collapse or resize the sidebar and the app remembers your layout. Open host memory from the bookmark in the header. Audit times now use your local time zone. Hover to see the original timestamp.

### Before upgrading

- **Opening a new Cloud IDE terminal runs the connection’s configured login command.** Opening the file tree alone does not trigger it. Review login commands, save files, and finish transfers before upgrading.
- **With “Check for updates every 2 hours” off, the app still checks every 24 hours while in use.** If overdue, it checks once when reopened. Automatic downloads have a separate switch and installation still requires confirmation.
