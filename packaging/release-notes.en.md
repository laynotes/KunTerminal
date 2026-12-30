### Reliable automatic command alias application after user switches

- Fixed intermittent failures to auto-apply command aliases after switching users via `su` / `sudo`: pressing Enter or starting to type the next command (such as `cd`) within the 250ms prompt settle window no longer discards automatic injection; the new shell ownership is confirmed immediately and aliases are silently reconciled once the prompt becomes idle and settled again.
- Fixed active IME preedit composition during the 250ms settle window interrupting or stalling alias application: preedit now pauses the settle timer and resumes idle prompt detection as soon as preedit ends.
- Fixed missed user-switch detection after `↑` / `↓` history recall, `Ctrl+R` reverse search, or `Ctrl+L` screen clear, where `\r` line resets and screen-clear / vertical cursor moves previously dropped the echoed switch command.
- Fixed a race where rapid Enters, pastes, or restored sessions before `su` / `sudo` could drop switch watching, and added regression tests covering these paths.
