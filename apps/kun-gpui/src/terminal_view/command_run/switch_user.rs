//! The su template uses a single server-side control flow. The password
//! receiver signals readiness with a fresh OSC, never a translated prompt.
use uuid::Uuid;
use vte::Perform;

use super::super::internal_script;
pub(crate) use kun_core::switch_user::{su_target, valid_su_user};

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
        let line = kun_core::switch_user::su_interactive_script(user, nonce, &filter);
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
