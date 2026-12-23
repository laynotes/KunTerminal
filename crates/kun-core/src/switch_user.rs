//! Shared switch-user strategy resolution, shell builders, and OSC handshake observers.
use kun_proto::{CustomCommand, SwitchStrategy};
use vte::Perform;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SwitchPlan {
    pub strategy: SwitchStrategy,
    pub target: String,
}

impl SwitchPlan {
    pub fn new(strategy: SwitchStrategy, target: impl Into<String>) -> Self {
        Self {
            strategy,
            target: target.into(),
        }
    }

    pub fn display(&self) -> String {
        match self.strategy {
            SwitchStrategy::DirectSu => format!("su - {}", self.target),
            SwitchStrategy::ViaRootSu => format!("su - root → su - {}", self.target),
            SwitchStrategy::Sudo => {
                if self.target == "root" {
                    "sudo -i".to_owned()
                } else {
                    format!("sudo -iu {}", self.target)
                }
            }
        }
    }
}

pub fn is_password_prompt(line: &str) -> bool {
    let Some(label) = line.trim().strip_suffix([':', '：']) else {
        return false;
    };
    let label = label.trim_end();
    label.eq_ignore_ascii_case("password") || matches!(label, "密码" | "口令")
}

// This name is the only user-controlled word in two nested shell commands.
// Keep it to one literal account name, never an option, expansion or script.
pub fn valid_su_user(user: &str) -> bool {
    matches!(
        user.as_bytes().first(),
        Some(b'a'..=b'z' | b'A'..=b'Z' | b'_')
    ) && user.len() <= 128
        && user
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'.' | b'-'))
}

fn legacy_su_target(command: &CustomCommand) -> Option<&str> {
    match command.steps.as_slice() {
        // Legacy 2-step `su - root` -> password.
        [start, password] => {
            if !start.secret
                && password.secret
                && start.wait_for.trim().is_empty()
                && start.send.trim() == "su - root"
                && is_password_prompt(&password.wait_for)
            {
                Some("root")
            } else {
                None
            }
        }
        // Legacy 3-step `su - root` -> password -> `su - <user>`.
        [start, password, target] => {
            if start.secret
                || !password.secret
                || target.secret
                || !start.wait_for.trim().is_empty()
                || start.send.trim() != "su - root"
                || !is_password_prompt(&password.wait_for)
                || !matches!(target.wait_for.trim(), "#" | "出现#" | "出现 #")
            {
                return None;
            }
            let user = target.send.trim().strip_prefix("su - ")?;
            valid_su_user(user).then_some(user)
        }
        _ => None,
    }
}

/// Resolve structured `switch_user` commands or legacy 2/3-step `su` templates.
/// Never reinterpret arbitrary custom sequences.
pub fn resolve_switch(command: &CustomCommand) -> Option<SwitchPlan> {
    if let Some(spec) = &command.switch_user {
        let user = spec.target_user.trim();
        if !valid_su_user(user)
            || (spec.strategy == SwitchStrategy::ViaRootSu && user == "root")
        {
            return None;
        }
        return Some(SwitchPlan {
            strategy: spec.strategy,
            target: user.to_owned(),
        });
    }
    let user = legacy_su_target(command)?;
    let strategy = if user == "root" {
        SwitchStrategy::DirectSu
    } else {
        SwitchStrategy::ViaRootSu
    };
    Some(SwitchPlan {
        strategy,
        target: user.to_owned(),
    })
}

/// Return the validated target account for a structured or legacy switch-user command.
pub fn su_target(command: &CustomCommand) -> Option<&str> {
    if let Some(spec) = &command.switch_user {
        let user = spec.target_user.trim();
        if !valid_su_user(user)
            || (spec.strategy == SwitchStrategy::ViaRootSu && user == "root")
        {
            return None;
        }
        return Some(user);
    }
    legacy_su_target(command)
}

/// Extract the decrypted password (if configured) from a resolved switch-user command.
pub fn switch_password(command: &CustomCommand) -> Result<Option<String>, &'static str> {
    if let Some(spec) = &command.switch_user {
        if spec.has_password || !spec.password.is_empty() {
            if spec.password.is_empty() {
                return Err("SWITCH_USER_FAILED");
            }
            return Ok(Some(spec.password.clone()));
        }
        return if spec.strategy == SwitchStrategy::Sudo {
            Ok(None)
        } else {
            Err("SWITCH_USER_FAILED")
        };
    }
    command
        .steps
        .iter()
        .find(|step| step.secret)
        .filter(|step| !step.send.is_empty())
        .map(|step| Some(step.send.clone()))
        .ok_or("SWITCH_USER_FAILED")
}

pub fn quote_shell(text: &str) -> String {
    format!("'{}'", text.replace('\'', "'\\''"))
}

fn via_root_bootstrap_script(nonce: &str, user: &str) -> String {
    // Use positional parameters for the non-secret script. The password only
    // goes to an isolated no-echo reader and a builtin pipe writer; exec drops
    // it before the target shell or command starts.
    format!(
        concat!(
            r#"set +ax; unset p; PATH=/usr/bin:/bin; k="\033]777;KunSu;{0}"; "#,
            r#"[[ -t 0 && -x /bin/su && -x /usr/bin/id ]] || {{ printf "$k;N\007"; exit 1; }}; "#,
            r#"[[ $(LC_ALL=C /bin/su --help </dev/null 2>&1) == *--session-command* ]] || {{ printf "$k;U\007"; exit 1; }}; "#,
            r#"/usr/bin/id -u {1} >/dev/null 2>&1 || {{ printf "$k;M\007"; exit 1; }}; "#,
            r#"if (( EUID == 0 )); then exec /bin/bash -pc "$1"; fi; "#,
            r#"t=$(stty -g) && trap "stty $t" EXIT && stty -echo || {{ printf "$k;N\007"; exit 1; }}; "#,
            r#"printf "$k;R\007" && IFS= read -r p && stty "$t" && trap - EXIT && "#,
            r#"exec /bin/su -l -c "$1" root < <(builtin printf "%s\n" "$p")"#,
        ),
        nonce, user,
    )
}

fn direct_su_bootstrap_script(nonce: &str, user: &str, interactive: bool) -> String {
    let (session_check, root_exec, auth_exec) = if interactive {
        (
            r#"[[ $(LC_ALL=C /bin/su --help </dev/null 2>&1) == *--session-command* ]] || { printf "$k;U\007"; exit 1; }; "#,
            format!(r#"exec /bin/su -l --session-command "$1" {user} </dev/tty"#),
            format!(
                r#"exec /bin/su -l --session-command "$1" {user} < <(builtin printf "%s\n" "$p")"#
            ),
        )
    } else {
        (
            "",
            format!(r#"exec /bin/su -l -c "$1" {user} </dev/null"#),
            format!(r#"exec /bin/su -l -c "$1" {user} < <(builtin printf "%s\n" "$p")"#),
        )
    };
    format!(
        concat!(
            r#"set +ax; unset p; PATH=/usr/bin:/bin; k="\033]777;KunSu;{0}"; "#,
            r#"[[ -t 0 && -x /bin/su && -x /usr/bin/id ]] || {{ printf "$k;N\007"; exit 1; }}; "#,
            r#"{2}"#,
            r#"/usr/bin/id -u {1} >/dev/null 2>&1 || {{ printf "$k;M\007"; exit 1; }}; "#,
            r#"if (( EUID == 0 )); then {3}; fi; "#,
            r#"t=$(stty -g) && trap "stty $t" EXIT && stty -echo || {{ printf "$k;N\007"; exit 1; }}; "#,
            r#"printf "$k;R\007" && IFS= read -r p && stty "$t" && trap - EXIT && "#,
            r#"{4}"#,
        ),
        nonce, user, session_check, root_exec, auth_exec,
    )
}

fn sudo_bootstrap_script(nonce: &str, user: &str, interactive: bool, has_password: bool) -> String {
    let non_interactive_stdin = if interactive { "</dev/tty" } else { "</dev/null" };
    let auth_tail = if has_password {
        format!(
            concat!(
                r#"t=$(stty -g) && trap "stty $t" EXIT && stty -echo || {{ printf "$k;N\007"; exit 1; }}; "#,
                r#"printf "$k;R\007" && IFS= read -r p && stty "$t" && trap - EXIT && "#,
                r#"exec "$S" -S -p "" -H -u {0} -- /bin/sh -c "$1" < <(builtin printf "%s\n" "$p")"#,
            ),
            user
        )
    } else {
        r#"printf "$k;P\007"; exit 1"#.to_owned()
    };
    format!(
        concat!(
            r#"set +ax; unset p; PATH=/usr/bin:/bin:/usr/sbin:/sbin; k="\033]777;KunSu;{0}"; "#,
            r#"S=$(command -v sudo 2>/dev/null); "#,
            r#"[[ -t 0 && -n "$S" && -x "$S" && -x /usr/bin/id ]] || {{ printf "$k;N\007"; exit 1; }}; "#,
            r#"/usr/bin/id -u {1} >/dev/null 2>&1 || {{ printf "$k;M\007"; exit 1; }}; "#,
            r#"if (( EUID == 0 )) || "$S" -n -H -u {1} true </dev/null 2>/dev/null; then exec "$S" -n -H -u {1} -- /bin/sh -c "$1" {2}; fi; "#,
            r#"{3}"#,
        ),
        nonce, user, non_interactive_stdin, auth_tail,
    )
}

fn interactive_verify(user: &str, nonce: &str, filter: &str) -> String {
    format!(
        concat!(
            r#"k="\033]777;KunSu;{0}"; u=$(/usr/bin/id -un) || exit 1; "#,
            r#"[ "$u" = {1} ] || {{ printf "$k;I\007"; exit 1; }}; "#,
            r#"[ -t 0 ] && [ -x "$SHELL" ] || exit 1; "#,
            r#"case "$PWD" in *[[:cntrl:]]*|*%*) ;; *) printf "\033]7;file://localhost%s\007" "$PWD";; esac; "#,
            r#"printf "$k;V;%s\007" "$u"; {2}"#,
            r#"case "$SHELL" in */bash|*/zsh) exec "$SHELL" -il;; *) exec "$SHELL" -i;; esac"#,
        ),
        nonce, user, filter,
    )
}

fn exec_verify(user: &str, nonce: &str, command: &str) -> String {
    format!(
        concat!(
            r#"k="\033]777;KunSu;{0}"; u=$(/usr/bin/id -un) || exit 1; "#,
            r#"[ "$u" = {1} ] || {{ printf "$k;I\007"; exit 1; }}; "#,
            r#"TERM=dumb; export TERM; printf "$k;B\007"; "#,
            r#"/bin/sh -c {2}; rc=$?; printf "$k;E;%d\007" "$rc"; exit "$rc""#,
        ),
        nonce,
        user,
        quote_shell(command),
    )
}

fn wrap_bootstrap(bootstrap: &str, enter: &str, nonce: &str) -> String {
    format!(
        r#" /bin/bash -pc {} kun {} ; (set -- "$?"; printf '\033]777;KunSu;{nonce};X\007'; exit "$1")"#,
        quote_shell(bootstrap),
        quote_shell(enter)
    )
}

/// Run a fixed protocol server instead of an interactive login shell. The
/// authentication pipe must not become the server's stdin. OpenSSH attaches
/// the same read/write PTY slave to fd 1, including across su -c (where a
/// controlling /dev/tty is not guaranteed). Leave failure handling to the
/// caller if the remote PTY cannot be made binary safe.
pub(crate) fn su_stream_script(plan: &SwitchPlan, nonce: &str, server: &str) -> String {
    let user = plan.target.as_str();
    debug_assert!(valid_su_user(user));
    let run = format!(
        r#"exec 0<&1 2>/dev/null; PATH=/usr/bin:/bin; stty raw -echo -echonl || exit 1; {server}"#
    );
    let (bootstrap, enter) = match plan.strategy {
        SwitchStrategy::DirectSu => (direct_su_bootstrap_script(nonce, user, false), run),
        SwitchStrategy::ViaRootSu => (
            via_root_bootstrap_script(nonce, user),
            format!(
                r#"exec /bin/su -l --session-command {} {user} </dev/null"#,
                quote_shell(&run)
            ),
        ),
        SwitchStrategy::Sudo => unreachable!("sudo uses a non-PTY channel"),
    };
    let enter = format!(r#"printf "\033]777;KunSu;{nonce};A\007"; {enter}"#);
    wrap_bootstrap(&bootstrap, &enter, nonce)
}

/// Legacy two-hop `su - root` -> `su - <user>` interactive script (kept for replay matching).
pub fn su_interactive_script(user: &str, nonce: &str, filter: &str) -> String {
    debug_assert!(valid_su_user(user));
    let verify = interactive_verify(user, nonce, filter);
    let enter = format!(
        r#"printf "\033]777;KunSu;{nonce};A\007"; exec /bin/su -l --session-command {} {user} </dev/tty"#,
        quote_shell(&verify)
    );
    let bootstrap = via_root_bootstrap_script(nonce, user);
    wrap_bootstrap(&bootstrap, &enter, nonce)
}

pub fn switch_interactive_script(
    plan: &SwitchPlan,
    nonce: &str,
    filter: &str,
    has_password: bool,
) -> String {
    let user = plan.target.as_str();
    debug_assert!(valid_su_user(user));
    match plan.strategy {
        SwitchStrategy::ViaRootSu => su_interactive_script(user, nonce, filter),
        SwitchStrategy::DirectSu => {
            let verify = interactive_verify(user, nonce, filter);
            let enter = format!(
                r#"printf "\033]777;KunSu;{nonce};A\007"; exec </dev/tty; {verify}"#
            );
            let bootstrap = direct_su_bootstrap_script(nonce, user, true);
            wrap_bootstrap(&bootstrap, &enter, nonce)
        }
        SwitchStrategy::Sudo => {
            let verify = interactive_verify(user, nonce, filter);
            let enter = format!(
                concat!(
                    r#"printf "\033]777;KunSu;{0};A\007"; exec </dev/tty; "#,
                    r#"cd "${{HOME:-/}}" 2>/dev/null || true; "#,
                    r#"if command -v getent >/dev/null 2>&1; then s=$(getent passwd {1} 2>/dev/null); s=${{s##*:}}; [ -n "$s" ] && [ -x "$s" ] && SHELL="$s"; export SHELL; fi; "#,
                    r#"{2}"#,
                ),
                nonce, user, verify,
            );
            let bootstrap = sudo_bootstrap_script(nonce, user, true, has_password);
            wrap_bootstrap(&bootstrap, &enter, nonce)
        }
    }
}

pub fn su_exec_script(user: &str, nonce: &str, command: &str) -> String {
    debug_assert!(valid_su_user(user));
    let run_verify = exec_verify(user, nonce, command);
    let enter = format!(
        r#"printf "\033]777;KunSu;{nonce};A\007"; exec /bin/su -l --session-command {} {user} </dev/tty"#,
        quote_shell(&run_verify)
    );
    let bootstrap = via_root_bootstrap_script(nonce, user);
    wrap_bootstrap(&bootstrap, &enter, nonce)
}

pub fn switch_exec_script(
    plan: &SwitchPlan,
    nonce: &str,
    command: &str,
    has_password: bool,
) -> String {
    let user = plan.target.as_str();
    debug_assert!(valid_su_user(user));
    match plan.strategy {
        SwitchStrategy::ViaRootSu => su_exec_script(user, nonce, command),
        SwitchStrategy::DirectSu => {
            let run_verify = exec_verify(user, nonce, command);
            let enter = format!(r#"printf "\033]777;KunSu;{nonce};A\007"; {run_verify}"#);
            let bootstrap = direct_su_bootstrap_script(nonce, user, false);
            wrap_bootstrap(&bootstrap, &enter, nonce)
        }
        SwitchStrategy::Sudo => {
            let run_verify = exec_verify(user, nonce, command);
            let enter = format!(
                r#"printf "\033]777;KunSu;{nonce};A\007"; cd "${{HOME:-/}}" 2>/dev/null || true; {run_verify}"#
            );
            let bootstrap = sudo_bootstrap_script(nonce, user, false, has_password);
            wrap_bootstrap(&bootstrap, &enter, nonce)
        }
    }
}

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum SuError {
    Unsupported,
    MissingUser,
    PasswordRequired,
    AuthDenied,
    Mismatch,
    TargetFailed,
    Interrupted,
}

impl SuError {
    pub fn code(self) -> &'static str {
        match self {
            Self::AuthDenied | Self::PasswordRequired => "AUTH_FAILED",
            Self::Unsupported
            | Self::MissingUser
            | Self::Mismatch
            | Self::TargetFailed
            | Self::Interrupted => "SWITCH_USER_FAILED",
        }
    }
}

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum SwitchSignal {
    Waiting,
    Ready,
    Verified,
    Failed(SuError),
}

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
enum SwitchPhase {
    Start,
    Authenticate,
    Switch,
    AwaitShell,
    Live,
}

pub struct SuSwitchObserver {
    nonce: String,
    target: String,
    phase: SwitchPhase,
    signal: SwitchSignal,
}

impl SuSwitchObserver {
    pub fn new(user: &str, nonce: &str) -> Self {
        Self {
            nonce: nonce.to_owned(),
            target: user.to_owned(),
            phase: SwitchPhase::Start,
            signal: SwitchSignal::Waiting,
        }
    }

    pub fn observe(&mut self, parser: &mut vte::Parser, bytes: &[u8]) -> SwitchSignal {
        self.signal = SwitchSignal::Waiting;
        let consumed = parser.advance_until_terminated(self, bytes);
        if self.signal == SwitchSignal::Ready && consumed != bytes.len() {
            self.phase = SwitchPhase::Start;
            return SwitchSignal::Failed(SuError::Interrupted);
        }
        if self.phase == SwitchPhase::Live && self.signal == SwitchSignal::Waiting {
            return SwitchSignal::Verified;
        }
        self.signal
    }

    /// Protocol servers wait for a client request and never send a shell prompt.
    pub(crate) fn observe_stream(
        &mut self,
        parser: &mut vte::Parser,
        bytes: &[u8],
    ) -> SwitchSignal {
        match self.observe(parser, bytes) {
            SwitchSignal::Waiting if self.phase == SwitchPhase::AwaitShell => {
                SwitchSignal::Verified
            }
            signal => signal,
        }
    }
}

impl Perform for SuSwitchObserver {
    fn print(&mut self, c: char) {
        if self.phase == SwitchPhase::AwaitShell && !c.is_whitespace() {
            self.phase = SwitchPhase::Live;
        }
    }

    fn osc_dispatch(&mut self, params: &[&[u8]], bell: bool) {
        let [b"777", b"KunSu", id, state, args @ ..] = params else {
            return;
        };
        if !bell || *id != self.nonce.as_bytes() {
            return;
        }
        match (self.phase, *state, args) {
            (SwitchPhase::Start, b"R", []) => {
                self.phase = SwitchPhase::Authenticate;
                self.signal = SwitchSignal::Ready;
            }
            (SwitchPhase::Start, b"N" | b"U", []) => {
                self.signal = SwitchSignal::Failed(SuError::Unsupported)
            }
            (SwitchPhase::Start, b"M", []) => {
                self.signal = SwitchSignal::Failed(SuError::MissingUser)
            }
            (SwitchPhase::Start, b"P", []) => {
                self.signal = SwitchSignal::Failed(SuError::PasswordRequired)
            }
            (SwitchPhase::Start | SwitchPhase::Authenticate, b"A", []) => {
                self.phase = SwitchPhase::Switch
            }
            (SwitchPhase::Switch, b"V", [user]) if *user == self.target.as_bytes() => {
                self.phase = SwitchPhase::AwaitShell
            }
            (SwitchPhase::Switch, b"V" | b"I", _) => {
                self.signal = SwitchSignal::Failed(SuError::Mismatch)
            }
            (_, b"X", []) => {
                self.signal = SwitchSignal::Failed(match self.phase {
                    SwitchPhase::Start => SuError::Unsupported,
                    SwitchPhase::Authenticate => SuError::AuthDenied,
                    _ => SuError::TargetFailed,
                })
            }
            _ => {}
        }
    }

    fn terminated(&self) -> bool {
        self.signal != SwitchSignal::Waiting
    }
}

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum ExecSignal {
    Waiting,
    Ready,
    Finished(i32),
    Failed(SuError),
}

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
enum ExecPhase {
    Start,
    Authenticate,
    Switch,
    Running,
    Done,
}

/// Tracks the `su_exec_script` / `switch_exec_script` OSC handshake and captures raw command output
/// strictly between `\x1b]777;KunSu;<nonce>;B\x07` and `\x1b]777;KunSu;<nonce>;E;<rc>\x07`.
pub struct SuExecObserver {
    nonce: String,
    begin_marker: Vec<u8>,
    end_prefix: Vec<u8>,
    phase: ExecPhase,
    pending: Vec<u8>,
    output: Vec<u8>,
    max_output: usize,
    overflowed: bool,
}

impl SuExecObserver {
    pub fn new(nonce: &str, max_output: usize) -> Self {
        Self {
            nonce: nonce.to_owned(),
            begin_marker: format!("\x1b]777;KunSu;{nonce};B\x07").into_bytes(),
            end_prefix: format!("\x1b]777;KunSu;{nonce};E;").into_bytes(),
            phase: ExecPhase::Start,
            pending: Vec::new(),
            output: Vec::new(),
            max_output,
            overflowed: false,
        }
    }

    /// Command data only. Never expose buffered switch prompts, markers or credentials.
    pub(crate) fn running_output(&self) -> &[u8] {
        if self.is_running() { &self.output } else { &[] }
    }

    pub fn take_output(&mut self) -> Vec<u8> {
        let mut raw = std::mem::take(&mut self.output);
        raw.retain(|&b| b != b'\r');
        raw
    }

    pub fn overflowed(&self) -> bool {
        self.overflowed
    }

    pub(crate) fn is_running(&self) -> bool {
        self.phase == ExecPhase::Running
    }

    pub fn feed(&mut self, bytes: &[u8]) -> ExecSignal {
        if self.phase == ExecPhase::Done {
            return ExecSignal::Waiting;
        }
        self.pending.extend_from_slice(bytes);
        if self.phase != ExecPhase::Running {
            return self.advance_handshake();
        }
        self.advance_running()
    }

    fn advance_handshake(&mut self) -> ExecSignal {
        let prefix = format!("\x1b]777;KunSu;{};", self.nonce).into_bytes();
        loop {
            let Some(pos) = find_subslice(&self.pending, &prefix) else {
                // Keep enough trailing bytes in case the marker splits across packets.
                let keep = prefix.len().saturating_sub(1);
                if self.pending.len() > keep {
                    let drop_len = self.pending.len() - keep;
                    self.pending.drain(..drop_len);
                }
                return ExecSignal::Waiting;
            };
            let after_prefix = pos + prefix.len();
            let Some(rel_bel) = self.pending[after_prefix..].iter().position(|&b| b == 0x07) else {
                if pos > 0 {
                    self.pending.drain(..pos);
                }
                return ExecSignal::Waiting;
            };
            let payload = self.pending[after_prefix..after_prefix + rel_bel].to_vec();
            let end = after_prefix + rel_bel + 1;
            self.pending.drain(..end);
            match (self.phase, payload.as_slice()) {
                (ExecPhase::Start, b"R") => {
                    self.phase = ExecPhase::Authenticate;
                    // Reject unexpected trailing bytes right after R.
                    if !self.pending.is_empty() {
                        self.phase = ExecPhase::Start;
                        return ExecSignal::Failed(SuError::Interrupted);
                    }
                    return ExecSignal::Ready;
                }
                (ExecPhase::Start, b"N" | b"U") => {
                    self.phase = ExecPhase::Done;
                    return ExecSignal::Failed(SuError::Unsupported);
                }
                (ExecPhase::Start, b"M") => {
                    self.phase = ExecPhase::Done;
                    return ExecSignal::Failed(SuError::MissingUser);
                }
                (ExecPhase::Start, b"P") => {
                    self.phase = ExecPhase::Done;
                    return ExecSignal::Failed(SuError::PasswordRequired);
                }
                (ExecPhase::Start | ExecPhase::Authenticate, b"A") => {
                    self.phase = ExecPhase::Switch;
                }
                (ExecPhase::Switch, b"I") => {
                    self.phase = ExecPhase::Done;
                    return ExecSignal::Failed(SuError::Mismatch);
                }
                (ExecPhase::Switch, b"B") => {
                    self.phase = ExecPhase::Running;
                    let _ = &self.begin_marker;
                    return self.advance_running();
                }
                (_, b"X") => {
                    let err = match self.phase {
                        ExecPhase::Start => SuError::Unsupported,
                        ExecPhase::Authenticate => SuError::AuthDenied,
                        _ => SuError::TargetFailed,
                    };
                    self.phase = ExecPhase::Done;
                    return ExecSignal::Failed(err);
                }
                _ => {}
            }
        }
    }

    fn advance_running(&mut self) -> ExecSignal {
        if let Some(pos) = find_subslice(&self.pending, &self.end_prefix) {
            let after_prefix = pos + self.end_prefix.len();
            if let Some(rel_bel) = self.pending[after_prefix..].iter().position(|&b| b == 0x07) {
                let rc_str =
                    std::str::from_utf8(&self.pending[after_prefix..after_prefix + rel_bel])
                        .unwrap_or("");
                let code = rc_str.parse::<i32>().unwrap_or(1);
                let end = after_prefix + rel_bel + 1;
                let chunk: Vec<u8> = self.pending[..pos].to_vec();
                self.pending.drain(..end);
                self.append_output(&chunk);
                self.phase = ExecPhase::Done;
                return ExecSignal::Finished(code);
            }
            // Wait for BEL to terminate the end marker.
            if pos > 0 {
                let chunk: Vec<u8> = self.pending.drain(..pos).collect();
                self.append_output(&chunk);
            }
            return ExecSignal::Waiting;
        }
        // Check if a suffix of `pending` could be a partial prefix of `end_prefix`.
        let max_keep = self
            .end_prefix
            .len()
            .saturating_sub(1)
            .min(self.pending.len());
        let mut keep = 0;
        for len in (1..=max_keep).rev() {
            if self.pending.ends_with(&self.end_prefix[..len]) {
                keep = len;
                break;
            }
        }
        let flush = self.pending.len() - keep;
        if flush > 0 {
            let chunk: Vec<u8> = self.pending.drain(..flush).collect();
            self.append_output(&chunk);
        }
        ExecSignal::Waiting
    }

    fn append_output(&mut self, bytes: &[u8]) {
        if self.output.len() + bytes.len() > self.max_output {
            self.overflowed = true;
            let room = self.max_output.saturating_sub(self.output.len());
            self.output.extend_from_slice(&bytes[..room]);
        } else {
            self.output.extend_from_slice(bytes);
        }
    }
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || haystack.len() < needle.len() {
        return None;
    }
    haystack.windows(needle.len()).position(|w| w == needle)
}

#[cfg(test)]
mod tests {
    use super::*;
    use kun_proto::{CommandStep, SwitchUserSpec};

    fn sample_su(user: &str) -> CustomCommand {
        CustomCommand {
            id: "sw".into(),
            title: format!("Switch to {user}"),
            steps: vec![
                CommandStep {
                    send: "su - root".into(),
                    ..Default::default()
                },
                CommandStep {
                    wait_for: "Password:".into(),
                    send: "enc:v1:abc".into(),
                    secret: true,
                    ..Default::default()
                },
                CommandStep {
                    wait_for: "#".into(),
                    send: format!("su - {user}"),
                    ..Default::default()
                },
            ],
            ..Default::default()
        }
    }

    #[test]
    fn validates_su_target_and_rejects_custom_sequences() {
        assert_eq!(su_target(&sample_su("deploy")), Some("deploy"));
        assert_eq!(su_target(&sample_su("svc-1.test_a")), Some("svc-1.test_a"));
        assert_eq!(
            resolve_switch(&sample_su("root")),
            Some(SwitchPlan::new(SwitchStrategy::DirectSu, "root"))
        );
        assert_eq!(
            resolve_switch(&sample_su("deploy")),
            Some(SwitchPlan::new(SwitchStrategy::ViaRootSu, "deploy"))
        );
        let two_step_root = CustomCommand {
            id: "r".into(),
            steps: vec![
                CommandStep {
                    send: "su - root".into(),
                    ..Default::default()
                },
                CommandStep {
                    wait_for: "Password:".into(),
                    send: "enc:v1:abc".into(),
                    secret: true,
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        assert_eq!(
            resolve_switch(&two_step_root),
            Some(SwitchPlan::new(SwitchStrategy::DirectSu, "root"))
        );
        assert!(su_target(&sample_su("root;id")).is_none());
        let mut bad = sample_su("deploy");
        bad.steps[1].wait_for = "Enter code:".into();
        assert!(su_target(&bad).is_none());
        let mut custom = sample_su("deploy");
        custom.steps[0].send = "sudo -i".into();
        assert!(su_target(&custom).is_none());
    }

    #[test]
    fn resolves_structured_switch_plans_and_displays_accurately() {
        let direct_root = CustomCommand {
            id: "1".into(),
            switch_user: Some(SwitchUserSpec {
                strategy: SwitchStrategy::DirectSu,
                target_user: "root".into(),
                has_password: true,
                ..Default::default()
            }),
            ..Default::default()
        };
        let plan = resolve_switch(&direct_root).unwrap();
        assert_eq!(plan.display(), "su - root");

        let direct_user = CustomCommand {
            id: "2".into(),
            switch_user: Some(SwitchUserSpec {
                strategy: SwitchStrategy::DirectSu,
                target_user: "deploy".into(),
                has_password: true,
                ..Default::default()
            }),
            ..Default::default()
        };
        assert_eq!(resolve_switch(&direct_user).unwrap().display(), "su - deploy");

        let via_root = CustomCommand {
            id: "3".into(),
            switch_user: Some(SwitchUserSpec {
                strategy: SwitchStrategy::ViaRootSu,
                target_user: "capaa".into(),
                has_password: true,
                ..Default::default()
            }),
            ..Default::default()
        };
        assert_eq!(
            resolve_switch(&via_root).unwrap().display(),
            "su - root → su - capaa"
        );

        let invalid_via_root = CustomCommand {
            id: "4".into(),
            switch_user: Some(SwitchUserSpec {
                strategy: SwitchStrategy::ViaRootSu,
                target_user: "root".into(),
                has_password: true,
                ..Default::default()
            }),
            ..Default::default()
        };
        assert!(resolve_switch(&invalid_via_root).is_none());
        assert!(su_target(&invalid_via_root).is_none());

        let sudo_root = CustomCommand {
            id: "5".into(),
            switch_user: Some(SwitchUserSpec {
                strategy: SwitchStrategy::Sudo,
                target_user: "root".into(),
                has_password: false,
                ..Default::default()
            }),
            ..Default::default()
        };
        assert_eq!(resolve_switch(&sudo_root).unwrap().display(), "sudo -i");
        assert_eq!(switch_password(&sudo_root), Ok(None));

        let sudo_user = CustomCommand {
            id: "6".into(),
            switch_user: Some(SwitchUserSpec {
                strategy: SwitchStrategy::Sudo,
                target_user: "deploy".into(),
                password: "pw".into(),
                has_password: true,
            }),
            ..Default::default()
        };
        assert_eq!(resolve_switch(&sudo_user).unwrap().display(), "sudo -iu deploy");
        assert_eq!(switch_password(&sudo_user), Ok(Some("pw".into())));
    }

    #[test]
    fn switch_and_exec_observers_handle_split_packets_and_root_bypass() {
        let nonce = "0123456789abcdef0123456789abcdef";
        let mut sw = SuSwitchObserver::new("deploy", nonce);
        let mut parser = vte::Parser::new();
        assert_eq!(
            sw.observe(
                &mut parser,
                format!("\x1b]777;KunSu;{nonce};R\x07").as_bytes()
            ),
            SwitchSignal::Ready
        );
        assert_eq!(
            sw.observe(
                &mut parser,
                format!("\x1b]777;KunSu;{nonce};A\x07").as_bytes()
            ),
            SwitchSignal::Waiting
        );
        assert_eq!(
            sw.observe(
                &mut parser,
                format!("\x1b]777;KunSu;{nonce};V;deploy\x07").as_bytes()
            ),
            SwitchSignal::Waiting
        );
        assert_eq!(sw.observe(&mut parser, b"$ "), SwitchSignal::Verified);

        let mut pw_req = SuSwitchObserver::new("root", nonce);
        assert_eq!(
            pw_req.observe(
                &mut parser,
                format!("\x1b]777;KunSu;{nonce};P\x07").as_bytes()
            ),
            SwitchSignal::Failed(SuError::PasswordRequired)
        );

        // Split B and E markers across chunks and skip R (EUID == 0 path).
        let mut ex = SuExecObserver::new(nonce, 1024);
        assert_eq!(
            ex.feed(format!("banner\x1b]777;KunSu;{nonce};A\x07\x1b]777;KunSu;").as_bytes()),
            ExecSignal::Waiting
        );
        assert!(!ex.is_running());
        assert_eq!(
            ex.feed(format!("{nonce};B\x07hello\r\nwo").as_bytes()),
            ExecSignal::Waiting
        );
        assert!(ex.is_running());
        assert_eq!(
            ex.feed(format!("rld\r\n\x1b]777;KunSu;{nonce};").as_bytes()),
            ExecSignal::Waiting
        );
        assert_eq!(ex.feed(b"E;7\x07"), ExecSignal::Finished(7));
        assert_eq!(ex.take_output(), b"hello\nworld\n");
        assert!(!ex.overflowed());
    }

    #[test]
    fn scripts_include_no_echo_and_quoted_payload_for_all_strategies() {
        let nonce = "0123456789abcdef0123456789abcdef";
        let interactive = su_interactive_script("deploy", nonce, "");
        assert!(interactive.contains("stty -echo"));
        assert!(interactive.contains("--session-command"));
        assert!(interactive.contains("exec \"$SHELL\" -il"));

        let direct_root = switch_interactive_script(
            &SwitchPlan::new(SwitchStrategy::DirectSu, "root"),
            nonce,
            "",
            true,
        );
        assert!(direct_root.contains("exec </dev/tty;"));
        assert!(!direct_root.contains("su -l -c \"$1\" root"));

        let direct_exec = switch_exec_script(
            &SwitchPlan::new(SwitchStrategy::DirectSu, "root"),
            nonce,
            "whoami",
            true,
        );
        assert!(!direct_exec.contains("--session-command"));
        assert!(direct_exec.contains("/bin/su -l -c \"$1\" root"));

        let sudo_pwless = switch_interactive_script(
            &SwitchPlan::new(SwitchStrategy::Sudo, "deploy"),
            nonce,
            "",
            false,
        );
        assert!(sudo_pwless.contains("command -v sudo"));
        assert!(sudo_pwless.contains(r#"printf "$k;P\007"; exit 1"#));
        assert!(!sudo_pwless.contains("stty -echo"));

        let sudo_pw = switch_interactive_script(
            &SwitchPlan::new(SwitchStrategy::Sudo, "deploy"),
            nonce,
            "",
            true,
        );
        assert!(sudo_pw.contains("stty -echo"));
        assert!(sudo_pw.contains("-S -p \"\" -H -u deploy"));

        let exec = su_exec_script("deploy", nonce, "echo 'hi'");
        assert!(exec.contains("stty -echo"));
        assert!(exec.contains("/bin/sh -c"));
        assert_eq!(quote_shell("echo 'hi'"), "'echo '\\''hi'\\'''");
        assert!(exec.contains("echo"));
    }
}
