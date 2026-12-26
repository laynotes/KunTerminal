# 01 - 架构设计

简体中文 · [English](en/01-architecture.md)

## 1. 设计目标

- **纯 Rust 实现**：桌面界面、终端内核、SSH / SFTP / FTP、端口转发、配置与 AI 编排全部使用 Rust，不依赖 Electron、WebView 或外部 sidecar 进程。
- **原生 GPU 渲染**：界面基于 GPUI 构建，终端画布使用自绘 `Element`，支持中文 IME、CJK 宽字符对齐与高刷新率渲染。
- **跨平台一致体验**：支持 macOS（Apple Silicon / Intel）、Windows x64 与 Linux x64 / ARM64。
- **精简依赖边界**：Workspace 固定为 5 个 crate，避免接口未稳定前过度拆分。
- **终端优先**：会话、分屏、文件管理与 AI 任务都以真实终端工作流为中心。

## 2. 进程与运行模式

### 2.1 默认：同进程模式

桌面端默认在同一进程内运行 UI 与核心服务。`kun-gpui` 通过 `SessionBackend` trait 调用 `InProcessBackend`，无 IPC 序列化与后台进程开销，适合日常使用与调试。

### 2.2 可选：后台会话常驻

在「系统设置 → 基础设置」开启「后台会话常驻」后，桌面端以独立进程启动会话服务：

```text
KunTerminal --core-daemon <config-dir>/run
```

- 服务通过 `core.lock` 文件锁保证单实例，仅监听 `127.0.0.1` 的临时端口。
- 随机令牌、监听地址、协议版本与进程 ID 写入 `run/core.json`（Unix 上要求仅当前用户可读）。
- 客户端先完成 `Hello(protocolVersion)` 握手，后续请求需携带令牌；每个会话保留最近 2 MiB 输出用于回放。
- 关闭窗口只断开 UI 连接，后台的本地 / SSH 会话继续运行；重新打开窗口后按保存的会话 ID 附着并回放输出。
- 常驻模式下 UI 进程在最后一个窗口关闭后继续运行：Windows 显示系统托盘图标（左键打开窗口，右键菜单提供「打开窗口」与「退出」），macOS 保留 Dock 图标（点击 Dock 图标重开窗口）；执行退出时停止端口转发、停止会话服务并关闭全部本地 / SSH 会话。
- UI 进程通过 `run/ui.lock` 保持单实例，再次启动只唤醒已运行实例的窗口；会话服务记录启动它的 UI 进程 PID，该进程异常退出或被强制结束后自动停止服务、关闭全部会话并清理 `run/core.json`。
- 服务启动失败或不可用时，桌面端自动回退到同进程后端，通过 Toast 通知提示并记录到「诊断中心」。

## 3. Workspace 结构

```text
KunTerminal/
├── apps/
│   └── kun-gpui/            # GPUI 桌面应用
├── crates/
│   ├── kun-proto/           # 混合帧编解码、IPC 消息与共享数据模型
│   ├── kun-layout/          # 二叉树 Split / Tabs / Pane 布局模型
│   ├── kun-terminal/        # 终端内核抽象、本地 PTY、Shell 环境与退出分类
│   └── kun-core/            # 配置、加密、SSH / SFTP / FTP、转发、会话服务、AI、更新
├── docs/                    # 设计与开发文档（含英文镜像 docs/en）
├── packaging/               # 图标、更新公钥与发布说明
├── scripts/                 # 版本与发布工具（Node）
│   └── package/             # 各平台打包与签名脚本（macOS / Linux / Windows）
└── Cargo.toml               # Workspace 清单
```

| Crate | 职责 | 关键模块 |
| --- | --- | --- |
| `kun-gpui` | 桌面 UI 与交互 | 窗口外壳、终端视图、标签与分屏、连接管理、SFTP、Cloud IDE、AI Copilot、设置、更新 |
| `kun-proto` | 协议与数据模型 | `frame.rs`（混合帧）、`models.rs`（连接、设置、转发、AI 等 serde 模型） |
| `kun-layout` | 布局模型 | `LayoutNode::{Pane, Split, Tabs}`、比例约束、窗格折叠 |
| `kun-terminal` | 终端与 PTY | `TerminalEngine` trait、`AlacrittyEngine`、`LocalPty`、`TerminalPalette`、`exit` 原因分类 |
| `kun-core` | 核心服务 | `ConfigStore`、`secrets`、`ssh`、`jump`、`sftp`、`forward`、`known_hosts`、`session`、`daemon`、`ai`、`update` |

依赖关系：

```text
apps/kun-gpui ──▶ kun-core ──▶ kun-proto
      │              │
      │              └──▶ kun-terminal
      ├──▶ kun-layout
      ├──▶ kun-terminal
      └──▶ kun-proto
```

约束：

- `kun-proto` 与 `kun-layout` 不依赖 GPUI 与异步运行时。
- `kun-terminal` 不依赖 GPUI，可独立测试 VT 解析、宽字符与 PTY。
- `kun-core` 不依赖 GPUI，业务逻辑可独立测试。

## 4. 终端内核抽象

`kun-terminal` 通过 `TerminalEngine` trait 隔离 VT 状态机实现：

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

当前实现为 `AlacrittyEngine`（`alacritty_terminal`），由 UI 侧持有并渲染 `TerminalSnapshot`。若未来需要 Sixel / Kitty 图形协议，可在该 trait 后评估替换为 `wezterm-term` 或 `libghostty-vt`。

## 5. 职责分工与数据流

- **核心侧**：持有真实 PTY / SSH 通道，持续消费输出并从不为无订阅者暂停；维护有界回放缓冲，向已附着客户端分发带序号的二进制帧。
- **UI 侧**：只为当前挂载的会话发送 `Attach`，收到 `0x02` 原始字节帧后直接喂给本地 `TerminalEngine::feed`，再根据 `TerminalSnapshot` 自绘终端画布。

终端输入流：

```text
GPUI 键盘 / IME（EntityInputHandler）
  → 编码为 UTF-8 或 ANSI / VT 字节序列
  → SessionBackend::write_terminal / IPC Input
  → 本地 PTY 或 SSH Channel
```

终端输出流：

```text
PTY / SSH 读取线程（持续消费，永不阻塞）
  → 2 MiB 回放缓冲
  → 0x02 二进制帧（session_id + seq + raw bytes）
  → UI TerminalEngine::feed
  → PTY 响应回写（如 DSR / DA）与 GPUI 重绘
```

## 6. UI 结构

- **左侧极窄导航栏（56px）**：连接管理、终端、SFTP、Cloud IDE、系统设置入口。
- **终端工作区**：36px 标签栏 + 自绘终端画布；标签支持分屏、固定、颜色标记与后台输出提醒。
- **右侧抽屉**：端口转发、命令历史、快捷命令（360px）与 AI Copilot（380px）共享空间，各自记住宽度与滚动位置。
- **Cloud IDE**：260px 远端文件树 + 多标签编辑器 + 内嵌 SSH 终端。
- **状态栏**：跟随当前分屏，展示主机、目录、当前用户、转发数量与往返延迟。
- **主题与字体**：16 套浅色 / 深色皮肤与完整 16 色终端调色板；内置字体随可执行文件打包，无需联网。

## 7. 错误与安全边界

- 错误统一通过 `CoreError` 分类（校验失败、连接失败、认证失败、超时、取消、内部错误等），不向界面透传密码、私钥口令或 API Key。
- 连接凭据使用 AES-256-GCM 本地加密（`enc:v1:`）；返回给界面的数据结构先脱敏。
- 主机指纹通过 `known_hosts` 校验；跳板链逐跳确认。
- 后台会话服务仅监听回环地址，依赖文件权限、随机令牌与协议版本握手阻止其他本机进程误连。

[MCP 服务](08-mcp-design.md)使用独立的本机接口。桌面进程按保存的 SSH 连接和全局开关计算共享范围，优先应用每台已授权服务器的独立模式，未单独设置时使用全局默认模式。客户端不能修改审批策略。全局开关保留手动授权，切换预设后会重新检查已有会话。SSH 主机指纹、路由与文件路径校验在所有档位生效。
