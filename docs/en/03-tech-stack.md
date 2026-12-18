# 03 - Tech Stack and Key Decisions

English · [简体中文](../03-tech-stack.md)

## 1. Tech Stack Overview

| Area | Technology | Version | Notes |
| --- | --- | --- | --- |
| Language & tooling | Rust, Edition 2024, Cargo Workspace | `1.100.1` | Toolchain pinned in `rust-toolchain.toml`, 5 crates |
| Desktop UI | `gpui`, `gpui-kit`, `gpui-component` | `0.3.0` / `1.0.0` / `1.0.0` | Window, widgets, and custom-drawn terminal canvas |
| Terminal engine | `alacritty_terminal` | `0.26.0` | VT state machine, scrollback, selection, and search |
| Local PTY | `portable-pty` | `0.9.0` | Cross-platform PTY; ConPTY on Windows |
| SSH / SFTP | `russh`, `russh-sftp` | `0.66.1` / `4.0.0` | Pure Rust async SSH and SFTP |
| FTP | `suppaftp` | `13.0.0` | Directory browsing, file operations, transfers |
| Async & messaging | `tokio`, `async-channel` | `1.x` / `2.5` | Runtime, tasks, channels |
| HTTP / TLS | `hyper`, `hyper-rustls`, `rustls` | `1` / `0.27` / `0.23` | AI requests and update downloads, `ring` crypto backend |
| Crypto & verification | `aes-gcm`, `sha2`, `ed25519-dalek`, `base64` | `0.10` / `0.10` / `3` / `0.22` | Local encryption, digests, signature verification |
| Serialization | `serde`, `serde_json` | `1` / `1` | Protocol, config, and layout |
| Parsing & utilities | `vte`, `regex`, `shell-words`, `pinyin`, `jiff`, `semver`, `which` | see table | Terminal sequence parsing, redaction, pinyin search, time/version handling |
| Platform abstraction | `rustix`, `windows-sys`, `system-configuration` | — | Unix / Windows / macOS capabilities |
| Packaging & release | `cargo-packager`, GitHub Actions, Node.js 22 scripts | `0.11.8` | Multi-platform artifacts and signed update manifests |

## 2. Key Decisions

### 2.1 UI: GPUI + gpui-kit

- Uses official `gpui 0.3.0` through `gpui-kit 1.0.0` and reuses common input, table, dialog, and icon components.
- Terminal canvas, tab bar, splits, and drag regions are custom-drawn for full control over interaction and render performance.
- No Electron or WebView, avoiding extra runtimes and WebView inconsistencies.

### 2.2 Terminal Engine: Replaceable Abstraction

- The shipped form uses `alacritty_terminal`: pure Rust, simple cross-platform builds.
- The `TerminalEngine` trait isolates the UI from the VT state machine.
- If Sixel / Kitty graphics protocols are needed later, evaluate `wezterm-term` first, then `libghostty-vt`.

### 2.3 Sessions and IPC

- In-process by default for simpler daily use and debugging; background persistence is optional.
- The background service uses loopback TCP + single-instance file lock + random token, uniform across platforms; no platform-specific socket paths.
- JSON control plane for debuggability; binary frames for terminal streams to avoid high-frequency escaping overhead.
- Terminal output buffer capped at 2 MiB, chunked at 64 KiB with sequence numbers, supporting re-attach replay.

### 2.4 Security and Encryption

- Connection credentials, quick-command passwords, etc. are encrypted with AES-256-GCM as `enc:v1:` + Base64(`12-byte random nonce || ciphertext and auth tag`).
- The local key is stored at `.secret.key` in the config directory (32-byte random key, Unix permissions `0600`).
- Config objects returned to the UI are redacted first; AI request context is redacted before sending.
- Host fingerprints are stored in `known_hosts`; unknown hosts or changed fingerprints require user confirmation.
- Local CLI invocations for AI pass content through argument arrays and stdin instead of shell-string concatenation, with timeouts and child-process cleanup.

### 2.5 Auto Update

- Built-in Ed25519 public key verifies the update manifest and update package signatures.
- Verifies package size and SHA-256, caps at 256 MiB, and rejects downgrades, prereleases, and unexpected repos / platforms.
- Before installation, checks tasks and unsaved state in all windows; restarts after confirmation.

### 2.6 Fonts and Themes

- Built-in fonts use raw TTF files licensed under SIL Open Font License 1.1 and are embedded into the binary at compile time.
- 7 light and 9 dark skins, each with a full 16-color ANSI palette, with follow-system appearance support.

## 3. Approaches Not Used

- No Electron, WebView, or external sidecar processes.
- No GPL projects as a code base.
- No database at this stage; config, layout, and history are persisted as local files.
