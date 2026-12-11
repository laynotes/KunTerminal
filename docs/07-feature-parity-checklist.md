# 07 - 原版功能对照清单

截至 2026-12-11，对照当前 Rust 工作区和本机 Go/Wails `v1.7.0` 工作区（基于 `3a722d0`，含本地改动）。已勾选的条目按所写范围实现，空框条目标记为 **待实现**。优先级沿用 Terminal-First 路线，先补日常终端与文件操作，再补效率功能和发布能力。 [分阶段实施计划](04-implementation-plan.md)

## P0 · 日常终端与基础文件管理

### 本地终端与 SSH

- [x] 通过本地 PTY 启动交互式 Shell，支持终端键盘输入、中文输入法、选区复制粘贴、滚轮回看和清屏。 [终端视图](../apps/kun-gpui/src/terminal_view.rs)
- [x] 打开、切换和关闭本地或 SSH 终端标签，切换侧栏页面后可回到原会话。 [终端工作区](../apps/kun-gpui/src/terminal_workspace.rs)
- [x] 建立和测试 SSH 连接，支持密码、私钥和私钥口令，交互终端支持窗口尺寸同步。 [SSH 实现](../crates/kun-core/src/ssh.rs)
- [x] 在首次连接或指纹变更时确认主机指纹，并保存到 `known_hosts`。 [连接入口](../apps/kun-gpui/src/app/connections.rs)
- [x] SSH 终端和 SFTP 会话均启用 SSH 保活，读取 `settings.keepalive`，默认 45 秒。 [SSH 保活](../crates/kun-core/src/ssh.rs) · [SFTP 建连](../crates/kun-core/src/sftp.rs)
- [ ] **待实现** · SSH 断线后在原标签按 Enter 重连。

### 连接与旧配置

- [x] 新增、编辑和删除 SSH 连接，按分组和关键字筛选连接，记录最近连接时间。 [连接管理](../apps/kun-gpui/src/app/connections.rs)
- [x] 读取旧版 `config.json`，兼容 `.secret.key` 和 `enc:v1:`，连接凭据加密保存并在界面数据中脱敏。 [配置读写](../crates/kun-core/src/config.rs)

### SFTP 浏览、传输与文件操作

- [x] 双栏浏览本地目录和一台远端，支持路径跳转、刷新、显示隐藏项、按大小或时间排序和多选。 [文件管理界面](../apps/kun-gpui/src/views/sftp.rs)
- [x] 通过拖拽或选中传输，在本地与远端之间流式上传和下载文件及目录。 [传输实现](../crates/kun-core/src/sftp/transfer.rs)
- [x] 查看传输队列及进度、取消传输和重试失败项。同名冲突可选择覆盖、保留两份或取消。 [传输队列](../apps/kun-gpui/src/app/sftp/transfer_queue.rs)
- [ ] **待实现** · 在本地和远端新建目录、重命名文件或目录。
- [ ] **待实现** · 在本地和远端批量删除文件或目录，支持删除前确认和预览。

## P1 · 效率功能、远端编辑与跨平台交付

### 标签、分屏与快捷命令

- [x] 在同一标签内横向或纵向分屏，新窗格启动本地终端，关闭窗格时合并布局。 [分屏实现](../apps/kun-gpui/src/terminal_workspace.rs)
- [ ] **待实现** · 拖动分割线调整窗格比例。
- [ ] **待实现** · 复制终端标签、批量关闭左侧／右侧／全部标签，从当前标签新开独立窗口。
- [ ] **待实现** · 终端滚动条、缓冲区关键字搜索和 URL／OSC 8 链接点击。
- [x] 从命令面板发送内置命令和从旧配置读入的自定义命令。 [命令面板](../apps/kun-gpui/src/terminal_workspace.rs)
- [ ] **待实现** · 快捷命令搜索、分组折叠、新建分组和命令、删除自定义命令、复制命令、隐藏内置命令，并保存修改。

### 连接、设置与传输扩展

- [ ] **待实现** · 复制连接配置，自动探测 SSH 远端操作系统和用户主目录。
- [x] 切换并保存浅色／深色主题，即时调整终端字号。 [设置入口](../apps/kun-gpui/src/app.rs)
- [ ] **待实现** · 持久化终端字号，提供字体选择、中英文切换和 SSH 保活间隔的设置入口。
- [x] 读取并保留旧版 FTP 连接配置。 [连接配置](../apps/kun-gpui/src/views/connections.rs)
- [ ] **待实现** · FTP 登录测试、连接、目录浏览和文件操作。传统 FTP 的协议层心跳在 Rust 版和 Go/Wails 原版均未接入。
- [ ] **待实现** · 双栏独立选择本地或远端端点，支持本地到本地和远端到远端复制。
- [ ] **待实现** · 支持并行传输及并发数设置。当前队列逐个处理任务。 [传输队列](../apps/kun-gpui/src/app/sftp/transfer_queue.rs)
- [ ] **待实现** · Windows 本地文件栏的盘符选择。

### Cloud IDE

- [x] 从侧栏打开 Cloud IDE 页面，显示文件树、编辑器和终端的布局。 [IDE 页面](../apps/kun-gpui/src/views/ide.rs)
- [ ] **待实现** · 连接目标主机，浏览和管理远端文件树。
- [ ] **待实现** · 打开、编辑和保存远端文件，支持多标签和语法高亮。
- [ ] **待实现** · 接入内嵌 SSH 终端和远端文件操作用户切换。 [接口对应关系](02-api-mapping.md)

### 安装包

- [x] 生成 macOS arm64 `.app` 和 `.dmg`，本地已有产物。 [macOS 打包脚本](../scripts/package-macos.sh)
- [ ] **待实现** · 补齐原版已有的 macOS `.pkg`、Windows ZIP／NSIS、Linux `.deb`／AppImage 打包任务。

## P2 · AI Copilot 与会话常驻

### AI Copilot

- [x] 打开 AI Copilot 侧栏并显示当前终端，通过 AI 设置查看旧配置的 Provider 模式、Base URL 和模型。 [Copilot 侧栏](../apps/kun-gpui/src/terminal_workspace.rs) · [AI 设置](../apps/kun-gpui/src/views/settings.rs)
- [ ] **待实现** · 配置并调用 OpenAI 和本地 CLI，支持聊天、终端上下文和图片引用。
- [ ] **待实现** · 接入 Agent、Skill、Playbook、自定义技能、知识库和主机记忆。
- [ ] **待实现** · 在终端中执行建议命令并获取结果，支持任务暂停、继续、取消及执行前确认。
- [ ] **待实现** · 对发送给模型的上下文做敏感信息脱敏，支持命令审计和 Markdown 任务报告导出。 [AI 迁移设计](03-ai-rust-migration.md)

### 会话与布局恢复

- [x] 提供可序列化的布局模型和混合帧编解码，桌面端通过进程内后端运行会话。 [布局模型](../crates/kun-layout/src/lib.rs) · [帧编解码](../crates/kun-proto/src/frame.rs)
- [ ] **待实现** · 独立常驻 `kun-core` 进程，通过 IPC 附着和分离终端会话、回放输出。
- [ ] **待实现** · 持久化窗口、标签和分屏布局，关闭桌面端后重新打开时恢复布局和本地／SSH 会话。 [会话与布局设计](05-session-layout-ipc.md)

## 核对记录

已对照两版源码。macOS arm64 上 `cargo build -p kun-gpui --locked` 构建成功，`cargo test --workspace --locked` 通过 33 项测试，包含本地回环 SSH。桌面交互和其他平台的状态以源码对照为依据。
