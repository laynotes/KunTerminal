# 00 - 迁移章程

## 1. 背景

现有 KunTerminal 采用 Go + Wails + React + xterm.js：

- 后端：Go 1.25+，负责 SSH/SFTP/FTP、连接配置、会话管理、配置持久化、AI 编排。
- 前端：React 18 + TypeScript + antd/Tailwind + xterm.js + Monaco Editor。
- 打包：Wails v3，覆盖 macOS / Linux / Windows。

新目标是使用 **Rust + GPUI** 重构为原生 GPU 加速桌面客户端，摆脱 WebView 与 Go 运行时开销，并支持窗口关闭不中断会话。

## 2. 硬性目标与原型约束

### 核心架构目标
- **全 Rust 实现**：UI、核心服务/daemon、终端引擎、SSH/SFTP、配置与 AI 编排全部为 Rust crate。
- **独立设计**：不使用 herdr-app / herdr-core 的代码、IPC schema、layout schema；只借鉴"UI + daemon 分离、会话独立于窗口"的产品思想。
- **保留产品完整能力**：连接管理、本地/SSH 终端、SFTP 文件管理、Cloud IDE、设置、AI Copilot、AI 任务、审计与知识库。
- **多平台**：macOS、Linux、Windows。

### UI 原型框架约束（必须保留旧版外壳与样式）
重构不是推翻重画，**必须保留旧 KunTerminal 的主体交互骨架与双主题视觉风格**：
- **顶部标题栏（macOS `38px`）**：透明融于红绿灯，`--canvas` 背景 + `1px` `--line` 底边（全屏时收起）。
- **左侧极窄图标导航栏（`56px`）**：`--sidebar` 背景 + `1px` `--line` 右边；上方 5 个 `40x40` 圆角导航按钮（连接管理、终端[带活跃圆点角标]、SFTP、Cloud IDE、系统设置），底部放置主题切换按钮（Light / Dark）。
- **终端工作区**：
  - 顶部 `36px` 标签栏（`--surface` 背景 + `--line` 底边）：左侧水平标签列表（含关闭 `×`、状态点、等宽标题；激活态顶部 `2px --primary` 高亮边 + `--canvas` 底色）+ `+` 新建按钮；右侧放置分屏快捷按钮、Commands 抽屉开关与 AI Copilot 抽屉开关。
  - 主体自绘终端画布（保留原版 Dark/Light 16 色 ANSI 调色板）+ 可折叠右侧 Commands 快捷命令面板（`360px`）与 AI Copilot 侧栏（`380px`）。
- **底部监视控制台**：在非终端/IDE 页面保留底部可折叠通信控制台（折叠 `36px` / 展开 `220px`）。
- **原版色彩令牌**：沿用 `frontend/src/styles.css` 与 `App.tsx` 中定义的 Light/Dark 语义色令牌。

## 3. 非目标

- 不直接 fork ZeeTerm，也不以 GPL 项目作为代码基础。
- 不保留 Go sidecar，不嵌入 Electron / WebView 兜底。
- 不在前期为追求所有旧 antd/Monaco 高级插件而阻塞核心终端交付。
- **不强求 IPC RPC 签名与旧 Wails 胶水方法 1:1 绑定**：既然旧 React 前端已不再使用，IPC 协议应面向多窗口 / 二进制终端流重新设计得更简洁清晰（如拆分本地/SSH 会话创建与 Attach 订阅）。

## 4. 决策摘要

| 决策点 | 选择 |
|---|---|
| UI 框架 | `gpui-kit = "0.13.0"`（锁定 `gpui-pre = "0.3.16"` + `gpui-base` + `gpui-component` + `gpui-kit-assets`） |
| 组件策略 | 表单/表格/弹窗/图标复用 `gpui-component` + 自定义薄封装；终端画布、标签栏、分屏与拖拽自绘 |
| 进程模型 | 架构通过 `SessionBackend` 隔离；M1 支持同进程启动调试，M3 切出独立 `kun-core` daemon |
| IPC 传输 | 混合帧协议（`[u32 len][u8 type][payload]`）：`0x01` 控制面 JSON + `0x02` 原始终端字节流；Unix socket / Windows named pipe |
| 终端内核 | M1 锁定纯 Rust `alacritty_terminal = "0.26.0"` + `portable-pty = "0.9.0"`，通过 `TerminalEngine` trait 保留后续评估 `wezterm-term` / `libghostty-vt` 的边界 |
| SSH / SFTP | `russh = "0.66.1"` + `russh-sftp = "4.0.0"`；FTP 延后 |
| AI | 全 Rust `kun-ai`，由 `kun-core` 调用，支持 OpenAI 与本地 CLI |
| 配置与密钥 | 100% 兼容旧版 `config.json` 与 `.secret.key`（`enc:v1:` AES-256-GCM 密文）；必要时后期补充 SQLite 索引 |

## 5. 兼容策略（磁盘数据严格兼容，IPC 按需重构）

### 必须严格兼容的持久化数据
- 读取旧 `KunTerminal/config.json`（含 `connections`、`settings`、`commands`、`aiTasks`、`aiAuditRecords`、`aiKnowledgeDocuments`、`aiServerMemories`、`customAISkills`）。
- **显式字段名映射**：保留非标准 camelCase 字段如 `openAIBaseURL`、`openAIAPIKey`、`openAIModel`、`openAIModels`、`openAIMultiModal`、`mtime`、`dataURL`，不得仅靠 `rename_all = "camelCase"` 自动转换。
- **加密与脱敏**：完整实现旧 `backend/config/secrets.go` 的 `enc:v1:` AES-256-GCM（`0600` `.secret.key`）加解密，以及返回给 UI 视图的 `RedactConnection` / `RedactSettings` 脱敏策略；M1 只读解析旧配置，不破坏老用户原有文件。

## 6. 里程碑标准（Terminal-First M1–M6，与 04 对齐）

- **M1（本地终端可用原型）**：5-crate 骨架跑通；保留旧版 UI 框架（56px 侧栏 + 38px 标题栏 + 36px 终端 Tab + 自绘终端 + 双主题 + 连接/SFTP/IDE/设置外壳）；支持真实本地 PTY、中英文 IME、CJK 列对齐、选区复制与只读加载旧 `config.json`。
- **M2（主力本地终端）**：Tabs 完整管理、二叉树 Split 拖拽调整、`kun-layout` 状态保存、终端搜索/回滚与快捷命令面板完全可用。
- **M3（Daemon 保活 + SSH）**：`kun-core` daemon 独立进程、混合帧 IPC、按 session 订阅、防双启文件锁；窗口关闭后会话不中断；`russh` SSH 连接与 `known_hosts` 冲突处理可用。
- **M4（SFTP 与文件管理）**：`russh-sftp` 浏览/上传/下载/取消、冲突决策、远端提权（`SetRemoteFileUser`）可用。
- **M5（AI 模块 Rust 化）**：`kun-ai` 上线，支持 OpenAI / 本地 CLI、`waiting_confirm` 安全确认流、知识检索、脱敏与审计等价。
- **M6（打包与发布）**：macOS / Linux / Windows 安装包、签名公证、配置迁移命令与自更新。

详细实施节奏见 [`04-implementation-plan.md`](04-implementation-plan.md)。
