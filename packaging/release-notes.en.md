### Connection migration center and CSV / Excel import

- New Settings › Connection migration page detects local Xshell, OpenSSH, FinalShell, MobaXterm, SecureCRT, Tabby, and WindTerm sessions; preview rows, pick connections, skip / overwrite / copy duplicates, and keep, merge, or clear groups.
- Added CSV / Excel (`.csv` / `.xlsx`) import with a downloadable template; a `jump_host` column links jump hosts by name. Imports and exports never include passwords or key passphrases, and everything runs locally.
- Export to KunTerminal JSON, OpenSSH config, Termius JSON, Xshell, FinalShell, MobaXterm, SecureCRT, Tabby, and WindTerm; choose a group scope and view connection / group / jump counts and format capability notes; scoped exports include out-of-scope jump hosts so jump links are preserved.
- Automatic pre-import backup with one-click undo; undo restores only connections and groups without touching other settings. New "Recently imported" and "Needs credentials" filters help locate new connections, and the credentials badge clears once credentials are supplied.

### Cloud IDE terminal path links and themed details

- Improved Ctrl/Cmd-click path handling in SSH terminals: relative and `~` paths are probed and shallow-searched on the remote even when the shell does not report cwd; missing files and permission errors are distinguished, and permission errors offer to switch file identity and retry.
- Path expansion uses the terminal session user's home directory; file identity is inferred from the actual terminal user, and the original file opens automatically after a successful identity switch.
- Warning / success prompts and other components now follow the active skin palette, so toasts match the theme.

### Connection migration and IDE fixes

- Fixed duplicate connections when multiple hosts share the same OpenSSH `ProxyJump` host.
- Fixed scoped exports dropping jump hosts outside the selected group.
- Fixed a stale pending terminal path opening after a later identity switch when the retry prompt was cancelled.
- Fixed "Needs credentials" badges staying on overwritten connections after credentials were supplied.
- Moved source detection to the background so opening the settings page does not stall; template downloads no longer overwrite an existing template.
- Bash / Zsh shell integration setup now erases the echoed setup line so it leaves no scrollback; the confirmation dialog copy is simpler.
- Aligned connection and migration menu icons and labels and polished IDE file tree rows; menus now close reliably on action, Escape, and main-tab switches.
