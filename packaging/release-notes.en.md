### Connection import / export and multi-client migration

- Export connections to KunTerminal JSON and import from KunTerminal JSON, OpenSSH `ssh_config`, Xshell `.xsh` files or folders, and Termius JSON; imports deduplicate entries while preserving groups and jump-host relationships.
- Passwords and key passphrases are never exported or imported; add credentials in the connection editor after migration.

### Cloud IDE: image preview, Markdown rendering, and performance

- Added read-only preview for remote images (PNG / JPEG / GIF / WebP / BMP / TIFF / ICO, up to 8 MiB) alongside a Markdown rendered preview with source toggle, and enabled `syntect` syntax highlighting support.
- Markdown preview now uses the full available width with compact side padding and refined headings, code blocks, tables, inline code, and blockquotes; unfenced directory trees and command runs keep their line breaks and indentation, and virtualized scrolling is restored to avoid lag on long documents.
- The file tree uses virtualized rows for smoother expansion and scrolling in large directories, and right-clicking directory rows, the empty-folder hint, or blank root space offers New File and New Folder directly.

### Unified context menus and selection-to-AI actions

- Source editor, Markdown preview, and terminal context menus now use theme-matched custom menus with consistent icon-plus-label alignment and a uniform minimum width; a new "AI Assistant" item attaches the current selection to the AI panel with automatic redaction.
- The source editor menu combines Cut / Copy / Paste / Select All with "AI Assistant" instead of the OS-native dark menu; Markdown preview supports selecting text to copy, Select All, and sending selections to AI; the terminal menu adds Select All.

### SSH terminal path links, echo fallback, and visual polish

- Hold `Cmd` / `Ctrl` and click a file path or `path:line[:column]` reference in an SSH terminal to open it in Cloud IDE at the exact line and column.
- Improved echo-only fallback when OSC 133 / 633 command blocks are unavailable: reconstructs multi-line continuation commands and handles inline cursor edits (backspace, left/right movement, insert/delete, clear line) for more accurate history and command capture.
- The sidebar bottom skin toggle now matches light and dark sidebar backgrounds and blends icon colors on hover without a gray box or orange tint, and an MIT `LICENSE` file is included.
