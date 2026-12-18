# 02 - Sessions, Layout, and IPC

English · [简体中文](../02-session-layout-ipc.md)

## 1. Implementation Overview

- The desktop app uses the in-process session backend by default; when "Persistent background sessions" is enabled, local / SSH sessions are managed through a dedicated session service over local IPC.
- Session output uses a mixed-frame protocol: `0x01` JSON control frames + `0x02` binary terminal stream frames.
- The background service only listens on a temporary port on `127.0.0.1`, using a single-instance file lock and random token authentication, keeping the last 2 MiB of output per session for replay.
- Window, tabs, split ratios, and focused pane are saved in `layout.json` in the config directory; layout changes are flushed after a 500 ms debounce, and immediately on window close or exit.

## 2. Session Model

- Sessions are identified by UUIDs generated in `kun-core`, with types distinguishing local terminals from SSH.
- A session stores connection ID, host, username, protocol, OS type, and timestamps.
- Closing the window or dropping the IPC connection only detaches; only explicitly closing a tab, closing a pane, or disconnecting terminates the PTY / SSH.
- **Startup size race**: a `Resize` received before the PTY is ready is recorded as a pending size and applied immediately once the PTY is created.
- **Local shell environment**: injects `TERM=xterm-256color` and `COLORTERM=truecolor`; fills in `en_US.UTF-8` when UTF-8 `LANG` / `LC_ALL` / `LC_CTYPE` is missing, and adds common Homebrew `PATH` entries on macOS.

## 3. Output Buffer and Replay

```text
Input / PTY output
  → session reader thread continuously draining (never blocking)
  → 2 MiB bounded history (chunked at 64 KiB, with increasing seq and cols/rows at the time)
  → Attach clients: 0x02 binary frames
```

- With no subscribers, the reader thread still drains output so background builds or deploys do not stall on a full PTY buffer.
- When a new client sends `Attach(session_id, after_seq)`, the service replays history first:
  - `Reply::ReplaySize(cols, rows)` JSON frames are inserted before each size change point;
  - history bytes are sent as `0x02` frames chunked at 64 KiB;
  - replay ends with `Reply::ReplayEnd`, followed by live output.
- The client replays using the rows/cols at output time, then adapts to the current pane size.

## 4. Layout Model (`kun-layout`)

```rust
pub enum LayoutNode {
    Pane {
        id: String,
        kind: PaneKind, // Terminal | Files | Editor | Ai | Settings
        session_id: Option<String>,
        connection_id: Option<String>,
        title: Option<String>,
    },
    Split {
        id: String,
        direction: SplitDirection, // Horizontal | Vertical
        ratio: f32,                // clamped to 0.15..=0.85
        first: Box<LayoutNode>,
        second: Box<LayoutNode>,
    },
    Tabs {
        id: String,
        active: usize,
        children: Vec<LayoutNode>,
    },
}
```

Auto-collapse rule: when closing the last `Pane` of either branch of a `Split`, its sibling subtree is promoted to replace the `Split` node, ensuring no empty branches remain in the layout tree.

## 5. Mixed-Frame Protocol (`kun-proto`)

### 5.1 Frame Format

```text
┌───────────────────────┬───────────────┬─────────────────────────────────────┐
│ payload_len (u32 LE)  │ frame_type u8 │ payload (payload_len bytes)         │
└───────────────────────┴───────────────┴─────────────────────────────────────┘
```

- Single frame limit: `MAX_FRAME_LEN = 8 MiB`.
- `0x01` (JSON): control-plane messages, including auth envelopes, requests, responses, and replay markers.
- `0x02` (TerminalBytes): `[sid_len: u16 LE][session_id: UTF-8][seq: u64 LE][raw_bytes...]`; high-frequency terminal output avoids JSON escaping and UTF-8 validation.

### 5.2 Control-Plane Messages

- Client requests are uniformly wrapped as `Envelope { token, request }`.
- Session management: `Hello(version)`, `Local(cols, rows)`, `Ssh(...)`, `SshWithHops(...)`, `Attach(id, after_seq)`, `Input(id)`, `Resize(id, cols, rows)`, `Close(id)`, `List`, `Shutdown`.
- Connection helpers: `Test`, `TestWithHops`, `AcceptHost`, `AcceptHostWithHops`, `RoundTrip`.
- Service responses: `Ok`, `Session`, `Sessions`, `ReplaySize`, `ReplayEnd`, `Exit`, `HostKey`, `Error`, etc.

## 6. Background Service Startup and Single-Instance Protection

1. The service creates and locks `core.lock` in the `run` subdirectory of the config directory; an existing instance causes it to exit immediately.
2. It binds `127.0.0.1:0` for a random port, generates a 32-byte random token (Base64URL), and writes the address, token, protocol version, and PID to `run/core.json`.
3. The client reads `core.json`, verifies the address is loopback, checks the token length and protocol version, and sends a `Hello` handshake.
4. If the client cannot connect, it spawns the same executable's `--core-daemon <dir>` child process and polls for readiness within 5 seconds.
5. On graceful shutdown, all sessions are stopped and `run/core.json` is removed; on Unix, `core.json` and its directory are accessible only by the current user.

The background service can be stopped from settings while running; stopping or restarting it interrupts the sessions it hosts. In-process sessions and port forwards are also disconnected when the app exits.
