//! Shell integration and a conservative echo-only fallback. Never construct a
//! command from keystrokes: a local submit merely arms the next echoed line.
mod store;

use std::time::Instant;

use gpui_kit::{Context, EventEmitter};
use kun_core::sftp::RemotePath;
use uuid::Uuid;
use vte::{Parser, Perform};

use super::{TerminalSessionStatus, TerminalView};
pub(crate) use store::{Block, History};

// No profile edits. The hooks expire with the current shell. Commands are
// inferred from the terminal echo, never expanded into shell escape sequences.
pub(crate) const INTEGRATION: &str = concat!(
    r#" if [ -z "${__kun_blocks-}" ]; then "#,
    r#"__kun_precmd() { local rc=$? __kun_path="$PWD" __kun_user; case "$__kun_path" in *[[:cntrl:]]*) __kun_path=;; esac; "#,
    r#"__kun_user=$(/usr/bin/id -un 2>/dev/null) || __kun_user=; case "$__kun_user" in *[[:cntrl:]]*) __kun_user=;; esac; "#,
    r#"printf '\033]133;D;%s\007\033]7;file://localhost%s\007\033]133;A\007\033]777;KunUser;%s\007' "$rc" "${__kun_path//\%/%25}" "$__kun_user"; if [ -n "${BASH_VERSION-}" ]; then return "$rc"; fi; }; "#,
    r#"if [ -n "${ZSH_VERSION-}" ]; then __kun_preexec() { printf '\033]133;C\007'; }; precmd_functions=(__kun_precmd "${precmd_functions[@]}"); preexec_functions+=(__kun_preexec); PROMPT="${PROMPT}%{$(printf '\033]133;B\007')%}"; __kun_blocks=1; "#,
    r#"elif [ -n "${BASH_VERSION-}" ]; then PROMPT_COMMAND="__kun_precmd;${PROMPT_COMMAND-}"; PS1="${PS1}"'\[\e]133;B\a\]'; PS0='\e]133;C\a'"${PS0-}"; __kun_blocks=1; fi; fi"#
);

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
    line: String,
    overflow: bool,
    carriage: bool,
    prompt: Option<String>,
    integrated: bool,
    dirty: bool,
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

pub(super) fn looks_like_prompt(line: &str) -> bool {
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
}

impl Stream {
    fn idle(&self) -> bool {
        self.prompt.is_some() && !self.dirty && !self.alt
    }

    fn reset_line(&mut self) {
        self.line.clear();
        self.carriage = false;
        self.overflow = false;
    }

    fn forget(&mut self) {
        self.submitted = None;
        self.running = None;
        self.finished = None;
    }

    fn begin(&mut self, command: Option<String>) {
        let Some(start) = self.submitted.take() else {
            return;
        };
        let text = command.or_else(|| {
            if self.overflow {
                return None;
            }
            self.line
                .strip_prefix(self.prompt.as_deref()?)
                .map(str::to_owned)
        });
        self.prompt = None;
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
            && self.line.len() <= 512
            && looks_like_prompt(&self.line)
        {
            // Do not relabel an in-progress command ending with "$" as a prompt.
            if self.dirty && self.prompt.is_some() {
                return;
            }
            self.finish(None);
            self.prompt = Some(self.line.clone());
            self.dirty = false;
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
        } else if submit && self.prompt.is_some() && enabled && !self.alt {
            self.submitted = Some(Instant::now());
        }
        if let Some(run) = &mut self.running {
            // Interleaved stdin can contain answers to interactive queries.
            run.hide();
        }
        self.dirty = true;
    }

    fn newline(&mut self) {
        if self.submitted.is_some() {
            self.begin(None);
        } else if let Some(run) = &mut self.running {
            run.append(&self.line, self.overflow);
        }
        self.prompt = None;
        self.reset_line();
    }
}

impl Perform for Stream {
    fn print(&mut self, c: char) {
        if self.alt {
            return;
        }
        if self.carriage {
            self.reset_line();
        }
        if self.line.len() < MAX_LINE {
            self.line.push(c);
        } else {
            self.overflow = true;
        }
        if !self.dirty && self.prompt.is_some() && !c.is_whitespace() {
            self.prompt = None;
        }
    }

    fn execute(&mut self, byte: u8) {
        match byte {
            b'\r' => self.carriage = true,
            b'\n' => self.newline(),
            b'\t' => self.print(' '),
            8 => {
                self.line.pop();
            }
            _ => {}
        }
    }

    fn csi_dispatch(&mut self, params: &vte::Params, intermediate: &[u8], _: bool, action: char) {
        if intermediate == b"?" && matches!(params.iter().next(), Some([1049] | [1047] | [47])) {
            self.alt = action == 'h';
            self.reset_line();
            self.prompt = None;
            self.submitted = None;
            if let Some(run) = &mut self.running {
                run.hide();
            }
        }
        if matches!(action, 'A' | 'B' | 'C' | 'D' | 'H' | 'G' | 'P' | '@') {
            // Non-linear edits cannot be accurately reconstructed by appending bytes.
            self.overflow = true;
        }
    }

    fn osc_dispatch(&mut self, params: &[&[u8]], _: bool) {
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
                self.integrated = true;
                self.user = None;
                self.finish(None);
                self.prompt = None;
                self.reset_line();
            }
            b"B" => {
                self.integrated = true;
                self.dirty = false;
                self.overflow = false;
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
                self.begin(None);
                if let Some(run) = &mut self.running {
                    run.output.clear();
                }
                self.prompt = None;
                self.dirty = true;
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
                    run.append(&self.line, self.overflow);
                }
                self.finish(code);
                self.prompt = None;
                self.reset_line();
            }
            _ => {}
        }
    }
}

impl Recorder {
    pub(super) fn forget(&mut self) {
        self.stream.forget();
    }

    fn feed(&mut self, bytes: &[u8]) {
        self.parser.advance(&mut self.stream, bytes);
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

    pub(super) fn track_history_input(&mut self, data: &[u8], cx: &mut Context<Self>) {
        let enabled = self.command_history.sync(cx.try_global::<History>());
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

    pub(crate) fn enable_shell_integration(&mut self, cx: &mut Context<Self>) {
        self.run_command_snippet(INTEGRATION, cx);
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
        self.command_history.feed(bytes);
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
