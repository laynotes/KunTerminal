//! Only merge complete, sanitized lines. An unterminated line stays with its
//! originating pipe, even if another pipe produces a newline in the meantime.
use super::{AiCommandProgress, AnsiStripper, OUTPUT_LIMIT, RAW_LIMIT, truncate_output};
use crate::ai::progress::{HIDDEN, sensitive_stream};

#[derive(Default)]
struct Pipe {
    parser: vte::Parser,
    pending: AnsiStripper,
    ended_with_cr: bool,
}

#[derive(Default)]
pub(super) struct Output {
    pipes: [Pipe; 2],
    accepted: usize,
    truncated: bool,
    blocked: bool,
    clean: String,
    progress: Option<AiCommandProgress>,
}

impl Output {
    pub(super) fn new(progress: Option<AiCommandProgress>) -> Self {
        Self {
            progress,
            ..Self::default()
        }
    }

    pub(super) fn push(&mut self, stream: usize, bytes: &[u8]) {
        let take = bytes.len().min(RAW_LIMIT - self.accepted);
        self.truncated |= take < bytes.len();
        if self.blocked || take == 0 {
            return;
        }
        self.accepted += take;
        let pipe = &mut self.pipes[stream];
        let previous = pipe.pending.0.len();
        pipe.parser.advance(&mut pipe.pending, &bytes[..take]);
        // Scan only newly decoded characters. Each parser retains its own
        // partial UTF-8 characters and escape sequences across reads.
        let text = &mut pipe.pending.0;
        if text.len() == previous {
            return;
        }
        // A split CRLF still represents one newline, even when the other
        // stream printed a line between the two reads.
        let skip_lf = pipe.ended_with_cr && text.starts_with('\n');
        pipe.ended_with_cr = text.ends_with('\r');
        if let Some(end) = text[previous..].rfind(['\r', '\n']) {
            let rest = text.split_off(previous + end + 1);
            let complete = std::mem::replace(text, rest);
            self.publish(&complete[usize::from(skip_lf)..]);
        }
    }

    fn publish(&mut self, text: &str) {
        if text.is_empty() || self.blocked {
            return;
        }
        // A key block or binary stream invalidates the whole command, including
        // earlier preview lines. Keep the same policy as SSH and PTY output.
        if sensitive_stream(text) {
            self.blocked = true;
            self.clean = HIDDEN.into();
            if let Some(progress) = &self.progress {
                progress.hide_stream();
            }
            return;
        }
        let safe = AiCommandProgress::sanitize_terminal(text);
        if let Some(progress) = &self.progress {
            progress.append_sanitized(&safe);
        }
        if !self.clean.is_empty() && !self.clean.ends_with('\n') {
            self.clean.push('\n');
        }
        self.clean.push_str(&safe);
    }

    pub(super) fn finish_pipe(&mut self, stream: usize) {
        let tail = std::mem::take(&mut self.pipes[stream].pending.0);
        self.publish(&tail);
    }

    pub(super) fn finish(mut self) -> String {
        // A grandchild may keep a descriptor open past the drain deadline.
        // Retain the last bytes already received even when EOF never arrived.
        self.finish_pipe(0);
        self.finish_pipe(1);
        truncate_output(self.clean, self.truncated, OUTPUT_LIMIT)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn never_splits_secrets_at_read_boundaries_or_across_pipes() {
        for padding in [0, 8183, 16375, 70_000] {
            let progress = AiCommandProgress::default();
            let mut output = Output::new(Some(progress.clone()));
            let start = format!("{}password=", " ".repeat(padding));
            for chunk in start.as_bytes().chunks(8192) {
                output.push(0, chunk);
            }
            output.push(1, b"warning\n");
            assert_eq!(progress.take().as_deref(), Some("warning"));
            output.push(0, b"abc123\n");
            assert_eq!(progress.take().as_deref(), Some("warning\n[REDACTED]"));
            assert_eq!(output.finish().trim_end(), "warning\n[REDACTED]");
        }
    }

    #[test]
    fn separate_parsers_keep_split_utf8_and_ansi_and_unterminated_lines() {
        let mut output = Output::default();
        let bytes = "中文".as_bytes();
        output.push(0, &bytes[..2]);
        output.push(1, b"\x1b[3");
        output.push(0, &bytes[2..]);
        output.push(1, b"1mpass\x1b[0mword=abc");
        assert_eq!(output.finish(), "中文\n[REDACTED]");
    }

    #[test]
    fn split_crlf_belongs_to_the_same_stream() {
        let mut output = Output::default();
        output.push(0, b"one\r");
        output.push(1, b"two\r\n");
        output.push(0, b"\nthree");
        assert_eq!(output.finish(), "one\ntwo\nthree");
    }

    #[test]
    fn key_blocks_hide_both_streams_and_stop_the_preview() {
        let progress = AiCommandProgress::default();
        let mut output = Output::new(Some(progress.clone()));
        output.push(0, b"normal\n-----BEGIN PRI");
        output.push(1, b"other\n");
        output.push(0, b"VATE KEY-----\n");
        output.push(0, b"key material\n");
        output.push(1, b"more\n");
        assert_eq!(progress.take().as_deref(), Some(HIDDEN));
        assert_eq!(output.finish(), HIDDEN);
    }

    #[test]
    fn budget_is_shared_and_does_not_reopen_after_a_long_line() {
        let mut output = Output::default();
        output.push(0, b"password=");
        output.push(0, &vec![b'x'; RAW_LIMIT]);
        output.push(1, b"unwanted\n");
        assert_eq!(output.finish(), "[REDACTED]\n… (output truncated)");
    }
}
