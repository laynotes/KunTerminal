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
            'J' if matches!(params.iter().next(), Some([2] | [3])) => self.line.clear(),
            'H' | 'f' => {
                self.line.clear();
                self.carriage = false;
            }
            _ => {}
        }
    }

    fn osc_dispatch(&mut self, _: &[&[u8]], _: bool) {}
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
}
