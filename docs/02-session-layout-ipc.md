# 02 - 会话、布局与 IPC

简体中文 · [English](en/02-session-layout-ipc.md)

## 1. 当前实现概览

- 桌面端默认使用同进程会话后端；开启「后台会话常驻」后通过独立会话服务与本机 IPC 管理本地 / SSH 会话。
- 会话输出使用混合帧协议：`0x01` 控制面 JSON + `0x02` 二进制终端流。
- 后台服务仅监听 `127.0.0.1` 的临时端口，使用单实例文件锁与随机令牌认证，每个会话保留最近 2 MiB 输出用于回放。
- 窗口、标签、分屏比例与焦点窗格保存在配置目录的 `layout.json`；布局变更后延迟 500 ms 落盘，关窗与退出时立即刷新。

## 2. 会话模型

- 会话由 `kun-core` 生成 UUID，类型区分本地终端与 SSH。
- 会话保存连接 ID、主机、用户名、协议、操作系统类型与时间信息。
- 关闭窗口或断开 IPC 连接只解除附着，不终止会话；显式关闭标签、关闭窗格或断开连接才终止 PTY / SSH。
- **启动尺寸竞态**：PTY 尚未就绪时收到的 `Resize` 会记录为待处理尺寸，PTY 创建后立即应用。
- **本地 Shell 环境**：注入 `TERM=xterm-256color` 与 `COLORTERM=truecolor`；缺少 UTF-8 `LANG` / `LC_ALL` / `LC_CTYPE` 时补全 `en_US.UTF-8`，并在 macOS 补充常见 Homebrew `PATH`。

## 3. 输出缓冲与回放

```text
输入 / PTY 输出
  → 会话读取线程持续消费（永不阻塞）
  → 2 MiB 有界历史（按 64 KiB 分块，带递增 seq 与当时行列数）
  → Attach 客户端：0x02 二进制帧
```

- 无订阅者时读取线程仍持续排空输出，避免后台编译或部署任务因 PTY 缓冲写满而卡死。
- 新客户端 `Attach(session_id, after_seq)` 时，服务先回放历史：
  - 每个尺寸变化点前插入 `Reply::ReplaySize(cols, rows)` JSON 帧；
  - 历史字节按 64 KiB 分块以 `0x02` 帧发送；
  - 回放结束发送 `Reply::ReplayEnd`，随后衔接实时输出。
- 客户端按输出时的行列尺寸回放，再适配当前窗格。

## 4. 布局模型（`kun-layout`）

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
        ratio: f32,                // 限制在 0.15..=0.85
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

自动折叠规则：关闭 `Split` 中任一分支的最后一个 `Pane` 时，将其兄弟子树提升替代原 `Split` 节点，保证布局树无空分支。

## 5. 混合帧协议（`kun-proto`）

### 5.1 帧格式

```text
┌───────────────────────┬───────────────┬─────────────────────────────────────┐
│ payload_len (u32 LE)  │ frame_type u8 │ payload (payload_len bytes)         │
└───────────────────────┴───────────────┴─────────────────────────────────────┘
```

- 单帧上限：`MAX_FRAME_LEN = 8 MiB`。
- `0x01`（JSON）：控制面消息，包括认证信封、请求、响应与回放标记。
- `0x02`（TerminalBytes）：`[sid_len: u16 LE][session_id: UTF-8][seq: u64 LE][raw_bytes...]`，高频终端输出无需 JSON 转义或 UTF-8 校验。

### 5.2 控制面消息

- 客户端请求统一包装为 `Envelope { token, request }`。
- 会话管理：`Hello(version)`、`Local(cols, rows)`、`Ssh(...)`、`SshWithHops(...)`、`Attach(id, after_seq)`、`Input(id)`、`Resize(id, cols, rows)`、`Close(id)`、`List`、`Shutdown`。
- 连接辅助：`Test`、`TestWithHops`、`AcceptHost`、`AcceptHostWithHops`、`RoundTrip`。
- 服务响应：`Ok`、`Session`、`Sessions`、`ReplaySize`、`ReplayEnd`、`Exit`、`HostKey`、`Error` 等。

## 6. 后台服务启动与单实例保护

1. 服务在配置目录的 `run` 子目录创建 `core.lock` 并尝试加锁；已有实例时直接退出。
2. 绑定 `127.0.0.1:0` 随机端口，生成 32 字节随机令牌（Base64URL），将地址、令牌、协议版本与 PID 写入 `run/core.json`。
3. 客户端读取 `core.json`，校验地址为回环、令牌长度与协议版本，发送 `Hello` 握手。
4. 客户端连接失败时启动同一可执行文件的 `--core-daemon <dir>` 子进程，并在 5 秒内轮询等待就绪。
5. 正常关闭时停止全部会话并删除 `run/core.json`；Unix 上 `core.json` 与目录仅当前用户可访问。

后台服务运行中可在设置中停止；停止或重启会中断由它承载的会话，进程内模式下的会话与端口转发也会在应用退出时断开。
