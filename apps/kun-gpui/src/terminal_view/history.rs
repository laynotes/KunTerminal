//! Shell integration and a conservative echo-only fallback. Never construct a
//! command from keystrokes: a local submit merely arms the next echoed line.
mod store;

use kun_terminal::TerminalEngine;

use std::time::Instant;

use gpui_kit::{Context, EventEmitter};
pub(super) use kun_core::alias_echo::looks_like_prompt;
use kun_core::sftp::RemotePath;
use uuid::Uuid;
use vte::{Parser, Perform};

use super::aliases::syntax::{self, Transition};
use super::{TerminalSessionStatus, TerminalView};
pub(crate) use store::{Block, History};

// No profile edits. The hooks expire with the current shell. Commands are
// inferred from the terminal echo, never expanded into shell escape sequences.
const INTEGRATION: &str = concat!(
    r#" if [ -z "${__kun_blocks-}" ]; then "#,
    r#"__kun_precmd() { local rc=$? __kun_path="$PWD" __kun_user; case "$__kun_path" in *[[:cntrl:]]*) __kun_path=;; esac; "#,
    r#"__kun_user=$(/usr/bin/id -un 2>/dev/null) || __kun_user=; case "$__kun_user" in *[[:cntrl:]]*) __kun_user=;; esac; "#,
    r#"printf '\033]133;D;%s\007\033]7;file://localhost%s\007\033]133;A\007\033]777;KunUser;%s\007' "$rc" "${__kun_path//\%/%25}" "$__kun_user"; if [ -n "${BASH_VERSION-}" ]; then return "$rc"; fi; }; "#,
    r#"if [ -n "${ZSH_VERSION-}" ]; then __kun_preexec() { printf '\033]133;C\007'; }; precmd_functions=(__kun_precmd "${precmd_functions[@]}"); preexec_functions+=(__kun_preexec); PROMPT="${PROMPT}%{$(printf '\033]133;B\007')%}"; __kun_blocks=1; "#,
    r#"elif [ -n "${BASH_VERSION-}" ]; then PROMPT_COMMAND="__kun_precmd;${PROMPT_COMMAND-}"; PS1="${PS1}"'\[\e]133;B\a\]'; PS0='\e]133;C\a'"${PS0-}"; __kun_blocks=1; fi; fi"#
);

pub(crate) fn integration_script(cols: usize, prompt_cols: usize) -> String {
    super::internal_script::integration_setup(INTEGRATION, cols, prompt_cols)
}

const MAX_LINE: usize = 4096;
const MAX_OUTPUT: usize = 8192;

pub(crate) struct HistoryActivity;
impl EventEmitter<HistoryActivity> for TerminalView {}

#[derive(Default)]
pub(super) struct Recorder {
    parser: Parser,
    stream: Stream,
    generation: usize,
}

#[derive(Default)]
struct Stream {
    cwd: Option<RemotePath>,
    user: Option<String>,
    switched_session: Option<String>,
    // A submit only arms the next echo. Never interpret a password or a
    // command from raw input, even when command history is disabled.
    watch_switch: u8,
    switch_origin: Option<String>,
    shell_change: Option<(Transition, Option<String>)>,
    switch_exit: Option<String>,
    line: String,
    cursor: usize,
    overflow: bool,
    unpositioned: bool,
    prompt: Option<String>,
    continuation: Option<String>,
    integrated: bool,
    dirty: bool,
    in_command: bool,
    submitted: Option<Instant>,
    running: Option<Running>,
    finished: Option<Running>,
    alt: bool,
}

struct Running {
    command: String,
    start: Instant,
    output: String,
    hidden: bool,
    truncated: bool,
    exit: Option<i32>,
}

impl Running {
    fn append(&mut self, line: &str, overflow: bool) {
        if self.hidden || self.truncated {
            return;
        }
        if overflow || self.output.len() + line.len() + 1 > MAX_OUTPUT {
            self.truncated = true;
        } else if store::sensitive(line) {
            self.hide();
        } else {
            self.output.push_str(line);
            self.output.push('\n');
        }
    }

    fn hide(&mut self) {
        self.output.clear();
        self.hidden = true;
    }

    fn append_command_line(&mut self, line: &str) {
        if self.command.len() + line.len() + 1 <= MAX_LINE {
            self.command.push('\n');
            self.command.push_str(line);
        }
    }
}

impl Stream {
    fn idle(&self) -> bool {
        self.prompt.is_some() && !self.dirty && !self.alt
    }

    fn reset_line(&mut self) {
        self.line.clear();
        self.cursor = 0;
        self.overflow = false;
        self.unpositioned = false;
    }

    fn move_left(&mut self, count: usize) {
        for _ in 0..count {
            let Some(previous) = self.line[..self.cursor]
                .char_indices()
                .next_back()
                .map(|(index, _)| index)
            else {
                break;
            };
            self.cursor = previous;
        }
    }

    fn move_right(&mut self, count: usize) {
        for _ in 0..count {
            let Some(current) = self.line[self.cursor..].chars().next() else {
                break;
            };
            self.cursor += current.len_utf8();
        }
    }

    fn move_to_column(&mut self, column: usize) {
        // shortcut: counts characters, not terminal cell widths; refine for wide-glyph editing.
        let target = column.saturating_sub(1);
        self.cursor = self
            .line
            .char_indices()
            .nth(target)
            .map(|(index, _)| index)
            .unwrap_or(self.line.len());
    }

    fn erase_in_line(&mut self, mode: usize) {
        match mode {
            0 => self.line.truncate(self.cursor),
            1 => {
                let end = self.line[self.cursor..]
                    .chars()
                    .next()
                    .map(|c| self.cursor + c.len_utf8())
                    .unwrap_or(self.cursor);
                self.line = self.line[end..].to_owned();
                self.cursor = 0;
            }
            2 | 3 => self.reset_line(),
            _ => {}
        }
    }

    fn insert_spaces(&mut self, count: usize) {
        let room = MAX_LINE.saturating_sub(self.line.len());
        if count > room {
            self.overflow = true;
        }
        let count = count.min(room);
        let spaces = " ".repeat(count);
        self.line.insert_str(self.cursor, &spaces);
    }

    fn delete_chars(&mut self, count: usize) {
        let start = self.cursor;
        let mut end = start;
        for (offset, ch) in self.line[start..].char_indices().take(count) {
            end = start + offset + ch.len_utf8();
        }
        self.line.replace_range(start..end, "");
    }

    fn erase_chars(&mut self, count: usize) {
        let start = self.cursor;
        let mut end = start;
        for (offset, ch) in self.line[start..].char_indices().take(count) {
            end = start + offset + ch.len_utf8();
        }
        if end > start {
            let spaces = " ".repeat(self.line[start..end].chars().count());
            self.line.replace_range(start..end, &spaces);
        }
    }

    fn forget(&mut self) {
        self.submitted = None;
        self.running = None;
        self.finished = None;
        self.continuation = None;
        self.in_command = false;
    }

    fn begin(&mut self, command: Option<String>) {
        let Some(start) = self.submitted.take() else {
            return;
        };
        let text = command.or_else(|| {
            if self.overflow || self.unpositioned {
                return None;
            }
            self.line
                .strip_prefix(self.prompt.as_deref()?)
                .map(|command| command.trim_end().to_owned())
        });
        self.prompt = None;
        self.continuation = None;
        if let Some(command) = text.filter(|s| store::allowed(s, "")) {
            self.running = Some(Running {
                start,
                command,
                exit: None,
                output: String::new(),
                hidden: false,
                truncated: false,
            });
        }
    }

    fn finish(&mut self, exit: Option<i32>) {
        self.submitted = None;
        if let Some(mut run) = self.running.take() {
            run.exit = exit;
            self.finished = Some(run);
        }
    }

    fn detect_idle(&mut self) {
        if !self.integrated
            && !self.alt
            && !self.overflow
            && !self.unpositioned
            && self.line.len() <= 512
            && looks_like_prompt(&self.line)
            && syntax::prompt_command(&self.line).is_none()
        {
            // Do not relabel an in-progress command ending with "$" as a prompt.
            if self.dirty && self.prompt.is_some() {
                return;
            }
            self.finish(None);
            self.prompt = Some(self.line.clone());
            self.continuation = None;
            self.dirty = false;
        }
    }

    fn detect_continuation(&mut self) {
        if self.integrated || self.alt || self.prompt.is_some() || self.continuation.is_some() {
            return;
        }
        let Some(run) = &self.running else {
            return;
        };
        if !command_continues(&run.command) {
            return;
        }
        if let Some(len) = continuation_prompt_prefix(&self.line) {
            self.continuation = Some(self.line[..len].to_owned());
        }
    }

    fn input(&mut self, submit: bool, cancel: bool, enabled: bool) {
        // A command can enter another shell or SSH session. Don't claim
        // the previous account until the shell actually reports it again.
        if submit || cancel {
            self.user = None;
            self.cwd = None;
        }
        if cancel {
            self.submitted = None;
            self.prompt = None;
            self.continuation = None;
        } else if submit && self.prompt.is_some() && enabled && !self.alt {
            self.submitted = Some(Instant::now());
        }
        if let Some(run) = &mut self.running {
            // Interleaved stdin can contain answers to interactive queries.
            // A continuation line is still part of the command being typed.
            let continuing =
                !cancel && (self.continuation.is_some() || command_continues(&run.command));
            if !continuing {
                run.hide();
            }
        }
        self.dirty = true;
    }

    fn inspect_switch_echo(&mut self) {
        if self.watch_switch == 0 {
            return;
        }
        self.watch_switch -= 1;
        let origin = if self.watch_switch == 0 {
            self.switch_origin.take()
        } else {
            self.switch_origin.clone()
        };
        if self.alt || self.overflow {
            return;
        }
        let echoed = (!self.unpositioned)
            .then(|| {
                self.prompt
                    .as_deref()
                    .filter(|prompt| !prompt.trim().is_empty())
                    .and_then(|prompt| {
                        self.line
                            .strip_prefix(prompt)
                            .map(|command| (prompt, command))
                    })
            })
            .flatten()
            .or_else(|| syntax::prompt_command(&self.line));
        if let Some((prompt, command)) = echoed
            && let Some(change) = syntax::transition(command)
        {
            let from = origin.or_else(|| syntax::prompt_user(prompt).map(str::to_owned));
            self.shell_change = Some((change, from));
            self.watch_switch = 0;
            self.switch_origin = None;
            // A login shell will normally not have the original OSC hooks.
            // Its own prompt markers, if present, will re-enable integration.
            self.integrated = false;
        }
    }

    fn newline(&mut self) {
        self.inspect_switch_echo();
        if self.submitted.is_some() {
            self.begin(None);
        } else if !self.take_continuation()
            && let Some(run) = &mut self.running
        {
            run.append(&self.line, self.overflow || self.unpositioned);
        }
        self.prompt = None;
        self.reset_line();
    }

    fn take_continuation(&mut self) -> bool {
        let Some(run) = &self.running else {
            return false;
        };
        let prefix = if let Some(prefix) = self.continuation.take() {
            Some(prefix)
        } else if command_continues(&run.command) {
            continuation_prompt_prefix(&self.line).map(|len| self.line[..len].to_owned())
        } else {
            None
        };
        let Some(prefix) = prefix else {
            return false;
        };
        let text = self
            .line
            .strip_prefix(&prefix)
            .unwrap_or(&self.line)
            .trim_end()
            .to_owned();
        if let Some(run) = &mut self.running {
            run.append_command_line(&text);
        }
        true
    }
}

impl Perform for Stream {
    fn print(&mut self, c: char) {
        if self.alt {
            return;
        }
        if self.cursor > self.line.len() {
            self.cursor = self.line.len();
        }
        if self.cursor == self.line.len() {
            if self.line.len() < MAX_LINE {
                self.line.push(c);
                self.cursor = self.line.len();
            } else {
                self.overflow = true;
            }
        } else if let Some(existing) = self.line[self.cursor..].chars().next() {
            let end = self.cursor + existing.len_utf8();
            let mut encoded = [0u8; 4];
            let replacement = c.encode_utf8(&mut encoded);
            if self.line.len() - (end - self.cursor) + replacement.len() <= MAX_LINE {
                self.line.replace_range(self.cursor..end, replacement);
                self.cursor += replacement.len();
            } else {
                self.overflow = true;
            }
        }
        if !self.dirty && self.prompt.is_some() && !c.is_whitespace() {
            self.prompt = None;
        }
    }

    fn execute(&mut self, byte: u8) {
        match byte {
            b'\r' => self.cursor = 0,
            b'\n' => self.newline(),
            b'\t' => self.print(' '),
            8 | 0x7f => self.move_left(1),
            _ => {}
        }
    }

    fn csi_dispatch(&mut self, params: &vte::Params, intermediate: &[u8], _: bool, action: char) {
        if intermediate == b"?" && matches!(params.iter().next(), Some([1049] | [1047] | [47])) {
            self.alt = action == 'h';
            self.watch_switch = 0;
            self.switch_origin = None;
            self.continuation = None;
            self.in_command = false;
            self.reset_line();
            self.prompt = None;
            self.submitted = None;
            if let Some(run) = &mut self.running {
                run.hide();
            }
        }
        match action {
            'C' => self.move_right(csi_parameter(params, 0, 1)),
            'D' => self.move_left(csi_parameter(params, 0, 1)),
            'G' => self.move_to_column(csi_parameter(params, 0, 1)),
            'H' | 'f' => self.move_to_column(csi_parameter(params, 1, 1)),
            'K' => self.erase_in_line(csi_mode(params)),
            'J' => match csi_mode(params) {
                0 => self.erase_in_line(0),
                2 | 3 => {
                    self.line.clear();
                    self.cursor = 0;
                    self.unpositioned = true;
                }
                _ => {}
            },
            'P' => self.delete_chars(csi_parameter(params, 0, 1)),
            '@' => self.insert_spaces(csi_parameter(params, 0, 1)),
            'X' => self.erase_chars(csi_parameter(params, 0, 1)),
            'A' | 'B' => self.unpositioned = true,
            _ => {}
        }
    }

    fn osc_dispatch(&mut self, params: &[&[u8]], bell: bool) {
        if bell
            && let [b"777", b"KunSu", nonce, b"X"] = params
            && nonce.len() == 32
        {
            self.switch_exit = std::str::from_utf8(nonce).ok().map(str::to_owned);
        }
        // A login shell started under another account will not inherit the
        // previous prompt hooks or working directory. Do not reuse either.
        if let [b"777", b"KunSu", nonce, phase] = params
            && (matches!(*phase, b"R" | b"D" | b"A")
                || (*phase == b"X"
                    && self.switched_session.as_deref().map(str::as_bytes) == Some(*nonce)))
        {
            self.forget();
            self.integrated = false;
            self.prompt = None;
            self.cwd = None;
            self.user = None;
            self.in_command = false;
            // Associate the directory with this switch even if the login
            // shell exits before it can finish the verification handshake.
            self.switched_session = if *phase == b"X" {
                None
            } else {
                std::str::from_utf8(nonce).ok().map(str::to_owned)
            };
            self.reset_line();
            return;
        }
        if let [b"777", b"KunUser", account] = params
            && self.integrated
            && !self.alt
        {
            self.user = std::str::from_utf8(account)
                .ok()
                .filter(|name| super::valid_su_user(name))
                .map(str::to_owned);
            return;
        }
        if params.first() == Some(&b"7".as_slice()) {
            self.cwd = super::directory::osc_directory(params);
            return;
        }
        let [b"133" | b"633", marker, args @ ..] = params else {
            return;
        };
        if self.alt {
            return;
        }
        match *marker {
            b"A" => {
                if self.in_command {
                    self.watch_switch = 0;
                    self.switch_origin = None;
                }
                self.integrated = true;
                self.user = None;
                self.in_command = false;
                self.finish(None);
                self.prompt = None;
                self.reset_line();
            }
            b"B" => {
                self.integrated = true;
                self.dirty = false;
                self.overflow = false;
                self.unpositioned = false;
                self.in_command = false;
                self.prompt = Some(self.line.clone());
            }
            b"E" if params[0] == b"633" => {
                if let Some(text) = args.first().and_then(|raw| std::str::from_utf8(raw).ok()) {
                    let command = text
                        .replace("\\x3b", ";")
                        .replace("\\x0a", "\n")
                        .replace("\\x5c", "\\");
                    if let Some(run) = &mut self.running {
                        if store::allowed(&command, "") {
                            run.command = command;
                        } else {
                            self.running = None;
                        }
                    } else {
                        self.begin(Some(command));
                    }
                }
            }
            b"C" => {
                self.inspect_switch_echo();
                self.begin(None);
                if let Some(run) = &mut self.running {
                    run.output.clear();
                }
                self.prompt = None;
                self.dirty = true;
                self.in_command = true;
                self.reset_line();
            }
            b"D" => {
                let code = args
                    .first()
                    .and_then(|raw| std::str::from_utf8(raw).ok())
                    .and_then(|s| s.parse().ok());
                if !self.line.is_empty()
                    && let Some(run) = &mut self.running
                {
                    run.append(&self.line, self.overflow || self.unpositioned);
                }
                if self.in_command {
                    self.watch_switch = 0;
                    self.switch_origin = None;
                }
                self.finish(code);
                self.prompt = None;
                self.in_command = false;
                self.reset_line();
            }
            _ => {}
        }
    }
}

fn command_continues(command: &str) -> bool {
    let trimmed = command.trim_end_matches(|c| c == ' ' || c == '\t');
    if trimmed.chars().rev().take_while(|c| *c == '\\').count() % 2 == 1 {
        return true;
    }
    let mut single = false;
    let mut double = false;
    let mut escaped = false;
    let mut depth = 0i32;
    for c in command.chars() {
        if escaped {
            escaped = false;
            continue;
        }
        if single {
            if c == '\'' {
                single = false;
            }
            continue;
        }
        match c {
            '\\' => escaped = true,
            '\'' if !double => single = true,
            '"' => double = !double,
            '(' | '[' | '{' if !double => depth += 1,
            ')' | ']' | '}' if !double => depth -= 1,
            _ => {}
        }
    }
    single || double || depth > 0
}

// shortcut: common PS2 markers plus shell quotes and brackets; full shell grammar (if/for, pipes) is not parsed.
fn continuation_prompt_prefix(line: &str) -> Option<usize> {
    let leading = line.len() - line.trim_start_matches(|c| c == ' ' || c == '\t').len();
    let text = &line[leading..];
    for marker in ["... ", ">>> ", ">> ", "> "] {
        if text.starts_with(marker) {
            return Some(leading + marker.len());
        }
    }
    matches!(text, "..." | ">>>" | ">>" | ">").then_some(leading + text.len())
}

fn csi_parameter(params: &vte::Params, index: usize, default: usize) -> usize {
    params
        .iter()
        .nth(index)
        .and_then(|values| values.first().copied())
        .map(|value| (value as usize).max(1))
        .unwrap_or(default)
}

fn csi_mode(params: &vte::Params) -> usize {
    params
        .iter()
        .next()
        .and_then(|values| values.first().copied())
        .unwrap_or(0) as usize
}

impl Recorder {
    pub(super) fn forget(&mut self) {
        self.stream.forget();
    }

    fn feed(&mut self, bytes: &[u8]) {
        self.parser.advance(&mut self.stream, bytes);
        self.stream.detect_continuation();
        self.stream.detect_idle();
    }

    fn sync(&mut self, history: Option<&History>) -> bool {
        if let Some(history) = history {
            if self.generation != history.generation {
                self.generation = history.generation;
                self.stream.forget();
            }
            history.enabled
        } else {
            false
        }
    }
}

impl TerminalView {
    #[cfg(test)]
    pub(super) fn history_has_running(&self) -> bool {
        self.command_history.stream.running.is_some()
    }

    pub(crate) fn reported_user(&self) -> Option<&str> {
        self.command_history.stream.user.as_deref()
    }

    pub(super) fn set_switch_identity(&mut self, account: String) {
        self.command_history.stream.user = Some(account);
    }

    pub(crate) fn running_history_command(&self, history: &History) -> Option<&str> {
        let run = self.command_history.stream.running.as_ref()?;
        if !history.enabled
            || history.generation != self.command_history.generation
            || !store::allowed(&run.command, &history.exclude)
        {
            return None;
        }
        Some(&run.command)
    }

    pub(crate) fn reported_directory(&self) -> Option<&RemotePath> {
        self.command_history.stream.cwd.as_ref()
    }

    pub(crate) fn integration_at_prompt(&self) -> bool {
        self.command_history.stream.integrated && self.history_at_prompt()
    }

    pub(crate) fn history_at_prompt(&self) -> bool {
        self.status == TerminalSessionStatus::Active
            && self.command_run.is_none()
            && self.capture.is_none()
            && self.ime_marked_text.is_empty()
            && !self.engine.is_alt_screen()
            && self.command_history.stream.idle()
    }

    pub(super) fn history_in_command(&self) -> bool {
        self.command_history.stream.in_command
    }

    pub(super) fn history_known_prompt(&self) -> Option<&str> {
        self.command_history.stream.prompt.as_deref()
    }

    pub(super) fn history_dirty(&self) -> bool {
        self.command_history.stream.dirty
    }

    pub(super) fn track_history_input(&mut self, data: &[u8], cx: &mut Context<Self>) {
        let enabled = self.command_history.sync(cx.try_global::<History>());
        let payload = data
            .strip_prefix(b"\x1b[200~")
            .and_then(|rest| rest.strip_suffix(b"\x1b[201~"))
            .unwrap_or(data);
        if data == b"\x03" || data == b"\x04" {
            self.command_history.stream.watch_switch = 0;
            self.command_history.stream.switch_origin = None;
        } else if matches!(payload.last(), Some(b'\r' | b'\n')) {
            let mut body = payload;
            while let Some(rest) = body.strip_suffix(b"\r").or_else(|| body.strip_suffix(b"\n")) {
                body = rest;
            }
            let single_line = !body.iter().any(|b| matches!(b, b'\r' | b'\n'));
            let stream = &mut self.command_history.stream;
            if self.shell == "posix"
                && !stream.in_command
                && self.capture.is_none()
                && self.command_run.is_none()
                && self.alias_inject.is_none()
                && !self.engine.is_alt_screen()
                && single_line
            {
                if stream.user.is_some() {
                    stream.switch_origin = stream.user.clone();
                } else if stream.watch_switch == 0 {
                    stream.switch_origin = None;
                }
                stream.watch_switch = stream.watch_switch.saturating_add(1).min(16);
            } else if !single_line {
                stream.watch_switch = 0;
                stream.switch_origin = None;
            }
        }
        self.command_history.stream.input(
            data == b"\r" || data == b"\n",
            data == b"\x03" || data == b"\x04" || self.capture.is_some(),
            enabled && self.alias_inject.is_none() && !self.engine.is_alt_screen(),
        );
    }

    pub(super) fn observe_history(&mut self, bytes: &[u8], cx: &mut Context<Self>) {
        let running = self.command_history.stream.running.is_some();
        let enabled = self.command_history.sync(cx.try_global::<History>());
        if !enabled
            || self.command_run.is_some()
            || self.capture.is_some()
            || self.alias_inject.is_some()
        {
            self.command_history.stream.forget();
        }
        self.command_history.feed(bytes);
        if let Some((change, from)) = self.command_history.stream.shell_change.take() {
            self.begin_alias_change(change, from, None, cx);
        }
        if let Some(nonce) = self.command_history.stream.switch_exit.take() {
            self.alias_switch_exited(nonce, cx);
        }
        let stream = &self.command_history.stream;
        if stream.idle()
            && let Some(account) = stream
                .user
                .as_deref()
                .or_else(|| stream.prompt.as_deref().and_then(syntax::prompt_user))
            && self.alias_owner_changed(account)
        {
            self.invalidate_alias_owner(true, cx);
        }
        if running != self.command_history.stream.running.is_some() {
            cx.emit(HistoryActivity);
        }
        self.store_block(cx);
    }

    pub(super) fn close_history_block(&mut self, cx: &mut Context<Self>) {
        if self.command_history.sync(cx.try_global::<History>()) {
            self.command_history.stream.finish(None);
            self.store_block(cx);
        }
        self.command_history = Recorder::default();
    }

    fn store_block(&mut self, cx: &mut Context<Self>) {
        let Some(run) = self.command_history.stream.finished.take() else {
            return;
        };
        let elapsed = run.start.elapsed().as_millis() as u64;
        let block = Block {
            id: Uuid::new_v4(),
            command: run.command,
            session: self.session_id.clone(),
            host: self.display_title(),
            connection: self.connection_id.clone(),
            shell: self.shell_family().to_owned(),
            started: jiff::Timestamp::now().as_second() - (elapsed / 1000) as i64,
            elapsed_ms: elapsed,
            exit: run.exit,
            starred: false,
            output: (!run.hidden).then(|| {
                let mut text = run.output.trim_end().to_owned();
                if run.truncated {
                    text.push_str("\n…");
                }
                text
            }),
        };
        if cx.has_global::<History>() {
            cx.global_mut::<History>().push(block);
        }
    }

    pub(crate) fn prompt_cursor_context(&self) -> (usize, usize) {
        let snap = self.engine.snapshot(&self.palette());
        let cols = snap.cols.max(1);
        (cols, snap.cursor.col.min(cols))
    }

    pub(crate) fn enable_shell_integration(&mut self, script: &str, cx: &mut Context<Self>) {
        self.run_command_snippet(script, cx);
        self.command_history.stream.forget();
        self.command_history.stream.prompt = None;
    }

    pub(crate) fn insert_history(&mut self, command: &str, cx: &mut Context<Self>) -> bool {
        let Some(history) = cx.try_global::<History>() else {
            return false;
        };
        if !self.history_at_prompt()
            || command.chars().any(char::is_control)
            || !store::allowed(command, &history.exclude)
        {
            return false;
        }
        self.send_pasted_text(command, cx);
        true
    }

    pub(super) fn replay_history_metadata(&mut self, bytes: &[u8], restored: bool) {
        self.command_history.stream.watch_switch = 0;
        self.command_history.stream.switch_origin = None;
        self.command_history.feed(bytes);
        self.command_history.stream.switch_exit = None;
        self.command_history.stream.forget();
        // A restored session may have received other input while detached.
        // Its last archived prompt is not authorization to send anything.
        if restored {
            self.command_history.stream.user = None;
            self.command_history.stream.prompt = None;
            self.command_history.stream.dirty = true;
        }
    }
}

#[cfg(test)]
mod tests;
