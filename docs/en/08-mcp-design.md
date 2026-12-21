# 08 - Using Saved SSH Connections Through MCP

English · [简体中文](../08-mcp-design.md)

KunTerminal provides three [MCP tools](https://modelcontextprotocol.io/specification/latest/server/tools) for local AI clients. The desktop app handles SSH login. Clients can list shared servers, check Linux system health, and request permission to run fixed quick commands you have explicitly enabled.

## Setup

1. Sign in to the target server through KunTerminal first. Verify the host fingerprints of the target and every jump host. A dedicated low-privilege account is recommended.
2. In **Settings → MCP server**, turn on **Allow local AI clients** and select **Copy JSON** or **Copy for Codex**. Access is off by default. Changes take effect immediately.
3. For [Codex](https://developers.openai.com/codex/mcp/), merge the copied TOML section into `config.toml`. For JSON, merge the `kunterminal` entry into the client’s existing `mcpServers` configuration. If the client has separate fields for the executable and arguments, use the absolute path from the copied configuration and `--mcp-stdio`. Reload the client, then check the connection count on the same settings page.
4. In **Connections**, right-click a saved SSH connection and choose **MCP access → Allow**. For multiple selections, open **More**. Choose **Deny** to revoke access. New and duplicated connections are private by default.
5. To enable an action, save a **Plain** command in **Commands**, open its **More** menu, and choose **Allow MCP requests**. Clients can then request that command on **any shared server**. Each run requires separate approval on your desktop. Choose **Revoke MCP access** in the same menu to withdraw permission.

This example uses the default macOS installation path. Use the actual path from the configuration you copied in KunTerminal.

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

Keep SSH passwords, private keys, jump host details, and session daemon tokens out of the client configuration. If you move the app, copy the configuration again.

## Example

Ask the AI client to “Check disk usage and Nginx status on the staging gateway.” The client calls `list_servers` and passes the returned server ID to `check_server`. Server and action IDs change when the MCP server restarts. Call `list_servers` again to get fresh IDs.

| Tool | Arguments | Result |
| --- | --- | --- |
| `list_servers` | Empty object | Each entry in `servers` contains `id`, `name`, and `actions`. Each action has an `id` and a `name`. |
| `check_server` | `serverId` and optional `service` | CPU usage, total and available physical memory (KiB), memory usage percentage, root filesystem usage percentage, 1-, 5-, and 15-minute load averages, and optional service status |
| `run_action` | `serverId` and `actionId` | Runs after local approval and returns `exitCode` and `success`. A nonzero exit code marks the tool call as an error. |

These examples show arguments for the two calls. Replace the placeholders in angle brackets with IDs from `list_servers`.

```json
{ "serverId": "<server-id>", "service": "nginx" }
```

```json
{ "serverId": "<server-id>", "actionId": "<action-id>" }
```

- Health checks require Linux with `/proc`, `/bin/sh`, `awk`, `sleep`, and `df`. Service checks also require systemd. Check one service per call. The `.service` suffix is optional.
- Only named, fixed, single-line commands are eligible. Try `/usr/bin/true` on a test server to verify approval. Command text is limited to 512 bytes and may contain ASCII letters, digits, spaces, and `/_-.+@`. Interactive steps, password steps, variable substitution, pipes, and command chaining are unsupported. Changing the name or command text requires fresh authorization.
- The approval dialog shows the actual target, account, and full command. Approval times out after 45 seconds. Checks have a 15-second limit and actions have a 30-second execution limit. If the client supports tool timeouts, allow at least 80 seconds for calls that require approval.
- Turning off the MCP server or quitting the app stops access. If the app keeps running in the background after you close its windows, checks remain available. Action requests are denied when no window is available for approval.

## Security Boundaries

- External clients use [MCP stdio](https://modelcontextprotocol.io/specification/latest/basic/transports/stdio) to launch the same executable in bridge mode. Persistent background sessions are optional. Internally, the desktop app uses a dedicated ephemeral loopback TCP port and a random token. Endpoint details are in `run/mcp.json` under the configuration directory. This interface cannot control existing terminals or accept host fingerprints.
- Local processes running under the same OS account that can read the endpoint file share the same permissions. Enable access only for trusted clients. Restrict any additional file, shell, or desktop control permissions separately. MCP cannot prevent an AI from using those other channels to access local configuration or control the desktop.
- Targets and actions come from locally saved settings. The desktop app rechecks authorization after approval, before sending the command, and before returning a successful result. It uses a separate non-interactive SSH channel and skips login commands, terminal aliases, user switching, and automatic port forwarding.
- Clients may send visible names and tool results to cloud models. Keep sensitive information out of names and commands. The command rules catch only some common risks. Review what a script actually does before approving it. Combined stdout and stderr are capped at 16 KiB per call. Neither stream is returned verbatim.
- The MCP settings page keeps the time, tool, target display name, and result code for the last 50 calls in memory. This history clears when the app exits. Across all clients, the desktop service accepts up to 60 tool calls per minute and handles one action request at a time.

## Troubleshooting

| Symptom or error | What to do |
| --- | --- |
| `APP_UNAVAILABLE` / `MCP_DISABLED` | Check that the desktop app is running, the MCP server is enabled, and the executable path is correct. Verify that the client and app use the same user configuration directory. |
| Empty list or `NOT_AVAILABLE` | Check connection and command permissions, then list servers again. Changing the target, account, or jump host chain may require fresh authorization. |
| `HOST_KEY_REQUIRED` | Independently verify the target and jump host fingerprints in the desktop app. The AI cannot accept them for you. |
| `DENIED` / `APPROVAL_EXPIRED` | The request was not approved. The action will not run. |
| `ACTION_RESULT_UNKNOWN` / disconnected call | Check the actual state manually before retrying. The remote action may already have run. Cancellation or disconnection cannot roll back an operation already sent. |
| `BUSY` / `RATE_LIMITED` | Wait for the current operation to finish or reduce the call rate. |

For implementation details, see [protocol and tools](../../crates/kun-core/src/mcp/protocol.rs), [authorization](../../crates/kun-core/src/mcp.rs), [local IPC](../../crates/kun-core/src/mcp/ipc.rs), [SSH execution](../../crates/kun-core/src/ssh/mcp.rs), and [desktop approval](../../apps/kun-gpui/src/app/mcp.rs).
