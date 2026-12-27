# 04 - 功能清单

简体中文 · [English](en/04-feature-checklist.md)

以下条目对应当前工作区已实现的能力。

## 终端与标签

- [x] 本地 PTY Shell 终端：IME、CJK 宽字符对齐、选中自动复制、右键粘贴、回滚与滚动条。 [终端视图](../apps/kun-gpui/src/terminal_view.rs)
- [x] 标签页：新建、切换、关闭、拖动排序、改名、固定、设色、复制、批量关闭、新窗口打开、重新打开最近关闭的 10 个标签。 [标签管理](../apps/kun-gpui/src/terminal_workspace/tabs.rs)
- [x] 横向 / 纵向分屏、拖动分割线调整比例、关闭窗格自动折叠。 [工作区](../apps/kun-gpui/src/terminal_workspace.rs)
- [x] 标题栏菜单与快捷键：全平台统一为 会话 / 终端 / 视图 / 帮助 / 关于 五个顶级菜单，macOS 渲染在系统原生菜单栏，Windows / Linux 内嵌在自绘标题栏并附带窗口按钮；菜单与快捷键共用同一套 Action，覆盖新建、快速连接、关闭 / 重开标签、分屏、搜索、清空、抽屉、字号、关于 KunTerminal（跳转设置「关于与更新」）、检查更新（右下角弹出更新通知，后台发现新版本自动弹出）、诊断中心与退出；终端专属菜单项在非终端页面自动禁用，视图菜单勾选当前抽屉，焦点丢失时回退到应用根节点保证菜单动作可派发。 [应用动作](../apps/kun-gpui/src/app/actions.rs)
- [x] 快捷键自定义：设置「快捷操作」页按会话 / 终端 / 视图列出可重绑快捷键，录制新组合键、校验冲突、单条 / 全部恢复默认，写入 `config.json` 并立即更新 keymap。 [快捷键设置](../apps/kun-gpui/src/app/shortcuts.rs)
- [x] 终端缓冲区搜索、URL 与 OSC 8 链接点击打开。 [终端交互](../apps/kun-gpui/src/terminal_view/interaction.rs)
- [x] 后台标签新输出圆点、断开状态空心圆点。 [输出提醒](../apps/kun-gpui/src/terminal_view/output.rs)
- [x] 退出原因分类：空闲注销、网络中断、心跳超时、正常退出、非零退出码、信号终止与未知。 [退出分类](../crates/kun-terminal/src/exit.rs)
- [x] Bash / Zsh 目录联动（OSC 7）与命令分块（OSC 133 / 633），会话内启用，不修改远端启动文件。 [Shell 集成](../apps/kun-gpui/src/terminal_view/history.rs)
- [x] 仅回显回退：重建续行多行命令并处理行内光标编辑（退格、左右移动、插入 / 删除、清行）。 [Shell 集成](../apps/kun-gpui/src/terminal_view/history.rs)
- [x] SSH 终端内 Cmd/Ctrl 点击可识别的文件路径与行号（`path:line[:column]`），在 Cloud IDE 打开并定位。 [路径跳转](../crates/kun-terminal/src/engine.rs)

## SSH 与连接管理

- [x] 密码、私钥、私钥口令认证；首次连接与指纹变更确认并写入 `known_hosts`。 [SSH 实现](../crates/kun-core/src/ssh.rs) · [主机指纹](../crates/kun-core/src/known_hosts.rs)
- [x] SSH 保活，默认 45 秒，可配置。 [SSH 实现](../crates/kun-core/src/ssh.rs)
- [x] 多级跳板机链（ProxyJump）、循环引用检查、逐跳指纹确认，终端 / SFTP / Cloud IDE 共用。 [跳板链](../crates/kun-core/src/jump.rs)
- [x] 本地 / 远程端口转发：按连接私有或按分组共享、启停、自动启动、端口冲突检测、浏览器打开、连接结束清理。 [端口转发](../crates/kun-core/src/forward.rs)
- [x] 反向 SOCKS5：服务器回环端口（默认 `127.0.0.1:1080`）经 SSH 隧道由本机解析并连接目标，仅支持 TCP CONNECT；无认证、拒绝 BIND / UDP，保存后可从规则菜单复制 `ALL_PROXY` 命令。 [SOCKS5](../crates/kun-core/src/forward/socks5.rs)
- [x] SSH 断线自动重连：全局开关与按连接覆盖、重试次数与退避间隔、倒计时、立即重试 / 取消、保留窗格与输出。 [重连策略](../apps/kun-gpui/src/terminal_workspace/reconnect.rs)
- [x] 快速连接：按名称、主机、IP、用户、分组、拼音首字母与全拼搜索，筛选最近 / 收藏，键盘操作。 [快速连接](../apps/kun-gpui/src/app/quick_open.rs)
- [x] 连接管理：分组、拖拽整理、多选批量操作、收藏 / 置顶 / 生产标记、撤销移动、排序、列设置、复制地址 / SSH 命令、连接测试与系统探测。 [连接管理](../apps/kun-gpui/src/app/connections.rs)
- [x] 连接迁移（设置 › 连接迁移）：自动检测 Xshell / OpenSSH / FinalShell 等本机数据，支持 CSV / Excel 模板导入，导入前逐条预览与逐行重复处理，支持导入前备份/撤销；导出支持 KunTerminal JSON、OpenSSH config、Termius JSON、Xshell `.xsh` 及 FinalShell / MobaXterm / SecureCRT / Tabby / WindTerm（实验格式），不导出或导入密码与私钥口令。 [配置迁移](../crates/kun-core/src/config/transfer.rs)
- [x] 各筛选视图和分组独立保存排序，支持按最近连接排序、恢复当前列表默认顺序及多窗口同步。[连接排序](../apps/kun-gpui/src/views/connections/columns.rs)
- [x] 状态栏：主机复制、SFTP 跳转、转发数量、往返延迟、当前用户与目录。 [状态栏](../apps/kun-gpui/src/terminal_workspace/status.rs)

## SFTP / FTP 文件管理

- [x] 双栏浏览：本地 / 远端端点独立切换、排序、多选、隐藏项、本地↔本地与远端↔远端复制。 [SFTP 视图](../apps/kun-gpui/src/views/sftp.rs)
- [x] 流式上传 / 下载、拖拽传输、并发数配置、进度队列、取消与重试。 [传输队列](../apps/kun-gpui/src/app/sftp/transfer_queue.rs) · [传输实现](../crates/kun-core/src/sftp/transfer.rs)
- [x] 同名冲突处理：覆盖、保留两份、取消。 [冲突处理](../apps/kun-gpui/src/views/sftp/conflict.rs)
- [x] 新建目录、重命名、批量删除确认与预览。 [文件操作](../crates/kun-core/src/sftp/operations.rs)
- [x] 快捷目录：收藏当前目录、本地 / 远端路径、服务器 / 分组 / 全部范围、置顶、搜索、最近 10 条、连接后默认目录、`⌘L` / `Ctrl+L` 路径编辑。 [快捷目录](../apps/kun-gpui/src/app/sftp/shortcuts.rs)
- [x] 终端与 SFTP 双向目录联动。 [目录联动](../apps/kun-gpui/src/terminal_view/directory.rs)
- [x] FTP 连接、浏览与文件操作；Windows 盘符切换。 [FTP 实现](../crates/kun-core/src/sftp/ftp.rs)

## 快捷命令与远程切换用户

- [x] 快捷命令分组、搜索、折叠、增删改、复制、隐藏内置命令与持久化。 [快捷命令](../apps/kun-gpui/src/terminal_workspace/commands.rs)
- [x] 普通命令、切换用户、多步交互三种类型。 [步骤编辑](../apps/kun-gpui/src/terminal_workspace/commands/steps.rs)
- [x] 切换用户：受控 Bash 命令、回显关闭后单次发送密码、`su --session-command` 登录环境、登录模式 Bash / Zsh。 [切换用户](../apps/kun-gpui/src/terminal_view/command_run/switch_user.rs)
- [x] 多步交互：等待文本匹配、密码行识别、超时与取消、失败 / 断线停止。 [命令执行](../apps/kun-gpui/src/terminal_view/command_run.rs)
- [x] SSH 连接登录后自动运行绑定命令。 [登录命令](../apps/kun-gpui/src/terminal_workspace/commands.rs)
- [x] 命令别名：快捷命令面板「别名」标签页管理名称 / 展开内容 / 适用 Shell（Bash/Zsh、PowerShell、cmd）；默认在首个提示符后自动应用，遇到已有定义时跳过。可在「快捷操作」中关闭自动应用，仍支持手动「应用到当前会话」。 [命令别名](../crates/kun-proto/src/aliases.rs) · [注入](../apps/kun-gpui/src/terminal_view/aliases.rs)

## Cloud IDE

- [x] 文件树、多标签编辑器与内嵌 SSH 终端布局，可收起与调整分割线。 [IDE 视图](../apps/kun-gpui/src/views/ide.rs)
- [x] 远端文件树管理、文本文件打开 / 编辑 / 保存、保存时检查远端变化。 [IDE 操作](../apps/kun-gpui/src/app/ide.rs)
- [x] 语法高亮：Rust、Go、JS / TS、Python、Shell、JSON、YAML、TOML、HTML、CSS、SQL、Markdown、C / C++、Java。 [语言映射](../apps/kun-gpui/src/app/ide.rs)
- [x] Markdown 渲染预览与源码切换；图片文件（PNG / JPEG / GIF / WebP / BMP / TIFF / ICO）只读预览。 [IDE 视图](../apps/kun-gpui/src/views/ide.rs)
- [x] 文件树支持已保存的 `sudo`、直接和两跳 `su`、临时 `sudo` 与切回登录用户。 [身份切换](../apps/kun-gpui/src/app/ide/identity.rs) · [SFTP 通道](../crates/kun-core/src/sftp/switch.rs)
- [x] 内嵌终端复用主机别名和登录命令，可同步文件树的已保存身份和当前目录。 [终端操作](../apps/kun-gpui/src/app/ide.rs)
- [x] 右侧 AI 助手可收起、拖动调宽并记住布局，与终端按连接共享对话和工具审批。 [Copilot](../apps/kun-gpui/src/terminal_workspace/ai/host.rs)

## 命令历史与分块

- [x] 全局命令历史默认开启，在「快捷操作」和命令历史面板中同步切换，最多 500 条，按主机 / 时间 / 结果 / 收藏筛选，填入输入行不发送。 [历史记录](../apps/kun-gpui/src/terminal_view/history.rs)
- [x] 加密存储 `command-history.enc`、敏感命令过滤、额外排除关键词、前导空格跳过。 [历史存储](../apps/kun-gpui/src/terminal_view/history/store.rs)
- [x] 命令分块：状态、耗时、退出码、输出预览与失败高亮。 [命令分块](../apps/kun-gpui/src/terminal_view/history.rs)

## AI Copilot

- [x] 选区附行号提问，写入后刷新文件并保护未保存的编辑。 [`ai.rs`](../apps/kun-gpui/src/app/ide/ai.rs)
- [x] 文件工具跟随文件树身份，预览 Diff、审批和完整备份。 [`files.rs`](../crates/kun-core/src/ai/tools/files.rs)
- [x] 可配置排查上限、续跑步数、智能重复检测和连续失败上限。 [`investigation.rs`](../apps/kun-gpui/src/app/ai_settings/investigation.rs)
- [x] 终端拖选后可点击「问 AI」或用自定义快捷键提问，保留右键粘贴。 [`selection_ai.rs`](../apps/kun-gpui/src/terminal_view/selection_ai.rs)

- [x] OpenAI 兼容 API 多 Provider、模型拉取、推理强度与图片引用。 [AI 设置](../apps/kun-gpui/src/app/ai_settings/providers.rs)
- [x] 本地 CLI 预设（Codex、Claude、Antigravity、Gemini、Ollama）、自动发现与自定义命令。 [本地 CLI](../crates/kun-core/src/ai/local_cli.rs)
- [x] Agent、Skill、Playbook、自定义技能、知识文档与按连接的主机记忆。 [AI 侧栏](../apps/kun-gpui/src/terminal_workspace/ai.rs)
- [x] 命令逐条确认执行、任务暂停 / 继续 / 取消、上下文脱敏与 Markdown 报告导出。 [任务执行](../apps/kun-gpui/src/terminal_workspace/ai/plan_card.rs) · [脱敏](../crates/kun-core/src/ai.rs)

## 会话、外观与发布

- [x] 同进程会话模式与可选后台会话常驻，混合帧 IPC 与输出回放。 [会话服务](../crates/kun-core/src/daemon.rs)
- [x] `layout.json` 保存窗口尺寸、标签、分屏比例与焦点窗格。 [布局持久化](../apps/kun-gpui/src/persistence.rs)
- [x] 16 套主题皮肤（7 浅色 + 9 深色）、跟随系统、16 色终端调色板。 [主题](../apps/kun-gpui/src/theme.rs) · [皮肤](../apps/kun-gpui/src/theme/skins.rs)
- [x] 内置 4 套字体、系统 / 自定义字体组合、字号与字体持久化。 [字体](../apps/kun-gpui/src/terminal_fonts/mod.rs)
- [x] 简体中文 / English 实时切换。 [多语言](../apps/kun-gpui/src/i18n.rs)
- [x] 诊断中心、日志轮转与脱敏导出。 [诊断](../apps/kun-gpui/src/diagnostics.rs)
- [x] Ed25519 签名校验的应用内更新与多平台打包发布。 [更新校验](../crates/kun-core/src/update.rs) · [发布指南](07-release.md)
