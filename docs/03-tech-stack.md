# 03 - 技术栈与关键决策

简体中文 · [English](en/03-tech-stack.md)

## 1. 技术栈总览

| 领域 | 技术 | 版本 | 说明 |
| --- | --- | --- | --- |
| 语言与工程 | Rust、Edition 2024、Cargo Workspace | `1.100.1` | `rust-toolchain.toml` 锁定工具链，5 个 crate |
| 桌面 UI | `gpui`、`gpui-kit`、`gpui-component` | `0.3.0` / `1.0.0` / `1.0.0` | 窗口、控件与自绘终端画布 |
| 终端内核 | `alacritty_terminal` | `0.26.0` | VT 状态机、回滚缓冲、选区与搜索 |
| 本地 PTY | `portable-pty` | `0.9.0` | 跨平台 PTY，Windows 使用 ConPTY |
| SSH / SFTP | `russh`、`russh-sftp` | `0.66.1` / `4.0.0` | 纯 Rust 异步 SSH 与 SFTP |
| FTP | `suppaftp` | `13.0.0` | 目录浏览、文件操作与传输 |
| 异步与通信 | `tokio`、`async-channel` | `1.x` / `2.5` | 运行时、任务与通道 |
| HTTP / TLS | `hyper`、`hyper-rustls`、`rustls` | `1` / `0.27` / `0.23` | AI 请求与更新下载，`ring` 加密后端 |
| 加密与校验 | `aes-gcm`、`sha2`、`ed25519-dalek`、`base64` | `0.10` / `0.10` / `3` / `0.22` | 本地加密、摘要与签名验证 |
| 序列化 | `serde`、`serde_json` | `1` / `1` | 协议、配置与布局 |
| 解析与工具 | `vte`、`regex`、`shell-words`、`pinyin`、`jiff`、`semver`、`which` | 见表内版本 | 终端序列解析、脱敏、拼音搜索、时间与版本处理 |
| 平台适配 | `rustix`、`windows-sys`、`system-configuration` | — | Unix / Windows / macOS 平台能力 |
| 打包与发布 | `cargo-packager`、GitHub Actions、Node.js 22 脚本 | `0.11.8` | 多平台产物与签名更新清单 |

## 2. 关键决策

### 2.1 UI：GPUI + gpui-kit

- 通过 `gpui-kit 1.0.0` 统一使用官方 `gpui 0.3.0`，并复用通用输入框、表格、弹窗与图标组件。
- 终端画布、标签栏、分屏与拖拽区域自绘，保留对交互和渲染性能的完全控制。
- 不使用 Electron / WebView，避免额外运行时与 WebView 差异。

### 2.2 终端内核：可替换抽象

- M1 形态采用 `alacritty_terminal`，纯 Rust、跨平台构建简单。
- 通过 `TerminalEngine` trait 隔离 UI 与 VT 状态机。
- 若未来需要 Sixel / Kitty 图形协议，优先评估 `wezterm-term`，其次评估 `libghostty-vt`。

### 2.3 会话与 IPC

- 默认同进程，降低日常使用与调试复杂度；后台常驻为可选能力。
- 后台服务使用回环 TCP + 单实例文件锁 + 随机令牌，跨平台统一；不依赖平台特定 socket 路径。
- 控制面使用 JSON 便于调试，终端流使用二进制帧避免高频转义开销。
- 终端输出缓冲上限 2 MiB，按 64 KiB 分块并附带序号，支持重新附着回放。

### 2.4 安全与加密

- 连接凭据、快捷命令密码等使用 AES-256-GCM 加密保存，密文格式为 `enc:v1:` + Base64(`12 字节随机 nonce || 密文与认证标签`)。
- 本地密钥保存在配置目录 `.secret.key`（32 字节随机密钥，Unix 权限 `0600`）。
- 返回界面的配置对象先经过脱敏处理；AI 请求前对上下文执行敏感信息替换。
- 主机指纹保存在 `known_hosts`，未知主机或指纹变化均需用户确认。
- AI 本地 CLI 调用使用参数数组与标准输入传递内容，不拼接 Shell 字符串，并配置超时与子进程回收。

### 2.5 自动更新

- 内置 Ed25519 公钥验证更新清单与更新包签名。
- 校验更新包大小与 SHA-256，限制最大 256 MiB，拒绝降级、预发布版本与意外仓库 / 平台。
- 安装前检查所有窗口的任务与未保存状态，确认后重启。

### 2.6 字体与主题

- 内置字体使用原始 TTF 并按 SIL Open Font License 1.1 授权，编译时嵌入可执行文件。
- 主题包含 7 套浅色与 9 套深色皮肤，每套提供完整 16 色 ANSI 调色板，支持跟随系统外观。

## 3. 不采用的方案

- 不引入 Electron、WebView 或外部 sidecar 进程。
- 不以 GPL 项目作为代码基础。
- 不在当前阶段引入数据库；配置、布局与历史均使用本地文件持久化。
