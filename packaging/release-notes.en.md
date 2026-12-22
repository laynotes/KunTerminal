### Local MCP server and access control

- **Connect local AI clients to saved SSH profiles over MCP.** Turn on **Allow local AI clients** under **Settings → MCP server** (off by default) and copy the JSON or Codex TOML snippet (`--mcp-stdio`). SSH passwords, private keys and jump host details stay out of client settings.
- Includes **15 MCP tools** (plus read-only `resources` and `prompts`): server listing and extended Linux health checks (CPU, memory, mount points, top processes, systemd units and redacted journal logs), enabled quick commands (`run_action`), one-off commands (`exec_command`), SFTP file read/write/list/upload/download, reusable SSH sessions and interactive PTY terminals.
- Configure sharing scope and approval policies per connection or globally. Select profiles in **Connections** (or right-click) to choose **Strict**, **Standard** (default), **Open**, **Use default** or **Deny**, and manage the global default, bulk grants and **Allow all SSH connections** under **Access control**.

### Connections table refinements

- Added a dedicated resizable **Tags** column right after **Name / Host** (toggleable in Table settings) to group **PROD**, **MCP**, group and bastion badges together, keeping aliases and hostnames cleanly left-aligned.
- Removed per-row favorite and pin buttons (still available in the batch toolbar and context menu), replaced Connect/Disconnect text buttons with Play/Power icon buttons, centered the **Actions** header and tightened default column widths to avoid unnecessary horizontal scrolling.
- Select-all and batch actions now apply only to currently filtered and searched rows.

### Alias sync and command history

- Enabled command aliases now sync automatically after switching users (`su`, `sudo -i`, etc.) with compacted switch-user output echoes.
- Internal shell setup and alias sync scripts are excluded from shared command history.

### Before upgrading

- Restarting ends existing terminal sessions and port forwards. Save your files and finish transfers first. For manual upgrades, quit the previous app completely before launching the new version so the background service updates too.
- If you use local MCP clients, make sure they point to the updated executable and restart their MCP server to refresh the tool list.
