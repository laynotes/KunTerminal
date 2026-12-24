//! Detect the same alias injection boundaries for live terminals and daemon replay.
use std::time::Duration;

/// Maximum wait for the prompt after writing an alias script.
pub const DONE_FALLBACK: Duration = Duration::from_millis(1500);

/// Recognize an idle shell prompt without consulting local shell configuration.
pub fn looks_like_prompt(line: &str) -> bool {
    let text = line.trim_end();
    if text.is_empty() || text.len() > 512 || text.contains("://") {
        return false;
    }
    (text.ends_with(['$', '%', '#', '❯'])
        && (text.chars().count() == 1 || text.contains('@') || line.ends_with(' ')))
        || (text.starts_with("PS ") && text.ends_with('>'))
        // cmd.exe prompt such as `C:\Users\name>`.
        || (text.ends_with('>')
            && text.as_bytes().len() >= 3
            && text.as_bytes()[0].is_ascii_alphabetic()
            && text.as_bytes()[1] == b':')
}

/// Swallows all terminal output from the moment an alias line is written
/// until the next shell prompt appears, so injection never shows the command
/// or its echo (Windows shells re-render highlighted input with cursor moves,
/// which makes byte-for-byte echo filtering unreliable).
#[derive(Default)]
pub struct AliasEcho {
    parser: vte::Parser,
    state: EchoState,
    done: bool,
}

#[derive(Default)]
struct EchoState {
    line: String,
    carriage: bool,
    saw_newline: bool,
    conflicts: Vec<String>,
}

impl vte::Perform for EchoState {
    fn print(&mut self, c: char) {
        if self.carriage {
            self.carriage = false;
            self.line.clear();
        }
        if self.line.len() < 512 {
            self.line.push(c);
        }
    }

    fn execute(&mut self, byte: u8) {
        match byte {
            b'\r' => self.carriage = true,
            b'\n' => {
                // Match a complete output line, never the echoed guard
                // command. VTE keeps split UTF-8/ANSI sequences and CRLF
                // across reads. cmd.exe can leave a space before "||".
                if let Some(name) = self
                    .line
                    .trim_end()
                    .strip_prefix(kun_proto::ALIAS_CONFLICT_MARKER)
                    .and_then(|suffix| suffix.strip_prefix(' '))
                    && !name.is_empty()
                    && !name.contains(char::is_whitespace)
                {
                    self.conflicts.push(name.to_owned());
                }
                self.carriage = false;
                self.line.clear();
                self.saw_newline = true;
            }
            8 => {
                self.line.pop();
            }
            b'\t' => self.print(' '),
            _ => {}
        }
    }

    fn csi_dispatch(&mut self, params: &vte::Params, _: &[u8], _: bool, action: char) {
        match action {
            'K' if params.iter().next() == Some(&[2]) => self.line.clear(),
            'J' if matches!(params.iter().next(), Some([2] | [3])) => {
                self.line.clear();
                self.carriage = false;
                self.saw_newline = true;
            }
            'H' | 'f' => {
                self.line.clear();
                self.carriage = false;
            }
            _ => {}
        }
    }

    fn osc_dispatch(&mut self, params: &[&[u8]], _: bool) {
        match params {
            [b"777", b"KunAliasExists", name_bytes] => {
                if let Ok(name) = std::str::from_utf8(name_bytes) {
                    let name = name.trim();
                    if !name.is_empty() && !name.contains(char::is_whitespace) {
                        self.conflicts.push(name.to_owned());
                    }
                }
            }
            [b"777", b"KunAliasDone"] => {
                self.saw_newline = true;
                self.line.clear();
                self.carriage = false;
            }
            _ => {}
        }
    }
}

impl AliasEcho {
    pub fn new() -> Self {
        Self::default()
    }

    /// Feed consecutive bytes from the same PTY. Suppress the returning prompt
    /// too: the original prompt is still on screen.
    pub fn feed(&mut self, bytes: &[u8]) -> Vec<u8> {
        if self.done {
            return bytes.to_vec();
        }
        self.parser.advance(&mut self.state, bytes);
        // A prompt redrawn while the shell edits input must not end hiding.
        self.done = self.state.saw_newline && looks_like_prompt(&self.state.line);
        Vec::new()
    }

    pub fn is_done(&self) -> bool {
        self.done
    }

    pub fn drain_conflicts(&mut self) -> impl Iterator<Item = String> + '_ {
        self.state.conflicts.drain(..)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_alias_echo_reports_conflicts_before_the_returning_prompt() {
        let mut echo = AliasEcho::new();
        let script = kun_proto::alias_injection(
            &[kun_proto::CommandAlias {
                name: "ll".into(),
                expansion: "ls -l".into(),
                ..Default::default()
            }],
            "posix",
        )
        .unwrap();
        let output = format!(
            "{}\r\n\x1b[32m{} ll\x1b[0m\r\n",
            script.line,
            kun_proto::ALIAS_CONFLICT_MARKER
        );
        for chunk in output.as_bytes().chunks(3) {
            assert!(echo.feed(chunk).is_empty());
        }
        assert!(!echo.is_done());
        assert_eq!(echo.drain_conflicts().collect::<Vec<_>>(), ["ll"]);
        assert!(echo.feed(b"user@host ~ % ").is_empty());
        assert!(echo.is_done());
        assert!(echo.drain_conflicts().next().is_none());
        assert_eq!(
            echo.feed(b"pwd\r\n/home/user\r\n"),
            b"pwd\r\n/home/user\r\n"
        );
    }

    #[test]
    fn handles_osc_777_conflicts_and_clear_screen_done() {
        let mut echo = AliasEcho::new();
        assert!(echo.feed(b"\x1b[2J\x1b[H").is_empty());
        assert!(!echo.is_done());
        assert!(echo.feed(b"\x1b]777;KunAliasExists;dir\x07").is_empty());
        assert_eq!(echo.drain_conflicts().collect::<Vec<_>>(), ["dir"]);
        assert!(echo.feed(b"\x1b]777;KunAliasDone\x07").is_empty());
        assert!(!echo.is_done());
        assert!(echo.feed(b"PS C:\\Users\\tester> ").is_empty());
        assert!(echo.is_done());
        assert_eq!(echo.feed(b"ok"), b"ok");
    }

    #[cfg(windows)]
    #[test]
    fn conpty_powershell_resize_does_not_repaint_hidden_alias_script() {
        use std::time::Instant;
        use kun_terminal::{LocalPty, PtyEvent};

        if kun_terminal::default_shell_family() != "powershell" {
            return;
        }
        let (pty, rx) = LocalPty::spawn_default(120, 30).unwrap();
        let recv_for = |deadline: Instant| -> Option<PtyEvent> {
            while Instant::now() < deadline {
                if let Ok(ev) = rx.try_recv() {
                    return Some(ev);
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            None
        };

        // Wait for initial PowerShell prompt, answering ConPTY's CPR query
        // (`CSI 6 n`) just like TerminalView does.
        let prompt_deadline = Instant::now() + Duration::from_secs(12);
        let mut boot = Vec::new();
        let mut cpr_answered = false;
        let mut saw_prompt = false;
        while let Some(ev) = recv_for(prompt_deadline) {
            if let PtyEvent::Data(bytes) = ev {
                boot.extend_from_slice(&bytes);
                if !cpr_answered && boot.windows(4).any(|w| w == b"\x1b[6n") {
                    pty.write(b"\x1b[1;1R").unwrap();
                    cpr_answered = true;
                }
                let text = String::from_utf8_lossy(&boot);
                if text.contains("PS ") && text.contains('>') {
                    saw_prompt = true;
                    break;
                }
            }
        }
        assert!(
            saw_prompt,
            "timed out waiting for PowerShell prompt; boot={:?}",
            String::from_utf8_lossy(&boot)
        );
        std::thread::sleep(Duration::from_millis(250));
        while rx.try_recv().is_ok() {}

        let aliases = [
            kun_proto::CommandAlias {
                name: "kunaliasprobe".into(),
                expansion: "Write-Output ok".into(),
                shells: vec!["powershell".into()],
                enabled: true,
                ..Default::default()
            },
            kun_proto::CommandAlias {
                name: "dir".into(),
                expansion: "Get-ChildItem".into(),
                shells: vec!["powershell".into()],
                enabled: true,
                ..Default::default()
            },
        ];
        let raw = kun_proto::alias_injection(&aliases, "powershell").unwrap();
        let rewritten = raw.line.replace(
            "Write-Output '__KUN_ALIAS_EXISTS__ dir'",
            "[Console]::Write(\"$([char]27)]777;KunAliasExists;dir$([char]7)\")",
        ).replace(
            "Write-Output '__KUN_ALIAS_EXISTS__ kunaliasprobe'",
            "[Console]::Write(\"$([char]27)]777;KunAliasExists;kunaliasprobe$([char]7)\")",
        );
        let script = format!(
            "Clear-Host; {rewritten}; [Console]::Write(\"$([char]27)]777;KunAliasDone$([char]7)\")\r"
        );
        pty.write(script.as_bytes()).unwrap();

        let mut echo = AliasEcho::new();
        let mut conflicts = Vec::new();
        let mut raw_after_inject = Vec::new();
        let inject_deadline = Instant::now() + Duration::from_secs(10);
        while let Some(ev) = recv_for(inject_deadline) {
            if let PtyEvent::Data(bytes) = ev {
                raw_after_inject.extend_from_slice(&bytes);
                let _ = echo.feed(&bytes);
                conflicts.extend(echo.drain_conflicts());
                if echo.is_done() {
                    break;
                }
            }
        }
        assert!(
            echo.is_done(),
            "alias echo did not finish; raw={:?}",
            String::from_utf8_lossy(&raw_after_inject)
        );
        assert!(
            conflicts.iter().any(|c| c == "dir"),
            "expected conflict 'dir', got {conflicts:?}; raw={:?}",
            String::from_utf8_lossy(&raw_after_inject)
        );

        // Simulate opening the right-side quick commands panel (shrink width).
        pty.resize(70, 30).unwrap();
        let resize_deadline = Instant::now() + Duration::from_millis(800);
        let mut repaint = Vec::new();
        while let Some(ev) = recv_for(resize_deadline) {
            if let PtyEvent::Data(bytes) = ev {
                repaint.extend_from_slice(&bytes);
            }
        }
        let repaint_text = String::from_utf8_lossy(&repaint);
        for needle in ["Get-Command", "function global:", "Clear-Host", "KunAlias"] {
            assert!(
                !repaint_text.contains(needle),
                "resize repaint leaked {needle:?}: {repaint_text:?}"
            );
        }
        pty.kill();
    }
}
