//! Human-readable exit reasons travel unchanged through the v1 daemon protocol.
use std::collections::VecDeque;

use alacritty_terminal::vte::{Parser, Perform};

pub const IDLE_LOGOUT: &str = "SSH idle timeout: automatic logout";
pub const NETWORK_LOST: &str = "SSH network connection lost";
pub const KEEPALIVE_TIMEOUT: &str = "SSH keepalive timed out";
pub const REMOTE_CLOSED: &str = "SSH channel closed by server";
pub const SIGNAL_PREFIX: &str = "terminated by signal ";

/// Keep only a short suffix. Parse it once on close, not on each redraw.
/// A shell can emit the diagnostic in several writes, including ANSI escapes.
#[derive(Default)]
pub struct SshOutputTail(VecDeque<u8>);

impl SshOutputTail {
    pub fn record(&mut self, bytes: &[u8]) {
        const LIMIT: usize = 512;
        let suffix = &bytes[bytes.len().saturating_sub(LIMIT)..];
        self.0
            .drain(..(self.0.len() + suffix.len()).saturating_sub(LIMIT));
        self.0.extend(suffix);
    }

    pub fn finish(mut self, reason: String) -> String {
        // A signal, transport error or failure code is stronger evidence than text.
        if !matches!(reason.as_str(), "exited (0)" | "closed" | REMOTE_CLOSED) {
            return reason;
        }
        let mut text = Printable::default();
        Parser::new().advance(&mut text, self.0.make_contiguous());
        let last = text.0.trim_end().lines().next_back().unwrap_or_default();
        if let Some(prefix) = last
            .trim_end()
            .strip_suffix("timed out waiting for input: auto-logout")
            && (prefix.trim().is_empty() || prefix.trim_end().ends_with(['$', '#', '%', '>', '❯']))
        {
            return IDLE_LOGOUT.into();
        }
        reason
    }
}

#[derive(Default)]
struct Printable(String);

impl Perform for Printable {
    fn print(&mut self, c: char) {
        self.0.push(c);
    }

    fn execute(&mut self, byte: u8) {
        if matches!(byte, b'\r' | b'\n') {
            self.0.push('\n');
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TIMEOUT: &[u8] = b"timed out waiting for input: auto-logout";

    #[test]
    fn idle_logout_survives_a_prompt_split_writes_and_terminal_escapes() {
        for split in 0..=TIMEOUT.len() {
            let mut tail = SshOutputTail::default();
            tail.record(&[b'x'; 4096]);
            tail.record(b"\r\n[user@host ~]$\x1b[?2004l");
            tail.record(&TIMEOUT[..split]);
            tail.record(&TIMEOUT[split..]);
            tail.record(b"\x1b[0m\r\n\r\n");
            assert!(tail.0.len() <= 512);
            assert_eq!(tail.finish("exited (0)".into()), IDLE_LOGOUT);
        }
    }

    #[test]
    fn only_a_final_shell_diagnostic_can_override_a_normal_exit() {
        for trailing in [
            b"\r\nuser@host $ exit\r\n".as_slice(),
            b" in logs",
            b"\r\nmore output",
        ] {
            let mut tail = SshOutputTail::default();
            tail.record(TIMEOUT);
            tail.record(trailing);
            assert_eq!(tail.finish("exited (0)".into()), "exited (0)");
        }
        for reason in [
            NETWORK_LOST,
            KEEPALIVE_TIMEOUT,
            "exited (7)",
            "disconnected",
        ] {
            let mut tail = SshOutputTail::default();
            tail.record(TIMEOUT);
            assert_eq!(tail.finish(reason.into()), reason);
        }
        let mut tail = SshOutputTail::default();
        tail.record(b"echo timed out waiting for input: auto-logout\r\n");
        assert_eq!(tail.finish("closed".into()), "closed");
    }
}
