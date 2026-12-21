# 08 - 通过 MCP 使用已保存的 SSH 连接

简体中文 · [English](en/08-mcp-design.md)

KunTerminal 向本机 AI 客户端提供三个 [MCP 工具](https://modelcontextprotocol.io/specification/latest/server/tools)。桌面应用负责 SSH 登录。客户端只能列出已共享的服务器、查询 Linux 运行状态和申请执行已授权的固定快捷命令。

## 接入

1. 先在 KunTerminal 中正常登录目标服务器，核对目标和每一跳的主机指纹。建议使用专用低权限账号。
2. 在「系统设置 → MCP 服务」开启「允许本机 AI 客户端接入」，按客户端选择「复制 JSON」或「复制 Codex 配置」。默认关闭，切换立即生效。
3. 使用 [Codex](https://developers.openai.com/codex/mcp/) 时，把复制的 TOML 段合并到 `config.toml`。使用 JSON 时，将 `kunterminal` 条目合并到客户端现有的 `mcpServers` 中。若客户端要求单独填写程序与参数，使用复制内容里的绝对路径和 `--mcp-stdio`。重载客户端后，可在同一设置页查看当前连接数。
4. 在连接管理中右键已保存的 SSH 连接，选择「MCP 访问 → 允许」。多选时从「更多」进入。选择「禁止」即可撤销。新建、复制的连接默认不共享。
5. 如需执行操作，在「快捷命令」中保存普通命令，再打开该命令的更多菜单，选择「允许 MCP 调用」。这会让客户端在**所有已共享服务器**上申请执行这条命令。每次都需本机单独批准。可从同一菜单撤销。

例如，macOS 默认安装位置对应的客户端配置如下。实际路径以应用内复制的配置为准。

```json
{
  "mcpServers": {
    "kunterminal": {
      "command": "/Applications/KunTerminal.app/Contents/MacOS/KunTerminal",
      "args": ["--mcp-stdio"]
    }
  }
}
```

不要将 SSH 密码、私钥、跳板机信息或后台会话令牌写入客户端配置。将应用移动到其他位置后重新复制配置。

## 使用示例

在 AI 客户端中输入「检查预发布网关的磁盘和 Nginx 状态」。客户端先调用 `list_servers`，再将返回的服务器 ID 传给 `check_server`。服务器和动作 ID 在 MCP 服务重启后会变化，需要重新列举。

| 工具 | 参数 | 返回内容 |
| --- | --- | --- |
| `list_servers` | 空对象 | `servers` 中每项含 `id`、`name`、`actions`，每个动作含 `id` 和 `name` |
| `check_server` | `serverId` 和可选的 `service` | CPU 使用率、物理内存总量和可用量（KiB）、内存使用率、根分区使用率、1 / 5 / 15 分钟负载及可选的服务状态 |
| `run_action` | `serverId` 和 `actionId` | 本机确认后执行，返回 `exitCode` 和 `success`。非零退出码标记为工具错误 |

以下是两次工具调用的参数示例。尖括号内的内容需替换为列举结果中的 ID。

```json
{ "serverId": "<server-id>", "service": "nginx" }
```

```json
{ "serverId": "<server-id>", "actionId": "<action-id>" }
```

- 健康检查需要 Linux 的 `/proc`、`/bin/sh`、`awk`、`sleep` 和 `df`。可选的服务检查另需 systemd。一次仅检查一个服务，可省略 `.service` 后缀。
- 只能授权已命名的单行固定命令。例如在测试机上可先用 `/usr/bin/true` 验证审批。正文最多 512 字节，可用 ASCII 字母、数字、空格和 `/_-.+@`。不支持交互步骤、密码步骤、变量替换、管道或命令拼接。修改名称或正文后需重新授权。
- 审批窗口显示真实目标、账号和完整命令。等待确认最多 45 秒，检查最多 15 秒，动作执行最多 30 秒。若客户端有工具超时设置，建议给需要审批的调用预留至少 80 秒。
- 关闭服务或退出应用停止接入。仅关闭窗口时，若应用仍在后台运行，检查仍可用。没有可用窗口时，执行申请会被拒绝。

## 安全边界

- 外部接入使用 [MCP stdio](https://modelcontextprotocol.io/specification/latest/basic/transports/stdio)。客户端启动同一程序的桥接模式，无需开启后台会话常驻。桌面端内部使用独立的回环 TCP 临时端口和随机令牌，端点位于配置目录的 `run/mcp.json`。该接口无法操作已有终端或接受主机指纹。
- 同一系统用户下能读取该端点的本机进程共享同一授权范围。请只对可信客户端开启服务。若 AI 还有本机文件、Shell 或界面控制能力，请另外限制这些权限。MCP 无法阻止它通过其他途径访问本地配置或操作桌面。
- 目标和动作都来自本地保存的配置。桌面端在批准后、发送命令前和返回成功结果前复查授权。使用独立的非交互 SSH 通道，不执行登录命令、终端别名、用户切换或自动端口转发。
- 客户端可以将公开名称和工具结果发送给云端模型。不要在名称或命令中包含敏感信息。命令规则只能拦截部分常见风险，批准前还应核对脚本实际作用。每次标准输出与错误输出合计上限为 16 KiB，均不回传原文。
- MCP 设置页在内存中保留最近 50 次调用的时间、工具、目标显示名称和结果码，退出后清除。整个桌面服务每分钟最多接受 60 次工具调用，同时只处理一个动作申请。

## 常见问题

| 现象或错误码 | 处理方式 |
| --- | --- |
| `APP_UNAVAILABLE` / `MCP_DISABLED` | 检查桌面应用、服务开关和程序路径。确认客户端和应用使用同一用户配置目录。 |
| 空列表或 `NOT_AVAILABLE` | 检查连接与命令的授权，重新列举。修改目标、账号或跳板链后可能需要重新授权。 |
| `HOST_KEY_REQUIRED` | 在桌面应用中独立核对目标及跳板指纹。AI 无法代为接受。 |
| `DENIED` / `APPROVAL_EXPIRED` | 本次未获批准，不会执行。 |
| `ACTION_RESULT_UNKNOWN` / 调用断开 | 远端可能已经执行，先人工核查实际状态。取消或断开不会回滚已经发送的操作。 |
| `BUSY` / `RATE_LIMITED` | 等待当前操作结束或降低调用频率。 |

实现入口见[协议与工具](../crates/kun-core/src/mcp/protocol.rs)、[授权](../crates/kun-core/src/mcp.rs)、[本机通信](../crates/kun-core/src/mcp/ipc.rs)、[SSH 执行器](../crates/kun-core/src/ssh/mcp.rs)和[桌面确认](../apps/kun-gpui/src/app/mcp.rs)。
