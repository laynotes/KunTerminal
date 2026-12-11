# 04 - 分阶段实施计划（Terminal-First M1–M6）

采用**垂直切片（Terminal-First）**路线：每个里程碑都产出一个可运行、可实测的原生桌面版本，优先攻克 GPUI 终端渲染、字体与中文 IME 等高风险核心区，而不是把终端渲染拖到第三个月。

## 总览（统一为 M1–M6，与 00 章程对齐）

| 里程碑 | 内容 | 预计周期 | 核心交付 |
|---|---|---:|---|
| **M1** | 骨架 + 单窗本地终端可用原型 | 1–2 周 | 5-crate 骨架、保留原版 UI 外壳与双主题、本地 PTY、`AlacrittyEngine`、CJK/IME/选区、只读旧 `config.json` |
| **M2** | 主力本地终端 | 2 周 | 完整多 Tab 管理、二叉树 Split 拖拽调大小、`kun-layout` 持久化、滚动条/搜索、快捷命令面板完全可用 |
| **M3** | Core Daemon + 混合帧 IPC + SSH | 2–3 周 | 独立 `kun-core` daemon、混合帧 IPC、按 session 订阅、单实例锁、`russh` 连接与 `known_hosts` 弹窗 |
| **M4** | SFTP 与文件管理 | 3–4 周 | `russh-sftp` 浏览/编辑、流式上传下载与取消、冲突决策、远端提权（`SetRemoteFileUser`） |
| **M5** | AI 模块 Rust 化 | 3–4 周 | `kun-ai`（OpenAI + 本地 CLI）、`waiting_confirm` 任务状态机、知识/Skill/审计 UI 对接 |
| **M6** | 打包与发布 | 2–3 周 | 三平台安装包、macOS 签名公证、配置迁移命令、自更新 |

---

## M1 - 骨架与本地终端可用原型（当前阶段）

### 任务
1. 初始化 5-crate workspace：`kun-proto`、`kun-layout`、`kun-terminal`、`kun-core`、`apps/kun-gpui`。
2. `kun-terminal`：实现 `TerminalEngine` trait、`AlacrittyEngine`、`LocalPty`、Light/Dark 原版调色板、Shell 与 UTF-8 `LANG`/`PATH` 探测。
3. `kun-core`：实现 `enc:v1:` AES-256-GCM 密钥解密与脱敏、只读加载旧版 `config.json`、`InProcessBackend`。
4. `kun-gpui`：复刻旧 KunTerminal 外壳框架（38px 标题栏、56px 左侧导航栏、36px 终端 Tab 栏、右侧 Commands/AI 抽屉槽位、非终端页底部折叠控制台、Connections/SFTP/IDE/Settings 框架页），并保证切换左侧导航不销毁终端实例。
5. 终端交互：GPUI 自定义 `Element` 渲染、CJK 宽字符逐格对齐、中文 IME（`EntityInputHandler` 光标定位）、基础键位编码与选区复制粘贴。

### 验收
- `cargo test --workspace` 与 `cargo build -p kun-gpui` 全部通过。
- 启动 `kun-gpui` 后即可直接在本地终端内输入命令、运行 `vim`/`htop`、输入中文并切换 Light/Dark 主题。

## M2 - 主力本地终端

### 任务
1. 将 `kun-layout` 接入 Tab 内部，实现水平/垂直分屏、拖拽分割线调整比例、关闭窗格自动折叠。
2. 终端交互增强：滚动条、缓冲区关键字搜索、`Cmd+K` 清屏、链接悬停与点击（OSC 8 / URL 识别）、字号持久化。
3. `TerminalCommandsPanel` 完整交互：搜索、分组折叠、新增/删除自定义命令并持久化。
4. `layout.json` 防抖持久化（500ms）。

### 验收
- 可作为日常主力本地终端连续使用，分屏拖拽与命令发送流畅无闪烁。

## M3 - Core Daemon + 混合帧 IPC + SSH

### 任务
1. 独立 `kun-core` daemon 入口、单实例启动文件锁、stale socket 清理、`Hello/Auth` 版本握手。
2. `kun-proto` 混合帧传输（Unix domain socket / Windows named pipe）：`0x01` 控制面 JSON + `0x02` 二进制终端流，按 session `Attach/Detach` 订阅，后台永不阻塞 PTY。
3. 接入 `russh`：密码/私钥/`enc:v1:` 密钥回填、Keepalive、OS 检测、`known_hosts` 未知主机/指纹变更弹窗确认、连接管理 CRUD 完整可用。

### 验收
- 关闭 `kun-gpui` 窗口后重新打开，原有本地/SSH 终端会话与屏幕输出完整恢复。

## M4 - SFTP 与文件管理

### 任务
1. `russh-sftp` 远端目录浏览、读写、重命名、批量删除预览（`PreviewDelete`）。
2. 流式传输调度队列（并发限制、进度节流、取消、重命名/覆盖冲突弹窗）。
3. 远端文件提权切换（`SetRemoteFileUser`）与 IDE 简化编辑器集成。

### 验收
- 大文件传输内存占用平稳且可随时取消；SFTP 双栏拖拽与传输队列功能对齐旧版。

## M5 - AI 模块 Rust 化

### 任务
1. 移植 `kun-ai`：Provider 归一化、OpenAI（90s 超时）、本地 CLI（stdin 传参 + `kill_on_drop`）、Prompt 拼装与容错 JSON 解析。
2. 移植 Skill/Agent 注册表、关键词检索、脱敏（修正后正则）、Patch 解析、6 个 Playbook。
3. 实现含 `waiting_confirm` 状态的 AI Task Runner 与 Markdown 报告导出，对接 AI Copilot 侧栏与设置面板。

### 验收
- 旧 Go AI 单测全部以 Rust 等价通过；高危命令必须经过用户确认；敏感凭据不泄露给大模型。

## M6 - 打包与发布

### 任务
1. macOS（`.app`/`.dmg` + 公证）、Linux（AppImage/deb）、Windows（MSI/NSIS + ConPTY）构建脚本。
2. `kun-core migrate --from <old-config-dir>` 显式迁移工具与无损升级保护。
3. 自更新端点与回滚机制。

## 风险与应对

| 风险 | 影响 | 应对 |
|---|---|---|
| GPUI API 随版本迭代变动 | 高 | 使用 `gpui-kit 0.13.0`（锁定 `gpui-pre 0.3.16`）统一封装 |
| CJK 字体回退与宽字符对齐偏移 | 高 | 终端绘制按 ASCII 连续段 + 非 ASCII 逐格 `col * cell_width` 对齐 |
| 无 UI 订阅时 daemon 阻塞 PTY | 高 | daemon 始终消费 PTY 写入有界环形缓冲，只对慢 UI 做节流合并 |
| 旧配置 `enc:v1:` 与非标准 JSON 键不兼容 | 中 | 启动阶段通过单元测试与只读加载直接校验老用户配置 |
