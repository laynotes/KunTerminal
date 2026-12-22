//! The su template uses a single server-side control flow. The password
//! receiver signals readiness with a fresh OSC, never a translated prompt.
use kun_proto::CustomCommand;
use uuid::Uuid;
use vte::Perform;

use super::super::internal_script;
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
pub(super) const UNVERIFIED: &str = "未能确认切换结果，请用 whoami 核对当前用户";
const MISSING: &str = "找不到目标用户，请检查用户名";
const NO_SESSION_COMMAND: &str = "服务器的 su 不支持 --session-command，未发送密码";
const DENIED: &str = "root 认证失败或服务器不允许此认证方式";
const TARGET_FAILED: &str = "目标 Shell 未就绪，请检查目标用户的登录权限和 Shell 配置";
const MISMATCH: &str = "实际用户与目标用户不符，已停止切换";

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub(super) enum Signal {
    Waiting,
    Ready,
    Verified,
    Failed(&'static str),
    Interrupted,
}

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
enum Phase {
    Start,
    Authenticate,
    Switch,
    AwaitShell,
    Live,
}

pub(super) struct Handshake {
    nonce: String,
    pub(super) target: String,
    phase: Phase,
    signal: Signal,
    pub(super) echo: String,
    pub(super) pending_echo: Vec<u8>,
}

fn quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', "'\\''"))
}

impl Handshake {
    pub(super) fn new(user: &str) -> (String, Self) {
        debug_assert!(valid_su_user(user));
        let nonce = Uuid::new_v4().simple().to_string();
        let line = Self::script(user, &nonce, true);
        (
            line.clone(),
            Self {
                nonce,
                target: user.to_owned(),
                phase: Phase::Start,
                signal: Signal::Waiting,
                echo: line,
                pending_echo: Vec::new(),
            },
        )
    }

    pub(super) fn script(user: &str, nonce: &str, tagged: bool) -> String {
        // The original untagged template is also used to recognize old replays.
        let filter = if tagged {
            internal_script::login_filter()
        } else {
            String::new()
        };
        // Run id in the target account's own login shell. --session-command
        // retains the controlling tty when switching to a non-root user.
        // Verify the requested name before allowing an interactive shell.
        // Aliases don't survive exec. Start Bash/Zsh as login shells so the
        // interactive session reads the same profiles as a manual su - user.
        let verify = format!(
            concat!(
                r#"k="\033]777;KunSu;{0}"; u=$(/usr/bin/id -un) || exit 1; "#,
                r#"[ "$u" = {1} ] || {{ printf "$k;I\007"; exit 1; }}; "#,
                r#"[ -t 0 ] && [ -x "$SHELL" ] || exit 1; "#,
                r#"case "$PWD" in *[[:cntrl:]]*|*%*) ;; *) printf "\033]7;file://localhost%s\007" "$PWD";; esac; "#,
                r#"printf "$k;V;%s\007" "$u"; {2}"#,
                r#"case "$SHELL" in */bash|*/zsh) exec "$SHELL" -il;; *) exec "$SHELL" -i;; esac"#,
            ),
            nonce, user, filter,
        );
        let enter = format!(
            r#"printf "\033]777;KunSu;{nonce};A\007"; exec /bin/su -l --session-command {} {user} </dev/tty"#,
            quote(&verify)
        );
        // Use positional parameters for the non-secret script. The password
        // only goes to an isolated no-echo reader and a builtin pipe writer;
        // exec drops it before the interactive session starts.
        let bootstrap = format!(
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
        );
        // Keep the original exit status without changing the user's own
        // positional arguments when reporting a failed login or shell exit.
        let line = format!(
            r#" /bin/bash -pc {} kun {} ; (set -- "$?"; printf '\033]777;KunSu;{nonce};X\007'; exit "$1")"#,
            quote(&bootstrap),
            quote(&enter)
        );
        if tagged {
            internal_script::tagged(&line, nonce)
        } else {
            line
        }
    }

    pub(super) fn nonce(&self) -> &str {
        &self.nonce
    }

    pub(super) fn awaiting_reader(&self) -> bool {
        self.phase == Phase::Start
    }

    pub(super) fn observe(&mut self, parser: &mut vte::Parser, bytes: &[u8]) -> Signal {
        self.signal = Signal::Waiting;
        let consumed = parser.advance_until_terminated(self, bytes);
        if self.signal == Signal::Ready && consumed != bytes.len() {
            // The reader may already have returned to the shell.
            self.phase = Phase::Start;
            return Signal::Interrupted;
        }
        if self.phase == Phase::Live && self.signal == Signal::Waiting {
            return Signal::Verified;
        }
        self.signal
    }
}

impl Perform for Handshake {
    fn print(&mut self, c: char) {
        if self.phase == Phase::AwaitShell && !c.is_whitespace() {
            // Require live output after the target's id check. A login
            // command which exits immediately also sends X and fails.
            self.phase = Phase::Live;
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
            (Phase::Start, b"R", []) => {
                self.phase = Phase::Authenticate;
                self.signal = Signal::Ready;
            }
            (Phase::Start, b"N", []) => self.signal = Signal::Failed(UNSUPPORTED),
            (Phase::Start, b"U", []) => self.signal = Signal::Failed(NO_SESSION_COMMAND),
            (Phase::Start, b"M", []) => self.signal = Signal::Failed(MISSING),
            (Phase::Start | Phase::Authenticate, b"A", []) => self.phase = Phase::Switch,
            (Phase::Switch, b"V", [user]) if *user == self.target.as_bytes() => {
                self.phase = Phase::AwaitShell
            }
            (Phase::Switch, b"V" | b"I", _) => self.signal = Signal::Failed(MISMATCH),
            (_, b"X", []) => {
                self.signal = Signal::Failed(match self.phase {
                    Phase::Start => UNSUPPORTED,
                    Phase::Authenticate => DENIED,
                    _ => TARGET_FAILED,
                })
            }
            _ => {}
        }
    }

    fn terminated(&self) -> bool {
        self.signal != Signal::Waiting
    }
}
