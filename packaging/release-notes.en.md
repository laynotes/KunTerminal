### Menus and shortcuts

- Open **Port Forwarding, Command History, Quick Commands or AI Copilot** directly from Connections, SFTP or Settings. Use the View menu or press `⌘⌥1` through `⌘⌥4` on macOS or `Ctrl+Alt+1` through `Ctrl+Alt+4` on Windows and Linux.
- macOS adds Edit and Window menus and groups About, Check for Updates and Settings under KunTerminal. On Windows and Linux, open Settings from Session and check for updates from Help.
- Open a new window with `⌘N` on macOS or `Ctrl+Shift+N` on Windows and Linux. Use `⌘,` or `Ctrl+,` to open Settings.
- The About dialog lets you copy version information or check for updates without leaving your page. When you adjust the terminal font size, the new size appears briefly in the upper right.

### Connections and terminal tabs

- Connections and the terminal, SFTP, IDE and jump host pickers now prioritize pinned profiles, then favorites, then recent connections. Ties keep their saved order. Drag tied profiles within a group to reorder them.
- Set group colors from the ellipsis or the context menu. The new tab button follows the last tab and stays on the right when tabs overflow.
- On a pinned tab with a single pane, **Close Tab or Pane** unpins the tab on the first press. The Session menu shows the name of the tab you can reopen.
- Choosing Quit from the menu asks for confirmation if SSH sessions are active or the current window has running or queued SFTP transfers. The prompt shows how many sessions are marked as production.

### MCP user switching and activity

- MCP clients can use an authorized switch-user action when opening a terminal, running a quick or one-off command, or switching users in an existing MCP terminal. KunTerminal enters the password over SSH with echo disabled. The client does not need the password.
- Authorize individual single-line commands and standard switch-user actions, or enable **Allow all quick commands (including switch-user)** under Settings → MCP server → Access control. This option is off by default and applies to all shared servers. Strict and Standard ask for confirmation before switching users. Open proceeds automatically.
- The new Activity tab lets you review and clear the last 50 calls since launch. The log excludes command output.

### Before upgrading

- Restarting ends terminal sessions and port forwards. Save files and finish transfers first. For manual upgrades, quit the previous version completely before starting the new one.
- If you use a local MCP client, check that it points to the updated executable and restart its MCP server to load the new parameters.
