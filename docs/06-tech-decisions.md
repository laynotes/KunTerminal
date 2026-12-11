# 06 - 技术决策清单

本文记录已实际核验的 Crate 版本与当前阶段锁定决策。

## 决策表

| 领域 | 选择与锁定版本 | 状态 | 原因 |
|---|---|---|---|
| UI 框架 | `gpui-kit = "0.13.0"`（内含 `gpui-pre = "0.3.16"`、`gpui-base = "0.13.0"`、`gpui-component = "0.13.0"`、`gpui-kit-assets = "0.13.0"`） | **已锁定** | 通过单一入口稳定依赖 Zed GPUI 快照，附带完整 `EntityInputHandler`（IME）、Lucide SVG 图标集与通用表单/表格组件 |
| UI 组件策略 | `gpui-component` 基础控件 + 自绘外壳/终端/分屏 | **已锁定** | 避免重复造轮子（带 IME 输入框/表格/弹窗），同时终端画布、36px Tab 与 56px 侧栏保留 100% 原型样式控制权 |
| 进程模型 | `SessionBackend` trait（M1 同进程，M3 演进为 `kun-core` daemon） | **已锁定** | M1–M2 降低调试阻力快速做出主力本地终端，M3 无缝切换常驻保活 daemon |
| Workspace 分包 | 5 个核心 crate：`kun-proto`、`kun-layout`、`kun-terminal`、`kun-core`、`kun-gpui` | **已锁定** | 防止初期过度拆包造成跨 crate 修改阻力；待 SSH/SFTP/AI 体量增长后再按需拆分 |
| IPC 协议 | 混合帧（`0x01` 控制面 JSON + `0x02` 二进制终端流）over Unix socket / Windows named pipe | **已锁定** | 兼顾控制面可读性与高频终端流零 JSON 转义性能 |
| 终端内核 | `alacritty_terminal = "0.26.0"`（封装在 `TerminalEngine` trait 后） | **M1 已锁定** | 纯 Rust 零 Zig/C 构建链痛点，三平台开箱编译，与 GPUI 生态最契合 |
| 本地 PTY | `portable-pty = "0.9.0"` | **已锁定** | 跨 macOS / Linux / Windows ConPTY，MIT 协议，行为稳定 |
| SSH / SFTP | `russh = "0.66.1"` + `russh-sftp = "4.0.0"` | **M3/M4 候选已核验** | 纯 Rust 异步实现，crates.io 版本已验证可用 |
| 配置与加密 | `serde` / `serde_json` + `aes-gcm` + `base64` | **已锁定** | 100% 兼容旧版 `config.json` 与 `enc:v1:` `.secret.key` 格式 |
| AI 编排 | 全 Rust（M5 落地 `kun-core::ai` / `kun-ai`） | **已确定** | 去掉 Go sidecar；复用旧 Prompt、脱敏规则与 `waiting_confirm` 安全流 |

## 终端内核后续演进评估（保留可替换边界）

M1 先采用 `alacritty_terminal 0.26.0` 快速打通日常可用终端，不把时间消耗在复杂跨平台 Zig 构建链上。通过 `kun_terminal::TerminalEngine` trait 隔离后，未来若强需求 **Kitty 图形协议 / Sixel**：
1. 首选评估 **`wezterm-term`**（纯 Rust、MIT 许可、内置图形协议支持）。
2. 备选评估 **`libghostty-vt`**（仅 VT 状态机，不绑定整套 Ghostty 桌面壳）。

## 不采用项

- 不 fork herdr-app / herdr-core，不使用其 layout / IPC schema。
- 不以 ZeeTerm 或任何 GPL 桌面客户端作为代码基础。
- 不在 M1 引入 WebView / Electron 兜底或保留 Go sidecar。

## 本机环境实测记录（2026-12-11）

- 工具链：通过 `rust-toolchain.toml` 锁定 `rustc 1.100.1` / `cargo 1.100.1`（Edition 2024；`gpui-pre-macros 0.3.16` 使用了稳定的 `str::trim_prefix`，1.98.1 会报 E0658）。
- 已核验可用 crates：`gpui = "0.3.0"`、`gpui-pre = "0.3.16"`、`gpui-kit = "0.13.0"`、`gpui-component = "0.13.0"`、`gpui-base = "0.13.0"`、`alacritty_terminal = "0.26.0"`、`portable-pty = "0.9.0"`、`russh = "0.66.1"`、`russh-sftp = "4.0.0"`。
- 已确认兼容细节：旧 `config.json` 使用 `openAIBaseURL` 等非标准大小写与 `enc:v1:` AES-256-GCM 密文，已全部纳入 `kun-proto` 与 `kun-core` 规范。
