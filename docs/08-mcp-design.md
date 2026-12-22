# 08 - 通过 MCP 使用已保存的 SSH 连接

简体中文 · [English](en/08-mcp-design.md)

KunTerminal 通过 15 个 [MCP 工具](https://modelcontextprotocol.io/specification/latest/server/tools) 向本机 AI 客户端提供 SSH 和 SFTP 能力。桌面应用负责登录、核验主机指纹和执行操作。在「连接管理」中选择要共享的服务器和每台服务器的 MCP 模式。模式决定哪些操作需要你确认。

**从三工具版本升级时**，请先检查已共享的连接。新版会向本机 MCP 客户端提供这些连接的别名、目标地址和端口。若不想分享某个地址，请先撤销该连接的 MCP 访问。桌面应用和客户端的启动命令都要指向新版程序。保存工作后退出旧版，启动新版，再重启客户端的 MCP 服务以刷新工具列表。

## 接入

1. 先在 KunTerminal 中正常登录目标服务器，核对目标和每一跳的主机指纹。建议使用专用低权限账号。
2. 在「系统设置 → MCP 服务」开启「允许本机 AI 客户端接入」，按客户端选择「复制 JSON」或「复制 Codex 配置」。默认关闭，切换立即生效。
3. 使用 [Codex](https://developers.openai.com/codex/mcp/) 时，把复制的 TOML 段合并到 `config.toml`。使用 JSON 时，将 `kunterminal` 条目合并到客户端现有的 `mcpServers` 中。若客户端要求单独填写程序与参数，使用复制内容里的绝对路径和 `--mcp-stdio`。重载客户端后，可在同一设置页查看当前连接数。
4. 在「系统设置 → MCP 服务 → 访问控制」选择全局默认模式，在「连接管理」勾选服务器并设置「MCP 访问」。设置会保存到本机，并立即同步到其他窗口。
5. 如需复用已保存的操作，可在「系统设置 → MCP 服务 → 访问控制」开启「全部允许快捷命令（含切换用户）」，或在「快捷命令」中打开普通命令或标准「切换用户」命令的更多菜单选择「允许 MCP 调用」。启用后，该命令可用于所有已共享服务器，同一菜单可以撤销。桌面端通过 SSH 无回显输入切换用户密码，密码不会发送给 MCP 客户端。
6. MCP 设置页分为「服务与访问」与「调用日志」两个标签页，最近 50 条调用记录独立展示并支持一键清空。

### 共享范围

- 在「连接管理」勾选一台或多台服务器，点击列表上方的「MCP 访问」。也可以右键单台服务器或已选中的行。选择模式后核对目标并确认，选择「禁止」会立即撤销授权并清除独立模式。
- 表头复选框可全选或取消全选当前列表。要批量设置某个分组，先在左侧选中分组，再全选。搜索条件仍然生效，隐藏的连接和以后加入的服务器不受影响。
- **手动授权**。点击「授权当前全部」可一次性共享当前所有可用的 SSH 连接。已有的独立模式会保留。「撤销手动授权」清空手动范围和独立模式。
- **全部允许 SSH 连接**。此开关默认关闭。开启后现有和新增 SSH 连接均可访问，手动范围保留但暂时不能编辑。关闭后恢复手动范围。如果之前使用过「授权当前全部」，还需点击「撤销手动授权」才能清空之前的选择。FTP 和演示连接不参与共享。

### MCP 模式

「跟随全局」使用「系统设置 → MCP 服务 → 访问控制 → 全局默认模式」。以前已授权且未指定模式的连接会沿用此设置。也可单独选择「严格」「标准」或「放开」。连接列表的 MCP 标签显示实际模式。更改全局默认模式或开启「全部允许 SSH 连接」都不会覆盖独立模式。例如，将生产服务器设为「严格」、测试服务器设为「放开」后，更改全局默认模式对这两台都没有影响。

| 操作 | 严格 | 标准（默认） | 放开 |
| --- | --- | --- | --- |
| 列出服务器、查看基本健康指标、列目录、打开可复用 SSH 会话 | 自动 | 自动 | 自动 |
| 读取日志或文件、以登录账号在交互终端外执行可识别的常规查询命令 | 确认 | 自动 | 自动 |
| 写入、上传、下载新文件（未要求覆盖） | 确认 | 自动 | 自动 |
| 请求覆盖文件、打开交互终端、向终端输入、切换用户或以切换后的用户执行命令 | 确认 | 确认 | 自动 |
| 修改系统、含复杂 Shell 语法或无法判定风险的命令 | 确认 | 确认 | 自动 |

标准档对快捷命令和临时命令使用相同规则。例如在交互终端外使用 SSH 登录账号时，`uptime`、`df -h /`、`ls -lah /srv` 和 `systemctl is-active nginx` 可直接执行。重启服务、未知程序、管道、重定向和组合命令需要确认。文件操作默认 `overwrite: false`，同名文件存在时直接报告冲突。标准档请求 `overwrite: true` 时即使目标尚不存在也会确认。

**升级提示**。没有保存过限制程度的配置采用标准档，现有共享连接同样生效。需要沿用原先逐次确认的用户请选择「严格」。连接的实际模式变化后，需重新打开该连接的 MCP 会话和终端。

**放开档**。选择时会提示一次风险。启用后，同一系统用户下的本机 MCP 客户端可用共享的 SSH 账号执行命令、读写文件、传输本机文件和操作终端。若已授权切换用户，客户端还可自动以目标用户身份执行命令。仅在客户端可信时开启，尤其注意同时开启「全部允许 SSH 连接」的影响。放开档仍检查共享范围、主机指纹、文件路径和大小，覆盖仍需显式指定 `overwrite: true`。AI 客户端自身的审批设置独立生效。

### 客户端配置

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

使用 Codex 时，复制的配置采用 TOML 格式，为本机确认、较长的命令执行和文件传输预留时间。

```toml
[mcp_servers.kunterminal]
command = "/Applications/KunTerminal.app/Contents/MacOS/KunTerminal"
args = ["--mcp-stdio"]
tool_timeout_sec = 300
```

不要将 SSH 密码、私钥、跳板机信息或后台会话令牌写入客户端配置。将应用移动到其他位置后重新复制配置。

## 使用示例

在 AI 客户端中输入「检查预发布网关的磁盘和 Nginx 状态」。客户端先调用 `list_servers`，再将返回的服务器 ID 传给 `check_server`。服务器和动作 ID 在 MCP 服务重启后会变化，需要重新列举。

| 工具 | 参数 | 返回内容 |
| --- | --- | --- |
| `list_servers` | 空对象 | `servers` 中每项含 `id`、`name`、`host`、`ip`、`port`、`actions` 及可选的 `defaultSwitchActionId`。每个动作含 `id`、`name`、`kind`（`command` 或 `switch_user`）及可选的 `targetUser` |
| `check_server` | `serverId`，可选 `service`、`services`、`mounts`、`topProcesses`、`journal` | CPU 使用率、内存、根分区与额外挂载点使用率、负载；可选的服务状态、按 CPU 排序的进程，以及经脱敏的服务日志（严格档读取日志需确认） |
| `run_action` | `serverId`、`actionId`，可选 `terminalId` 或 `switchActionId` | 普通命令默认返回 `exitCode` 和 `success`。可指定 `switchActionId` 切换用户后执行，或指定 `terminalId` 在已有终端中执行，两者互斥。直接调用切换用户命令时必须指定 `terminalId` |
| `exec_command` | `serverId`、`command`，可选 `returnOutput`、`sessionId`、`switchActionId` | 运行单条临时命令（可传 `switchActionId` 切换到目标用户后执行）。返回退出码、成败、`outputStatus` 和可选的输出（最多 16 KiB） |
| `upload_file` | `serverId`、`localPath`、`remotePath` 和可选的 `overwrite` | 通过 SFTP 上传，返回 `success` 和字节数 `bytes` |
| `read_file` | `serverId`、`remotePath`，可选 `maxBytes` | 读取远端 UTF-8 文本文件，默认 16 KiB，上限 64 KiB；拒绝符号链接、目录、二进制与敏感路径 |
| `write_file` | `serverId`、`remotePath`、`content` 和可选的 `overwrite` | 写入或替换远端文本文件（最多 64 KiB）。新文件权限 0600，覆盖需服务端支持原子重命名 |
| `list_files` | `serverId`，可选 `path`（默认 `/`） | 只读列出一个远端目录，最多 500 项；无需确认，拒绝敏感目录 |
| `download_file` | `serverId`、`remotePath`、`localPath` 和可选的 `overwrite` | 下载普通文件（最多 64 MiB）到运行 KunTerminal 的电脑 |
| `open_session` | `serverId` | 打开一个可复用的 SSH 会话，返回 `sessionId`；15 分钟空闲、关闭或授权撤销后失效 |
| `close_session` | `sessionId` | 关闭会话，返回 `closed`；未知或已关闭时返回 `false` |
| `open_terminal` | `serverId`，可选 `switchActionId` | 打开一个交互式 PTY shell（可指定已授权的切换用户命令），返回 `terminalId` 与可选 `currentUser` |
| `send_terminal_input` | `terminalId`、`input` | 按当前预设原样发送（不自动追加换行），返回随后约 1.5 秒内的脱敏输出 |
| `read_terminal_output` | `terminalId` | 读取终端缓冲输出，无需确认，最多 16 KiB |
| `close_terminal` | `terminalId` | 关闭终端，返回 `closed` |

`host` 为保存的 IP 地址或域名，`port` 为实际 SSH 端口。使用 IP 作为别名时可直接显示。使用域名时 `ip` 为 `null`，列举服务器不会解析 DNS 或尝试 SSH 登录。未共享连接、登录用户名、密码、私钥和跳板链均不在列表中。

下面是工具参数示例，使用时请替换尖括号中的 ID。

```json
{ "serverId": "<server-id>", "service": "nginx" }
```

```json
{ "serverId": "<server-id>", "actionId": "<action-id>" }
```

### 临时命令

```json
{ "serverId": "<server-id>", "command": "df -h /", "returnOutput": true }
```

- 出现确认框时，请核对目标、完整命令和输出范围。命令默认以 SSH 登录账号运行，指定 `switchActionId` 时以对应的目标用户运行。请先核实程序本身会造成的修改或数据外发。命令检查不能替代权限隔离。
- 支持单行、非交互命令，最多 4096 个 UTF-8 字节；不接受控制字符或双向文本控制符。严格和标准档下，涉及管道、重定向、变量、通配符、串联和常见 Shell 的命令会触发确认。确认框会提示命令可能包含凭据或敏感内容，但这只是提示，不能替代人工核对。
- `returnOutput` 默认开启。将合并标准输出和错误输出，先过滤常见敏感内容，再截取最多 16 KiB 随结果返回。脱敏可能有遗漏，请确认前了解程序可能输出的内容。可设置 `returnOutput: false` 仅请求退出状态。
- `outputStatus` 为 `shared` 时附带 `output` 和 `truncated`；没有可返回文本返回 `empty`，只要求退出状态时返回 `not_requested`。这些状态都表示命令已经执行，请勿因缺少输出重复执行。

### 健康检查扩展

`check_server` 的基础指标始终返回。可选参数各自独立，全部在同一个只读命令中采集，不逐项弹窗：

- `service`：兼容旧版的单个服务，额外作为 `serviceState` 返回。`services` 最多 8 个 systemd 单元，可省略 `.service` 后缀，结果在 `services` 数组中返回 `name` 和 `state`（如 `active`、`inactive`、`failed`、`not_found`）。
- `mounts`：最多 8 个绝对挂载点，结果在 `disks` 数组中返回 `mount` 和 `usedPct`。根分区始终在 `rootDiskUsedPct` 中返回。
- `topProcesses`：1 到 20 之间的整数，按 CPU 返回 `topProcesses`（`pid`、`cpuPct`、`memoryPct`、`name`）。
- `journal`：`{ "unit": "nginx", "lines": 50 }`，每个服务最多 200 行。严格档读取日志需要确认，返回前按与命令输出相同的规则脱敏，结果在 `logs` 和 `logsTruncated` 中。

检查工具不可用、执行失败或缺少请求的指标时会返回错误。日志读取成功但没有记录时，`logs` 为空字符串。

### 文件读取、写入与下载

文件操作按当前预设执行。需要确认时，应用会显示完整远端路径。读取时显示请求的字节上限，返回文件开头的原文。写入时可滚动查看完整内容，写入和下载都会明确是否允许覆盖。`list_files` 是只读操作，不需要确认。

- `read_file` 默认最多返回 16 KiB，`maxBytes` 可在 1 到 65536 之间设置。拒绝符号链接、目录、包含 NUL 或非 UTF-8 的文件，以及常见敏感路径。返回 `size`、`text` 和 `truncated`。
- `write_file` 内容上限 64 KiB（`content` 为字符串）。新文件通过私有临时文件和重命名创建；`overwrite: true` 才允许替换已有文件，要求服务端支持 `posix-rename@openssh.com`。拒绝敏感远端路径。
- `download_file` 目标为本机绝对路径，父目录需已存在。下载按 1 MiB 分块写入同目录临时文件，默认不覆盖已有文件。最终替换前会核对授权和目标状态。取消、撤权或目标发生变化时，尚未提交的内容不会替换原文件。返回 `success` 和 `bytes`。
- 敏感路径（`.ssh`、`.gnupg`、`.aws`、`/proc`、`/dev`、`/sys`、常见密钥后缀等）在打开连接前即被拒绝；无法识别所有敏感文件，请自行核对路径。

### 会话复用

`open_session` 建立一条独立 SSH 连接并返回 `sessionId`。把它传给 `exec_command.sessionId` 可省去重复连接。每次命令仍会检查共享范围和当前预设。会话在以下情况失效并断开：空闲超过 15 分钟、调用 `close_session`、连接授权被撤销或 MCP 服务停止。未知会话返回 `SESSION_NOT_FOUND`；`serverId` 或授权已变化返回 `NOT_AVAILABLE` / `AUTHORIZATION_CHANGED`。会话只用于命令执行，不复用终端的输入输出状态。

可复用 SSH 会话和交互式终端合计最多 16 个。两者空闲 15 分钟后自动回收，即使客户端没有继续发送请求也会清理。撤销连接授权或更换登录目标后，旧 ID 立即失效，重新授权后请重新打开会话或终端。

### 交互式终端

严格和标准档在 `open_terminal` 及每次 `send_terminal_input` 时确认。`read_terminal_output` 只读无确认。终端输出在返回前脱敏并截断到 16 KiB，`truncated` 标明是否截断，`closed` 标明 shell 是否已结束。交互式终端用于必须交互的场景，能使用 `exec_command` 完成的操作优先使用命令，便于审计。关闭终端或 MCP 服务停止时通道随即关闭。

### 资源与提示

除工具外，服务声明 `resources` 和 `prompts` 能力：

- `resources/list` 返回 `kunterminal://servers`（与 `list_servers` 相同的已脱敏 JSON）和 `kunterminal://commands`（已授权快捷命令列表）。`resources/read` 读取这些只读快照，不触发连接或确认；服务未启用或无权限时返回错误码 `-32002`。
- `prompts/list` 为每个已授权快捷命令生成一个提示，`name` 为动作 ID，`arguments` 要求 `serverId`。`prompts/get` 返回一条提示消息，普通命令提示调用 `run_action`，切换用户提示调用带 `switchActionId` 的 `open_terminal`。获取提示不会执行命令。真正调用时才会应用限制程度。

### 文件上传

```json
{ "serverId": "<server-id>", "localPath": "/tmp/report.txt", "remotePath": "/srv/reports/report.txt", "overwrite": false }
```

- 本机路径指运行 KunTerminal 的电脑。两个路径均需是绝对文件路径，各自最多 1024 个 UTF-8 字节。远端使用 POSIX 路径，父目录需已存在。如果触发确认，应用会展示两个路径及覆盖意图。文件内容直接通过 SFTP 发送，不放入 MCP 消息。
- 单文件上限 64 MiB，仅限普通文件。拒绝符号链接、多个硬链接、常见密钥路径、KunTerminal 配置和可识别的私钥文件。并非所有敏感文件都能自动识别。
- 默认 `overwrite: false`。上传先在目标目录创建私有临时文件，检查完成后重命名。明确请求覆盖已有文件时，要求服务端支持 [OpenSSH 原子重命名扩展](https://github.com/openssh/openssh-portable/blob/master/PROTOCOL#L2189)。目标必须是普通文件，不能允许组或其他用户写入。属主或属组信息不匹配时停止。替换时保留普通权限位，其他元数据不保证继承。请避免其他程序同时修改目标。
- 失败或取消时会尝试清理临时文件，断网或应用被强制结束可能留下 `.kunterminal-*.part` 文件。

### 限制

- 健康检查需要 Linux 的 `/proc`、`/bin/sh`、`awk`、`sleep` 和 `df`；服务检查另需 `systemctl`，进程检查另需 `ps`，日志检查另需 `journalctl`。`services` 与 `mounts` 各最多 8 项，进程最多 20 项，日志每个服务最多 200 行。
- 普通快捷命令需有名称，正文限单行、最多 4096 个 UTF-8 字节，不含控制字符。可使用管道、变量等 Shell 语法。多步命令仅支持标准「切换用户」模板，远端需要 Bash 和支持 `--session-command` 的 `su`。单独授权的命令修改名称、正文、步骤或密码后需要重新授权。
- 每次确认限时 2 分钟。健康检查限时 15 秒，命令执行限时 120 秒，文件传输限时 120 秒，交互式终端单次输入等待输出最多约 1.5 秒。建议将客户端工具超时设为 300 秒，旧版配置请重新复制或更新 `tool_timeout_sec`。
- 关闭服务或退出应用停止接入。仅关闭窗口时，若应用仍在后台运行，检查仍可用。没有可用窗口时，需要确认的请求会被拒绝。

## 安全边界

- 外部接入使用 [MCP stdio](https://modelcontextprotocol.io/specification/latest/basic/transports/stdio)。客户端启动同一程序的桥接模式，无需开启后台会话常驻。桌面端内部使用独立的回环 TCP 临时端口和随机令牌，端点位于配置目录的 `run/mcp.json`。该接口无法操作已有终端或接受主机指纹。
- 同一系统用户下能读取该端点的本机进程共享同一授权范围。请只对可信客户端开启服务。若 AI 还有本机文件、Shell 或界面控制能力，请另外限制这些权限。MCP 无法阻止它通过其他途径访问本地配置或操作桌面。
- 目标只能来自本地授权配置。桌面端在批准后、执行前、文件读写/传输期间、会话复用与终端输入前后、以及回传结果前复查授权。命令默认使用独立的非交互 SSH 通道，不自动运行登录命令、加载终端别名、切换用户或启动端口转发。指定 `switchActionId` 或 `terminalId` 时通过交互式终端执行，遵循当前审批模式。
- 客户端可能将地址、端口、文件路径、命令和工具结果发送给云端模型。不要在名称或命令中包含敏感信息。每次 SSH 命令的标准输出与错误输出合计上限为 64 KiB，超限时可能无法确认最终执行结果。
- MCP 设置页在内存中保留最近 50 次调用的时间、工具、目标显示名称、状态、耗时和操作摘要（快捷命令名称、命令正文、服务名或文件路径），退出后清除。整个桌面服务每分钟最多接受 120 次工具调用，同一时间只显示一个审批窗口。

## 常见问题

| 现象或错误码 | 处理方式 |
| --- | --- |
| `APP_UNAVAILABLE` / `MCP_DISABLED` | 检查桌面应用、服务开关和程序路径。确认客户端和应用使用同一用户配置目录。 |
| 空列表或 `NOT_AVAILABLE` | 检查连接与命令的授权，重新列举。修改目标、账号或跳板链后可能需要重新授权。 |
| `HOST_KEY_REQUIRED` | 在桌面应用中独立核对目标及跳板指纹。AI 无法代为接受。 |
| `DENIED` / `APPROVAL_EXPIRED` | 本次未获批准，不会执行。 |
| `DESTINATION_EXISTS` / `DESTINATION_CHANGED` | 目标已存在或在传输期间变化。先核对目标内容，再选择其他路径或明确申请覆盖。 |
| `SENSITIVE_REMOTE_PATH` | 路径命中敏感目录或密钥文件名规则，已被拒绝。 |
| `NOT_FOUND` / `NOT_TEXT` / `FILE_TOO_LARGE` | 远端文件不存在、不是 UTF-8 文本，或超过大小限制。 |
| `SESSION_LIMIT` | 请先调用 `close_session` 或 `close_terminal` 关闭闲置连接。 |
| `CHECK_FAILED` / `INVALID_CHECK_RESULT` | 检查远端工具是否可用、账号权限和请求的挂载点或服务。 |
| `SESSION_NOT_FOUND` / `TERMINAL_NOT_FOUND` / `TERMINAL_CLOSED` | 会话或终端已过期、关闭或从未存在，请重新打开。 |
| `ATOMIC_REPLACE_UNSUPPORTED` / `UNSAFE_DESTINATION_PERMISSIONS` | 服务端不支持安全替换或文件权限不匹配。请改用新文件名。 |
| `ACTION_RESULT_UNKNOWN` / `UPLOAD_RESULT_UNKNOWN` / 调用断开 | 远端可能已经执行，先人工核查实际状态。取消或断开不会回滚已经发送的操作。 |
| `BUSY` / `RATE_LIMITED` | 等待当前操作结束或降低调用频率。 |

实现入口见[协议与工具](../crates/kun-core/src/mcp/protocol.rs)、[授权与工具分发](../crates/kun-core/src/mcp.rs)、[本机通信](../crates/kun-core/src/mcp/ipc.rs)、[会话管理](../crates/kun-core/src/mcp/live.rs)、[限制程度](../crates/kun-core/src/mcp/policy.rs)、[SSH 执行器与终端](../crates/kun-core/src/ssh/mcp.rs)、[SFTP 上传](../crates/kun-core/src/mcp/upload.rs)、[文件读写](../crates/kun-core/src/mcp/files.rs)和[桌面确认](../apps/kun-gpui/src/app/mcp.rs)。
