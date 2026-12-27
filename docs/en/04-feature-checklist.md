# 04 - Feature Checklist

English · [简体中文](../04-feature-checklist.md)

The items below reflect capabilities already implemented in the workspace.

## Terminal and Tabs

- [x] Local PTY shell terminal: IME, CJK wide-character alignment, auto-copy on selection, right-click paste, scrollback, and scrollbar. [Terminal view](../../apps/kun-gpui/src/terminal_view.rs)
- [x] Tabs: new, switch, close, drag reorder, rename, pin, color tag, duplicate, bulk close, open in new window, reopen last 10 closed tabs. [Tab management](../../apps/kun-gpui/src/terminal_workspace/tabs.rs)
- [x] Horizontal / vertical splits, drag dividers to resize, auto-collapse on pane close. [Workspace](../../apps/kun-gpui/src/terminal_workspace.rs)
- [x] Title-bar menus and shortcuts: every platform shares the same five top-level menus — Session / Terminal / View / Help / About — rendered in the native system menu bar on macOS and embedded in the custom title bar with window controls on Windows / Linux; menus and shortcuts share one set of Actions for new tab, quick connect, close / reopen tab, split, search, clear, drawers, font size, about (opens Settings > About & updates), updates (bottom-right update notification that also pops up after background checks), diagnostics, and quit; terminal-only items are disabled on other pages, View checks the open drawer, and focus falls back to the app root so menu actions stay dispatchable. [App actions](../../apps/kun-gpui/src/app/actions.rs)
- [x] Shortcut customization: the Settings > Quick Actions tab groups rebindable shortcuts by Session / Terminal / View, supports recording a new chord, conflict checks, and per-item / reset-all defaults; overrides persist to `config.json` and update the keymap immediately. [Shortcut settings](../../apps/kun-gpui/src/app/shortcuts.rs)
- [x] Terminal buffer search, URL and OSC 8 link click-to-open. [Terminal interaction](../../apps/kun-gpui/src/terminal_view/interaction.rs)
- [x] Background tab new-output dot, disconnected hollow dot. [Output alerts](../../apps/kun-gpui/src/terminal_view/output.rs)
- [x] Exit reason classification: idle logout, network interruption, heartbeat timeout, normal exit, non-zero exit code, signal termination, and unknown. [Exit classification](../../crates/kun-terminal/src/exit.rs)
- [x] Bash / Zsh directory tracking (OSC 7) and command blocks (OSC 133 / 633), enabled per session without modifying remote startup files. [Shell integration](../../apps/kun-gpui/src/terminal_view/history.rs)
- [x] Echo-only fallback: reconstruct multi-line continuation commands and handle in-line cursor editing (backspace, left/right movement, insert/delete, line erase). [Shell integration](../../apps/kun-gpui/src/terminal_view/history.rs)
- [x] Cmd/Ctrl-click a recognized file path and line (`path:line[:column]`) in an SSH terminal to open and locate it in Cloud IDE. [Path links](../../crates/kun-terminal/src/engine.rs)

## SSH and Connection Management

- [x] Password, private key, and key passphrase authentication; confirm and persist first-time connections and fingerprint changes in `known_hosts`. [SSH implementation](../../crates/kun-core/src/ssh.rs) · [Host fingerprints](../../crates/kun-core/src/known_hosts.rs)
- [x] SSH keepalive, default 45 seconds, configurable. [SSH implementation](../../crates/kun-core/src/ssh.rs)
- [x] Multi-hop jump host chains (ProxyJump), cycle detection, hop-by-hop fingerprint confirmation, shared by terminal / SFTP / Cloud IDE. [Jump chains](../../crates/kun-core/src/jump.rs)
- [x] Local / remote port forwarding: per-connection private or per-group shared, start/stop, auto-start, port conflict detection, open in browser, cleanup on connection close. [Port forwarding](../../crates/kun-core/src/forward.rs)
- [x] Reverse SOCKS5: a server loopback port (default `127.0.0.1:1080`) resolves and dials targets from this device over the SSH tunnel, TCP CONNECT only; no authentication, BIND / UDP rejected, and the rule menu copies an `ALL_PROXY` command. [SOCKS5](../../crates/kun-core/src/forward/socks5.rs)
- [x] SSH auto-reconnect on disconnect: global switch and per-connection override, retry count and backoff interval, countdown, retry now / cancel, preserve panes and output. [Reconnect policy](../../apps/kun-gpui/src/terminal_workspace/reconnect.rs)
- [x] Quick connect: search by name, host, IP, user, group, pinyin initials, and full pinyin; filter recent / favorites; keyboard navigation. [Quick connect](../../apps/kun-gpui/src/app/quick_open.rs)
- [x] Connection manager: groups, drag organization, multi-select bulk actions, favorite / pin / production tag, undo move, sorting, column settings, copy address / SSH command, connection test, and OS detection. [Connection manager](../../apps/kun-gpui/src/app/connections.rs)
- [x] Connection migration (Settings › Connection migration): auto-detect local Xshell / OpenSSH / FinalShell data, import CSV / Excel templates, and preview imports row by row with per-row duplicate handling and a pre-import backup/undo; export to KunTerminal JSON, OpenSSH config, Termius JSON, Xshell `.xsh`, plus FinalShell / MobaXterm / SecureCRT / Tabby / WindTerm (experimental); passwords and key passphrases are never exported or imported. [Config migration](../../crates/kun-core/src/config/transfer.rs)
- [x] Each filter and group saves its sort order across windows. Sort by recent connections or restore the current list’s defaults. [Connection sorting](../../apps/kun-gpui/src/views/connections/columns.rs)
- [x] Status bar: copy host, jump to SFTP, forward count, round-trip latency, current user and directory. [Status bar](../../apps/kun-gpui/src/terminal_workspace/status.rs)

## SFTP / FTP File Management

- [x] Dual-pane browsing: independent local / remote endpoint switching, sorting, multi-select, hidden items, local↔local and remote↔remote copy. [SFTP view](../../apps/kun-gpui/src/views/sftp.rs)
- [x] Streaming upload / download, drag transfers, configurable concurrency, progress queue, cancel and retry. [Transfer queue](../../apps/kun-gpui/src/app/sftp/transfer_queue.rs) · [Transfer implementation](../../crates/kun-core/src/sftp/transfer.rs)
- [x] Name conflict handling: overwrite, keep both, cancel. [Conflict handling](../../apps/kun-gpui/src/views/sftp/conflict.rs)
- [x] Create directory, rename, bulk delete with confirmation and preview. [File operations](../../crates/kun-core/src/sftp/operations.rs)
- [x] Quick folders: favorite current directory, local / remote paths, server / group / all scopes, pin, search, recent 10, default directory after connect, `⌘L` / `Ctrl+L` path editing. [Quick folders](../../apps/kun-gpui/src/app/sftp/shortcuts.rs)
- [x] Two-way directory sync between terminal and SFTP. [Directory sync](../../apps/kun-gpui/src/terminal_view/directory.rs)
- [x] FTP connection, browsing, and file operations; Windows drive switching. [FTP implementation](../../crates/kun-core/src/sftp/ftp.rs)

## Quick Commands and Switch User

- [x] Quick command groups, search, collapse, create/edit/delete, duplicate, hide built-ins, and persistence. [Quick commands](../../apps/kun-gpui/src/terminal_workspace/commands.rs)
- [x] Three types: plain command, switch user, multi-step interaction. [Step editor](../../apps/kun-gpui/src/terminal_workspace/commands/steps.rs)
- [x] Switch user: controlled Bash command, single password send after echo is disabled, `su --session-command` login environment, login-mode Bash / Zsh. [Switch user](../../apps/kun-gpui/src/terminal_view/command_run/switch_user.rs)
- [x] Multi-step interaction: wait-for-text matching, password line detection, timeout and cancel, stop on failure / disconnect. [Command execution](../../apps/kun-gpui/src/terminal_view/command_run.rs)
- [x] Auto-run bound commands after SSH login. [Login commands](../../apps/kun-gpui/src/terminal_workspace/commands.rs)
- [x] Command aliases: manage name / expansion / shells (Bash/Zsh, PowerShell, cmd) in Commands → Aliases; new sessions apply enabled aliases after the first prompt by default and skip existing definitions. Turning off automatic application in Quick Actions keeps “Apply to current session” available. [Aliases](../../crates/kun-proto/src/aliases.rs) · [Injection](../../apps/kun-gpui/src/terminal_view/aliases.rs)

## Cloud IDE

- [x] File tree, multi-tab editor, and embedded SSH terminal; collapsible with adjustable dividers. [IDE view](../../apps/kun-gpui/src/views/ide.rs)
- [x] Remote file tree management, open / edit / save text files, check for remote changes on save. [IDE actions](../../apps/kun-gpui/src/app/ide.rs)
- [x] Syntax highlighting: Rust, Go, JS / TS, Python, Shell, JSON, YAML, TOML, HTML, CSS, SQL, Markdown, C / C++, Java. [Language mapping](../../apps/kun-gpui/src/app/ide.rs)
- [x] Rendered Markdown preview with source toggle; read-only preview for images (PNG / JPEG / GIF / WebP / BMP / TIFF / ICO). [IDE view](../../apps/kun-gpui/src/views/ide.rs)
- [x] Choose saved `sudo`, direct or two-step `su`, temporary `sudo`, or the login user in the file tree. [Account switching](../../apps/kun-gpui/src/app/ide/identity.rs) · [SFTP channel](../../crates/kun-core/src/sftp/switch.rs)
- [x] Apply host aliases and login commands in the embedded terminal and sync the file tree’s saved action and directory. [Terminal actions](../../apps/kun-gpui/src/app/ide.rs)
- [x] Resize and collapse the AI panel, retain its layout, and share chats and tool approvals with Terminal by connection. [Copilot](../../apps/kun-gpui/src/terminal_workspace/ai/host.rs)

## Command History and Blocks

- [x] Global command history, on by default, shared toggle in Quick Actions and the history drawer, up to 500 entries, filter by host / time / result / favorite, fill into input line without sending. [History view](../../apps/kun-gpui/src/terminal_view/history.rs)
- [x] Encrypted storage in `command-history.enc`, sensitive command filtering, extra exclusion keywords, skip leading space. [History storage](../../apps/kun-gpui/src/terminal_view/history/store.rs)
- [x] Command blocks: status, duration, exit code, output preview, and failure highlighting. [Command blocks](../../apps/kun-gpui/src/terminal_view/history.rs)

## AI Copilot

- [x] Ask AI about line-numbered selections and refresh clean editor tabs after writes. [`ai.rs`](../../apps/kun-gpui/src/app/ide/ai.rs)
- [x] Run file tools with the selected account, approve a diff and back up the original. [`files.rs`](../../crates/kun-core/src/ai/tools/files.rs)
- [x] Configure step limits, continuations, repetition checks and failure limits. [`investigation.rs`](../../apps/kun-gpui/src/app/ai_settings/investigation.rs)
- [x] Ask AI about terminal selections using a button or a custom shortcut while preserving right-click paste. [`selection_ai.rs`](../../apps/kun-gpui/src/terminal_view/selection_ai.rs)

- [x] Multi-provider OpenAI-compatible API, model fetching, reasoning effort, and image references. [AI settings](../../apps/kun-gpui/src/app/ai_settings/providers.rs)
- [x] Local CLI presets (Codex, Claude, Antigravity, Gemini, Ollama), auto-discovery, and custom commands. [Local CLI](../../crates/kun-core/src/ai/local_cli.rs)
- [x] Agent, Skill, Playbook, custom skills, knowledge docs, and per-connection host memory. [AI sidebar](../../apps/kun-gpui/src/terminal_workspace/ai.rs)
- [x] Command-by-command confirmation and execution, task pause / resume / cancel, context redaction, and Markdown report export. [Task execution](../../apps/kun-gpui/src/terminal_workspace/ai/plan_card.rs) · [Redaction](../../crates/kun-core/src/ai.rs)

## Sessions, Appearance, and Release

- [x] In-process session mode and optional persistent background sessions, mixed-frame IPC, and output replay. [Session service](../../crates/kun-core/src/daemon.rs)
- [x] `layout.json` stores window size, tabs, split ratios, and focused pane. [Layout persistence](../../apps/kun-gpui/src/persistence.rs)
- [x] 16 skins (7 light + 9 dark), follow system, 16-color terminal palette. [Themes](../../apps/kun-gpui/src/theme.rs) · [Skins](../../apps/kun-gpui/src/theme/skins.rs)
- [x] 4 built-in fonts, system / custom font combinations, font size and font persistence. [Fonts](../../apps/kun-gpui/src/terminal_fonts/mod.rs)
- [x] Simplified Chinese / English live switching. [i18n](../../apps/kun-gpui/src/i18n.rs)
- [x] Diagnostics center, log rotation, and redacted export. [Diagnostics](../../apps/kun-gpui/src/diagnostics.rs)
- [x] Ed25519-signature-verified in-app updates and multi-platform packaging/release. [Update verification](../../crates/kun-core/src/update.rs) · [Release guide](07-release.md)
