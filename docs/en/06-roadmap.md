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

### Named Workspaces and Layout Snapshots

- [ ] Save the current window, tabs, split ratios, and focus as a named snapshot while keeping automatic `layout.json` restore.
- [ ] Support multiple saved workspaces with rename, update, delete, and quick switching.
- [ ] On restore, prefer re-attaching sessions still running; mark panes whose connection config is missing while restoring the rest normally.

### Cross-Window Drag and Drop and Pane Zoom

- [ ] Drag a whole tab to another window, preserving its session, split layout, and scroll position.
- [ ] Drag a single pane to another window with drop preview; canceling keeps the original layout.
- [ ] Zoom the current pane via shortcut or menu, and restore split ratios and focus on repeat.

### Output Marks

- [ ] Add, name, and delete marks in terminal output, with previous / next navigation and a list view.
- [ ] Notify when marks become invalid after content scrolls out of the buffer.

### Session Recording and Export (asciinema)

- [ ] Start, pause, resume, and stop recording per session, showing status while recording.
- [ ] Record output timing and terminal size changes; export `.cast` files playable by asciinema, verifying Chinese, colors, and window resizing.
- [ ] Keyboard input is not recorded by default; warn to check output for sensitive information before export; recordings can be linked to audit records or AI reports.

### Shell Integration Enhancements

- [ ] Handle multi-line input and complex cursor editing more completely in echo-only terminal scenarios.
- [ ] Click an error location to jump to the corresponding output line, and open recognized file paths and line numbers in the editor.
