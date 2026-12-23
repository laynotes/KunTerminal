### Multi-strategy user switching

- Switch-user commands now support three strategies: **Direct su** (`su - root` or `su - <user>` in a single hop without redundant nested `su`), **Via root** (`su - root → su - <user>` for passwordless or locked service accounts), and **sudo** (`sudo -i` / `sudo -iu <user>`, supporting both `NOPASSWD` and no-echo password entry).
- New switch-user forms default to direct `root` switching with a live command preview, one-click “Use root”, and a toggle between saved password and passwordless `sudo`. Existing 2-step and 3-step `su` commands and encrypted passwords stay compatible automatically.
- The status-bar switch menu avoids repeating target usernames already in the title, marks `sudo` entries, and marks the current confirmed user as Active to prevent nested shells. Terminal echo compaction, command cards, and MCP approval dialogs all show the exact strategy summary.

### Scoped quick commands and aliases

- Quick commands, switch-user commands, and command aliases now share a unified three-level scope (**Server only > Group shared > Global**) and shell-type filtering (`Bash/Zsh`, `PowerShell`, `cmd`).
- The Commands drawer organizes entries automatically by the focused terminal context (Current server, Group shared, Global commands, and Built-in commands), showing only applicable items by default with a **Show all** toggle for cross-scope and cross-shell management.
- Legacy custom command groups whose names match an existing server group automatically migrate into that server group, removing duplicate group management. Renaming or deleting server groups and deleting servers cascade cleanly to scoped commands and aliases.
- Aliases can share names across different scopes and merge by precedence (**Server only > Group shared > Global**) when injected, with clear badges when a broader alias is overridden. Edits sync only to matching active sessions.
- The status-bar switch menu, connection login-command picker, and MCP action lists, prompts, and authorization checks strictly filter by target server scope, ordered by precedence with optional `shells` metadata.

### Shell- and OS-aware built-in commands

- Built-in commands stay global and dynamically adapt to the focused terminal's actual shell and OS: Linux (`free -h`, `ss -tlnp`, `journalctl`, `systemctl`), macOS (`vm_stat`, `lsof`), PowerShell (`Get-Location`, `Get-PSDrive`, `Get-NetTCPConnection`, `Get-Process`), and cmd.

### Before upgrading

- Restarting ends terminal sessions and port forwards. Save files and finish transfers first. For manual upgrades, quit the previous version completely before starting the new one.
- Legacy command groups matching an existing server group name are automatically mapped to that server group on load, while other commands stay in Global commands. Saved switch-user passwords are preserved automatically.
- Changing a command's scope, switch strategy, target user, or password revokes prior MCP approval until confirmed again.
