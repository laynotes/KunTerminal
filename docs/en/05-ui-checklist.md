# 05 - UI and Interaction Checklist

English · [简体中文](../05-ui-checklist.md)

This checklist defines layout specs and key interaction constraints for the desktop app; all items below are covered in the current implementation.

## 1. Layout Specs

| Area | Spec |
| --- | --- |
| macOS title bar | `38px` tall, `--canvas` background with `1px --line` bottom border, integrated with system traffic lights |
| Windows / Linux title bar | `TitleBar` embeds the menu bar and minimize / maximize / close buttons; menu clicks stay clickable without dragging the window |
| Left navigation bar | `56px` wide, `--sidebar` background; entries for connection manager, terminal, SFTP, Cloud IDE, and system settings |
| Terminal tab bar | `36px` tall, active tab highlighted with a top `2px --primary` border |
| Terminal canvas | `--canvas` background, full 16-color ANSI palette, cell-by-cell CJK wide-character alignment |
| Right drawer | Quick commands `360px`, AI Copilot `380px`; port forwarding and command history share the right space |
| Status bar | Follows the current split; collapses secondary metrics in narrow windows |
| Cloud IDE | `260px` file tree, multi-tab editor, embedded SSH terminal; regions collapse and dividers drag |
| Settings page | Left category navigation, themes shown as cards, a Quick Actions tab for history recording, alias application, and keyboard shortcuts, and dedicated tabs for AI config and assets |
| Bottom console | Collapsible communication monitor console on non-terminal / IDE pages |

## 2. Key Interactions

- **Title-bar menus and shortcuts**: menu items and shortcuts share one set of Actions scoped to the current window; terminal-only items (split / search / clear / close and reopen tab / drawers) are disabled outside the terminal page with visibly faded labels like macOS, font size fades the same way where no terminal is visible, and View checks the open drawer; all platforms share the top-level menus Session / Terminal / View / Help / About: Help holds Check for Updates (opens a bottom-right update notification without leaving the current page; background checks raise the same notification and closing it quiets that version for the session) and Diagnostics, while About holds About KunTerminal (jumps to Settings > About & updates) and Quit KunTerminal; macOS renders the same menus in the native system menu bar and Windows / Linux render them inside the custom title bar; menu labels refresh after language switches; menu-bar buttons prevent window dragging on press.
- **AI Copilot**: chat and tasks have separate entries; generation can be stopped; attachments can be removed individually; task cards clearly distinguish waiting-for-confirmation, running, paused, and finished states.
- **Cloud IDE**: editor tabs show the current path, unsaved, and saving states; collapsing the sidebar or terminal does not end the SSH session; the terminal keeps running after being collapsed.
- **Quick command drawer**: independent search, collapsible groups, list with command previews; the new form includes group, title, description, and multi-line content; run, copy, hide, and delete entries are clearly distinguishable.
- **Settings and AI configuration**: theme cards distinguish common settings; the AI provider form clearly shows the currently selected provider, key input, and save result; skills, docs, and host memory are managed in dedicated tabs.
- **SFTP file operations**: create, rename, and delete live in compact toolbars and context menus; dialogs consistently initialize focus, confirm, and cancel paths; delete previews show names and counts; danger colors remain readable in both light and dark themes.
- **Terminal search**: unified toolbar style with search box, previous / next, and close; match state, shortcuts, and focus are clear; link hover and click gestures are consistent.
- **Right panel scrolling**: when a panel expands a delete confirmation, group, or task output, the current operation is shown automatically; when content is already visible, manual scroll position is preserved; canceling an action prefers retaining the original position.
- **Forward rules**: the create / edit dialog offers three direction segments: Local (-L) / Remote (-R) / Reverse SOCKS5; Reverse SOCKS5 shows only the server listen host and port (default `127.0.0.1:1080`), hides local targets and the browser option, and rejects non-loopback binding inline; rule cards show a `SOCKS5` badge with `listen address → this device's network` and the menu offers "Copy proxy command".
- **Result toasts**: new group, save, connection test, and similar results auto-dismiss after 5 seconds; a new toast in the same position restarts the timer; confirm dialogs, task progress, and input hints requiring correction stay visible.
- **Update and mirror settings**: the update settings card contains automatic check, automatic download, and release-mirror switches; when mirrors are on it lists the built-in mirror order with move up / move down controls and a "Restore default order" action, saving changes to `updates.json` immediately.
- **Status hint colors**: success-style hints (update ready / no updates, AI task completion, command switch success, history exit code 0) use the active skin's accent color (`accent_text`, paired with `primary_soft` when a tinted background is needed); errors use `error_text` and warnings use `warning_text`, avoiding isolated green that clashes with the theme; update and session badge dots on the left navigation also use `accent_text` rather than a red alert dot.
- **Buttons and motion**: common buttons provide hover, press, and release feedback; icon scaling does not change the clickable area; can be disabled under "General → Interface motion", and follows the system "reduce motion" preference when enabled.

## 3. Verification Scope

- Light / dark themes verified in GPUI test windows at `1180 × 785` and `660 × 440`.
- Mock sessions and test files verify Copilot newline submit, IDE terminal collapse/expand, quick command filtering, SFTP delete dialog cancel, and terminal search.
- Right panel regression tests cover delete confirmation in the middle and at the end of long lists, cancel rollback, group expansion, new commands and interactive steps, AI task output, and action buttons.
- Forward rule deletion, port conflict suggestions, and dialog bottom buttons checked in a `400px`-tall window.
