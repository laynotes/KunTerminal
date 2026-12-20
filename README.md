<h1 align="center">KunTerminal</h1>

> 基于 Rust 与 GPUI 打造的跨平台桌面终端、SSH / SFTP 客户端与 AI 编程助手。

<p align="center"><img src="docs/assets/badges.svg" alt="license MIT, rust 1.100.1, platform macOS Windows Linux"></p>

<p align="center"><a href="README.md">简体中文</a> · <a href="README.en.md">English</a></p>

KunTerminal 是一款纯 Rust 自研的跨平台桌面终端工具，将本地终端、SSH 远程连接、SFTP / FTP 文件管理、端口转发、Cloud IDE 与 AI 编程助手整合在同一原生桌面应用中。界面基于 GPUI 构建，原生 GPU 渲染，不依赖 Electron、WebView 或外部 sidecar 进程，支持 macOS、Windows 与 Linux。

## 功能明细

### 终端与标签

- 本地 Shell 终端：自动识别并启动系统 Shell，配置 UTF-8 环境，支持中文输入法（IME）、CJK 宽字符等宽排版、鼠标选中自动复制、右键粘贴、回滚缓冲与滚动条。
- 标签页管理：新建、切换、关闭、拖动排序、双击改名、右键固定或设置颜色、复制标签、批量关闭左侧／右侧／全部标签、从当前标签新开独立窗口；可依次重新打开最近关闭的 10 个标签，并沿用原分屏布局与标签外观。
- 分屏布局：同一标签内横向或纵向分屏，拖动分割线调整比例，关闭窗格自动合并布局；SSH 窗格按当前连接配置新建独立会话，本地窗格新建本地终端。
- 终端搜索与链接：缓冲区关键字搜索、URL 与 OSC 8 超链接识别，按 `Cmd` / `Ctrl` 点击打开。
- 标题栏菜单与快捷键：全平台统一为 会话 / 终端 / 视图 / 帮助 / 关于 五个顶级菜单，macOS 渲染在系统原生菜单栏，Windows / Linux 内嵌在自绘标题栏并附带窗口控制按钮；新建标签 `⌘T` / `Ctrl+T`、快速连接 `⌘P` / `Ctrl+P`、关闭标签或窗格 `⌘W` / `Ctrl+W`、重新打开关闭的标签 `⌘⇧T` / `Ctrl+Shift+T`、左右分屏 `⌘D` / `Ctrl+Shift+D`、上下分屏 `⌘⇧D` / `Ctrl+Shift+E`、终端搜索 `⌘F` / `Ctrl+F`、清空缓冲区 `⌘K` / `Ctrl+Shift+K`、放大 / 缩小 / 重置字号 `⌘=` / `⌘-` / `⌘0`（Windows / Linux 为 `Ctrl+` 对应组合）、退出 `⌘Q` / `Ctrl+Q`；视图菜单切换端口转发、命令历史、快捷命令与 AI 助手抽屉，帮助菜单提供检查更新（右下角弹出更新通知，不跳转页面，后台检查发现新版本时也会自动弹出）与诊断中心，关于菜单进入关于 KunTerminal（设置「关于与更新」）与退出；非终端页面自动禁用并淡化终端专属菜单项；设置「快捷键」页按会话／终端／视图分组重新录制快捷键，支持单项或全部恢复默认，冲突会提示并立即生效。
- 后台输出提醒：后台标签任一窗格收到新输出时显示主题色实心圆点，已断开的会话显示空心圆点，切回标签后清除。
- 退出原因识别：区分远端 Shell 空闲自动注销、网络中断、心跳超时、正常退出、非零退出码与信号终止；缺少判断依据时显示原因未知。
- Shell 集成：Bash / Zsh 目录联动（OSC 7）与命令分块（OSC 133 / 633），可在会话内直接启用，无需修改服务器启动文件，支持 OSC 633 多行命令。

### SSH 与连接管理

- 认证方式：支持密码、私钥与私钥口令认证。
- 主机指纹校验：首次连接或指纹变更时弹窗确认，确认后写入 `known_hosts`。
- SSH 保活：终端与 SFTP 会话均启用保活，间隔可配置，默认 45 秒。
- 跳板机（ProxyJump）：在连接编辑器中选择已保存的 SSH 连接作为跳板，支持多级跳板链、添加／移除／调整顺序、连接测试与循环引用检查；SSH 终端、SFTP 与 Cloud IDE 共用跳板配置，并逐跳确认主机指纹。
- 端口转发：支持本地转发、远程转发与反向 SOCKS5（服务器回环监听，仅 TCP CONNECT，服务器上的程序经隧道使用本机网络）；规则可按连接私有或按分组共享，支持保存、启停、自动启动、状态查看，以及一键在浏览器中打开转发后的 Web 服务；提供端口占用检测与空闲端口建议，默认监听回环地址，连接结束或会话关闭时自动清理。
- 断线自动重连：默认关闭，支持全局开关与按连接覆盖；全局可配置重试次数（1–20）、初始间隔与最大间隔（1–300 秒），默认最多 5 次，依次等待 2、4、8、16、30 秒。网络中断或心跳超时后显示倒计时，可立即重试或取消；认证失败或主机指纹变化时停止重试；重连成功后保留原窗格与已有输出，不重放断线前未提交的输入。
- 快速连接：按 `⌘P`（Windows / Linux 为 `Ctrl+P`）打开，可按名称、主机、IP、用户名、分组、拼音首字母或全拼搜索，多个条件用空格分隔；支持筛选最近连接与收藏，`Enter` 连接或切换已有会话，`Shift+Enter` 新开标签，`⌘Enter` / `Ctrl+Enter` 在 SFTP 中打开。
- 连接管理：新增、编辑、删除、复制连接，按分组与关键字筛选，拖拽整理分组与收藏，支持多选批量操作（批量连接、修改跳板机、设置登录命令、设置自动重连）、5 秒内撤销移动、收藏与置顶、生产环境标记、手动排序、列宽调整、紧凑模式与隐藏列，以及复制连接地址或 SSH 命令（不含密码）。
- 连接测试与探测：支持连接测试，自动探测远端操作系统与用户主目录。
- 状态栏：跟随当前分屏，可复制主机名或 IP、以登录账号打开 SFTP、查看当前连接转发规则数量；每 30 秒测量一次 SSH 往返延迟；显示当前登录用户（root 以红色标出）与当前目录。

### 文件管理（SFTP / FTP）

- 双栏文件管理：支持路径跳转、刷新、显示隐藏项、按大小或时间排序与多选；左右两侧可独立选择本地或远端端点，支持本地到本地、远端到远端复制（涉及 FTP 的传输组合使用本地临时目录）。
- 文件传输：拖拽或选中即可在本地与远端之间流式上传、下载文件及目录；支持并行传输与并发数设置；队列展示进度，可取消传输、重试失败项。
- 同名冲突处理：覆盖、保留两份或取消。
- 文件操作：在本地与远端新建目录、重命名文件或目录、批量删除（提供确认弹窗与删除预览）。
- 快捷目录：路径栏星标可收藏当前目录，可编辑名称及本地／远端目录；适用范围支持当前服务器、当前分组或所有远程服务器；支持置顶到工具栏、下拉搜索、自动记录最近访问的 10 个目录，以及设置「连接后默认进入此目录」。按 `⌘L`（Windows / Linux 为 `Ctrl+L`）快速编辑当前活动面板路径。
- 终端联动：右键 SSH 标签可在 SFTP 中打开服务器文件；启用 Bash / Zsh 目录联动后可在 SFTP 中打开当前目录；SFTP 工具栏可「在终端打开当前目录」，优先复用空闲分屏；绑定了登录命令的连接可在登录结束后自动进入目录。
- 平台支持：FTP 登录测试、连接、目录浏览与文件操作；Windows 本地文件栏支持盘符切换。

### 快捷命令与远程切换用户

- 快捷命令抽屉：支持搜索、分组折叠、新建分组与命令、删除自定义命令、复制命令、隐藏内置命令，并自动保存修改；支持三种类型：普通命令、切换用户、多步交互。
- 切换用户：在当前终端内运行一条受控 Bash 命令，远端关闭回显并回传专用控制信号后，客户端只发送一次密码；服务器以 root 认证成功后通过支持 `--session-command` 的 `su` 进入目标用户的登录环境，并以登录模式启动 Bash / Zsh（加载目标账号登录配置中的别名），通过 `id -un` 核对账号，无需匹配 `Password:`、`$` 或 `#`；若已是 root 则直接切换。
- 切换用户使用条件：仅适用于可信的 Linux 主机，远端需要 `/bin/bash`、`stty`、`/usr/bin/id`、支持 `--session-command` 的 `/bin/su` 以及兼容的目标 Shell，且认证策略允许从标准输入读取一次 root 密码；条件不满足时会在发送密码前停止；等待控制信号超过 10 秒或按 `Esc` 取消会中断远端读取且不再发送密码。
- 多步交互：每个步骤按当前行末尾匹配等待文本，发送一行并回车；第一步留空时手动运行立即发送，登录自动运行等待常见 Shell 提示符；密码步骤按整行识别 `Password:`、`密码：` 或 `口令：`；每步最多等待 10 秒，识别到失败、断线或手动输入时停止；按 `Esc` 或点击取消停止自动发送，`Ctrl+C` 会额外向远端发送中断。
- 登录后自动运行：在连接编辑器中为 SSH 连接绑定快捷命令，默认不运行；新建 SSH 终端、分屏建立新连接、手动或自动重连成功时运行一次；切换标签、恢复已有会话、测试连接、文件传输与 Cloud IDE 不触发。多条连接可绑定同一命令，修改后同步生效。

### Cloud IDE

- 界面布局：从侧栏打开 Cloud IDE 页面，包含远端文件树、编辑器多标签与内嵌 SSH 终端；文件树、编辑器与终端可收起并拖动分割线调整，收起终端不会结束 SSH 会话。
- 远端文件：连接目标主机，浏览与管理远端文件树；打开、编辑与保存远端文本文件，支持多标签、语法高亮（Rust、Go、JavaScript / TypeScript、Python、Shell、JSON、YAML、TOML、HTML、CSS、SQL、Markdown、C / C++、Java 等），保存时检查远端内容变化与未保存状态。
- 用户切换：内嵌终端与远端文件操作支持切换用户，依赖服务器的 `sudo` 授权及 `sftp-server`。

### 命令历史与命令分块

- 全局命令历史：在终端工具栏开启记录，默认关闭；所有窗口共享最多 500 条记录；支持搜索命令或主机，并按时间、执行结果、当前主机与收藏筛选；「填入终端」仅在空闲输入行填入单行命令，不发送回车。
- 隐私保护：历史文件 `command-history.enc` 使用本地密钥加密，输出预览不写入历史文件；过滤常见认证命令与敏感字段，支持设置额外排除关键词、在命令前加空格跳过记录、删除单条或清空历史（无法保证识别所有秘密）。
- 命令分块：在记录设置中启用 Bash / Zsh 分块，仅对当前 Shell 生效并同时启用目录联动；分块展示运行状态、耗时、退出码与本次应用运行期间的输出预览，失败命令自动高亮，无法取得退出码时显示状态未知；未启用集成时可从可识别的终端回显提取命令；切换用户或重连后可重新启用集成。

### AI Copilot

- 模型接入：右侧抽屉打开 AI Copilot，与端口转发、命令历史、快捷命令共享右侧空间并各自记住宽度与滚动位置。
  - OpenAI 兼容 API：支持多个 Provider 配置（自定义 Base URL、API Key、模型列表与模型拉取），支持推理强度选择与多模态／图片引用。
  - 本地 CLI：内置 Codex、Claude、Antigravity、Gemini、Ollama 预设，启动时扫描本机安装路径与配置文件，模型列表在打开模型选择器或 AI 设置时按需加载，支持自定义命令；Windows 上由应用启动的 Antigravity CLI 不触发自动更新窗口。
- Agent 与资产：支持选择 Agent、Skill 与 Playbook，维护自定义技能、知识文档以及按连接保存的主机记忆。
- 任务执行与安全：AI 建议的命令经逐条确认后在终端执行并收集结果，支持暂停、继续与取消任务（运行中选择暂停会在当前命令结束后生效）；发送给模型的上下文会进行脱敏处理；支持记录命令执行结果并导出 Markdown 任务报告，支持停止生成与单独移除附件。

### 会话常驻与布局恢复

- 会话模式：默认采用同进程会话模式，不依赖后台进程；可在设置中按需开启「后台会话常驻」，启用独立会话服务与本机 IPC，支持附着、分离与终端输出回放。开启后关闭窗口时应用保持常驻（Windows 为系统托盘，macOS 为 Dock），点击「退出」或 ⌘Q 会停止后台服务并关闭全部会话。
- 混合帧 IPC：控制面使用 `0x01` JSON 帧，终端流使用 `0x02` 二进制帧，按会话 `Attach` / `Detach` 订阅，兼顾控制面可读性与高频终端输出的性能。
- 布局持久化：`layout.json` 保存窗口尺寸、标签、分屏比例与焦点窗格；重新打开桌面端时自动恢复布局，并重新附着后台的本地／SSH 会话；回放时按输出时的行列数还原，再适配当前窗格尺寸。

### 外观、字体与语言

- 主题皮肤：内置 16 套皮肤（7 套浅色 + 9 套深色），支持跟随系统外观、手动切换与即时预览，包含完整的终端 16 色 ANSI 调色板。
- 终端字体：内置 JetBrains Mono、Fira Code、Source Code Pro 与适合中英文混排的 Maple Mono CN；支持搜索和预览系统等宽字体、自动选择及自定义字体组合；可持久化字号与字体并应用于当前窗口及 Cloud IDE 内嵌终端；终端与字体预览关闭编程连字。
- 界面语言：支持简体中文与 English 实时切换，同步刷新界面、输入框占位提示、连接反馈与应用日志，同时保留用户输入、服务器别名、文件路径、终端原始输出与 AI 回复。
- 界面动效：常用按钮提供悬停、按下与松开反馈，可在「基础设置 → 界面动效」中关闭；开启时跟随系统的减少动态效果偏好。

### 诊断与安全

- 诊断中心：在「系统设置 → 诊断中心」查看本地连接事件、Rust 异常的源文件与行号、上次未正常退出的记录；支持筛选异常、复制或导出报告，以及确认后清空日志。报告使用事件类别，不包含原始错误正文、主机地址、终端输入输出与凭据。每类进程保留两份轮转日志，每份最大 128 KiB。
- 本地凭据加密：连接凭据以 AES-256-GCM 加密保存（`enc:v1:` 格式），在界面数据中脱敏展示；AI 请求上下文脱敏；命令历史与快捷命令密码均加密保存。
- 主机信任：通过 `known_hosts` 校验主机指纹，首次连接与指纹变化均需用户确认。

### 应用更新与发布

- 检查更新：在「系统设置 → 关于与更新」查看当前版本、检查 GitHub 稳定版、查看发布说明或跳过指定版本；启动 1 分钟后首次检查，之后每 2 小时检查一次；自动下载默认关闭，下载支持取消；检查更新以右下角通知卡片显示，不跳转页面，后台检查发现新版本时自动弹出，关闭后本次运行内不再提示该版本。
- 加速镜像：更新设置可开关国内加速镜像并调整内置镜像顺序。开关默认跟随界面语言（简体中文开启、English 关闭），手动切换后跨语言保持；内置 `gh-proxy.com`、`ghfast.top`、`gh-proxy.org`，支持上移／下移或恢复默认顺序。检查与下载始终先直连 GitHub，仅在连接失败、超时、5xx 或 429 时按顺序回退；每个候选独立超时（检查约 10 秒、下载空闲 15 秒），镜像只改写传输地址，清单与安装包仍验证签名、长度与 SHA-256，无效响应会跳过并继续尝试下一个。
- 签名校验：内置 Ed25519 公钥验证更新清单与更新包签名，同时校验文件长度与 SHA-256（更新包上限 256 MiB）；拒绝降级、预发布版本以及非预期仓库或平台的更新。
- 安装流程：安装前检查所有窗口中的任务，存在文件传输、未保存文件或正在执行的相关任务时阻止重启；确认重启前请保存 Cloud IDE 文件并完成传输。重启会中断进程内终端、文件连接与端口转发。
- 支持平台与产物：
  - macOS Apple Silicon / Intel：`.app`、`.dmg`、`.pkg`、`.app.zip`，支持可选的 Developer ID 签名与公证。
  - Windows x64：NSIS 安装包与便携 ZIP。
  - Linux x64 / ARM64：`.deb` 与 AppImage。
- 应用内更新：macOS 通过 `.app.zip` 原位替换，Windows 安装版启动 NSIS 升级向导（便携版从发布页手动更新），Linux AppImage 支持原位更新，DEB 通过包管理器或手动更新。

## 技术栈

| 层次         | 技术                                                           | 版本与说明                                                           |
| ---------- | ------------------------------------------------------------ | --------------------------------------------------------------- |
| 语言与工程      | Rust、Edition 2024、Cargo Workspace                            | `rustc 1.100.1`（`rust-toolchain.toml` 锁定），5 个 crate             |
| 桌面 UI      | GPUI、gpui-kit、gpui-component                                 | `0.3.0` / `1.0.0` / `1.0.0`；自绘终端画布与 `EntityInputHandler` 中文 IME |
| 终端内核       | `alacritty_terminal`                                         | `0.26.0`；通过 `TerminalEngine` trait 隔离，可替换                       |
| 本地 PTY     | `portable-pty`                                               | `0.9.0`；跨平台 PTY，Windows 使用 ConPTY                               |
| SSH / SFTP | `russh`、`russh-sftp`                                         | `0.66.1` / `4.0.0`；纯 Rust 异步实现                                  |
| FTP        | `suppaftp`                                                   | `13.0.0`                                                        |
| 异步与通信      | `tokio`、`async-channel`                                      | `1.x` / `2.5`                                                   |
| HTTP / TLS | `hyper`、`hyper-rustls`、`rustls`                              | `1` / `0.27` / `0.23`（ring）                                     |
| 加密与校验      | `aes-gcm`、`sha2`、`ed25519-dalek`、`base64`                    | AES-256-GCM 本地加密、SHA-256、Ed25519 签名校验                           |
| 序列化        | `serde`、`serde_json`                                         | 协议、配置与布局模型                                                      |
| 终端解析与工具    | `vte`、`regex`、`shell-words`、`pinyin`、`jiff`、`semver`、`which` | `0.15` / `1` / `1` / `0.11` / `1` / `1` / `8`                   |
| 平台适配       | `rustix`、`windows-sys`、`system-configuration`                | Unix / Windows / macOS 平台能力                                     |
| 打包与发布      | `cargo-packager`、GitHub Actions、Node.js 22 脚本                | 多平台产物构建与 Ed25519 更新签名                                           |

## 架构与目录

| 路径                    | 职责                                                                          |
| --------------------- | --------------------------------------------------------------------------- |
| `apps/kun-gpui`       | GPUI 桌面应用：窗口外壳、终端自绘、标签与分屏、连接管理、SFTP、Cloud IDE、设置、更新与 i18n                   |
| `crates/kun-proto`    | 混合帧编解码、IPC 消息与配置 / 布局等共享数据模型                                                |
| `crates/kun-layout`   | 强类型二叉树 Split / Tabs / Pane 布局模型与操作                                          |
| `crates/kun-terminal` | `TerminalEngine` trait、`AlacrittyEngine`、`LocalPty`、终端调色板、Shell 环境探测与退出原因分类 |
| `crates/kun-core`     | 配置与密钥、SSH / 跳板链、SFTP / FTP、端口转发、会话后端与常驻服务、AI 调用、更新校验                        |

运行模型：

- 默认模式下，UI 与核心服务运行在同一进程，调试与本地使用零 IPC 开销。
- 开启「后台会话常驻」后，`KunTerminal --core-daemon <dir>` 启动独立会话服务，UI 通过本机回环 TCP IPC 附着或分离会话，关闭窗口后本地与 SSH 会话继续运行；退出应用时停止后台服务并关闭全部会话，会话服务也会在启动它的 UI 进程异常退出后自动停止。


## 构建与运行

环境要求：

- Rust `1.100.1`（`rust-toolchain.toml` 已锁定，使用 rustup 时自动安装）。
- Node.js 22（仅发布与打包脚本使用）。
- macOS：Xcode Command Line Tools（含 Metal 工具链）。
- Windows x64：MSVC 构建工具与 NASM。
- Linux（Ubuntu 24.04 已验证）：参考以下依赖。

```bash
sudo apt-get install -y clang cmake pkg-config libssl-dev libfontconfig1-dev libfreetype6-dev \
  libwayland-dev libxkbcommon-dev libxkbcommon-x11-dev libx11-xcb-dev libxi-dev libxcb1-dev \
  libxcb-render0-dev libxcb-shape0-dev libxcb-xfixes0-dev libx11-dev libdbus-1-dev libvulkan-dev \
  libasound2-dev libfuse2t64 patchelf desktop-file-utils
```

构建、运行与测试：

```bash
git clone https://github.com/laynotes/KunTerminal.git
cd KunTerminal

cargo run -p kun-gpui                       # 调试运行
cargo build --release --locked -p kun-gpui  # 发布构建
cargo test --locked --workspace -- --test-threads=4
```

打包（非 macOS 需先安装 `cargo install cargo-packager --locked --version 0.11.8`）：

```bash
./scripts/package/macos.sh        # macOS: .app / .dmg / .pkg / .app.zip
./scripts/package/linux.sh        # Linux: .deb / AppImage
./scripts/package/windows.ps1     # Windows: NSIS / ZIP
```

发布流程、更新签名与 GitHub Actions 说明见[打包与发布指南](docs/07-release.md)。

## 文档

- [架构设计](docs/01-architecture.md)：进程模型、Crate 边界、终端内核抽象与安全边界。
- [会话、布局与 IPC](docs/02-session-layout-ipc.md)：会话生命周期、二叉树布局、混合帧协议与常驻服务。
- [技术栈与关键决策](docs/03-tech-stack.md)：依赖版本、关键技术选型与不采用的方案。
- [功能清单](docs/04-feature-checklist.md) 与 [界面交互清单](docs/05-ui-checklist.md)：已实现能力与交互规格。
- [路线图](docs/06-roadmap.md)：后续功能规划。
- [打包、发布与自动更新](docs/07-release.md)：多平台打包、签名公证与更新机制。
- [内置字体说明](apps/kun-gpui/assets/fonts/README.md)：字体版本、来源与许可。

英文文档见 [docs/en](docs/en/01-architecture.md)。

## 许可证

KunTerminal 以 MIT 许可证开源（见 `Cargo.toml`）。内置字体遵循各自的 SIL Open Font License 1.1，详见[内置字体说明](apps/kun-gpui/assets/fonts/README.md)。
