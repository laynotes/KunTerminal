### Confirmation dialogs and operation feedback

- Confirmation dialogs now match the app theme and slide gently into the center of the window. Long content scrolls while the action buttons stay visible. Deletions, history clearing and permission grants highlight the risks involved.
- Check the target terminal and production label before running a command. Command and multiline paste previews use a monospace font, and an ellipsis marks each truncated line in paste previews.
- Quit and update dialogs list affected sessions or tasks. Closing files shows which files have unsaved changes, and reloading warns that unsaved edits will be lost. Fixed a file permission message that appeared in Chinese in the English interface.
- Cancel gets initial focus, so pressing Enter or `Esc` immediately dismisses the dialog without running the action. Requesting quit again while a dialog is open no longer bypasses session and file transfer safeguards.
- Connection migration messages for template downloads, imports, undo and exports now match the theme and disappear after 30 seconds. Import results and the undo option remain available.
