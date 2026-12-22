use async_channel::{Receiver, Sender};
use gpui_kit::Context;
use uuid::Uuid;

use super::{TerminalEngine, TerminalSessionStatus, TerminalView};

pub(crate) struct CapturedCommand {
    pub output: String,
    pub exit_code: i32,
}

pub(super) struct CommandCapture {
    start: Vec<u8>,
    end_prefix: Vec<u8>,
    buffer: Vec<u8>,
    started: bool,
    result: Sender<Result<CapturedCommand, String>>,
}

impl CommandCapture {
    pub(super) fn feed(&mut self, bytes: &[u8]) -> bool {
        self.buffer.extend_from_slice(bytes);
        if !self.started {
            if let Some(index) = find(&self.buffer, &self.start) {
                self.buffer.drain(..index + self.start.len());
                self.started = true;
            } else {
                let keep = self.start.len().saturating_sub(1);
                self.buffer.drain(..self.buffer.len().saturating_sub(keep));
                return false;
            }
        }
        if let Some(index) = find(&self.buffer, &self.end_prefix) {
            let tail = &self.buffer[index + self.end_prefix.len()..];
            if let Some(end) = tail.iter().position(|&b| b == 31) {
                let exit_code = String::from_utf8_lossy(&tail[..end]).parse::<i32>();
                let result = exit_code
                    .map(|exit_code| CapturedCommand {
                        output: String::from_utf8_lossy(&self.buffer[..index])
                            .trim()
                            .to_owned(),
                        exit_code,
                    })
                    .map_err(|_| crate::i18n::tr("终端未返回有效退出码。").to_owned());
                let _ = self.result.try_send(result);
                return true;
            }
        }
        if self.buffer.len() > 1024 * 1024 {
            let _ = self.result.try_send(Err(crate::i18n::tr(
                "命令输出超过 1 MiB，可在终端查看完整输出。",
            )
            .into()));
            return true;
        }
        false
    }

    pub(super) fn fail(self, reason: &str) {
        let _ = self.result.try_send(Err(reason.into()));
    }
}

fn find(bytes: &[u8], needle: &[u8]) -> Option<usize> {
    bytes
        .windows(needle.len())
        .position(|window| window == needle)
}

impl TerminalView {
    pub(crate) fn ai_context(&self) -> String {
        let text = self
            .engine
            .text_in_selection((0, 0), (self.engine.cols() - 1, self.engine.rows() - 1));
        let mut start = text.len().saturating_sub(8000);
        while !text.is_char_boundary(start) {
            start += 1;
        }
        text[start..].to_owned()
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
        let id = Uuid::new_v4().simple().to_string();
        let start = format!("KUN:{id}:start");
        let end = format!("KUN:{id}:end:");
        let line = if self.shell_os == "windows" {
            let escaped = command.replace('\'', "''");
            format!(
                "[Console]::Write([char]30 + '{start}' + [char]31); & ([ScriptBlock]::Create('{escaped}')); if ($?) {{ $kun = 0 }} else {{ $kun = 1 }}; [Console]::Write([char]30 + '{end}' + $kun + [char]31)\r"
            )
        } else {
            let quote = |text: &str| format!("'{}'", text.replace('\'', "'\\''"));
            let script = format!(
                "printf '\\036%s\\037' {start}; sh -c {}; status=$?; printf '\\036%s%s\\037' {end} \"$status\"",
                quote(command)
            );
            format!("sh -c {}\r", quote(&script))
        };
        let (result, receiver) = async_channel::bounded(1);
        self.capture = Some(CommandCapture {
            start: format!("\x1e{start}\x1f").into_bytes(),
            end_prefix: format!("\x1e{end}").into_bytes(),
            buffer: Vec::new(),
            started: false,
            result,
        });
        self.write_bytes(line.as_bytes(), cx);
        Ok(receiver)
    }

    pub(crate) fn cancel_confirmed_command(&mut self, cx: &mut Context<Self>) {
        if let Some(capture) = self.capture.take() {
            self.write_bytes(b"\x03", cx);
            capture.fail(crate::i18n::tr("已取消命令。"));
        }
    }
}
