//! The su template uses a single server-side control flow. The password
//! receiver signals readiness with a fresh OSC, never a translated prompt.
use kun_proto::CustomCommand;
use uuid::Uuid;
use vte::Perform;

use super::is_password_prompt;

// This name is the only user-controlled word in two nested shell commands.
// Keep it to one literal account name, never an option, expansion or script.
pub(crate) fn valid_su_user(user: &str) -> bool {
    matches!(
        user.as_bytes().first(),
        Some(b'a'..=b'z' | b'A'..=b'Z' | b'_')
    ) && user.len() <= 128
        && user
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'.' | b'-'))
}

/// Recognize the existing template even in the redacted editor. The first
/// version accepted "出现#" literally. Do not reinterpret custom sequences.
pub(crate) fn su_target(command: &CustomCommand) -> Option<&str> {
    let [start, password, target] = command.steps.as_slice() else {
        return None;
    };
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

pub(super) const UNSUPPORTED: &str = "切换用户需要 Linux、Bash 和 su，未发送密码";
pub(super) const TIMEOUT: &str = "切换用户超时，未发送密码";

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub(super) enum Signal {
    Waiting,
    Ready,
    Skip,
    Unavailable,
    Interrupted,
}

pub(super) struct Handshake {
    nonce: String,
    signal: Signal,
}

impl Handshake {
    pub(super) fn new(user: &str) -> (String, Self) {
        debug_assert!(valid_su_user(user));
        let nonce = Uuid::new_v4().simple().to_string();
        // Run in a separate Bash with no BASH_ENV, imported functions or
        // inherited xtrace. Check stty before emitting the private ready frame.
        // A builtin writes to an anonymous pipe: neither argv, environment,
        // history nor a temporary file contains the password. Restore the
        // controlling tty for the *interactive* inner su only after auth.
        // The client owns the timeout and interrupts the reader on cancel.
        // A second timeout on the host could send a delayed reply to the shell.
        let line = format!(
            concat!(
                r#" /bin/bash -pc 'set +ax; unset p; PATH=/usr/bin:/bin; "#,
                r#"k="\033]777;KunSu;{0}"; s=/bin/su; "#,
                r#"[[ -t 0 && -x $s ]] || {{ printf "$k;N\007"; exit 1; }}; "#,
                r#"if (( EUID == 0 )); then printf "$k;D\007"; exec $s - {1}; fi; "#,
                r#"t=$(stty -g) && trap "stty $t" EXIT && stty -echo || {{ printf "$k;N\007"; exit 1; }}; "#,
                r#"printf "$k;R\007" && IFS= read -r p && stty "$t" && trap - EXIT && "#,
                r#"exec $s -l -c "echo; exec /bin/su - {1} </dev/tty" root < <(builtin printf "%s\n" "$p")'"#,
            ),
            nonce, user,
        );
        (
            line,
            Self {
                nonce,
                signal: Signal::Waiting,
            },
        )
    }

    pub(super) fn observe(&mut self, parser: &mut vte::Parser, bytes: &[u8]) -> Signal {
        let consumed = parser.advance_until_terminated(self, bytes);
        if self.signal == Signal::Ready && consumed != bytes.len() {
            // If the reader has already returned to a shell, never reply.
            return Signal::Interrupted;
        }
        self.signal
    }
}

impl Perform for Handshake {
    fn osc_dispatch(&mut self, params: &[&[u8]], bell: bool) {
        if bell
            && let [b"777", b"KunSu", id, state] = params
            && *id == self.nonce.as_bytes()
        {
            self.signal = match *state {
                b"R" => Signal::Ready,
                b"D" => Signal::Skip,
                _ => Signal::Unavailable,
            };
        }
    }

    fn terminated(&self) -> bool {
        self.signal != Signal::Waiting
    }
}
