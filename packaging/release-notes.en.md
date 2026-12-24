### Local AI commands run in the background by default

- In local terminals, AI Copilot now runs built-in commands in a separate background shell. Commands and output appear in the AI panel, leaving the terminal free for you to use.
- At the start of each task, Copilot uses the directory reported by the terminal via OSC 7. If that directory is unavailable, it usually falls back to your home directory. Check the path on the approval card or in the run details. **Changing directories while a request awaits approval leaves the task’s working directory unchanged.**
- To see commands and output in the terminal, choose **Current foreground terminal (PTY)** from the permission menu below the input. Both channels start a fresh shell for each command. Directory and environment changes last for that command only. Foreground CMD accepts one line at a time.

### Execution targets and cancellation

- Copilot no longer falls back to your computer when no server is selected in Cloud IDE, a terminal disconnects or the original session is replaced. You can still ask questions without an execution target.
- The local background channel supports shell commands only. Built-in file tools, server checks and saved user switches still require a saved SSH connection and the background SSH channel.
- Stopping a local background command or reaching the 120-second timeout also stops child processes in the same group. You can cancel while Copilot collects the last output, even after the parent shell exits.

### Output and terminal replay

- Copilot redacts standard output and error output separately to prevent sensitive values in long lines from appearing when the streams interleave. Fixed truncation of long multibyte text and missing output when the last line has no newline.
- Foreground commands that use `exit` or `exec` leave the current shell running. When a log contains old terminal markers, Copilot waits for the current command to finish before reporting its result.
- Fixed a possible crash when replaying terminal sessions containing multibyte characters. Improved PowerShell exit code reporting and the display of CMD output delivered in multiple chunks on Windows.
