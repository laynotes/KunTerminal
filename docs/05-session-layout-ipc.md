# 05 - 会话、布局与混合帧 IPC 设计

## 当前桌面端实现

桌面端以 `--core-daemon` 启动独立会话服务。服务使用仅绑定本机回环地址的 TCP IPC、单实例文件锁和随机令牌，终端输入与输出使用混合帧。每个会话保留最近 2 MiB 的终端输出供重新附着时回放。

窗口、标签、分屏比例和焦点窗格保存在用户配置目录的 `layout.json` 中。布局变更后延迟 500 ms 写盘，关窗和退出时刷新。会话服务可用时，重新打开窗口会按保存的会话 ID 附着本地或 SSH 终端。服务启动失败时，桌面端使用进程内会话后端并在通信监视控制台显示原因。 [实现清单](07-feature-parity-checklist.md#会话与布局恢复)

本文件定义完全自研的会话、布局与 IPC 规范，不继承任何第三方项目 schema。

## 1. Session 模型

```rust
pub struct Session {
    pub id: String,                 // uuid
    pub kind: SessionKind,          // Local | Ssh
    pub status: SessionStatus,      // Connecting | Active | Paused | Disconnected | Closed | Error
    pub connection_id: Option<String>,
    pub host: Option<String>,
    pub username: Option<String>,
    pub protocol: Option<String>,   // ssh / local
    pub os_type: Option<String>,
    pub created_at: String,         // RFC3339
    pub updated_at: String,
}
```

规则：
- `session_id` 由 `kun-core` 生成；不再使用旧版 `local-terminal` 隐式魔法字符串，统一通过显式创建接口创建。
- 关闭窗口只触发 `DetachSession` 并断开 IPC 连接，绝不触发 `Disconnect`；只有显式关闭标签/断开连接才终止 PTY/SSH。
- **Startup Resize 竞态**：若 UI 在 PTY 尚未启动前发送 `ResizeTerminal`，core 必须记录 `pending_cols` / `pending_rows`，PTY 创建完毕后立即应用。
- **Shell 与区域环境**：本地终端启动时自动注入 `TERM=xterm-256color`、`COLORTERM=truecolor`；若缺失 UTF-8 `LANG`/`LC_ALL`/`LC_CTYPE`，默认补全 `en_US.UTF-8`，并在 macOS 补充常见 Homebrew `PATH`，防止 `.app` 启动中文乱码或找不到 CLI。

## 2. 终端输出与背压（关键修正）

```text
TerminalInput(session_id, raw_bytes)
  → SessionManager::write
  → PTY / SSH channel stdin
  → PTY/SSH reader 线程（始终消费，永不阻塞）
  → Core 轻量回放缓冲 / 状态机（有界 2–4 MiB）
  → 按需分发给已 Attach 该 session 的 UI 客户端（0x02 二进制帧，带 seq）
  → UI TerminalEngine::feed(&bytes) → TerminalElement 重绘
```

**核心背压原则**：
- **无订阅者时绝不暂停读取 PTY**：窗口关闭或终端处于后台标签时，内核 PTY 缓冲区仅几十 KB；若停止读取会直接卡死用户正在后台运行的编译或部署进程。Daemon 必须持续排空输出到有界回放缓冲中。
- **按 Session 订阅（Attach / Detach）**：仅向当前正挂载该 session 的 UI 连接推流，避免后台窗格狂刷日志拖垮其他窗口。
- **慢客户端合并**：若某 UI 连接消费不过来，daemon 合并帧或丢弃中间过旧帧并推送最新快照重同步，确保不阻塞 PTY 读取线程。
- **多窗口 Resize 仲裁**：同一 session 被多个窗口同时挂载时，以最近聚焦（last-focused）的窗格尺寸作为 PTY 尺寸，防止两个窗口尺寸抖动拉锯。

## 3. 强类型二叉树 Layout 模型（`kun-layout`）

修复旧文档中 `Split` 用单个 `ratio` 却配 `Vec<LayoutNode>` 的模型缺陷，改为严格二叉树：

```rust
pub type PaneId = String;

pub enum PaneKind {
    Terminal,
    Files,
    Editor,
    Ai,
    Settings,
}

pub enum SplitDirection {
    Horizontal, // 左右切分
    Vertical,   // 上下切分
}

pub enum LayoutNode {
    Pane {
        id: PaneId,
        kind: PaneKind,
        session_id: Option<String>,
        connection_id: Option<String>,
        title: Option<String>,
    },
    Split {
        id: String,
        direction: SplitDirection,
        ratio: f32,                 // 限制在 0.15..=0.85
        first: Box<LayoutNode>,
        second: Box<LayoutNode>,
    },
    Tabs {
        id: String,
        active: usize,
        children: Vec<LayoutNode>,
    },
}

pub struct WorkspaceLayout {
    pub version: u32,
    pub windows: Vec<WindowLayout>,
}
```

自动折叠规则：关闭 `Split` 中任一分支的最后一个 `Pane` 时，自动将其兄弟子树提升替代原 `Split` 节点，保证布局树永远无空分支。

## 4. 混合帧 IPC 协议（`kun-proto`）

### 4.1 原生传输层设计
- macOS / Linux：Unix domain socket（`$XDG_RUNTIME_DIR/kunterminal/kun-core.sock` 或 `~/Library/Application Support/KunTerminal/run/kun-core.sock`）。
- Windows：Named pipe（`\\.\pipe\kunterminal-<user>-<protocol_version>`）。

### 4.2 线缆帧格式（Hybrid Framing）

```text
┌───────────────────────┬───────────────┬─────────────────────────────────────────┐
│ payload_len (u32 LE)  │ frame_type u8 │ payload (payload_len bytes)             │
└───────────────────────┴───────────────┴─────────────────────────────────────────┘
```

- 上限：`MAX_FRAME_LEN = 8 MiB`（含头部约束验证，拒绝非法超大包）。
- `frame_type = 0x01`（**控制面 JSON**）：承载 `IpcRequest` / `IpcResponse` / `IpcEvent`（camelCase JSON）。适合调试与结构化 RPC。
- `frame_type = 0x02`（**二进制终端字节流**）：载荷为 `[sid_len: u16 LE][session_id: UTF-8][seq: u64 LE][raw_bytes...]`。高频终端输出与输入无需 JSON 转义或 UTF-8 校验失败丢包，直接零开销透传给 `TerminalEngine`。

### 4.3 认证与协议握手
- Daemon 启动时生成随机 token 写入 `0600` 元数据文件（包含 `pid`、`protocolVersion`、`appVersion`）。
- 客户端连接首帧发送 `Auth { token, protocolVersion, clientVersion }`；若协议版本不兼容则返回明确错误码，防止新版 UI 误连旧版残余 daemon。

## 5. Daemon 生命周期与并发启动保护（M3）

```text
UI 启动
  → 获取启动互斥锁（Unix flock / Windows Named Mutex）
  → 探测 socket 是否存活
      ├─ 连接成功且协议版本匹配：Auth → ListSessions → GetLayout → Attach 活跃窗格
      ├─ 连接拒绝（stale .sock 文件）：清理残余 socket 后 spawn kun-core
      └─ 不存在：spawn kun-core → 退避等待就绪 → Auth → 恢复 UI
  → 释放启动互斥锁
```

多窗口并发同时启动时，互斥锁保证全机最多拉起一个 `kun-core` 实例。

## 6. 明确排除

- 不复制 herdr 的 `layout.rs` / `layout_sync.rs` 或 machine/agent IPC 格式。
- 不依赖 ZeeTerm 或任何 GPL 桌面客户端作为代码基础。
