# 08 - Using Saved SSH Connections Through MCP

English · [简体中文](../08-mcp-design.md)

KunTerminal gives local AI clients 15 [MCP tools](https://modelcontextprotocol.io/specification/latest/server/tools), plus read-only `resources` and `prompts`. The desktop app handles SSH login. Choose which connections clients can use and when KunTerminal should ask for confirmation.

**Before upgrading**, review existing grants. Shared profiles expose their aliases, host addresses, and ports. If you have not chosen a policy, **Standard** applies, including automatic file and journal reads, recognized read-only commands, and file creation. Select **Strict** before connecting clients if you prefer the previous approval behavior. Save your work, quit the old app, and launch the new version. Point your client at the same executable and restart its MCP server to refresh the tool list.

## Setup

1. Sign in through KunTerminal first. Verify the fingerprints of the target and each jump host. Use a dedicated low-privilege account where possible.
2. In **Settings → MCP server**, turn on **Allow local AI clients** and choose **Copy JSON** or **Copy for Codex**. Access is off by default. Changes take effect immediately.
3. Merge the copied `kunterminal` entry into your client’s `mcpServers` object. For [Codex](https://developers.openai.com/codex/mcp/), update the `[mcp_servers.kunterminal]` section in `config.toml` instead. Restart the client and check the connection count on the same settings page.
4. Choose a connection scope and approval policy as described below. Changes take effect across windows and persist after restart.
5. For `run_action` and user switching, either turn on **Allow all quick commands (including switch-user)** under **Settings → MCP server → Access control**, or choose **More → Allow MCP requests** on individual plain or standard switch-user commands in **Commands**. KunTerminal enters the password over SSH with echo disabled and does not share it with MCP clients.
6. Use the **Activity** tab to review and clear the last 50 calls since launch.

### Connection scope

| Scope | How to set it | What changes |
| --- | --- | --- |
| One or more servers | In **Connections**, select servers and choose **MCP access** above the list or right-click a selected row. Review the targets and confirm the mode. | Only selected SSH profiles change. **Deny** immediately revokes access and clears the individual mode. |
| Filtered list | Choose a group or search, then use the header checkbox to select all and choose **MCP access**. | Hidden profiles and future additions are unaffected. |
| Existing connections | In **Settings → MCP server → Access control**, use **Allow existing SSH connections** or **Clear manual grants**. | Granting preserves individual modes. Clearing grants also resets them. Newly created and duplicated profiles start without a manual grant. |
| Current and future connections | Turn on **Allow all SSH connections** under **Access control**. | Shares all eligible SSH profiles, including future ones. Manual access controls are disabled until you turn this switch off, which restores the original manual grants. |

FTP and demo profiles are excluded. Turning off **Allow all SSH connections** can leave manually shared connections accessible. To stop sharing every server, turn off the switch and choose **Clear manual grants**, or stop the MCP server.

### Approval policy

Choose **Settings → MCP server → Access control → Default policy**. Existing grants follow this policy until you set an individual mode. In **MCP access**, choose **Strict**, **Standard**, or **Open** for the selected connections, or **Use default** to follow the global setting. The MCP badge shows the effective mode. Individual modes remain in effect even when you change the default or enable **Allow all SSH connections**.

| Operation | Strict | Standard (default) | Open |
| --- | --- | --- | --- |
| List servers or directories, check health without journals, open or close an SSH session, read terminal output or close a terminal | Automatic | Automatic | Automatic |
| Read a remote file or service journal | Ask | Automatic | Automatic |
| Write, upload, or download with `overwrite: false` | Ask | Automatic | Automatic |
| Write, upload, or download with `overwrite: true` | Ask | Ask | Automatic |
| Run a recognized read-only command as the SSH user outside an interactive terminal | Ask | Automatic | Automatic |
| Run any other eligible command | Ask | Ask | Automatic |
| Open an interactive terminal, send input, switch users or run a command as a switched user | Ask | Ask | Automatic |

Standard checks the full command and arguments. For example, `uptime` and `df -h /` run automatically as the SSH user outside an interactive terminal. Unknown commands, unrecognized options, shell expansion, pipes, redirection, and chaining require confirmation. A request with `overwrite: true` asks for approval in Standard even if the destination does not yet exist.

Selecting **Open** displays a warning. Choose **Enable open mode** once to allow automatic execution, including shell commands, transfers, and file replacement. All clients with access to the endpoint can run commands as the shared SSH account or as the target user of an authorized switch-user action. Combining a global default of Open with **Allow all SSH connections** extends this to future saved servers. Only use this combination with trusted clients and low-privilege accounts.

All presets retain shared-server and quick-command checks, SSH host fingerprint verification, file path restrictions, size limits, and timeouts. The AI client can still ask for its own approvals. When a connection’s effective policy changes, reopen its reusable sessions and terminals before sending more commands.

## Client configuration

These examples use the default macOS installation path. Use the absolute executable path from KunTerminal and the `--mcp-stdio` argument. Copy the configuration again if you move the app. Keep SSH passwords, private keys, jump host details, and session daemon tokens out of client settings.

### JSON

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

### Codex

KunTerminal’s current Codex configuration allows 300 seconds for a tool call, including time for approval, longer commands, and file transfer. Update older configurations to use this timeout.

```toml
[mcp_servers.kunterminal]
command = "/Applications/KunTerminal.app/Contents/MacOS/KunTerminal"
args = ["--mcp-stdio"]
tool_timeout_sec = 300
```

## Tools

Ask the client to “Check disk usage and Nginx status on the staging gateway.” It calls `list_servers` and passes the returned server ID to `check_server`. Server and action IDs change when the MCP server restarts. List servers again to get fresh IDs.

| Tool | Arguments | Result |
| --- | --- | --- |
| `list_servers` | `{}` | Each entry in `servers` contains `id`, `name`, `host`, `ip`, `port`, `actions` and optional `defaultSwitchActionId`. Each action includes `id`, `name`, `kind` (`command` or `switch_user`) and optional `targetUser`. |
| `check_server` | `serverId`, optional `service`, `services`, `mounts`, `topProcesses`, `journal` | CPU usage, memory, root and extra mount usage, load averages, optional service states, top processes by CPU, and redacted journal lines. |
| `run_action` | `serverId`, `actionId`, optional `terminalId` or `switchActionId` | Regular commands return `exitCode` and `success` by default. Use either `switchActionId` to run as the target user or `terminalId` to run in an existing terminal. A `switch_user` action requires `terminalId`. |
| `exec_command` | `serverId`, `command`, optional `returnOutput`, `sessionId`, `switchActionId` | Runs a one-off command (optionally as the user selected by `switchActionId`) and returns `exitCode`, `success`, `outputStatus`, and optional filtered output (up to 16 KiB). |
| `upload_file` | `serverId`, `localPath`, `remotePath`, optional `overwrite` | Uploads one local file via SFTP and returns `success` and the number of `bytes` transferred. |
| `read_file` | `serverId`, `remotePath`, optional `maxBytes` | Reads one remote UTF-8 text file (16 KiB default, 64 KiB maximum). Rejects symlinks, directories, binary data, and secret paths. |
| `write_file` | `serverId`, `remotePath`, `content`, optional `overwrite` | Creates or replaces one remote text file (up to 64 KiB). New files use mode 0600; replacement needs atomic rename support. |
| `list_files` | `serverId`, optional `path` (`/` default) | Lists one remote directory, up to 500 entries. Read-only; no confirmation. Secret directories are rejected. |
| `download_file` | `serverId`, `remotePath`, `localPath`, optional `overwrite` | Downloads one regular file (up to 64 MiB) to the computer running KunTerminal. |
| `open_session` | `serverId` | Opens a reusable SSH session and returns a `sessionId`. It expires after 15 minutes idle, on close, or when access is revoked. |
| `close_session` | `sessionId` | Closes a session. Returns `closed: false` for unknown or already closed IDs. |
| `open_terminal` | `serverId`, optional `switchActionId` | Opens an interactive PTY shell (optionally switching users on the server) and returns a `terminalId` plus optional `currentUser`. |
| `send_terminal_input` | `terminalId`, `input` | Sends text verbatim without adding a newline and returns redacted output collected for up to 1.5 seconds. |
| `read_terminal_output` | `terminalId` | Reads buffered terminal output without confirmation, capped at 16 KiB. |
| `close_terminal` | `terminalId` | Closes the terminal. Returns `closed`. |

`host` is the saved IP address or domain name and `port` is the SSH port. An IP address can also appear as an alias. For an IP literal, `ip` contains the address. For a domain, `ip` is `null`. Listing performs no DNS lookup or SSH login. It excludes unshared connections, login usernames, passwords, private keys, and jump host chains.

The following examples show tool arguments. Replace the placeholders with IDs from `list_servers`.

### Check Linux health and a service

```json
{ "serverId": "<server-id>", "service": "nginx" }
```

Checks require Linux with `/proc`, `/bin/sh`, `awk`, `sleep`, and `df`. Service checks also need `systemctl`, process checks need `ps`, and journal checks need `journalctl`. `services` and `mounts` accept up to 8 entries each, `topProcesses` up to 20, and journal up to 200 lines per service.

### Extended health checks

`check_server` always returns the basic metrics. Optional arguments are collected by the same read-only command:

- `service`: legacy single service, also reported as `serviceState`. `services` accepts up to 8 systemd units (with or without `.service`) and returns `name` and `state` (`active`, `inactive`, `failed`, `not_found`, and so on) in `services`.
- `mounts`: up to 8 absolute mount points, returned in `disks` as `mount` and `usedPct`. The root filesystem is always reported as `rootDiskUsedPct`.
- `topProcesses`: integer from 1 to 20; returns the busiest processes in `topProcesses` (`pid`, `cpuPct`, `memoryPct`, `name`).
- `journal`: `{ "unit": "nginx", "lines": 50 }`, up to 200 lines per service. KunTerminal filters journal output before returning it in `logs` with `logsTruncated`. Strict requires confirmation for journal queries.

If a probe fails or a requested metric is missing, the call returns an error. A successful journal query with no entries returns an empty `logs` string.

### Read, write, and download files

When the policy requires approval, `read_file`, `write_file`, and `download_file` show full paths in the dialog. Reads show the requested byte limit and return the original text. Writes include a scrollable view of the entire file. Both writes and downloads indicate whether replacement is allowed. `list_files` is read-only and needs no confirmation.

- `read_file` returns up to 16 KiB by default; `maxBytes` accepts 1 to 65536. It rejects symlinks, directories, files containing NUL or invalid UTF-8, and common secret paths. The result contains `size`, `text`, and `truncated`.
- `write_file` accepts up to 64 KiB of text. New files are created through a private temporary file and a rename. Replacement requires `overwrite: true` and the `posix-rename@openssh.com` extension. Secret remote paths are rejected.
- `download_file` requires an absolute local path whose parent exists. Downloads use a temporary file in the destination directory and transfer data in 1 MiB chunks. Replacing a file requires `overwrite: true`. KunTerminal rechecks authorization and the destination before publishing. Cancellation or revocation before publication leaves the original in place. Returns `success` and `bytes`.
- Secret paths (`.ssh`, `.gnupg`, `.aws`, `/proc`, `/dev`, `/sys`, common key suffixes, and others) are rejected before any connection is opened. These rules cannot detect every secret, so check paths yourself.

### Reuse a session

`open_session` opens one independent SSH connection and returns a `sessionId`. Pass it as `exec_command.sessionId` to reuse the connection. The desktop policy still applies to each command. A session ends after 15 minutes idle, on `close_session`, when connection access is revoked, or when the MCP server stops. Unknown IDs return `SESSION_NOT_FOUND`; a revoked or changed server returns `NOT_AVAILABLE` or `AUTHORIZATION_CHANGED`. Sessions are for command execution only and do not share terminal input/output state.

Reusable sessions and interactive terminals share a 16-connection limit. Both expire after 15 minutes of inactivity, including when no client is sending requests. Revoking access or changing the login target invalidates the old IDs. Open a new session or terminal after granting access again.

### Interactive terminal

Strict and Standard ask before `open_terminal` and each `send_terminal_input` call. Open runs both automatically. `read_terminal_output` is read-only. Terminal output is redacted and capped at 16 KiB, with `truncated` and `closed` flags. Prefer `exec_command` whenever a command can do the job, so actions stay auditable. Closing the terminal or stopping the MCP server closes the channel.

### Resources and prompts

The server also advertises `resources` and `prompts`:

- `resources/list` exposes `kunterminal://servers` (the same sanitized JSON as `list_servers`) and `kunterminal://commands` (allowed quick commands). `resources/read` returns these read-only snapshots without connecting or prompting; errors use code `-32002` when the service is disabled or unavailable.
- `prompts/list` exposes one prompt per allowed quick command, with the action ID as `name` and a required `serverId` argument. `prompts/get` returns a message suggesting `run_action` for regular commands or `open_terminal` with `switchActionId` for switch-user actions. Retrieving the prompt does not execute the command. The approval policy applies when the client calls the tool.

### Run a saved quick command

```json
{ "serverId": "<server-id>", "actionId": "<action-id>" }
```

The client selects an action by ID. Regular commands must have a name and fit on one line of up to 4096 UTF-8 bytes without control characters. Shell syntax such as pipes, variables, and chaining is allowed. Strict and Standard display the full command for review when it uses this syntax. The standard switch-user template is the only supported multi-step action. The server needs Bash and a version of `su` that supports `--session-command`. Changing the name, command text, steps or password revokes individual authorization. Use `uptime` on a test server to verify the selected policy.

### Request a one-off command

```json
{ "serverId": "<server-id>", "command": "df -h /", "returnOutput": true }
```

The client supplies one non-interactive command of up to 4096 UTF-8 bytes without control or bidirectional formatting characters. Pipes, redirection, variables, wildcards, chaining, common shells, and `sudo` are passed verbatim. When prompted, check the target, account, and complete command before selecting **Run once**.

`returnOutput` defaults to `true`. KunTerminal filters common secrets and returns up to 16 KiB of combined stdout and stderr without a second prompt. Filtering can miss sensitive data. Set `returnOutput` to `false` to request exit status only.

| `outputStatus` | Meaning |
| --- | --- |
| `shared` | Output is returned in `output`; check `truncated` to see if it was shortened. |
| `empty` | No text was available to return, including when filtering suppressed the output. |
| `not_requested` | The client set `returnOutput` to `false`. |

All statuses mean the command ran. Never retry solely because output is missing. Both command tools mark a nonzero exit code as a tool error. Combined stdout and stderr must stay within 64 KiB, even when requesting status only. Exceeding that limit can leave the result unknown.

**Programs run with the SSH account’s permissions.** They can change the server or send data elsewhere. Output filtering only applies to text returned through MCP.

### Upload a file

```json
{ "serverId": "<server-id>", "localPath": "/tmp/report.txt", "remotePath": "/srv/reports/report.txt", "overwrite": false }
```

- `localPath` refers to the computer running KunTerminal. Use absolute file paths up to 1024 UTF-8 bytes each. The remote POSIX path must have an existing parent directory. Verify the server, both paths, and overwrite setting. KunTerminal sends the contents directly over SFTP, outside MCP messages.
- Use a regular file of at most 64 MiB. KunTerminal rejects symlinks, files with multiple hard links, common secret files, its configuration directory, and recognizable private keys. These checks cannot detect every secret. Never upload credentials.
- `overwrite` defaults to `false`. To replace an existing regular file, request `"overwrite": true`. Strict and Standard ask you to select **Upload and allow overwrite**. The server must support the [OpenSSH atomic rename extension](https://github.com/openssh/openssh-portable/blob/master/PROTOCOL#L2189). KunTerminal checks that the staged file matches the destination owner and group, rejects group- or world-writable destinations, and preserves ordinary permission bits. Other metadata may change.
- KunTerminal rechecks the destination before renaming the private temporary file. Avoid concurrent changes to the destination. Cleanup after cancellation or failure is best effort. An interrupted transfer may leave a `.kunterminal-*.part` file.

## Access and Limits

- Each approval prompt expires after 2 minutes. Checks have a 15-second limit, commands 120 seconds, file transfers 120 seconds, and each terminal input waits for output for about 1.5 seconds at most. The desktop service accepts up to 120 tool calls per minute across clients. It can return `BUSY` while another operation is in progress.
- Turning off the MCP server or quitting KunTerminal stops access. If the app keeps running in the background after you close its windows, checks remain available. Operations that require confirmation cannot run without a window. Automatic operations remain available.
- The client launches the app in [MCP stdio](https://modelcontextprotocol.io/specification/latest/basic/transports/stdio) bridge mode. Persistent background sessions are optional. The desktop app uses a separate loopback TCP port and random token recorded in `run/mcp.json` under the configuration directory. The interface cannot control existing terminals or accept host fingerprints.
- Local processes under your OS account that can read this endpoint file share the same permissions. Enable access only for trusted clients. Limit any separate file, shell, and desktop permissions. Clients may send server details, file paths, commands, and tool results to cloud models.
- KunTerminal rechecks authorization after approval, before execution, during file transfers, around session reuse and terminal input, and before returning results. By default, commands use independent non-interactive SSH channels and skip configured login commands, terminal aliases, user switching and automatic port forwarding. Commands with `switchActionId` or `terminalId` use a terminal and follow the selected approval policy.
- The MCP settings page keeps the time, tool, target display name, status, duration, and a short summary (quick command name, command text, service name, or file paths) for the last 50 calls in memory. Output text is not stored. This history clears when the app exits.

## Troubleshooting

| Symptom or error | What to do |
| --- | --- |
| `APP_UNAVAILABLE` / `MCP_DISABLED` | Check the desktop app, MCP switch, executable path, and user configuration directory. Restart the client if tools are missing after an update. |
| Empty list or `NOT_AVAILABLE` | Check connection and action permissions, then list servers again. A changed target, account, or jump host chain may require fresh authorization. |
| `HOST_KEY_REQUIRED` | Verify the target and jump host fingerprints in the desktop app. The AI cannot accept them for you. |
| `DENIED` / `APPROVAL_EXPIRED` | The request did not receive the required approval and will not run. |
| `DESTINATION_EXISTS` / `DESTINATION_CHANGED` | Inspect the existing file before choosing another path or explicitly requesting replacement. |
| `SENSITIVE_REMOTE_PATH` | The path matches a secret directory or key-file rule and was rejected. |
| `NOT_FOUND` / `NOT_TEXT` / `FILE_TOO_LARGE` | The remote file does not exist, is not UTF-8 text, or exceeds the size limit. |
| `SESSION_LIMIT` | Close an unused session or terminal with `close_session` or `close_terminal`. |
| `CHECK_FAILED` / `INVALID_CHECK_RESULT` | Check the remote utilities, account permissions, and requested mounts or services. |
| `SESSION_NOT_FOUND` / `TERMINAL_NOT_FOUND` / `TERMINAL_CLOSED` | The session or terminal expired, closed, or never existed. Open a new one. |
| `UNSAFE_DESTINATION_PERMISSIONS` / `ATOMIC_REPLACE_UNSUPPORTED` | Choose a new filename. Replacement requires compatible permissions, ownership, and server support for atomic rename. |
| `ACTION_RESULT_UNKNOWN` / `UPLOAD_RESULT_UNKNOWN` / disconnect | Check the remote state manually before retrying. Cancellation or disconnection cannot roll back a command or file replacement already sent. |
| `BUSY` / `RATE_LIMITED` | Wait for the current operation to finish or reduce the call rate. |

See [protocol and tools](../../crates/kun-core/src/mcp/protocol.rs), [authorization and dispatch](../../crates/kun-core/src/mcp.rs), [approval policy](../../crates/kun-core/src/mcp/policy.rs), [local IPC](../../crates/kun-core/src/mcp/ipc.rs), [SSH execution and terminal](../../crates/kun-core/src/ssh/mcp.rs), [SFTP uploads](../../crates/kun-core/src/mcp/upload.rs), [file operations](../../crates/kun-core/src/mcp/files.rs), and [desktop approval](../../apps/kun-gpui/src/app/mcp.rs).
