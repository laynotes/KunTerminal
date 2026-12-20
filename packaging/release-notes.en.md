### Quick command aliases

- The Commands panel adds an **Aliases** tab: define aliases for common commands (for example `ll → ls -l`), choose the shells they apply to (Bash/Zsh, PowerShell, cmd), enable or disable them, edit, duplicate or delete entries, and preview the exact script that will be injected.
- New local, SSH and IDE terminals automatically receive aliases after their first prompt. Saving, editing or deleting an alias also syncs all open sessions without reconnecting.
- Aliases apply only to the current shell session; `~/.zshrc`, `$PROFILE` and the registry are never modified. Existing definitions in the shell are not overridden, and nested shells do not inherit aliases.
- Injection runs silently: the command and its echo are hidden, nothing is added to command history or blocks, and SSH login commands wait for alias injection to finish before running.

### Background session service and system tray

- New **Background session service** mode (off by default): local and SSH sessions stay alive in a separate session service. Closing the window keeps the app in the system tray (the Dock on macOS), so you can reopen it and replay output at any time.
- The tray menu offers **Open window** and **Quit**; quitting stops the background service and closes every session. The service follows the UI process lifetime and cleans up sessions and runtime files when the UI exits or crashes.
- The app now runs as a single instance; launching it again focuses the existing window. The Windows application icon has been updated.

### Diagnostics center

- The diagnostics event list now uses severity colors, shows full timestamps (`YYYY-MM-DD HH:MM:SS`), source locations and panic causes, and keeps the header, summary, actions and filters fixed while only the event list scrolls.

### Installation

- Installers are provided for macOS (Apple Silicon, Intel), Windows x64, and Linux x64 / ARM64.
- Save files and finish transfers before upgrading. Restarting may interrupt terminal sessions and port forwarding.
