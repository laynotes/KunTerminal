//! One redacted snapshot per command. No raw packets or switch prompts are
//! retained here. SSH has one writer and the UI polls for the latest snapshot.
use std::sync::{Arc, Mutex};

const MAX_ROWS: usize = 5;
const MAX_BYTES: usize = 1800;
const PTY_SCAN: usize = 16 * 1024;
pub(super) const HIDDEN: &str = "[REDACTED]";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AiCommandStage {
    ConnectingSsh,
    ReusingSsh,
    SwitchingUser,
    WaitingOutput,
}

#[derive(Default, Clone)]
pub struct AiCommandProgress(Arc<Mutex<Snapshot>>);

#[derive(Default)]
struct Snapshot {
    scanned: usize,
    consumed: usize,
    text: String,
    dirty: bool,
    blocked: bool,
    stage: Option<AiCommandStage>,
}

impl AiCommandProgress {
    pub fn take(&self) -> Option<String> {
        let mut snapshot = self.0.lock().ok()?;
        std::mem::take(&mut snapshot.dirty).then(|| snapshot.text.clone())
    }

    pub fn stage(&self) -> Option<AiCommandStage> {
        self.0.lock().ok().and_then(|snapshot| snapshot.stage)
    }

    pub(crate) fn set_stage(&self, stage: AiCommandStage) {
        if let Ok(mut snapshot) = self.0.lock() {
            snapshot.stage = Some(stage);
        }
    }

    /// Both SSH readers supply cumulative bytes from the same command. Scrub
    /// each completed line once. Throttling belongs in the UI, since the last
    /// packet before a long silence may arrive milliseconds after the first.
    pub(crate) fn update(&self, data: &[u8], scrub: impl FnOnce(&[u8]) -> String) {
        let Ok(mut snapshot) = self.0.lock() else {
            return;
        };
        if snapshot.blocked {
            return;
        }
        let start = snapshot.scanned;
        let Some(new_bytes) = data.get(start..) else {
            return;
        };
        // A long line can arrive one byte at a time. Scan only new bytes,
        // but always include the previous incomplete prefix when redacting.
        snapshot.scanned = data.len();
        let Some(end) = new_bytes.iter().rposition(|&b| matches!(b, b'\r' | b'\n')) else {
            return;
        };
        let complete = &data[snapshot.consumed..=start + end];
        snapshot.consumed += complete.len();
        if std::str::from_utf8(complete).map_or(true, sensitive_stream) {
            snapshot.blocked = true;
            snapshot.text = HIDDEN.to_string();
            snapshot.dirty = true;
            return;
        }
        // Do not hold a lock on the UI's read path while scrubbing output.
        drop(snapshot);
        let normalized = complete
            .iter()
            .map(|&b| if b == b'\r' { b'\n' } else { b })
            .collect::<Vec<_>>();
        self.append_sanitized(&scrub(&normalized));
    }

    /// Local stdout and stderr are scrubbed separately before sharing a preview.
    pub(super) fn append_sanitized(&self, safe: &str) {
        if safe.trim().is_empty() {
            return;
        }
        let Ok(mut snapshot) = self.0.lock() else {
            return;
        };
        if snapshot.blocked {
            return;
        }
        snapshot.text = tail(&format!("{}\n{}", snapshot.text, safe));
        snapshot.dirty = true;
    }

    pub(super) fn hide_stream(&self) {
        if let Ok(mut snapshot) = self.0.lock() {
            snapshot.blocked = true;
            snapshot.text = HIDDEN.to_string();
            snapshot.dirty = true;
        }
    }

    /// PTY output is scoped by the terminal's command start/end markers.
    /// Never split a line before scrubbing: doing so can remove the key name
    /// but leave a credential visible. The entire buffer is checked for key
    /// blocks, but only a bounded tail goes through the line and regex filters.
    pub fn terminal_preview(data: &[u8]) -> Option<String> {
        let end = data.iter().rposition(|&b| matches!(b, b'\r' | b'\n'))?;
        let text = std::str::from_utf8(&data[..=end]).ok()?;
        if sensitive_stream(text) {
            return None;
        }
        let recent = if text.len() <= PTY_SCAN {
            text
        } else {
            let suffix = &text[text.ceil_char_boundary(text.len() - PTY_SCAN)..];
            let (_, rest) = suffix.split_once(['\r', '\n'])?;
            if rest.trim().is_empty() {
                return None;
            }
            rest
        };
        let rows = tail(&Self::sanitize_terminal(recent));
        (!rows.is_empty()).then_some(rows)
    }

    /// Apply identical protection to the finished PTY result, which can
    /// subsequently be displayed, audited and included in model history.
    pub fn sanitize_terminal(text: &str) -> String {
        if sensitive_stream(text) {
            return HIDDEN.to_owned();
        }
        let normalized = text.replace("\r\n", "\n");
        let mut safe = String::with_capacity(normalized.len());
        for (index, line) in normalized.split(['\r', '\n']).enumerate() {
            if index > 0 {
                safe.push('\n');
            }
            if crate::sensitive_command(line)
                || line
                    .chars()
                    .any(|c| c != '\t' && crate::mcp::unsafe_char(c))
            {
                safe.push_str(HIDDEN);
            } else {
                safe.push_str(line);
            }
        }
        super::redact(&safe)
    }
}

pub(super) fn sensitive_stream(text: &str) -> bool {
    text.contains('\0') || text.contains("PRIVATE KEY")
}

fn tail(safe: &str) -> String {
    let rows = safe
        .lines()
        .rev()
        .filter(|line| !line.trim().is_empty())
        .take(MAX_ROWS)
        .collect::<Vec<_>>();
    let text = rows.into_iter().rev().collect::<Vec<_>>().join("\n");
    let start = text.ceil_char_boundary(text.len().saturating_sub(MAX_BYTES));
    text[start..].to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn never_publishes_partial_or_secret_output() {
        assert!(AiCommandProgress::terminal_preview(b"password=part").is_none());
        let text =
            AiCommandProgress::terminal_preview("完成 52%\rpassword=secret\nunfinished".as_bytes())
                .unwrap();
        assert!(text.contains("52%") && !text.contains("secret") && !text.contains("unfinished"));
        assert!(
            AiCommandProgress::terminal_preview(b"-----BEGIN PRIVATE KEY-----\nsecret\n").is_none()
        );
        let text =
            AiCommandProgress::terminal_preview(format!("{}\n", "字".repeat(3000)).as_bytes())
                .unwrap();
        assert!(text.len() <= MAX_BYTES);
    }

    #[test]
    fn live_and_final_pty_hide_the_same_credentials_and_control_chars() {
        let raw = "normal\r\nCookie: value\nhttps://name:pwd@example.invalid/\nghp_fakeexample\nspoof\u{202e}ed\n";
        let safe = AiCommandProgress::sanitize_terminal(raw);
        assert_eq!(
            safe,
            "normal\n[REDACTED]\n[REDACTED]\n[REDACTED]\n[REDACTED]\n"
        );
        assert_eq!(
            AiCommandProgress::terminal_preview(raw.as_bytes()).unwrap(),
            safe.trim_end()
        );
        let huge = format!("password={}\nvisible\n", "字".repeat(PTY_SCAN));
        assert_eq!(
            AiCommandProgress::terminal_preview(huge.as_bytes()).as_deref(),
            Some("visible")
        );
    }

    #[test]
    fn coalescing_retains_the_last_complete_line_without_rescanning() {
        let progress = AiCommandProgress::default();
        progress.update(b"one\npass", |bytes| {
            assert_eq!(bytes, b"one\n");
            "one".into()
        });
        progress.update(b"one\npassword=demo\n", |bytes| {
            assert_eq!(bytes, b"password=demo\n");
            HIDDEN.into()
        });
        progress.update(b"one\npassword=demo\ntwo\rpart", |bytes| {
            assert_eq!(bytes, b"two\n");
            "two".into()
        });
        assert_eq!(progress.take().as_deref(), Some("one\n[REDACTED]\ntwo"));
        assert_eq!(progress.take(), None);
        progress.update(b"one\npassword=demo\ntwo\rpartial", |_| {
            panic!("no complete line")
        });
        assert_eq!(progress.take(), None);
    }

    #[test]
    fn key_block_remains_hidden_across_later_packets() {
        let progress = AiCommandProgress::default();
        progress.update(b"ok\n-----BEGIN PRIVATE", |_| "ok".to_owned());
        progress.update(b"ok\n-----BEGIN PRIVATE KEY-----\n", |_| {
            panic!("must withhold")
        });
        progress.update(b"ok\n-----BEGIN PRIVATE KEY-----\nleaked\n", |_| {
            panic!("must stay hidden")
        });
        assert_eq!(progress.take().as_deref(), Some(HIDDEN));
        assert!(progress.take().is_none());
    }

    #[test]
    fn stage_transitions_are_tracked_independently_of_output_snapshots() {
        let progress = AiCommandProgress::default();
        assert_eq!(progress.stage(), None);
        progress.set_stage(AiCommandStage::ConnectingSsh);
        assert_eq!(progress.stage(), Some(AiCommandStage::ConnectingSsh));
        assert_eq!(progress.take(), None);
        progress.set_stage(AiCommandStage::WaitingOutput);
        assert_eq!(progress.stage(), Some(AiCommandStage::WaitingOutput));
        progress.update(b"ready\n", |_| "ready".to_owned());
        assert_eq!(progress.take().as_deref(), Some("ready"));
        assert_eq!(progress.stage(), Some(AiCommandStage::WaitingOutput));
    }
}
