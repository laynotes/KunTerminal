### Title-bar menus and shortcuts

- All platforms share five top-level menus — **Session / Terminal / View / Help / About**: macOS renders them in the native system menu bar, while Windows and Linux embed them in the custom title bar with minimize, maximize, and close buttons.
- Unified shortcuts: new local terminal tab `⌘T` / `Ctrl+T`, quick connect `⌘P` / `Ctrl+P`, close tab or pane `⌘W` / `Ctrl+W`, reopen closed tab `⌘⇧T` / `Ctrl+Shift+T`, split left/right `⌘D` / `Ctrl+Shift+D`, split up/down `⌘⇧D` / `Ctrl+Shift+E`, terminal search `⌘F` / `Ctrl+F`, clear terminal buffer `⌘K` / `Ctrl+Shift+K`, increase / decrease / reset font size `⌘=` / `⌘-` / `⌘0` (`Ctrl+` equivalents on Windows / Linux), and quit `⌘Q` / `Ctrl+Q`.
- The View menu toggles **Port Forwarding, Command History, Quick Commands, and AI Copilot** drawers and shows their checked state; Help provides **Check for Updates** and **Diagnostics**; About opens **About KunTerminal** and Quit.
- Menu items and shortcuts share one set of actions; terminal-only items are automatically disabled and faded on non-terminal pages, and menu labels refresh when the interface language changes.
- A new **Shortcuts** page in Settings groups bindings by Session / Terminal / View; click a shortcut and press a new chord to rebind it, changes are saved to `config.json` and take effect immediately, conflicts are reported, individual or all shortcuts can be reset to defaults, and `Esc` cancels recording.

### Update notifications and release mirrors

- Check for Updates now appears as a **bottom-right notification card** instead of jumping to Settings; background checks raise the same notification when a new version is found, and it can be closed with the close button, `Esc`, or by clicking the backdrop; closing it hides that version for the rest of the current run.
- Automatic checks run **once, one minute after startup, and then every 2 hours**; manual checks can show versions you previously skipped. Update settings still control automatic checks and automatic downloads.
- A new **Release mirrors** switch follows the interface language by default (on for Simplified Chinese, off for English) and keeps an explicit choice across language switches; when enabled, built-in mirror order can be adjusted or restored to defaults under "About & Updates → Update settings", stored in `updates.json`.
- Three mirrors are built in: `gh-proxy.com`, `ghfast.top`, and `gh-proxy.org`. Checks and downloads always try GitHub first and fall back in order only on connection failures, timeouts, 5xx, or 429; 401/403/404, signature or verification failures, and user cancellation do not fall back.
- Mirrors only rewrite the transport URL and never change the canonical GitHub URL in the manifest; manifests and packages still pass signature, length, and SHA-256 verification with the built-in key, and invalid mirror responses are skipped in favor of the next candidate. Each candidate has its own timeout (about 10 seconds for checks, 15 seconds idle for downloads), and redirects are limited to the active mirror and its declared aliases.
- Release notes follow the interface language: English UI shows English release notes, `latest.json` adds `notes_en`, and older manifests fall back to Chinese automatically.

### Theme colors and UI polish

- Success-style hints now follow the active theme accent color, fixing fixed green in "Update verified, ready to install", "No updates available", completed AI tasks, switch-user / quick command success, history exit code 0, and similar notices.
- Update and session badge dots in the left sidebar use the theme accent color instead of a fixed red alert dot; tinted highlights pair it with the theme's soft primary color.
- Fixed native macOS menus showing terminal-only items and font-size controls as clickable outside the terminal page; they are now properly disabled and dimmed.

### AI and platform fixes

- Fixed the **Antigravity CLI** auto-update window popping up on Windows: `agy` processes launched by the app set `AGY_CLI_DISABLE_AUTO_UPDATE=true`, while running it manually in a terminal still updates normally.
- Local CLI model discovery now loads **on demand**: startup only scans install paths and config files, and subprocesses such as `agy models` and `ollama list` run when opening the model picker or AI settings, reducing startup wait.

### Installation

- Installers are provided for macOS (Apple Silicon, Intel), Windows x64, and Linux x64.
- Save files and finish transfers before upgrading. Restarting may interrupt terminal sessions and port forwarding.
