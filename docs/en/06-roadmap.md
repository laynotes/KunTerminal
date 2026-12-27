# 06 - Roadmap

English · [简体中文](../06-roadmap.md)

## Implemented

- [x] Multi-hop jump host chains (ProxyJump), shared by SSH / SFTP / Cloud IDE with hop-by-hop fingerprint confirmation.
- [x] Port forwarding: local and remote forwarding, per-connection private or per-group shared, auto-start and status view.
- [x] SSH auto-reconnect on disconnect: backoff policy, countdown, retry now, and cancel.
- [x] Global command history, Bash / Zsh command blocks, and exit code display.
- [x] 16 theme skins, built-in fonts, and live Chinese / English UI switching.
- [x] AI multi-provider model selection, local CLI discovery, and code operations.
- [x] FTP / SFTP quick folders and recent access.
- [x] Ed25519-signed in-app updates and macOS / Windows / Linux release pipeline.
- [x] Split layout presets (two columns, two rows, main + two, 2×2 grid) and same-host split directory inheritance via OSC 7.
- [x] Named workspace snapshots: save the active tab's split layout, ratios, and pane titles; keep multiple snapshots, restore as a new tab, and delete; keep automatic `layout.json` restore and fall back to a local terminal with a notice when a connection config is missing.
- [x] Pane zoom: zoom the current pane via shortcut or menu, and restore the original split ratios and focus on repeat.
- [x] Cross-window pane moves: move a pane to a new window or into another window's split via menu, keeping its session and scroll position.
- [x] Connection migration: new Settings › Connection migration page with Import / Export tabs, local source auto-detection, CSV / Excel template import, import preview with per-row duplicate handling, pre-import backup/undo, and exports for KunTerminal JSON / OpenSSH / Termius / Xshell plus 5 experimental formats; passwords and key passphrases are never exported or imported.
- [x] Shell integration enhancements: echo-only sessions reconstruct multi-line continuation commands and handle in-line cursor editing (backspace, left/right movement, insert/delete, line erase); Cmd/Ctrl-click a `path:line[:column]` or recognized path in an SSH terminal to open and locate it in Cloud IDE (relative paths resolve via OSC 7 cwd and remote home).

## Planned

### SSH Agent and Multi-Factor Authentication

- [ ] Log in with the local SSH Agent, select identities, and display corresponding public key fingerprints.
- [ ] Configure Agent forwarding per connection, off by default, with the authorization scope explained when enabled.
- [ ] Display multi-round keyboard-interactive prompts in server order, answer each independently, and respect echo requirements.
- [ ] Support verification code confirmation after password or public key auth, cancellable with timeout handling; codes are never written to config or logs.

### Key Manager

- [ ] Generate and import SSH keys, distinguishing new keys from referencing existing files, avoiding overwriting original files.
- [ ] List name, algorithm, and fingerprint; support notes, copying public keys, and duplicate import detection.
- [ ] Associate keys with host and username, auto-match on connect, and allow manual override.

### Inline Images in Terminal

- [ ] Support Sixel image display.
- [ ] Support iTerm2 Inline Images display.
- [ ] Images scroll with output and keep their position after pane resize; corrupted or oversized images show a placeholder without affecting subsequent text.

### Workspace Snapshot Enhancements

- [ ] Save all tabs in the window, split ratios, and the focused pane (currently only the active tab is saved and focus returns to the first pane).
- [ ] Rename and update existing snapshots (currently only create, restore, and delete are supported).
- [ ] Prefer re-attaching sessions still running on restore; mark panes with missing connection configs individually while restoring the rest (currently they all fall back to local terminals with a shared notice).

### Cross-Window Drag and Drop

- [ ] Drag a whole tab to another window, preserving its session, split layout, and scroll position (multi-pane tabs can currently move only the focused pane via the menu).
- [ ] Drag a single pane to another window with drop preview; canceling keeps the original layout (currently only menu moves to a new window or another window's split are supported).

### Output Marks

- [ ] Add, name, and delete marks in terminal output, with previous / next navigation and a list view.
- [ ] Notify when marks become invalid after content scrolls out of the buffer.

### Session Recording and Export (asciinema)

- [ ] Start, pause, resume, and stop recording per session, showing status while recording.
- [ ] Record output timing and terminal size changes; export `.cast` files playable by asciinema, verifying Chinese, colors, and window resizing.
- [ ] Keyboard input is not recorded by default; warn to check output for sensitive information before export; recordings can be linked to audit records or AI reports.

## Pending Fixes

- [x] Skin switcher background does not follow the theme: the skin toggle button at the bottom of the left navigation bar keeps a light gray rounded background after switching to a dark skin, clashing with the sidebar / theme colors; render it with the active skin's semantic colors, including hover and selected states.
- [x] Cloud IDE file tree context menu lacks "New Folder" and "New File": it currently offers only Copy Path, Rename, and Delete; support creating folders / files in directories and at the root, respecting the file tree's identity switching and remote write flow.
- [x] Refactor context menus and add selection-to-AI actions: terminal and editor selection menus should offer "Send to AI Assistant" and similar actions while keeping Copy / Paste / Select All; Markdown rendered preview should also support selecting a region to copy or send to the AI assistant.
- [x] Markdown rendering is incomplete with excessive left / right whitespace: code blocks and directory trees are not laid out as Markdown (line breaks and indentation collapse into plain text), and large blank margins remain on both sides; complete the rendering and narrow the side padding so content uses the available width.
