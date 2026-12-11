# 01 - 目标架构

## 1. 进程与运行模式

```text
┌───────────────────────────┐    混合帧 IPC (0x01 JSON / 0x02 Raw Bytes)    ┌──────────────────────────────┐
│    kun-gpui (UI 进程)      │  ◀────────────────────────────────────────────▶  │   kun-core (服务 / Daemon)    │
│  - 原版外壳 / 主题令牌     │   Control RPC + Attach 按需终端流 + CoreEvent    │  - session registry           │
│  - Tabs / 二叉 Split 视图  │                                                │  - PTY / SSH / SFTP           │
│  - 本地 TerminalEngine 渲染 │                                                │  - 轻量回放缓冲 / 轻量 VT     │
│  - 连接 / 文件 / 设置 / AI  │                                                │  - 配置与密钥 (enc:v1:)       │
└───────────────────────────┘                                                │  - AI 编排 (kun-ai)           │
                                                                              └──────────────────────────────┘
```

关键演进策略：
- **M1–M2 同进程直连（`--in-process`）**：`kun-gpui` 通过 `SessionBackend` trait 直接调用 `kun-core` 内存服务，零 IPC 调试阻力，先把本地终端渲染、IME、Split 交互做到主力可用。
- **M3 起默认切换 Daemon 模式**：UI 进程不直接持有长期 PTY/SSH 句柄；窗口关闭仅断开 IPC 客户端并 `Detach`，后台进程与编译/部署任务继续在 `kun-core` 中存活，UI 重启后通过 `ListSessions` + `GetLayout` + 历史回放恢复工作台。
- **保留 `--in-process` 开发模式**：后续仍保留单进程启动开关用于单元测试与快速断点调试。

## 2. 精简 5-Crate Workspace 结构

避免在接口定型前过早拆分十余个 crate 导致跨包改造阻力，起步阶段固定为 **5 个清晰 crate**：

```text
KunTerminal/
├── apps/
│   └── kun-gpui/                  # GPUI 桌面应用（外壳、终端自绘、连接/文件/IDE/设置视图）
│       ├── src/
│       │   ├── main.rs
│       │   ├── app.rs             # KunTerminalApp（38px 标题栏 + 56px 侧栏 + 折叠控制台 + 常驻工作区）
│       │   ├── theme.rs           # Light / Dark 原版 Hex 令牌
│       │   ├── terminal_view.rs   # TerminalView Entity、TerminalElement 自绘、IME EntityInputHandler
│       │   ├── terminal_workspace.rs # 36px Tab 栏、二叉树 Split 渲染、Commands & AI 侧栏
│       │   └── views/             # connections / sftp / ide / settings
│       └── Cargo.toml
│
├── crates/
│   ├── kun-proto/                 # 混合帧编解码（JSON + 二进制字节流）、IPC 消息、serde 兼容模型
│   ├── kun-layout/                # 强类型二叉树 Split / Tabs / Pane 布局树与纯函数 diff/操作
│   ├── kun-terminal/              # TerminalEngine trait、AlacrittyEngine、LocalPty、Palette、Shell env
│   └── kun-core/                  # secrets (enc:v1:)、ConfigStore、SessionBackend（M3+ 扩展 ssh/files/ai/daemon）
│
├── docs/                          # 设计文档
├── rust-toolchain.toml            # 锁定 rustc 1.100.1（满足 gpui-pre-macros 编译要求）
└── Cargo.toml                     # Workspace 清单
```

后续 M4/M5 若 `kun-ai` 或 `kun-ssh` 体积独立增长，再从 `kun-core` 内部模块平滑拆分为独立 crate。

## 3. 依赖关系

```text
apps/kun-gpui ──▶ kun-core ──▶ kun-proto
      │              │
      │              └──▶ kun-terminal
      ├──▶ kun-layout
      ├──▶ kun-terminal
      └──▶ kun-proto
```

约束：
- `kun-proto` 与 `kun-layout` 不依赖 GPUI，也不依赖异步运行时。
- `kun-terminal` 不依赖 GPUI，可独立 `cargo test` 验证 VT 解析、宽字符、选区和 PTY。
- `kun-core` 不依赖 GPUI，未来 AI 模块（M5）同样保持纯业务逻辑独立可测。

## 4. 终端内核抽象与双侧状态分工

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

**为什么终端状态机要在 UI 本地保留一份渲染引擎？**
- 60–120fps 渲染时，UI 每次刷屏不应通过 IPC 序列化整个 Grid（数千个带颜色/样式的 Cell）；
- 正确职责划分：
  1. **Core / Daemon 侧**：持有真实 PTY / SSH 通道，持续消费输出字节流（永不因无 UI 而暂停），维护有界环形回放缓冲（或轻量 VT 状态机，供 UI 重连回放屏幕 & 给 AI 提供 `recentOutput`）。
  2. **UI 侧**：只对用户当前挂载的 Session 发送 `Attach`，收到 `0x02` 原始字节帧直接喂给本地 `TerminalEngine::feed`，本地零拷贝生成 `TerminalSnapshot` 并绘制到 GPUI Canvas。

## 5. UI 原型结构与组件边界

严格保留旧 KunTerminal 外壳结构（参考旧项目 `frontend/src/styles.css` 与 `app/App.tsx`）：

| 区域 | 尺寸与视觉规范 | 实现方案 |
|---|---|---|
| macOS 顶部标题栏 | 高 `38px`，`--canvas` 背景 + `1px --line` 底边，融于交通灯 | 自绘标题栏容器 |
| 左侧极窄导航栏 | 宽 `56px`，`--sidebar` 背景 + `1px --line` 右边，5 个 `40x40` `rounded-lg` 导航入口 + 底部主题切换 | 自绘 + `gpui-kit` Lucide Icon |
| 终端 Tab 标签栏 | 高 `36px`，`--surface` 背景 + `1px --line` 底边；激活 Tab 顶部 `2px --primary` 边 + `--canvas` 背景 | 自绘 Tab 条 |
| 终端画布 | `--canvas` 底色 + 原版 Dark/Light 16 色 ANSI；CJK 宽字符逐格精确对齐 | 自绘 `Element` + `EntityInputHandler` |
| Commands / AI 侧栏 | 右侧折叠抽屉（Commands `360px` / AI `380px`，`1px --line` 左边） | 自绘面板 + `gpui-component` 基础控件 |
| 连接 / 文件 / 设置表单 | 保留原版顶栏过滤、表格与双栏布局 | 复用 `gpui-component` + 令牌封装 |
| 底部通信监视台 | 仅在非 Terminal/IDE 页显示；折叠 `36px` / 展开 `220px` | 自绘折叠抽屉 |

主题核心色令牌（精确对应旧 `styles.css`）：
- **Dark**：`primary=#3168f4`, `primary_hover=#4f7cff`, `primary_soft=#172554`, `surface=#111827`, `surface_hover=#182235`, `canvas=#0f172a`, `sidebar=#080d14`, `line=#273244`, `line_soft=#1f2937`, `text=#f8fafc`, `muted=#8b96a8`, `muted_strong=#b7c0cf`, `success=#22c55e`, `danger=#fb7185`, `warning=#fbbf24`
- **Light**：`primary=#1e3a8a`, `primary_hover=#2548a4`, `primary_soft=#dbeafe`, `surface=#ffffff`, `surface_hover=#f9fafb`, `canvas=#f3f4f6`, `sidebar=#e5e7eb`, `line=#d1d5db`, `line_soft=#e5e7eb`, `text=#374151`, `muted=#9ca3af`, `muted_strong=#6b7280`, `success=#10b981`, `danger=#ef4444`, `warning=#f59e0b`

## 6. 数据流示例

### 终端交互流（正向顺序）
```text
GPUI KeyDown / EntityInputHandler (IME)
  → 编码为字节流（特殊键转 ANSI/VT 序列；文本转 UTF-8）
  → SessionBackend::write / IPC TerminalInput(sessionId, bytes)
  → PTY / SSH channel 写入远端或本地 shell
  → PTY/SSH reader 线程读取原始字节（永不阻塞）
  → 0x02 二进制帧（或 async_channel 批量合并）推送至 UI
  → UI TerminalEngine::feed(&bytes) + 回写 PtyWrite 响应（如 DSR/DA）
  → GPUI TerminalElement 重绘
```

### AI Task 事件流
`AITaskStarted`、`AITaskUpdated`、`AITaskCompleted`、`AITaskFailed` 统一通过控制面事件推送（与旧版单一 `ai:task:update` 事件语义等价，按 `task.id` 更新任务列表）。

## 7. 错误模型

```rust
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IpcError {
    pub code: String,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub details: Option<serde_json::Value>,
}
```

约定：错误码分类沿用 `validation`、`connection`、`auth`、`notFound`、`cancelled`、`timeout`、`internal`，绝不透传敏感密码/口令/API Key。
