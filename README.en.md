<h1 align="center">KunTerminal</h1>

> A cross-platform desktop terminal, SSH / SFTP client, and AI coding assistant built with Rust and GPUI.

<p align="center"><img src="docs/assets/badges.svg" alt="license MIT, rust 1.100.1, platform macOS Windows Linux"></p>

<p align="center"><a href="README.md">简体中文</a> · <a href="README.en.md">English</a></p>

<p align="center"><a href="https://laynotes.github.io/KunTerminal/?lang=en">Website</a> · <a href="https://laynotes.github.io/KunTerminal/scenarios/?lang=en">Scenarios</a> · <a href="https://laynotes.github.io/KunTerminal/guide/?lang=en">Interactive Demo (No Install)</a> · <a href="https://laynotes.github.io/KunTerminal/mcp/?lang=en">AI &amp; MCP</a> · <a href="https://laynotes.github.io/KunTerminal/download/?lang=en">Download</a></p>

KunTerminal is a pure-Rust cross-platform desktop tool that combines a local terminal, SSH remote connections, SFTP / FTP file management, port forwarding, Cloud IDE, and an AI coding assistant in one native desktop app. The UI is built on GPUI with native GPU rendering and no Electron, WebView, or external sidecar processes, and supports macOS, Windows, and Linux.

## Features

### Terminal and Tabs

- Local shell terminal: detects and launches the system shell, configures a UTF-8 environment, supports Chinese IME, CJK wide-character monospace layout, auto-copy on selection, right-click paste, scrollback, and scrollbar.
- Tab management: new, switch, close, drag reorder, double-click rename, right-click pin or color, duplicate tab, bulk close left / right / all tabs, open current tab in a new window; reopen the last 10 closed tabs in order while preserving the original split layout and tab appearance.
- Split layout: horizontal or vertical splits within a tab, drag dividers to resize, auto-collapse layout when a pane closes; SSH panes create a new independent session with the current connection config, local panes create a local terminal.
- Terminal search and links: buffer keyword search, URL and OSC 8 hyperlink detection, `Cmd` / `Ctrl` click to open.
- Title-bar menus and shortcuts: all platforms share five top-level menus — Session / Terminal / View / Help / About — rendered in the native system menu bar on macOS and embedded in the custom title bar with window controls on Windows / Linux; new tab `⌘T` / `Ctrl+T`, quick connect `⌘P` / `Ctrl+P`, close tab or pane `⌘W` / `Ctrl+W`, reopen closed tab `⌘⇧T` / `Ctrl+Shift+T`, split left/right `⌘D` / `Ctrl+Shift+D`, split up/down `⌘⇧D` / `Ctrl+Shift+E`, terminal search `⌘F` / `Ctrl+F`, clear buffer `⌘K` / `Ctrl+Shift+K`, increase / decrease / reset font size `⌘=` / `⌘-` / `⌘0` (`Ctrl+` equivalents on Windows / Linux), and quit `⌘Q` / `Ctrl+Q`; the View menu toggles Port Forwarding, Command History, Quick Commands, and AI Copilot drawers, Help offers Check for Updates (bottom-right notification card without leaving the page, also raised automatically when background checks find a release) and Diagnostics, and About opens About KunTerminal (Settings → About & Updates) and Quit; terminal-only menu items are disabled and faded outside the terminal page; Settings → Quick Actions groups rebindable shortcuts by Session / Terminal / View, supports recording a new chord, conflict hints, single / reset-all defaults, and applies changes immediately.
- Background output alerts: when any pane in a background tab produces new output, a solid theme-colored dot is shown; disconnected sessions show a hollow dot, both cleared when returning to the tab.
- Exit reason detection: distinguishes remote shell idle logout, network interruption, heartbeat timeout, normal exit, non-zero exit code, and signal termination; shows unknown when evidence is insufficient.
- Shell integration: Bash / Zsh directory tracking (OSC 7) and command blocks (OSC 133 / 633), enabled in-session without modifying server startup files, supporting OSC 633 multi-line commands.

### SSH and Connection Management

- Authentication: password, private key, and private key passphrase.
- Host fingerprint verification: prompts for confirmation on first connect or fingerprint change, then writes to `known_hosts`.
- SSH keepalive: enabled for both terminal and SFTP sessions, configurable interval, default 45 seconds.
- Jump hosts (ProxyJump): select saved SSH connections as jump hosts in the connection editor; supports multi-hop chains, adding / removing / reordering, connection tests, and cycle detection; SSH terminal, SFTP, and Cloud IDE share jump host config and confirm fingerprints hop by hop.
- Port forwarding: local, remote, and reverse SOCKS5 forwarding (server loopback listener, TCP CONNECT only, letting server programs use this device's network through the tunnel); rules can be private per connection or shared per group, with saving, start/stop, auto-start, status view, and one-click open of forwarded web services in the browser; port occupancy detection and free port suggestions; binds loopback by default, cleaned up automatically when connections end or sessions close.
- Auto-reconnect on disconnect: off by default, with a global switch and per-connection overrides; global retry count (1–20), initial interval, and max interval (1–300 seconds) are configurable, defaulting to 5 retries waiting 2, 4, 8, 16, 30 seconds; shows a countdown after network interruption or heartbeat timeout, with retry now or cancel; stops retrying on auth failure or host fingerprint changes; after reconnecting, keeps original panes and existing output without replaying unsubmitted input from before disconnect.
- Quick connect: open with `⌘P` (`Ctrl+P` on Windows / Linux); search by name, host, IP, username, group, pinyin initials, or full pinyin with space-separated terms; filter recent and favorites; `Enter` connects or switches to an existing session, `Shift+Enter` opens a new tab, `⌘Enter` / `Ctrl+Enter` opens in SFTP.
- Connection management: add, edit, delete, duplicate connections; filter by group and keyword; drag to organize groups and favorites; multi-select bulk actions (bulk connect, change jump host, set login command, set auto-reconnect); undo moves within 5 seconds; favorite and pin; production environment tags; manual sorting; column width adjustment; compact mode and hidden columns; copy connection address or SSH command (without password).
- All Connections, Favorites, Connected, and each group remember their own sort order. Use the menu beside search or click a column heading. **Restore default order** affects only the current list. Column widths, visibility, and compact mode remain shared.
- Default order puts pinned connections first, then favorites, then the most recently used connections within each tier. Connected sorts by pin and recency only. Choose **Last connected** to sort by time alone within each pin tier. Hover over a time to see milliseconds for new connections.
- Connection tests and detection: supports connection tests and automatically detects remote OS and user home directory.
- Status bar: follows the current split; copy hostname or IP, open SFTP with the login account, view forward rule count for the current connection; measures SSH round-trip latency every 30 seconds; shows current logged-in user (root in red) and current directory.

### File Management (SFTP / FTP)

- Dual-pane file management: path navigation, refresh, show hidden items, sort by size or time, and multi-select; left and right sides independently choose local or remote endpoints, supporting local-to-local and remote-to-remote copy (FTP combinations use a local temporary directory).
- File transfers: drag or select to stream upload and download files and directories between local and remote; parallel transfers with configurable concurrency; queue shows progress, allows canceling transfers and retrying failed items.
- Name conflict handling: overwrite, keep both, or cancel.
- File operations: create directories locally and remotely, rename files or directories, bulk delete with confirmation dialog and delete preview.
- Quick folders: click the star in the path bar to favorite the current directory; edit name and local / remote directory; scope can be current server, current group, or all remote servers; pin to toolbar, search in dropdown, automatically records the last 10 visited directories, and supports "enter this directory after connecting". Press `⌘L` (`Ctrl+L` on Windows / Linux) to quickly edit the active panel's path.
- Terminal integration: right-click an SSH tab to open the server in SFTP; with Bash / Zsh directory tracking enabled, open the current directory in SFTP; the SFTP toolbar can "open current directory in terminal", preferring an idle split; connections bound to a login command can enter the directory automatically after login.
- Platform support: FTP login test, connection, directory browsing, and file operations; Windows local file pane supports drive switching.

### Quick Commands and Remote Switch User

- Quick command drawer: search, group collapsing, new groups and commands, delete custom commands, duplicate commands, hide built-in commands, and auto-save changes; supports three types: plain commands, switch user, and multi-step interactions.
- Switch user: runs a controlled Bash command in the current terminal; after the remote side disables echo and returns a dedicated control signal, the client sends the password only once; after the server authenticates as root, it uses `su` supporting `--session-command` to enter the target user's login environment and starts Bash / Zsh in login mode (loading aliases from the target account's login config), verifies the account via `id -un`, without matching `Password:`, `$`, or `#`; if already root, switches directly.
- Switch user requirements: only for trusted Linux hosts; remote needs `/bin/bash`, `stty`, `/usr/bin/id`, `/bin/su` supporting `--session-command`, and compatible target shells, and the authentication policy must allow reading one root password from stdin; stops before sending the password if requirements are not met; waiting for the control signal over 10 seconds or pressing `Esc` interrupts remote reading and does not send the password.
- Multi-step interaction: each step matches wait text at the end of the current line, sends one line plus Enter; if the first step is left empty, manual run sends immediately, and auto-run after login waits for common shell prompts; password steps match `Password:`, `密码：`, or `口令：` on a whole line; each step waits up to 10 seconds, stops on detected failure, disconnect, or manual input; `Esc` or clicking cancel stops auto-sending, `Ctrl+C` additionally sends interrupt to the remote.
- Bind a login command in the connection editor to run it once for each new SSH terminal, including splits and the Cloud IDE terminal, and on successful reconnects. This is off by default. Switching tabs, restoring a session, testing a connection, and opening the file tree alone leave the command idle. Multiple connections can share a command, and edits apply to all of them.

### Cloud IDE

- Open Cloud IDE from the sidebar. Drag the dividers to resize the file tree, editor, embedded terminal, and AI assistant. Collapsing the terminal keeps its SSH session alive.
- Remote files: connect to the target host, browse and manage the remote file tree; open, edit, and save remote text files with multi-tab and syntax highlighting (Rust, Go, JavaScript / TypeScript, Python, Shell, JSON, YAML, TOML, HTML, CSS, SQL, Markdown, C / C++, Java, etc.); checks remote content changes and unsaved state on save.
- Click the username in the file tree to choose a saved action for the host or group, use temporary `sudo`, or return to the login account. Switching closes open files after prompting about unsaved changes. If the switch fails or you edit a file while connecting, the current account and files stay in place.
- Switching file access requires an external `sftp-server` on the host. Choose `sudo`, direct `su`, or two-step `su` through `root`. Both `su` options need Bash and a PTY. The two-step option also needs `su --session-command` support.
- The embedded terminal uses the connection’s command aliases. Switch accounts independently or apply the file tree’s saved action from the terminal bar. Sync the directory at an idle shell prompt to move to the current file tree folder. Temporary passwords apply only to the file connection.
- Click the AI assistant button on the terminal bar to open Copilot. Each window remembers the panel width and whether it was open. Terminal and Cloud IDE share conversations, host memory, approvals, and auditing for the same SSH connection in that window. Background tools work without an open terminal.
- By default, Copilot includes only the active file path and account. Select code and choose **Ask AI → Attach selection** to add it to your draft and keep your question. With no selection, **Attach file excerpt** starts at the top of the file. Choosing to explain, diagnose or suggest changes also adds a question to your draft.
- Attachments include line numbers and take up to 8 KiB. Click the attachment above the input to preview it or click × to remove it. If the excerpt is truncated, select a smaller range and attach it again. Review the draft before sending.
- Background file tools use the file tree account selected at the start of the turn. Choose the login account or a saved switch action. Temporary `sudo` credentials stay with the file connection. Before sending a shell snippet from a reply, check the embedded terminal account and confirm the command.
- Review and approve the diff before writing a file. If reading the original needs approval, click **Read and preview diff** first. Writes support UTF-8 text up to 1 MiB. Before replacing a file atomically, the app rechecks its contents and creates a full backup, preserving any existing `.bak`. If the remote file changes, review a new diff. After a successful write, the IDE refreshes open files and loaded folders for the same account and preserves unsaved edits.

### Command History and Command Blocks

- Command history is on by default and shares the latest 500 entries across windows. Turn it off in **Settings → Quick Actions** or the history drawer. Upgrades preserve a previous opt-out. Search by command or host and filter by time, result, current host, or favorites. **Insert** fills a single line at an idle prompt without pressing Enter.
- **Frequency** shows commands used at least 5 times within the current filters by default. Sort by count or recency. Select **At least 5 uses** to change the minimum or enter any whole number from 1 to 500 under **Settings → Quick Actions → Minimum uses for frequency statistics**. Set it to 1 to include every command. **Records** shows individual runs and preserves your filters and scroll position when you return.
- Use **Convert** to save a quick command or a single-line alias. Plain commands and aliases are stored as plain text in your configuration and remain after you clear history. Remove sensitive arguments before saving.
- Aliases created from history start disabled. Select a shell if the original shell is unknown or the command was used in multiple shell families. **Settings → Quick Actions → Apply aliases automatically** is on by default. Enabled aliases apply when sessions start or reconnect, and edits sync to matching sessions in this window. Turning off automatic application preserves existing definitions and allows manual application. Use **Commands → Aliases → All shells** to manage aliases for other shells.
- With automatic application on, KunTerminal checks for conflicts again after you switch users and the new shell is ready. It skips names already used by commands or aliases. If the switch cannot be confirmed, verify the current user and choose **Commands → Aliases → Apply to current session** at an idle prompt. KunTerminal leaves the server’s shell startup files unchanged.
- Privacy protection: history file `command-history.enc` is encrypted with a local key, and output previews are not written to the history file; filters common authentication commands and sensitive fields; supports extra exclusion keywords, prefixing a command with a space to skip recording, deleting single entries, or clearing history (cannot guarantee detection of all secrets).
- Command blocks: enable Bash / Zsh blocks in history settings, effective only for the current shell and enabling directory tracking at the same time; blocks show running status, duration, exit code, and output preview during this app run, with failed commands highlighted automatically and "unknown" shown when no exit code is available; when integration is not enabled, commands can be extracted from recognizable terminal echo; re-enable integration after switching users or reconnecting.

### AI Copilot

- Click the clock in the upper right of Copilot to open **Session history**. Search by keyword, rename or delete chats, or select one to continue the conversation. Restoring a chat after a restart never reruns commands automatically.
- Terminal and Cloud IDE share history for the same SSH connection. Local panes share a separate history on this device. After a restart, the first local pane in each window restores the latest local chat by default. Other panes can open it from **Session history**.
- Under **Settings → AI → Context & chats**, you can turn off automatic saving and last-chat restoration independently. Local history and each SSH connection’s history keep the latest 100 chats by default. You can change this limit. Chat records are redacted and encrypted on this device. They exclude original images, unsent messages and temporary permissions.
- Click the ring beside the model name below the input to see estimated context usage for the next request and the last response’s reported usage, if available. Toggle terminal output and host memory here, or open **Context & chat settings** to adjust how many terminal lines to include (120 by default).
- Auto mode estimates the context window from the model name and uses it to set the number of previous turns and the tool output budget in characters per turn. You can adjust all three limits. A per-model window overrides the default. Copilot automatically compacts history at 80% estimated usage by default. Choose **Compact context** to do this manually. By default, compaction shortens only the model input and keeps the original redacted output visible in the chat.
- The permission menu remembers the mode, channel, elevation and production protection locally for each saved SSH connection. Terminal and Cloud IDE share these settings. **Reset** affects only the current connection. Production confirmation defaults to on in Standard and off in Open. The two modes remember your choices separately.
- Approval cards offer a one-time choice and, when eligible, a task approval. Standard can remember the exact command. With production protection enabled, Open can also allow other routine commands, including changes, under the same account. Elevated read approvals apply only to the same switch action. Destructive commands and built-in file writes still require individual review. Task approvals expire when the task ends. You can revoke them earlier in the permission menu.
- Standard mode allows recognized read-only pipelines such as `ps aux | grep nginx` and `journalctl -u nginx -n 80 --no-pager` when every stage passes inspection. Unknown commands, redirections and sensitive paths still require review.
- Each operation shows its channel, account, elevation path, approval and elapsed time. A running command shows recent redacted lines. The progress bar tracks completed operations against known steps. Plan titles never authorize execution. Pause after a step to resume later or skip the next queued action.
- When an ordinary or compound diagnostic script exits with a nonzero code, or a background command hits the 120-second timeout or output cap, the assistant skips the rest of that batch and continues reasoning from available output. If the script was not verified as read-only, the assistant clears temporary task approvals and applies the current permission policy to subsequent actions. Step and consecutive failure limits still apply.
- After a failed high-risk change, uncertain outcome or rejection, choose **Summarize only** or **Replan**. Replanning asks the model to verify the current state and applies the current permission policy to subsequent operations. Regenerating an answer reuses existing results. Use **Resend** to submit a new request.
- During the current app session, if the built-in `write_file` tool replaced an existing file and created a backup, choose **Preview restore** after the task ends and review the diff. Restoration rechecks the host, route, account, file and backup and saves the current version first. New files and changes made through shell commands have no such restore action.
- Use the controls below a question to copy it, quote it or resend it. Times are local. Resending starts a new turn and preserves the draft.
- Right-click selected message text to copy it or choose **Add to chat** to attach a removable quote above your draft. The preview shows up to two lines and sends the full text. Hover over conversation icons to see their actions.
- Type `@` for context or `/` for skills. Use ↑ and ↓ to select, Enter to confirm and Esc to dismiss. Models with image support accept pasted screenshots, up to four images per message and 5 MiB per image. Pasting inserts a reference such as **Image #1** at the cursor. Numbers match the thumbnail and upload order. Click a reference or thumbnail to preview the image, including thumbnails in sent messages. Press Esc to close. Images stay in memory for the app session. History restored from disk shows filenames only.
- Press Enter during a task to queue another message in that conversation. Messages run in order after successful completion. Choose **Send now** on a queued message to add it to the current task while keeping the rest in order. A running command finishes first. Pending approvals and unsent steps of the previous plan are withdrawn. After an interruption, error or host change, return to the original conversation and choose **Resume sending** or remove individual items.
- Built-in AI accepts native API `tool_calls` or `function_call` requests. Local CLIs submit a complete JSON proposal. KunTerminal checks permissions, handles approval and records the outcome. The default is Standard. Use the permission menu below the input to change the policy or execution channel.
- Local terminals run AI commands in a separate background shell by default. The approval card and run details show the working directory fixed for the task. Saved SSH connections use a separate SSH/SFTP channel in the background. Choose **Current foreground terminal (PTY)** to see commands and output in the terminal. Each command runs in a fresh shell, so directory and environment changes do not carry over.
- External clients can use the [MCP service](docs/en/08-mcp-design.md) to access shared hosts. Built-in AI works independently of MCP grants. When running Codex as a model, KunTerminal disables configured MCP servers for that invocation and leaves external client settings intact.
- For OpenAI-compatible APIs, each reply can contain up to 1 MiB of text and tool calls combined. Transfer overhead counts separately. The task view tracks actual operations. The tool limit still applies in the background. If the reply stops early, Copilot marks any text received as incomplete. **Retry answer** uses the existing results without repeating commands or file writes.
- Drag over at least eight characters or multiple lines in Terminal or the embedded Cloud IDE terminal. Releasing the mouse copies the text immediately. Choose **Ask AI** beside the selection to attach up to 4,000 characters to the current host’s draft and focus the input. Press Enter when ready to send. Typing, scrolling, or clicking elsewhere hides the button. Right-click still pastes directly.
- For shorter selections and double-clicked words, press `⌘⇧L` on macOS or `Ctrl+Shift+L` on Windows and Linux. Rebind **Ask AI about Selection** under **Settings → Quick Actions → Keyboard Shortcuts → Terminal**.
- The audit list uses your computer’s local time zone. Hover over a timestamp to see the original value and offset. Use the bookmark button in the Copilot header to open host memory.
- Under **Settings → AI → Channel & audit**, select the maximum steps per investigation (10, 20, 30, 50, any positive integer, or unlimited), continuation steps (5, 10, or 20), consecutive failure limit (2, 3, or 5), and repetition detection. The defaults are 20 steps, 10 more on continuation, three consecutive failures, and repetition detection on. New requests and retries use the latest settings. Continuations retain the original settings.
- Copilot pauses and summarizes before a third consecutive similar call or when it reaches the failure limit. Unlimited investigations stay unlimited when resumed and still enforce the failure limit and tool approvals. To stop, use the stop button or press `Esc` in the panel. If a completion menu or subpanel is open, the first keypress dismisses it.

- Model access: open AI Copilot from the right drawer, sharing the right space with port forwarding, command history, and quick commands while each remembers its width and scroll position.
  - Manage OpenAI-compatible providers under **Settings → AI → Providers → API providers**. Only the first provider defaults to active. Search fetched models or enter a model name manually. Adjust reasoning effort or enable **Multimodal** to send images to compatible models.
  - **Test connection** requests the model list and shows latency without sending a chat message. You can enter a model manually if the service does not expose a model list. Advanced settings include a request timeout (1–600 seconds) and custom headers.
  - API keys and custom header values are encrypted on disk. A blank key keeps the saved key only for the same provider, type and service address. Duplicating a provider omits keys and headers.
  - Local CLI: built-in presets for Codex, Claude, Antigravity, Gemini, and Ollama; scans local install paths and config files at startup and loads model lists on demand when opening the model picker or AI settings; supports custom commands; app-launched Antigravity CLI does not trigger its auto-update window on Windows.
- Agents and assets: select Agent, Skill, and Playbook; maintain custom skills, knowledge docs, and per-connection host memory.
- Pause, resume or cancel a multistep task. A pause takes effect after the current command finishes. Context is redacted before sending it to the model. You can export task results as a Markdown report.

### MCP server

Enable **Settings → MCP server → Allow local AI clients**, copy the JSON or Codex configuration, and restart the client. The server is off by default. In **Connections**, select one or more servers and use **MCP access** above the list to choose a mode or revoke access. The header checkbox selects only the filtered results. **Allow all SSH connections** also shares future profiles until you turn it off. Clients can see shared aliases, addresses, and ports. KunTerminal handles SSH login, so no SSH credentials are needed in the client configuration.

Under **Access control → Default policy**, choose **Strict**, **Standard (default)**, or **Open**. Individual server modes take precedence. Standard runs routine checks, recognized read-only commands, and file transfers to new paths automatically. It asks before overwrites, interactive terminal use, and other commands. Open automatically approves all available operations on shared servers, including file replacement and shell commands. Use it only with trusted clients. See the [MCP setup guide](docs/en/08-mcp-design.md) for the full policy and tool list.

### Persistent Sessions and Layout Restore

- Session modes: in-process session mode by default with no background process; "Persistent background sessions" can be enabled in settings on demand, enabling a dedicated session service with local IPC for attach, detach, and terminal output replay. While enabled, closing the window keeps the app resident (system tray on Windows, the Dock on macOS); choosing Quit or pressing ⌘Q stops the background service and closes every session.
- Mixed-frame IPC: JSON frames (`0x01`) for the control plane and binary frames (`0x02`) for terminal streams, with per-session `Attach` / `Detach` subscriptions, balancing control-plane readability with high-frequency terminal output performance.
- Layout persistence: `layout.json` stores window size, tabs, split ratios, and focused pane; the layout is restored automatically when reopening the desktop app, re-attaching background local / SSH sessions; replay restores the rows / cols at output time and then adapts to the current pane size.

### Appearance, Fonts, and Languages

- Theme skins: 16 built-in skins (7 light + 9 dark), follow-system appearance, manual switching and live preview, with a complete 16-color terminal ANSI palette.
- Terminal fonts: built-in JetBrains Mono, Fira Code, Source Code Pro, and Maple Mono CN for mixed Chinese / English; supports searching and previewing system monospace fonts, auto-selection, and custom font combinations; font selections save automatically and apply immediately to the current window and the embedded Cloud IDE terminal; programming ligatures are disabled in terminal and font preview.
- **General** saves the SSH keepalive interval, reconnect policy and concurrent transfer limit automatically. Invalid values leave the previous settings in place.
- UI language: live switching between Simplified Chinese and English, refreshing the UI, input placeholders, connection feedback, and app logs while preserving user input, server aliases, file paths, raw terminal output, and AI replies.
- Interface motion: common buttons provide hover, press, and release feedback, and can be disabled under "General → Interface motion"; when enabled, follows the system reduce-motion preference.

### Diagnostics and Security

- Diagnostics center: under "System Settings → Diagnostics", view local connection events, Rust panic source files and line numbers, and records of the last abnormal exit; filter events, copy or export reports, and clear logs after confirmation. Reports use event categories and exclude raw error text, host addresses, terminal I/O, and credentials. Each process type keeps two rotated logs of up to 128 KiB each.
- Local credential encryption: connection credentials are saved with AES-256-GCM (`enc:v1:` format) and redacted in UI data; AI request context is redacted; command history and quick command passwords are encrypted.
- Host trust: host fingerprints are verified via `known_hosts`, with user confirmation required on first connect and fingerprint changes.

### App Updates and Releases

- Visit **Settings → About & Updates** to check for stable releases, read release notes, or skip a version. **Check for updates every 2 hours** is on by default. The first check runs one minute after launch. With the switch off, the app checks every 24 hours while in use and remembers the last check across restarts. Automatic downloads have a separate switch, are off by default, and can be cancelled.
- Results appear in the lower right. Background checks show a notification when a release is available. Dismiss it to silence that version for the rest of the session.
- In Update settings, GitHub comes first by default and can be moved but cannot be deleted. Enable mirrors to put any built-in or custom mirror first. Checks, downloads and resumed transfers follow the list order. Turning mirrors off uses only GitHub and preserves the saved order. Built-in mirrors include `gh-proxy.com` and `gh-proxy.org`. Mirrors default to on in Chinese and off in English. Your explicit choice survives language changes. Test a custom mirror before saving, remove mirrors or reset the order. The same signature and integrity checks apply to all sources.
- Signature verification: built-in Ed25519 public key verifies update manifests and package signatures, along with file length and SHA-256 (up to 256 MiB); rejects downgrades, prereleases, and updates from unexpected repos or platforms.
- Installation flow: checks tasks in all windows before installing, blocking restart while file transfers, unsaved files, or related running tasks exist; save Cloud IDE files and finish transfers before confirming restart. Restart interrupts in-process terminals, file connections, and port forwards.
- Supported platforms and artifacts:
  - macOS Apple Silicon / Intel: `.app`, `.dmg`, `.pkg`, `.app.zip`, with optional Developer ID signing and notarization.
  - Windows x64: NSIS installer and portable ZIP.
  - Linux x64 / ARM64: `.deb` and AppImage.
- In-app updates: macOS replaces in place via `.app.zip`; Windows installed editions launch the NSIS upgrade wizard (portable editions update manually from the release page); Linux AppImage supports in-place updates, and DEB updates via the package manager or manually.

## Tech Stack

| Area | Technology | Version & Notes |
| --- | --- | --- |
| Language & tooling | Rust, Edition 2024, Cargo Workspace | `rustc 1.100.1` (pinned in `rust-toolchain.toml`), 5 crates |
| Desktop UI | GPUI, gpui-kit, gpui-component | `0.3.0` / `1.0.0` / `1.0.0`; custom-drawn terminal canvas and `EntityInputHandler` Chinese IME |
| Terminal engine | `alacritty_terminal` | `0.26.0`; isolated behind the `TerminalEngine` trait, replaceable |
| Local PTY | `portable-pty` | `0.9.0`; cross-platform PTY, ConPTY on Windows |
| SSH / SFTP | `russh`, `russh-sftp` | `0.66.1` / `4.0.0`; pure Rust async implementation |
| FTP | `suppaftp` | `13.0.0` |
| Async & messaging | `tokio`, `async-channel` | `1.x` / `2.5` |
| HTTP / TLS | `hyper`, `hyper-rustls`, `rustls` | `1` / `0.27` / `0.23` (ring) |
| Crypto & verification | `aes-gcm`, `sha2`, `ed25519-dalek`, `base64` | AES-256-GCM local encryption, SHA-256, Ed25519 signature verification |
| Serialization | `serde`, `serde_json` | Protocol, config, and layout models |
| Terminal parsing & utilities | `vte`, `regex`, `shell-words`, `pinyin`, `jiff`, `semver`, `which` | `0.15` / `1` / `1` / `0.11` / `1` / `1` / `8` |
| Platform abstraction | `rustix`, `windows-sys`, `system-configuration` | Unix / Windows / macOS capabilities |
| Packaging & release | `cargo-packager`, GitHub Actions, Node.js 22 scripts | Multi-platform artifacts and Ed25519 update signing |

## Architecture and Layout

| Path | Responsibility |
| --- | --- |
| `apps/kun-gpui` | GPUI desktop app: window shell, custom terminal rendering, tabs and splits, connection manager, SFTP, Cloud IDE, settings, updates, and i18n |
| `crates/kun-proto` | Mixed-frame codec, IPC messages, and shared data models for config / layout |
| `crates/kun-layout` | Strongly typed binary-tree Split / Tabs / Pane layout model and operations |
| `crates/kun-terminal` | `TerminalEngine` trait, `AlacrittyEngine`, `LocalPty`, terminal palette, shell environment detection, and exit reason classification |
| `crates/kun-core` | Config and keys, SSH / jump chains, SFTP / FTP, port forwarding, session backend and persistent service, AI calls, update verification |

Running modes:

- By default, the UI and core services run in the same process, with zero IPC overhead for debugging and local use.
- With "Persistent background sessions" enabled, `KunTerminal --core-daemon <dir>` starts a dedicated session service; the UI attaches to or detaches from sessions over local loopback TCP IPC, and local and SSH sessions keep running after the window is closed. Quitting stops the service and closes every session; the service also stops on its own if the UI process that spawned it exits unexpectedly.

## Building and Running

Requirements:

- Rust `1.100.1` (pinned by `rust-toolchain.toml`, auto-installed with rustup).
- Node.js 22 (only for release and packaging scripts).
- macOS: Xcode Command Line Tools (including the Metal toolchain).
- Windows x64: MSVC build tools and NASM.
- Linux (verified on Ubuntu 24.04): see dependencies below.

```bash
sudo apt-get install -y clang cmake pkg-config libssl-dev libfontconfig1-dev libfreetype6-dev \
  libwayland-dev libxkbcommon-dev libxkbcommon-x11-dev libx11-xcb-dev libxi-dev libxcb1-dev \
  libxcb-render0-dev libxcb-shape0-dev libxcb-xfixes0-dev libx11-dev libdbus-1-dev libvulkan-dev \
  libasound2-dev libfuse2t64 patchelf desktop-file-utils
```

Build, run, and test:

```bash
git clone https://github.com/laynotes/KunTerminal.git
cd KunTerminal

cargo run -p kun-gpui                       # debug run
cargo build --release --locked -p kun-gpui  # release build
cargo test --locked --workspace -- --test-threads=4
```

Packaging (install `cargo install cargo-packager --locked --version 0.11.8` first on non-macOS):

```bash
./scripts/package/macos.sh        # macOS: .app / .dmg / .pkg / .app.zip
./scripts/package/linux.sh        # Linux: .deb / AppImage
./scripts/package/windows.ps1     # Windows: NSIS / ZIP
```

For the release flow, update signing, and GitHub Actions, see the [packaging and release guide](docs/en/07-release.md).

## Documentation

- [Architecture](docs/en/01-architecture.md): process model, crate boundaries, terminal engine abstraction, and security boundaries.
- [Sessions, Layout, and IPC](docs/en/02-session-layout-ipc.md): session lifecycle, binary-tree layout, mixed-frame protocol, and persistent service.
- [Tech Stack and Key Decisions](docs/en/03-tech-stack.md): dependency versions, key technical choices, and approaches not used.
- [Feature Checklist](docs/en/04-feature-checklist.md) and [UI and Interaction Checklist](docs/en/05-ui-checklist.md): implemented capabilities and interaction specs.
- [Roadmap](docs/en/06-roadmap.md): planned features.
- [Packaging, Release, and Auto Update](docs/en/07-release.md): multi-platform packaging, signing/notarization, and update mechanism.
- [Built-in Fonts](apps/kun-gpui/assets/fonts/README.md): font versions, sources, and licenses.

中文文档见 [docs/](docs/01-architecture.md)。

## License

KunTerminal is open-sourced under the MIT License (see `Cargo.toml`). Built-in fonts follow their respective SIL Open Font License 1.1; see [Built-in Fonts](apps/kun-gpui/assets/fonts/README.md) for details.
