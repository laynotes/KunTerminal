# KunTerminal（Rust 重构版）

目标：用 Rust + GPUI 重构现有 KunTerminal，实现跨平台 SSH/SFTP 客户端、本地终端、AI Copilot 与可持久化的多窗口会话。

当前桌面端支持本地和 SSH 会话常驻，以及窗口、标签和分屏布局恢复。各模块进度见 [原版功能对照清单](docs/07-feature-parity-checklist.md)。

## 快捷命令与 SSH 登录后自动运行

在终端右侧打开「快捷命令」，点「＋ → 新建命令」，或直接点分组旁的「＋」。两处从左到右依次为「普通命令」「切换用户」「多步交互」。从分组进入时，表单会自动填入当前分组。

选择「切换用户」，填写目标用户（默认 `capaa`）和 root 密码。名称留空时会按目标用户自动命名。保存后点击命令卡片即可运行，可用 `whoami` 核对当前用户。旧模板的第三步填写过 `#` 或 `出现#` 时，可以直接使用已保存的命令和密码。

切换用户时，KunTerminal 会在当前终端运行一条 Bash 命令。远端关闭回显并发回本次运行专用的控制信号后，客户端只发送一次密码。服务器通过 root 认证后直接执行 `su - capaa`，整个流程无需匹配 `Password:`、`$` 或 `#`。如果已是 root，直接切换，不发送密码。退出目标用户后回到执行这条命令的账号。

只在可信的 Linux 主机上使用。远端需要 `/bin/bash`、`stty`、`/bin/su`，且认证策略允许从标准输入读取一次 root 密码。终端可能显示这条 Bash 命令，其中不含密码。若服务器要求交互式认证或额外验证码，请手动切换。等待控制信号超过 10 秒或按 Esc 取消时，客户端会中断远端读取，不再发送密码。

在「连接管理」中编辑目标 SSH 连接，选择「登录后自动运行快捷命令」并保存。默认不运行。新建 SSH 终端、分屏建立新连接和手动重连时会运行一次。切换标签、恢复已有会话、测试连接、文件传输和 Cloud IDE 不触发。多台服务器可选同一条自定义命令，编辑后所有绑定都会使用新内容。

- 选择「多步交互」时，每个步骤按当前行末尾匹配等待文本，发送一行并回车。第一步留空时，手动运行会立即发送，登录自动运行会等待常见 Shell 提示符。自定义提示符可在第一步指定。
- 通用多步交互中的密码步骤仍按整行识别 `Password:`、`密码：` 或 `口令：`，无法验证远端程序身份或是否关闭回显。只在信任目标主机和所运行的程序时使用。密码加密保存，编辑时留空会保留原密码。普通命令和普通步骤按明文保存，旧命令中的明文密码不会自动迁移。
- 通用交互每步最多等待 10 秒。识别到认证失败、断线或手动输入时停止后续步骤。按 Esc 或点「取消」停止自动发送，按 Ctrl+C 还会向远端发送中断。已执行的命令不会撤销。

## SSH 空闲自动注销

如果终端显示 `timed out waiting for input: auto-logout`，说明远端 Shell 等待输入超时。按 Enter 可在原窗格重连，保留已有输出。若远端使用 Bash，重连后可运行 `declare -p TMOUT` 查看等待时限。正数表示 Bash 显示提示符后等待一整行输入的秒数。如需延长，请联系服务器管理员调整。

“系统设置 → 基础设置”中的 SSH 心跳间隔默认是 45 秒。心跳用于保持网络连接，无法重置 Shell 的输入计时。

## 终端字体

在“系统设置 → 终端设置”中搜索和预览字体。“自动选择”优先使用 JetBrains Mono。应用还内置 Fira Code、Source Code Pro 和适合中英文混排的 Maple Mono CN。也可选择系统等宽字体或自定义字体组合。各字体版本与授权见[内置字体说明](apps/kun-gpui/assets/fonts/README.md)。

## 迁移原则

1. **全 Rust 自研**：UI、core daemon、AI、SSH/SFTP、配置全部迁移到 Rust 技术栈，不保留 Go sidecar。
2. **保留原型框架与双套主题**：严格延续旧版 KunTerminal 的整体外壳与交互布局（`38px` macOS 标题栏、`56px` 左侧极窄图标导航栏、`36px` 终端标签栏、自绘终端主区、右侧可折叠 Commands / AI Copilot 侧栏、非终端页底部折叠式通信控制台），并沿用 Light / Dark 精确主题与终端 16 色令牌。
3. **精简 Workspace + 先行终端垂直切片**：起步收拢为 5 个清晰 crate（`kun-proto`、`kun-layout`、`kun-terminal`、`kun-core`、`apps/kun-gpui`），按 **M1–M6** 垂直交付，优先打通真正日常可用的本地终端。
4. **UI 进程与 core 分离边界**：通过 `SessionBackend` trait 与混合帧 IPC（`0x01` 控制面 JSON + `0x02` 原始终端字节流）隔离 UI 与核心状态；支持 `--in-process`（M1 开发调试）与常驻 daemon（M3）双模式。
5. **磁盘数据 100% 兼容**：兼容旧版 `config.json` 与 `.secret.key`（`enc:v1:` AES-256-GCM 密文与字段脱敏），不破坏老用户本地配置。
6. **参考边界**：herdr-app / herdr-core 仅作为"UI 与会话独立存活"的产品形态参考，不复制其代码、IPC schema 或 layout schema；不以 GPL 项目作为代码基础。

## Workspace 结构

- `apps/kun-gpui`：GPUI 桌面应用（基于 `gpui-kit 0.13.0` / `gpui-pre 0.3.16` + `gpui-component`）
- `crates/kun-proto`：混合帧编解码（JSON + 二进制终端流）、IPC 协议与兼容旧版 `config.json` 的 serde 模型
- `crates/kun-layout`：强类型二叉树 Split / Tabs / Pane 布局模型与纯函数操作
- `crates/kun-terminal`：`TerminalEngine` trait、`AlacrittyEngine`（`alacritty_terminal 0.26.0`）、`LocalPty`（`portable-pty 0.9.0`）、原版双主题调色板与 Shell 环境探测
- `crates/kun-core` 包含加密与脱敏、`ConfigStore`、进程内会话后端和独立会话服务。

## 文档入口

- [`docs/00-migration-charter.md`](docs/00-migration-charter.md)：迁移边界、原型约束、兼容性规则与决策摘要。
- [`docs/01-target-architecture.md`](docs/01-target-architecture.md)：5-crate 架构、终端状态机分工、混合帧数据流与 UI 原型规范。
- [`docs/02-api-mapping.md`](docs/02-api-mapping.md)：旧 Wails/Go 方法、事件与 serde 显式字段映射表。
- [`docs/03-ai-rust-migration.md`](docs/03-ai-rust-migration.md)：AI 模块 Rust 化设计（含 `waiting_confirm` 状态机与脱敏规则）。
- [`docs/04-implementation-plan.md`](docs/04-implementation-plan.md)：Terminal-First M1–M6 分阶段实施计划与验收标准。
- [`docs/05-session-layout-ipc.md`](docs/05-session-layout-ipc.md)：会话生命周期、二叉树布局、混合帧 IPC 与 daemon 运维边界。
- [`docs/06-tech-decisions.md`](docs/06-tech-decisions.md)：已验证并锁定的技术选型与依赖版本清单。
- 按优先级追踪功能对齐与交付状态。 [原版功能对照清单](docs/07-feature-parity-checklist.md)
- 对照原型追踪界面和交互的完善进度。 [原型交互与界面对照清单](docs/08-ui-parity-checklist.md)
- 跟踪 SSH 连接、认证、重连和终端体验的后续开发。 [SSH 与终端功能待办清单](docs/09-ssh-terminal-todo.md)

旧项目参考位置：`/Users/laycoding/projects/goCode/KunTerminal`。
