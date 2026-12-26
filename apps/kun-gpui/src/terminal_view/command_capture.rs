use std::time::Duration;

use async_channel::{Receiver, Sender};
use gpui_kit::Context;
use kun_terminal::ReplayChunk;
use uuid::Uuid;

use super::{TerminalEngine, TerminalSessionStatus, TerminalView};

const MAX_CAPTURE_BYTES: usize = 1024 * 1024;
const REPLAY_PREFIX: &[u8] = b"printf '\\033]777;Cmd;";
const REPLAY_END: &[u8] = br#";E;%d\007' "$?""#;
const REPLAY_LIMIT: usize = 16 * 1024;

pub(crate) struct CapturedCommand {
    pub output: String,
    pub exit_code: i32,
}

// Only a marker belonging to this invocation can complete a command. Public
// shell integration sequences can also appear in ordinary output (e.g. logs).
pub(super) struct CommandCapture {
    pub(super) id: Uuid,
    result: Sender<Result<CapturedCommand, String>>,
    start: Vec<u8>,
    end_prefix: Vec<u8>,
    end_suffix: &'static [u8],
    line_delimited: bool,
    buffer: Vec<u8>,
    started: bool,
    display_command: Vec<u8>,
    echo_flushed: bool,
    echo_limit: usize,
    // After the start marker the bytes up to this offset have reached the
    // emulator. Keep only a possible end marker pending across reads.
    displayed: usize,
}

impl CommandCapture {
    pub(super) fn is_started(&self) -> bool {
        self.started
    }

    pub(super) fn captured_bytes(&self) -> &[u8] {
        &self.buffer[..self.displayed]
    }

    fn find_start(&self) -> Option<(usize, usize)> {
        let mut offset = 0;
        while let Some(rel) = find(&self.buffer[offset..], &self.start) {
            let idx = offset + rel;
            let after = idx + self.start.len();
            if !self.line_delimited {
                return Some((idx, after));
            }
            match self.buffer.get(after..)? {
                [b'\r', b'\n', ..] => return Some((idx, after + 2)),
                [b'\r', _, ..] | [b'\n', ..] => return Some((idx, after + 1)),
                [] | [b'\r'] => return None,
                // cmd.exe also echoes the wrapper, with '&' after the marker.
                _ => offset = after,
            }
        }
        None
    }

    fn flush_echo(&mut self) -> Vec<u8> {
        self.echo_flushed = true;
        // An incomplete start marker can straddle the fallback timer.
        let keep = if self.line_delimited
            && self
                .buffer
                .strip_suffix(b"\r")
                .is_some_and(|s| s.ends_with(&self.start))
        {
            self.start.len() + 1
        } else {
            prefix_suffix_overlap(&self.buffer, &self.start)
        };
        self.buffer.drain(..self.buffer.len() - keep).collect()
    }

    pub(super) fn feed(&mut self, bytes: &[u8]) -> (bool, Option<Vec<u8>>) {
        self.buffer.extend_from_slice(bytes);
        let mut display = Vec::new();
        if !self.started {
            let Some((index, after)) = self.find_start() else {
                if self.echo_flushed || self.buffer.len() > self.echo_limit {
                    return (false, Some(self.flush_echo()));
                }
                return (false, Some(display));
            };
            if self.echo_flushed {
                display.extend_from_slice(&self.buffer[..index]);
            } else {
                display.append(&mut self.display_command);
            }
            self.buffer.drain(..after);
            self.started = true;
        }

        // Use the same offsets for capture and display. A split inside the
        // exit code or the suffix must withhold the entire marker, too.
        let mut offset = self.displayed;
        let emit = loop {
            let pending = &self.buffer[offset..];
            let Some(rel) = find(pending, &self.end_prefix) else {
                break self.buffer.len() - prefix_suffix_overlap(pending, &self.end_prefix);
            };
            let index = offset + rel;
            let tail = &self.buffer[index + self.end_prefix.len()..];
            let Some(end) = find(tail, self.end_suffix) else {
                break index;
            };
            let code = std::str::from_utf8(&tail[..end])
                .ok()
                .and_then(|s| s.parse::<i32>().ok());
            let mut after = index + self.end_prefix.len() + end + self.end_suffix.len();
            if self.line_delimited {
                if code.is_none() {
                    offset = after;
                    continue;
                }
                if self.buffer.get(after) == Some(&b'\r') {
                    after += 1;
                }
                if self.buffer.get(after) == Some(&b'\n') {
                    after += 1;
                }
            }
            let outcome = code
                .map(|code| captured_from_bytes(&self.buffer[..index], code))
                .ok_or_else(|| crate::i18n::tr("终端未返回有效退出码。").to_owned());
            let _ = self.result.try_send(outcome);
            display.extend_from_slice(&self.buffer[self.displayed..index]);
            display.extend_from_slice(&self.buffer[after..]);
            return (true, Some(display));
        };

        if self.buffer.len() > MAX_CAPTURE_BYTES {
            display.extend_from_slice(&self.buffer[self.displayed..]);
            let _ = self.result.try_send(Err(crate::i18n::tr(
                "命令输出超过 1 MiB，可在终端查看完整输出。",
            )
            .into()));
            return (true, Some(display));
        }
        if display.is_empty() && emit == self.buffer.len() && emit - self.displayed == bytes.len() {
            self.displayed = emit;
            return (false, None);
        }
        display.extend_from_slice(&self.buffer[self.displayed..emit]);
        self.displayed = emit;
        (false, Some(display))
    }

    pub(super) fn take_pending_display(&mut self) -> Vec<u8> {
        self.buffer.split_off(self.displayed)
    }

    pub(super) fn fail(self, reason: &str) {
        let _ = self.result.try_send(Err(reason.into()));
    }
}

fn captured_from_bytes(bytes: &[u8], exit_code: i32) -> CapturedCommand {
    let raw = String::from_utf8_lossy(bytes);
    let output = kun_core::ai::strip_ansi(&raw).trim().to_owned();
    CapturedCommand { output, exit_code }
}

fn find(bytes: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() {
        return Some(0);
    }
    bytes
        .windows(needle.len())
        .position(|window| window == needle)
}

fn prefix_suffix_overlap(haystack: &[u8], needle: &[u8]) -> usize {
    let max = haystack.len().min(needle.len());
    for len in (1..=max).rev() {
        if haystack[haystack.len() - len..] == needle[..len] {
            return len;
        }
    }
    0
}

fn quote_posix(text: &str) -> String {
    format!("'{}'", text.replace('\'', "'\\''"))
}

fn unquote_posix(text: &str) -> Option<String> {
    let mut chars = text.chars();
    let mut out = String::with_capacity(text.len());
    while let Some(ch) = chars.next() {
        if ch != '\'' {
            out.push(ch);
            continue;
        }
        if chars.next() != Some('\\') || chars.next() != Some('\'') || chars.next() != Some('\'') {
            return None;
        }
        out.push('\'');
    }
    Some(out)
}

fn extract_posix_wrapper(plain: &str) -> Option<String> {
    let rest = plain.strip_prefix("printf '\\033]777;Cmd;")?;
    let (nonce, rest) = rest.split_at_checked(12)?;
    if !nonce.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let (rest, close) = if let Some(rest) = rest.strip_prefix(";S\\007'; { (eval '") {
        (rest.strip_suffix("; } || :")?, "')")
    } else {
        // Older replay chunks used eval directly in the interactive shell.
        (rest.strip_prefix(";S\\007'; eval '")?, "'")
    };
    let suffix = format!("{close}; printf '\\033]777;Cmd;{nonce};E;%d\\007' \"$?\"");
    let quoted = rest.strip_suffix(&suffix)?;
    unquote_posix(quoted)
}

enum ReplayCandidate {
    Partial,
    Other,
    Complete(usize, String),
}

fn replay_candidate(raw: &[u8]) -> ReplayCandidate {
    if let Some(b) = raw.get(1)
        && !matches!(*b, b'r' | b' ' | b'\r' | 0x1b)
    {
        return ReplayCandidate::Other;
    }
    let mut plain = Vec::new();
    let mut i = 0;
    while i < raw.len() && i < REPLAY_LIMIT {
        let tail = &raw[i..];
        match tail {
            [b' ', b'\r', ..] if tail.get(2) != Some(&b'\n') => i += 2,
            [b'\r', b'\n', ..] => i += 2,
            [b' '] | [b'\r'] | [0x1b] => return ReplayCandidate::Partial,
            [b'\r', next, ..] if plain.last() == Some(next) => i += 2,
            [0x1b, b'[', rest @ ..] => {
                let Some(end) = rest
                    .iter()
                    .take(32)
                    .position(|b| !b.is_ascii_digit() && *b != b';')
                else {
                    return if rest.len() < 32 {
                        ReplayCandidate::Partial
                    } else {
                        ReplayCandidate::Other
                    };
                };
                if !matches!(rest[end], b'K' | b'm') {
                    return ReplayCandidate::Other;
                }
                i += end + 3;
            }
            [byte @ (b' '..=b'~' | 0x80..=0xff), ..] => {
                if REPLAY_PREFIX
                    .get(plain.len())
                    .is_some_and(|want| want != byte)
                {
                    return ReplayCandidate::Other;
                }
                plain.push(*byte);
                i += 1;
                if (plain.ends_with(REPLAY_END) || plain.ends_with(b"; } || :"))
                    && let Some(original) = std::str::from_utf8(&plain)
                        .ok()
                        .and_then(extract_posix_wrapper)
                {
                    return ReplayCandidate::Complete(i, original);
                }
            }
            _ => return ReplayCandidate::Other,
        }
    }
    if i >= REPLAY_LIMIT {
        ReplayCandidate::Other
    } else {
        ReplayCandidate::Partial
    }
}

fn compact_replay_slice(input: &[u8], end: usize) -> (Option<Vec<u8>>, usize) {
    let mut cursor = 0;
    let mut display = Vec::new();
    for (start, byte) in input[..end].iter().enumerate() {
        if *byte != b'p' || start < cursor {
            continue;
        }
        if let ReplayCandidate::Complete(len, original) = replay_candidate(&input[start..]) {
            display.extend_from_slice(&input[cursor..start]);
            display.extend_from_slice(original.as_bytes());
            cursor = start + len;
        }
    }
    if cursor == 0 {
        return (None, end);
    }
    if cursor < end {
        display.extend_from_slice(&input[cursor..end]);
    }
    (Some(display), cursor.max(end))
}

pub(in crate::terminal_view) fn compact_capture_replay(chunks: &mut [ReplayChunk]) {
    if let [only] = chunks {
        if let (Some(display), _) = compact_replay_slice(&only.data, only.data.len()) {
            only.data = display;
        }
        return;
    }
    let history: Vec<_> = chunks
        .iter()
        .flat_map(|chunk| chunk.data.iter().copied())
        .collect();
    let (mut offset, mut cursor) = (0, 0);
    for chunk in chunks {
        offset += chunk.data.len();
        if cursor >= offset {
            chunk.data.clear();
            continue;
        }
        let (display, consumed) = compact_replay_slice(&history[cursor..], offset - cursor);
        if let Some(display) = display {
            chunk.data = display;
        } else if consumed < chunk.data.len() {
            chunk.data.drain(..chunk.data.len() - consumed);
        }
        cursor += consumed;
    }
}

impl TerminalView {
    #[cfg(test)]
    pub(crate) fn ai_context(&self) -> String {
        self.ai_context_lines(120)
    }

    pub(crate) fn ai_context_lines(&self, lines: usize) -> String {
        let mut header = String::new();
        if !self.shell_os.is_empty() || !self.shell.is_empty() {
            header.push_str(&format!(
                "[Host: {} | OS: {} | Shell: {}]\n",
                self.display_title(),
                if self.shell_os.is_empty() {
                    "unknown"
                } else {
                    self.shell_os.as_str()
                },
                if self.shell.is_empty() {
                    "unknown"
                } else {
                    self.shell.as_str()
                }
            ));
        }
        // Preserve the previous byte ceiling at the default line count.
        let bytes = lines
            .saturating_mul(8_000)
            .div_ceil(120)
            .clamp(8_000, 256_000);
        let body = self.engine.recent_text(lines, bytes);
        if header.is_empty() {
            body
        } else {
            format!("{header}{body}")
        }
    }

    pub(crate) fn live_ai_output(&self) -> Option<String> {
        let capture = self.capture.as_ref().filter(|c| c.is_started())?;
        kun_core::ai::AiCommandProgress::terminal_preview(capture.captured_bytes())
    }

    pub(crate) fn selected_ai_snippet(&self) -> Option<String> {
        let (start, end) = self.selection?.ordered();
        let text = self
            .engine
            .text_in_selection((start.col, start.row), (end.col, end.row));
        let trimmed = text.trim();
        (!trimmed.is_empty()).then(|| trimmed.chars().take(4000).collect())
    }

    pub(crate) fn run_confirmed_command(
        &mut self,
        command: &str,
        cx: &mut Context<Self>,
    ) -> Result<Receiver<Result<CapturedCommand, String>>, String> {
        if self.capture.is_some()
            || self.command_run.is_some()
            || self.status != TerminalSessionStatus::Active
        {
            return Err(crate::i18n::tr("终端未连接或仍在等待上一条命令。").into());
        }
        if command
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\n' | '\t'))
        {
            return Err(crate::i18n::tr("命令包含无法发送到终端的控制字符。").into());
        }
        let capture_id = Uuid::new_v4();
        let (result, receiver) = async_channel::bounded(1);

        let nonce = &Uuid::new_v4().simple().to_string()[..12];
        let cmd = self.shell == "cmd";
        let powershell = self.shell == "powershell" || (self.shell_os == "windows" && !cmd);
        // Run the user's text in a child shell. exit, exec and directory
        // changes must not affect the host shell or skip its closing marker.
        let (line, start, end_prefix) = if cmd {
            // The interactive cmd parses this line before /C receives it.
            // Escape its metacharacters once, including embedded quotes.
            // CALL expands ERRORLEVEL only after the child exits.
            if command.contains('\n') {
                return Err(crate::i18n::tr("前台 CMD 仅支持单行命令，请分步执行。").into());
            }
            let mut escaped = String::with_capacity(command.len());
            for ch in command.chars() {
                if matches!(ch, '"' | '^' | '&' | '|' | '<' | '>' | '(' | ')') {
                    escaped.push('^');
                }
                escaped.push(ch);
            }
            (
                format!(
                    " echo __CMD_S_{nonce}__& cmd.exe /D /S /C ^\"{escaped}^\"& call echo __CMD_E_{nonce}_%^ERRORLEVEL%__\r"
                ),
                format!("__CMD_S_{nonce}__"),
                format!("__CMD_E_{nonce}_"),
            )
        } else {
            let line = if powershell {
                use base64::Engine;
                // -EncodedCommand accepts UTF-16LE in both Windows PowerShell
                // and pwsh. Keep nested quotes and newlines out of the PTY.
                let script = kun_core::ai::powershell_command_script(command);
                let bytes: Vec<_> = script.encode_utf16().flat_map(u16::to_le_bytes).collect();
                let encoded = base64::engine::general_purpose::STANDARD.encode(bytes);
                format!(
                    " & {{ [Console]::Write(\"$([char]27)]777;Cmd;{nonce};S$([char]7)\"); $__rc = 1; try {{ & ((Get-Process -Id $PID).Path) -NoLogo -NoProfile -EncodedCommand {encoded}; $__rc = $LASTEXITCODE }} finally {{ [Console]::Write(\"$([char]27)]777;Cmd;{nonce};E;$__rc$([char]7)\") }} }}\r"
                )
            } else {
                // The OR list keeps a parent with errexit enabled alive until
                // it reports the child's status, including explicit exits.
                let script = format!(
                    "printf '\\033]777;Cmd;{nonce};S\\007'; {{ (eval {}); printf '\\033]777;Cmd;{nonce};E;%d\\007' \"$?\"; }} || :",
                    quote_posix(command)
                );
                if self.shell == "posix" && !command.contains('\n') {
                    format!(" {script}\r")
                } else {
                    format!(" sh -c {}\r", quote_posix(&script))
                }
            };
            (
                line,
                format!("\x1b]777;Cmd;{nonce};S\x07"),
                format!("\x1b]777;Cmd;{nonce};E;"),
            )
        };

        self.capture = Some(CommandCapture {
            id: capture_id,
            result,
            start: start.into_bytes(),
            end_prefix: end_prefix.into_bytes(),
            end_suffix: if cmd { b"__" } else { b"\x07" },
            line_delimited: cmd,
            buffer: Vec::new(),
            started: false,
            display_command: format!("{}\r\n", command.replace('\n', "\r\n")).into_bytes(),
            echo_flushed: false,
            echo_limit: line.len() * 4 + 4096,
            displayed: 0,
        });
        self.write_terminal_input(line.as_bytes(), cx);

        let timer = cx.background_executor().timer(Duration::from_millis(600));
        cx.spawn(async move |this, cx| {
            timer.await;
            let _ = this.update(cx, |view, cx| {
                if let Some(capture) = view
                    .capture
                    .as_mut()
                    .filter(|c| c.id == capture_id && !c.is_started())
                {
                    let pending = capture.flush_echo();
                    if !pending.is_empty() {
                        view.output.feed_live(&mut view.engine, &pending);
                        cx.notify();
                    }
                }
            });
        })
        .detach();

        Ok(receiver)
    }

    pub(crate) fn cancel_confirmed_command(&mut self, cx: &mut Context<Self>) {
        if let Some(mut capture) = self.capture.take() {
            let pending = capture.take_pending_display();
            if !pending.is_empty() {
                self.output.feed(&mut self.engine, &pending);
            }
            self.write_bytes(b"\x03", cx);
            capture.fail(crate::i18n::tr("已取消命令。"));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::TestAppContext;
    use kun_terminal::{PtyError, PtyEvent, TerminalTransport};
    use std::sync::{Arc, Mutex};

    struct Sink(Arc<Mutex<Vec<Vec<u8>>>>);
    impl TerminalTransport for Sink {
        fn write(&self, data: &[u8]) -> Result<(), PtyError> {
            self.0.lock().unwrap().push(data.to_vec());
            Ok(())
        }
        fn resize(&self, _: u16, _: u16) -> Result<(), PtyError> {
            Ok(())
        }
        fn close(&self) {}
    }

    fn screen_text(view: &TerminalView) -> String {
        let snap = view.engine.snapshot(&view.palette());
        let mut s = String::new();
        for row in 0..snap.rows {
            for cell in &snap.cells[row * snap.cols..(row + 1) * snap.cols] {
                if !cell.wide_spacer {
                    s.push(cell.c);
                }
            }
            s.push('\n');
        }
        s
    }

    fn make_view(
        cx: &mut TestAppContext,
        os: &str,
        shell: &str,
    ) -> (
        gpui_kit::Entity<TerminalView>,
        Arc<Mutex<Vec<Vec<u8>>>>,
        async_channel::Sender<PtyEvent>,
    ) {
        cx.update(gpui_kit::init);
        let writes = Arc::new(Mutex::new(Vec::new()));
        let (tx, rx) = async_channel::unbounded();
        let sink = Arc::new(Sink(writes.clone()));
        let os = os.to_owned();
        let shell = shell.to_owned();
        let (view, _) = cx.add_window_view(|_, cx| {
            let mut view = TerminalView::new(
                "sess".into(),
                "pane".into(),
                "local",
                None,
                sink,
                crate::theme::ThemeSkin::Paper,
                14.,
                cx,
            );
            view.shell_os = os;
            view.shell = shell;
            view.start_output(rx, false, cx);
            view
        });
        (view, writes, tx)
    }

    #[gpui_kit::test]
    fn integrated_terminal_ignores_public_markers_in_command_output(cx: &mut TestAppContext) {
        let (view, writes, tx) = make_view(cx, "macos", "posix");
        tx.try_send(PtyEvent::Data(
            b"\x1b]133;D;0\x07\x1b]133;A\x07me$ \x1b]133;B\x07".to_vec(),
        ))
        .unwrap();
        cx.run_until_parked();
        let rx = view.update(cx, |v, cx| {
            assert!(v.integration_at_prompt());
            v.run_confirmed_command("cat session.log", cx).unwrap()
        });
        let sent = String::from_utf8(writes.lock().unwrap()[0].clone()).unwrap();
        let nonce = sent
            .split("777;Cmd;")
            .nth(1)
            .unwrap()
            .split(';')
            .next()
            .unwrap();
        let stream = format!(
            "{sent}\n\x1b]133;C\x07\x1b]777;Cmd;{nonce};S\x07before\x1b]133;D;0\x07\x1b]633;A\x07\x1b]633;C\x07\x1b[32mafter\x1b[0m\x1b]633;D;0\x1b\\"
        );
        for byte in stream.bytes() {
            tx.try_send(PtyEvent::Data(vec![byte])).unwrap();
            // Let the receiver drain each byte to exercise real split packets.
            cx.run_until_parked();
        }
        assert!(rx.is_empty());
        let end = format!("\x1b]777;Cmd;{nonce};E;7\x07\x1b]133;D;0\x07");
        for byte in end.bytes() {
            tx.try_send(PtyEvent::Data(vec![byte])).unwrap();
            cx.run_until_parked();
        }
        let captured = rx.try_recv().unwrap().unwrap();
        assert_eq!(captured.exit_code, 7);
        assert_eq!(captured.output, "beforeafter");
    }

    #[cfg(unix)]
    #[gpui_kit::test]
    fn posix_exit_and_exec_leave_parent_shell_and_marker_intact(cx: &mut TestAppContext) {
        let (view, writes, tx) = make_view(cx, "linux", "posix");
        for command in [
            "exit 7",
            "exec /bin/sh -c 'exit 7'",
            "outer=changed; exit 7",
        ] {
            let rx = view.update(cx, |v, cx| v.run_confirmed_command(command, cx).unwrap());
            let sent = String::from_utf8(writes.lock().unwrap().pop().unwrap()).unwrap();
            let line = sent.strip_suffix('\r').unwrap();
            assert_eq!(
                extract_posix_wrapper(line.trim_start()).as_deref(),
                Some(command)
            );
            let (replayed, _) = compact_replay_slice(line.as_bytes(), line.len());
            assert_eq!(replayed.unwrap(), format!(" {command}").as_bytes());
            let result = std::process::Command::new("/bin/sh")
                .arg("-ec")
                .arg(format!("outer=parent; {line}; printf '%s' \"$outer\""))
                .output()
                .unwrap();
            assert!(result.status.success(), "{:?}", result.stderr);
            assert!(result.stdout.ends_with(b"parent"));
            tx.try_send(PtyEvent::Data(result.stdout)).unwrap();
            cx.run_until_parked();
            let captured = rx.try_recv().unwrap().unwrap();
            assert_eq!(captured.exit_code, 7);
            assert!(captured.output.is_empty());
        }
    }

    #[gpui_kit::test]
    fn posix_fallback_uses_invisible_osc777_eval_and_compacts_echo(cx: &mut TestAppContext) {
        let (view, writes, tx) = make_view(cx, "linux", "posix");
        let rx = view.update(cx, |v, cx| {
            v.run_confirmed_command("echo 'ok'", cx).unwrap()
        });
        let sent = String::from_utf8(writes.lock().unwrap()[0].clone()).unwrap();
        assert!(!sent.contains("KUN:"), "{sent}");
        assert!(sent.starts_with(" printf '\\033]777;Cmd;"), "{sent}");
        assert!(sent.contains("; { (eval 'echo '\\''ok'\\'''"), "{sent}");
        let nonce = sent
            .split("777;Cmd;")
            .nth(1)
            .unwrap()
            .split(';')
            .next()
            .unwrap();
        assert_eq!(nonce.len(), 12);

        // Single-chunk fast response.
        let payload = format!(
            "{sent}\n\x1b]777;Cmd;{nonce};S\x07\x1b[32mok\x1b[0m\r\n\x1b]777;Cmd;{nonce};E;0\x07$ "
        );
        tx.try_send(PtyEvent::Data(payload.into_bytes())).unwrap();
        cx.run_until_parked();
        let captured = rx.try_recv().unwrap().unwrap();
        assert_eq!(captured.exit_code, 0);
        assert_eq!(captured.output, "ok");

        let screen = view.read_with(cx, |v, _| screen_text(v));
        assert!(screen.contains("echo 'ok'"), "{screen:?}");
        assert!(screen.contains("ok"), "{screen}");
        assert!(!screen.contains("printf"), "{screen}");
        assert!(!screen.contains("777;Cmd;"), "{screen}");
        assert!(!screen.contains("KUN:"), "{screen}");

        // 1-byte chunked response.
        writes.lock().unwrap().clear();
        let rx2 = view.update(cx, |v, cx| v.run_confirmed_command("pwd", cx).unwrap());
        let sent2 = String::from_utf8(writes.lock().unwrap()[0].clone()).unwrap();
        let nonce2 = sent2
            .split("777;Cmd;")
            .nth(1)
            .unwrap()
            .split(';')
            .next()
            .unwrap();
        let payload2 =
            format!("{sent2}\n\x1b]777;Cmd;{nonce2};S\x07/tmp\r\n\x1b]777;Cmd;{nonce2};E;5\x07$ ");
        for b in payload2.as_bytes().chunks(1) {
            tx.try_send(PtyEvent::Data(b.to_vec())).unwrap();
        }
        cx.run_until_parked();
        let captured2 = rx2.try_recv().unwrap().unwrap();
        assert_eq!(captured2.exit_code, 5);
        assert_eq!(captured2.output, "/tmp");
    }

    #[gpui_kit::test]
    fn powershell_and_cmd_wrappers_avoid_kun_markers_and_strip_sentinels(cx: &mut TestAppContext) {
        let (ps_view, ps_writes, _ps_tx) = make_view(cx, "windows", "powershell");
        let _ps_rx = ps_view.update(cx, |v, cx| {
            v.run_confirmed_command("Get-Item C:\\missing", cx).unwrap()
        });
        let ps_sent = String::from_utf8(ps_writes.lock().unwrap()[0].clone()).unwrap();
        assert!(!ps_sent.contains("$kun"), "{ps_sent}");
        assert!(!ps_sent.contains("KUN:"), "{ps_sent}");
        assert!(ps_sent.contains("777;Cmd;"), "{ps_sent}");
        use base64::Engine;
        let encoded = ps_sent
            .split_once("-EncodedCommand ")
            .unwrap()
            .1
            .split_once(';')
            .unwrap()
            .0;
        let expected: Vec<_> = kun_core::ai::powershell_command_script("Get-Item C:\\missing")
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect();
        assert_eq!(
            base64::engine::general_purpose::STANDARD
                .decode(encoded)
                .unwrap(),
            expected
        );
        assert!(ps_sent.contains("finally"), "{ps_sent}");

        let (cmd_view, cmd_writes, cmd_tx) = make_view(cx, "windows", "cmd");
        cmd_view.update(cx, |v, cx| {
            assert!(v.run_confirmed_command("echo one\nexit", cx).is_err());
        });
        assert!(cmd_writes.lock().unwrap().is_empty());
        let cmd_rx = cmd_view.update(cx, |v, cx| v.run_confirmed_command("echo hi", cx).unwrap());
        let cmd_sent = String::from_utf8(cmd_writes.lock().unwrap()[0].clone()).unwrap();
        assert!(!cmd_sent.contains("KUN:"), "{cmd_sent}");
        let nonce = cmd_sent
            .split("__CMD_S_")
            .nth(1)
            .unwrap()
            .split("__")
            .next()
            .unwrap();
        let stream =
            format!("{cmd_sent}\n__CMD_S_{nonce}__\r\nhi\r\n__CMD_E_{nonce}_3__\r\nC:\\> ");
        assert!(cmd_sent.contains("cmd.exe /D /S /C"), "{cmd_sent}");
        assert!(cmd_sent.contains("%^ERRORLEVEL%"), "{cmd_sent}");
        for byte in stream.bytes() {
            cmd_tx.try_send(PtyEvent::Data(vec![byte])).unwrap();
            cx.run_until_parked();
        }
        let captured = cmd_rx.try_recv().unwrap().unwrap();
        assert_eq!(captured.exit_code, 3);
        assert_eq!(captured.output, "hi");
        let screen = cmd_view.read_with(cx, |v, _| screen_text(v));
        assert!(screen.contains("echo hi"), "{screen:?}");
        assert!(!screen.contains("__CMD_S_"), "{screen}");
        assert!(!screen.contains("__CMD_E_"), "{screen}");
    }

    #[gpui_kit::test]
    fn sentinel_fallback_flushes_withheld_echo_on_cancel_and_overflow(cx: &mut TestAppContext) {
        let (view, _writes, tx) = make_view(cx, "linux", "posix");
        let rx = view.update(cx, |v, cx| v.run_confirmed_command("sleep 10", cx).unwrap());
        tx.try_send(PtyEvent::Data(b"partial-echo".to_vec()))
            .unwrap();
        cx.run_until_parked();
        assert!(
            !view
                .read_with(cx, |v, _| screen_text(v))
                .contains("partial-echo")
        );
        view.update(cx, |v, cx| v.cancel_confirmed_command(cx));
        assert!(rx.try_recv().unwrap().is_err());
        assert!(
            view.read_with(cx, |v, _| screen_text(v))
                .contains("partial-echo")
        );

        let rx2 = view.update(cx, |v, cx| v.run_confirmed_command("ls", cx).unwrap());
        let big = "x".repeat(8192);
        tx.try_send(PtyEvent::Data(big.into_bytes())).unwrap();
        cx.run_until_parked();
        assert!(view.read_with(cx, |v, _| screen_text(v)).contains("xxxx"));
        view.update(cx, |v, cx| v.cancel_confirmed_command(cx));
        assert!(rx2.try_recv().unwrap().is_err());
    }

    #[cfg(windows)]
    #[gpui_kit::test]
    fn cmd_wrapper_reports_the_child_exit_and_keeps_the_parent_alive(cx: &mut TestAppContext) {
        use std::os::windows::process::CommandExt;
        let (view, writes, tx) = make_view(cx, "windows", "cmd");
        let rx = view.update(cx, |v, cx| {
            v.run_confirmed_command("echo hi& exit 7", cx).unwrap()
        });
        let sent = String::from_utf8(writes.lock().unwrap().pop().unwrap()).unwrap();
        let line = sent.strip_suffix('\r').unwrap();
        let result = std::process::Command::new("cmd.exe")
            .args(["/D", "/C"])
            .raw_arg(format!("{line}& echo parent"))
            .output()
            .unwrap();
        assert!(String::from_utf8_lossy(&result.stdout).contains("parent"));
        tx.try_send(PtyEvent::Data(result.stdout)).unwrap();
        cx.run_until_parked();
        let captured = rx.try_recv().unwrap().unwrap();
        assert_eq!(captured.exit_code, 7);
        assert_eq!(captured.output, "hi");
    }

    #[test]
    fn malformed_non_ascii_nonce_is_replayed_verbatim() {
        let malformed = r#"printf '\033]777;Cmd;0123456789a车;E;%d\007' "$?""#;
        let (display, _) = compact_replay_slice(malformed.as_bytes(), malformed.len());
        assert!(display.is_none());
    }

    #[test]
    fn replay_compacts_exact_posix_wrapper_and_preserves_mismatched_nonces() {
        let nonce = "0123456789ab";
        let cmd = "echo 'hi' && uname -a";
        let wrapped = format!(
            " printf '\\033]777;Cmd;{nonce};S\\007'; eval {}; printf '\\033]777;Cmd;{nonce};E;%d\\007' \"$?\"",
            quote_posix(cmd)
        );
        let mismatched = wrapped.replacen(nonce, "fedcba987654", 1);
        let with_ansi = wrapped
            .replace("eval", "ev\x1b[32mal\x1b[0m")
            .replace("; ", "; \r\n");
        let text = format!("$ {with_ansi}\r\n{mismatched}\r\nprintf hello");
        let mut chunks: Vec<_> = text
            .as_bytes()
            .chunks(31)
            .map(|data| ReplayChunk {
                cols: 80,
                rows: 24,
                data: data.to_vec(),
            })
            .collect();
        compact_capture_replay(&mut chunks);
        let result =
            String::from_utf8(chunks.into_iter().flat_map(|c| c.data).collect::<Vec<_>>()).unwrap();
        assert_eq!(result, format!("$  {cmd}\r\n{mismatched}\r\nprintf hello"));
    }
}
