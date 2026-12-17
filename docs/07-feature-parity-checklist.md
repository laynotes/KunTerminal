# 07 - 原版功能对照清单

截至 2026-12-11，对照当前 Rust 工作区和本机 Go/Wails `v1.7.0` 工作区（基于 `3a722d0`，含本地改动）。已勾选的条目按所写范围实现，空框条目标记为 **待实现**。优先级沿用 Terminal-First 路线，先补日常终端与文件操作，再补效率功能和发布能力。 [分阶段实施计划](04-implementation-plan.md)

## P0 · 日常终端与基础文件管理

### 本地终端与 SSH

- [x] 通过本地 PTY 启动交互式 Shell，支持终端键盘输入、中文输入法、滚轮回看和清屏。 [终端视图](../apps/kun-gpui/src/terminal_view.rs)
- [x] 终端左键拖选后松开或双击选词时自动复制，单击和纯空白选区保留剪贴板。右键直接向点击的窗格粘贴最新剪贴板文本，保留多行粘贴模式。 [鼠标交互测试](../apps/kun-gpui/src/terminal_view/mouse_tests.rs)
- [x] 打开、切换和关闭本地或 SSH 终端标签，切换侧栏页面后可回到原会话。 [终端工作区](../apps/kun-gpui/src/terminal_workspace.rs)
- [x] 后台标签任一窗格收到新输出时，在标题右侧间隔 8px 显示主题色实心圆点。切回标签后清除圆点，保留占位以稳定标签宽度。已断开的会话使用空心圆点。 [输出提醒](../apps/kun-gpui/src/terminal_view/output.rs)
- [x] 建立和测试 SSH 连接，支持密码、私钥和私钥口令，交互终端支持窗口尺寸同步。 [SSH 实现](../crates/kun-core/src/ssh.rs)
- [x] 在首次连接或指纹变更时确认主机指纹，并保存到 `known_hosts`。 [连接入口](../apps/kun-gpui/src/app/connections.rs)
- [x] SSH 终端和 SFTP 会话均启用 SSH 保活，读取 `settings.keepalive`，默认 45 秒。 [SSH 保活](../crates/kun-core/src/ssh.rs) · [SFTP 建连](../crates/kun-core/src/sftp.rs)
- [x] SSH 断线后在原标签按 Enter 重连，保留原窗格和已有终端输出。 [重连入口](../apps/kun-gpui/src/terminal_workspace.rs)
- [x] SSH 结束提示区分服务器空闲自动注销、网络中断、心跳超时、正常退出、非零退出码和信号终止。空闲注销依据远端 Shell 最后一行的明确提示判断。缺少依据时显示原因未知。悬停断开的标签可查看原因。 [退出判断](../crates/kun-terminal/src/exit.rs) · [SSH 事件处理](../crates/kun-core/src/ssh.rs)

### 连接与旧配置

- [x] 新增、编辑和删除 SSH 连接，按分组和关键字筛选连接，记录最近连接时间。 [连接管理](../apps/kun-gpui/src/app/connections.rs)
- [x] 读取旧版 `config.json`，兼容 `.secret.key` 和 `enc:v1:`，连接凭据加密保存并在界面数据中脱敏。 [配置读写](../crates/kun-core/src/config.rs)

### SFTP 浏览、传输与文件操作

- [x] 双栏浏览本地目录和一台远端，支持路径跳转、刷新、显示隐藏项、按大小或时间排序和多选。 [文件管理界面](../apps/kun-gpui/src/views/sftp.rs)
- [x] 通过拖拽或选中传输，在本地与远端之间流式上传和下载文件及目录。 [传输实现](../crates/kun-core/src/sftp/transfer.rs)
- [x] 查看传输队列及进度、取消传输和重试失败项。同名冲突可选择覆盖、保留两份或取消。 [传输队列](../apps/kun-gpui/src/app/sftp/transfer_queue.rs)
- [x] 在本地和远端新建目录、重命名文件或目录。 [文件操作](../crates/kun-core/src/sftp/operations.rs)
- [x] 在本地和远端批量删除文件或目录，支持删除前确认和预览。 [删除确认](../apps/kun-gpui/src/views/sftp/operations.rs)

## P1 · 效率功能、远端编辑与跨平台交付

### 标签、分屏与快捷命令

- [x] 在同一标签内横向或纵向分屏。SSH 窗格使用当前连接配置新建独立会话，本地窗格新建本地终端。关闭窗格时合并布局。 [分屏实现](../apps/kun-gpui/src/terminal_workspace.rs)
- [x] 拖动分割线调整窗格比例。
- [x] 复制终端标签、批量关闭左侧／右侧／全部标签，从当前标签新开独立窗口。
- [x] 终端滚动条、缓冲区关键字搜索和 URL／OSC 8 链接。按 Cmd 或 Ctrl 点击打开链接。 [终端交互](../apps/kun-gpui/src/terminal_view/interaction.rs)
- [x] 从命令面板发送内置命令和从旧配置读入的自定义命令。 [命令面板](../apps/kun-gpui/src/terminal_workspace.rs)
- [x] 快捷命令搜索、分组折叠、新建分组和命令、删除自定义命令、复制命令、隐藏内置命令，并保存修改。 [快捷命令](../apps/kun-gpui/src/terminal_workspace/commands.rs)
- [x] 顶部和分组内的「新建命令」共用普通命令、切换用户、多步交互三种类型。可绑定到 SSH 连接，登录后自动运行。切换用户由服务器在 root 认证成功后执行，兼容旧模板。 [步骤编辑](../apps/kun-gpui/src/terminal_workspace/commands/steps.rs) · [切换用户](../apps/kun-gpui/src/terminal_view/command_run/switch_user.rs) · [终端执行](../apps/kun-gpui/src/terminal_view/command_run.rs)

### 连接、设置与传输扩展

- [x] 复制连接配置，自动探测 SSH 远端操作系统和用户主目录。
- [x] 切换并保存浅色／深色主题，即时调整终端字号。 [设置入口](../apps/kun-gpui/src/app.rs)
- [x] 常用按钮提供悬停、按下和松开反馈，图标缩放保持点击区域不变。在“基础设置 → 界面动效”中可关闭动效，开启时跟随系统的减少动态效果偏好。 [按钮动效](../apps/kun-gpui/src/views/controls/button.rs)
- [x] 持久化终端字号和字体。下拉列表支持分组搜索内置和系统等宽字体、预览、自动选择和自定义字体组合。保存后应用到当前窗口的终端窗格和 Cloud IDE 内嵌终端。 [字体选择](../apps/kun-gpui/src/app/preferences/fonts.rs) · [字体解析](../apps/kun-gpui/src/terminal_fonts/mod.rs) · [内置字体与许可](../apps/kun-gpui/assets/fonts/README.md)
- [x] 提供 SSH 保活间隔的设置入口，应用到之后建立的连接。 [设置实现](../apps/kun-gpui/src/app/preferences.rs)
- [x] 切换中英文后同步刷新各窗口的界面、输入框占位提示、连接反馈和应用日志。保留用户输入、服务器别名、文件路径、终端原始输出与 AI 回复。 [语言切换](../apps/kun-gpui/src/i18n.rs) · [动态提示](../apps/kun-gpui/src/i18n/message.rs)
- [x] 读取并保留旧版 FTP 连接配置。 [连接配置](../apps/kun-gpui/src/views/connections.rs)
- [x] FTP 登录测试、连接、目录浏览和文件操作。 [FTP 实现](../crates/kun-core/src/sftp/ftp.rs)
- [x] 双栏独立选择本地或远端端点，支持本地到本地和远端到远端复制。涉及 FTP 的某些传输组合使用本地临时目录。
- [x] 支持并行传输及并发数设置。 [传输队列](../apps/kun-gpui/src/app/sftp/transfer_queue.rs)
- [x] Windows 本地文件栏的盘符选择。 [盘符枚举](../crates/kun-core/src/sftp.rs)

### Cloud IDE

- [x] 从侧栏打开 Cloud IDE 页面，显示文件树、编辑器和终端的布局。 [IDE 页面](../apps/kun-gpui/src/views/ide.rs)
- [x] 连接目标主机，浏览和管理远端文件树。
- [x] 打开、编辑和保存远端文本文件，支持多标签、语法高亮和保存时检查远端内容变化。
- [x] 接入内嵌 SSH 终端和远端文件操作用户切换。切换用户依赖服务器的 sudo 授权及 `sftp-server`。 [IDE 操作](../apps/kun-gpui/src/app/ide.rs)

### 安装包

- [x] 生成 macOS arm64 `.app` 和 `.dmg`，本地已有产物。 [macOS 打包脚本](../scripts/package-macos.sh)
- [x] macOS `.pkg` 打包任务。已在 macOS arm64 生成安装包并核对内容。 [macOS 打包脚本](../scripts/package-macos.sh)
- [x] Windows ZIP／NSIS 打包脚本。目标平台产包待验证。 [Windows 打包脚本](../scripts/package-windows.ps1)
- [x] Linux `.deb`／AppImage 打包脚本。目标平台产包待验证。 [Linux 打包脚本](../scripts/package-linux.sh)

## P2 · AI Copilot 与会话常驻

### AI Copilot

- [x] 打开 AI Copilot 侧栏并显示当前终端。 [Copilot 侧栏](../apps/kun-gpui/src/terminal_workspace/ai.rs)
- [x] 配置并调用 OpenAI 兼容接口和本地 CLI，支持聊天和终端上下文。OpenAI 模式支持图片引用。 [AI 设置](../apps/kun-gpui/src/app/ai_settings.rs) · [模型调用](../crates/kun-core/src/ai.rs)
- [x] 支持选择 Agent、Skill 和 Playbook，维护自定义技能、知识文档和按连接保存的主机记忆。 [Copilot 侧栏](../apps/kun-gpui/src/terminal_workspace/ai.rs) · [AI 设置](../apps/kun-gpui/src/app/ai_settings.rs)
- [x] 建议命令经逐条确认后在终端执行并收集结果，支持暂停、继续和取消任务。运行中选择暂停时，当前命令执行结束后暂停。 [AI 任务](../apps/kun-gpui/src/terminal_workspace/ai/tasks.rs)
- [x] 对发给模型的文本上下文脱敏，记录命令返回的结果，支持导出 Markdown 任务报告。 [文本脱敏](../crates/kun-core/src/ai.rs) · [审计和报告](../apps/kun-gpui/src/terminal_workspace/ai/tasks.rs)

### 会话与布局恢复

- [x] 提供可序列化的布局模型和混合帧编解码。 [布局模型](../crates/kun-layout/src/lib.rs) · [帧编解码](../crates/kun-proto/src/frame.rs)
- [x] 默认采用同进程会话模式，不向后台常驻进程；可在设置中按需开启「后台会话常驻」，启用后通过独立会话服务和本机 IPC 附着、分离、回放终端输出并支持在设置中停止后台服务。 [会话服务](../crates/kun-core/src/daemon.rs) · [设置页](../apps/kun-gpui/src/views/settings.rs)
- [x] 新建本地和 SSH 终端标签或分屏时，先测量窗格再启动会话。重新附着时按输出时的行列数回放，再适配当前窗格。旧服务没有记录尺寸，使用首次显示时的窗格尺寸回放。 [终端回放](../apps/kun-gpui/src/terminal_view/output.rs)
- [x] 在 `layout.json` 保存窗口尺寸、标签、分屏比例和焦点窗格，重新打开桌面端时恢复布局并重新附着后台的本地／SSH 会话。 [布局持久化](../apps/kun-gpui/src/persistence.rs)

## 核对记录

2026-12-14，工作区 99 项自动化测试通过，调试构建通过。在隔离的 134 列 zsh 中采集了连续 12 次提示符输出。回归测试覆盖隐藏标签首次显示、跨尺寸回放、旧服务兼容、实时输出衔接、后台标签圆点、中英文往返切换及用户数据保留。回环 SSH 对照测试验证了心跳能保持空闲连接，且不会向 Shell 输入字符。另有测试覆盖 Shell 空闲自动注销、EOF 后到达的退出码、网络和心跳错误。macOS 无窗口测试核对了 GPUI 对四款内置字体的加载、等宽筛选和 Maple Mono CN 的中英文宽度比，另用临时配置验证了字体保存和重新加载。GPUI 无窗口交互测试覆盖按钮颜色过渡、连续点击、拖出释放、键盘激活、禁用与加载状态。终端选区复制、双击选词和分屏右键粘贴通过 GPUI 内存剪贴板测试。未在真实桌面窗口验收。

已对照两版源码。macOS arm64 上 `cargo test --workspace --locked` 通过 40 项测试，覆盖窗口布局落盘和 SSH 脱离后重新附着。另以临时目录启动独立会话服务，验证单实例、脱离后本地 PTY 继续运行、按序回放输出和显式关闭会话。

macOS arm64 原生打包生成了 `.app`、`.dmg` 和 `.pkg`，并核对了 `.pkg` 中的应用二进制。AI 请求使用本地 OpenAI 模拟服务和模拟 CLI 验证，覆盖接口调用、图片引用、标准输入和文本脱敏。
