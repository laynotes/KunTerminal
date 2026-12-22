# 01 - Architecture

English · [简体中文](../01-architecture.md)

## 1. Design Goals

- **Pure Rust implementation**: desktop UI, terminal engine, SSH / SFTP / FTP, port forwarding, configuration, and AI orchestration are all implemented in Rust, with no Electron, WebView, or external sidecar processes.
- **Native GPU rendering**: the UI is built on GPUI and the terminal canvas is a custom `Element`, supporting Chinese IME, CJK wide-character alignment, and high refresh rates.
- **Consistent cross-platform experience**: macOS (Apple Silicon / Intel), Windows x64, and Linux x64 / ARM64.
- **Lean dependency boundaries**: the workspace is fixed at 5 crates to avoid over-splitting before interfaces stabilize.
- **Terminal-first**: sessions, splits, file management, and AI tasks are all centered on real terminal workflows.

## 2. Processes and Running Modes

### 2.1 Default: In-Process Mode

By default, the desktop app runs the UI and core services in the same process. `kun-gpui` calls `InProcessBackend` through the `SessionBackend` trait, with no IPC serialization or background process overhead — ideal for daily use and debugging.

### 2.2 Optional: Persistent Background Sessions

When "Persistent background sessions" is enabled under "System Settings → General", the desktop app launches the session service as a separate process:

```text
KunTerminal --core-daemon <config-dir>/run
```

- The service uses a `core.lock` file lock to guarantee a single instance and only listens on a temporary port on `127.0.0.1`.
- A random token, listen address, protocol version, and process ID are written to `run/core.json` (on Unix, readable only by the current user).
- Clients first complete a `Hello(protocolVersion)` handshake; subsequent requests carry the token. Each session keeps the last 2 MiB of output for replay.
- Closing the window only detaches the UI connection; local / SSH sessions keep running in the background. Reopening the window attaches by saved session ID and replays output.
- In resident mode the UI process outlives its last window: Windows shows a system tray icon (left click opens the window; right-click menu offers "Open window" and "Quit"), while macOS keeps the Dock icon (clicking it reopens the window). Quitting stops port forwards, stops the session service, and closes every local / SSH session.
- The UI process keeps a single instance via `run/ui.lock`; launching it again only wakes the running instance's windows. The session service records the PID of the UI process that spawned it and, if that process crashes or is killed, stops itself, closes every session, and removes `run/core.json`.
- If the service fails to start or is unavailable, the desktop app automatically falls back to the in-process backend and shows the reason in the communication monitor console.

## 3. Workspace Structure

```text
KunTerminal/
├── apps/
│   └── kun-gpui/            # GPUI desktop app
├── crates/
│   ├── kun-proto/           # Mixed-frame codec, IPC messages, shared data models
│   ├── kun-layout/          # Binary-tree Split / Tabs / Pane layout model
│   ├── kun-terminal/        # Terminal engine abstraction, local PTY, shell env, exit classification
│   └── kun-core/            # Config, crypto, SSH / SFTP / FTP, forwarding, session service, AI, updates
├── docs/                    # Design and development docs (English mirror under docs/en)
├── packaging/               # Icons, update public key, release notes
├── scripts/                 # Versioning and release tooling (Node)
│   └── package/             # Per-platform packaging and signing scripts (macOS / Linux / Windows)
└── Cargo.toml               # Workspace manifest
```

| Crate | Responsibility | Key Modules |
| --- | --- | --- |
| `kun-gpui` | Desktop UI and interaction | Window shell, terminal view, tabs and splits, connection manager, SFTP, Cloud IDE, AI Copilot, settings, updates |
| `kun-proto` | Protocol and data models | `frame.rs` (mixed frames), `models.rs` (serde models for connections, settings, forwarding, AI, etc.) |
| `kun-layout` | Layout model | `LayoutNode::{Pane, Split, Tabs}`, ratio constraints, pane collapsing |
| `kun-terminal` | Terminal and PTY | `TerminalEngine` trait, `AlacrittyEngine`, `LocalPty`, `TerminalPalette`, `exit` classification |
| `kun-core` | Core services | `ConfigStore`, `secrets`, `ssh`, `jump`, `sftp`, `forward`, `known_hosts`, `session`, `daemon`, `ai`, `update` |

Dependencies:

```text
apps/kun-gpui ──▶ kun-core ──▶ kun-proto
      │              │
      │              └──▶ kun-terminal
      ├──▶ kun-layout
      ├──▶ kun-terminal
      └──▶ kun-proto
```

Constraints:

- `kun-proto` and `kun-layout` do not depend on GPUI or async runtimes.
- `kun-terminal` does not depend on GPUI; VT parsing, wide characters, and PTY can be tested independently.
- `kun-core` does not depend on GPUI; business logic can be tested independently.

## 4. Terminal Engine Abstraction

`kun-terminal` isolates the VT state machine behind the `TerminalEngine` trait:

```rust
pub trait TerminalEngine: Send {
    fn feed(&mut self, bytes: &[u8]);
    fn resize(&mut self, cols: usize, rows: usize);
    fn cols(&self) -> usize;
    fn rows(&self) -> usize;
    fn scroll_display(&mut self, delta: i32);
    fn reset_scroll(&mut self);
    fn clear_history(&mut self);
    fn snapshot(&self, palette: &TerminalPalette) -> TerminalSnapshot;
    fn take_pty_responses(&mut self) -> Vec<Vec<u8>>;
    fn text_in_selection(&self, start: (usize, usize), end: (usize, usize)) -> String;
}
```

The current implementation is `AlacrittyEngine` (`alacritty_terminal`), with the UI holding and rendering `TerminalSnapshot`. If Sixel / Kitty graphics protocols are needed later, `wezterm-term` or `libghostty-vt` can be evaluated behind this trait.

## 5. Responsibilities and Data Flow

- **Core side**: owns the real PTY / SSH channel, continuously drains output and never pauses for lack of subscribers, keeps a bounded replay buffer, and distributes sequenced binary frames to attached clients.
- **UI side**: only sends `Attach` for the currently mounted session; `0x02` raw byte frames are fed directly into the local `TerminalEngine::feed`, and the terminal canvas is drawn from `TerminalSnapshot`.

Terminal input flow:

```text
GPUI keyboard / IME (EntityInputHandler)
  → encoded as UTF-8 or ANSI / VT byte sequences
  → SessionBackend::write_terminal / IPC Input
  → local PTY or SSH channel
```

Terminal output flow:

```text
PTY / SSH reader thread (continuously draining, never blocking)
  → 2 MiB replay buffer
  → 0x02 binary frame (session_id + seq + raw bytes)
  → UI TerminalEngine::feed
  → PTY responses (e.g. DSR / DA) and GPUI redraw
```

## 6. UI Structure

- **Narrow left navigation bar (56px)**: entry points for connection manager, terminal, SFTP, Cloud IDE, and system settings.
- **Terminal workspace**: 36px tab bar + custom-drawn terminal canvas; tabs support splits, pinning, color tags, and background output badges.
- **Right drawer**: port forwarding, command history, quick commands (360px), and AI Copilot (380px) share the space, each remembering width and scroll position.
- **Cloud IDE**: 260px remote file tree + multi-tab editor + embedded SSH terminal.
- **Status bar**: follows the current split and shows host, directory, current user, forward count, and round-trip latency.
- **Themes and fonts**: 16 light / dark skins with full 16-color terminal palettes; built-in fonts are bundled with the binary and need no network.

## 7. Error and Security Boundaries

- Errors are classified through `CoreError` (validation, connection, authentication, timeout, cancellation, internal errors, etc.); passwords, private-key passphrases, and API keys are never passed through to the UI.
- Connection credentials are encrypted locally with AES-256-GCM (`enc:v1:`); data structures returned to the UI are redacted first.
- Host fingerprints are verified via `known_hosts`; jump host chains confirm fingerprints hop by hop.
- The background session service only listens on loopback and relies on file permissions, a random token, and protocol version handshake to prevent accidental connections from other local processes.

The [MCP server](08-mcp-design.md) uses a stdio bridge (`--mcp-stdio`) and a dedicated loopback endpoint separate from the session daemon. The desktop app owns SSH credentials and checks access, routes, host fingerprints, and tool arguments. Clients under the same OS account with access to this endpoint share the same permissions.

- **Connection scope** combines per-profile grants with the **Allow all SSH connections** switch. Batch actions in Connections affect only selected, visible profiles. The switch also covers future eligible connections, preserving manual grants for when it is turned off.
- **Approval policy** is enforced per server. The desktop app uses the individual mode of a manually shared connection when present and the global default otherwise. Strict prompts for commands, file reads and writes, transfers, journal queries, and interactive terminal use. Standard, the default, prompts only for overwrite requests, interactive terminals and input, and commands outside a narrow set of read-only checks. Open automatically approves operations within the shared scope. All modes retain validation, including host fingerprint and file path checks.
- **Session lifetime** is tied to the saved SSH route and policy. Reusable sessions and interactive terminals expire after 15 minutes idle. Revoking access or changing the policy invalidates existing handles. Clients must reopen affected sessions or terminals.
- **Tool results** include shared aliases, host addresses, ports, and enabled actions. Saved actions return exit status. One-off commands can also return up to 16 KiB of filtered output without a second prompt. Remote text file reads return the original text up to the requested limit.
