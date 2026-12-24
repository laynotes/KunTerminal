//! A grant represents one explicit choice on an approval card. It is never
//! serialized. A subsequent request must independently qualify for the same grant.
use super::{AiPolicyMode, AiToolCall, ToolApprovalDecision, evaluate_tool_policy, inspection};

#[derive(Clone, PartialEq, Eq)]
pub enum TaskGrant {
    ElevatedReads(String),
    SameCommand {
        command: String,
        action: Option<String>,
    },
    ProductionCommands {
        action: Option<String>,
    },
}

impl TaskGrant {
    pub fn for_call(call: &AiToolCall, mode: AiPolicyMode, protected: bool) -> Option<Self> {
        if !matches!(mode, AiPolicyMode::Standard | AiPolicyMode::Open) {
            return None;
        }
        // Reuse cannot bypass an unconditional review (destructive commands,
        // file writes and their diff, or memory proposals).
        let ToolApprovalDecision::NeedsConfirmation {
            risky: false,
            can_session_allow_ro_priv,
            ..
        } = evaluate_tool_policy(call, mode, protected, false)
        else {
            return None;
        };

        if can_session_allow_ro_priv {
            if let AiToolCall::ListFiles { path, .. }
            | AiToolCall::ReadFile {
                remote_path: path, ..
            } = call
                && (inspection::sensitive_source(path) || crate::sensitive_command(path))
            {
                return None;
            }
            return Some(Self::ElevatedReads(call.switch_action_id()?.to_owned()));
        }

        let AiToolCall::ExecCommand { command, .. } = call else {
            return None;
        };
        if !crate::mcp::valid_command(command) || crate::sensitive_command(command) {
            return None;
        }
        // Scope a grant to a single invocation. Shell compositions and
        // explicit identity switches need their own review.
        if command.contains([';', '|', '&', '<', '>', '$', '(', ')', '\x60']) {
            return None;
        }
        let words = shell_words::split(command).ok()?;
        let program = words
            .first()?
            .rsplit(['/', '\\'])
            .next()?
            .to_ascii_lowercase();
        if program.contains('=')
            || matches!(
                program.strip_suffix(".exe").unwrap_or(&program),
                "sudo"
                    | "su"
                    | "runas"
                    | "doas"
                    | "pkexec"
                    | "ssh"
                    | "env"
                    | "eval"
                    | "sh"
                    | "bash"
                    | "dash"
                    | "zsh"
                    | "fish"
                    | "cmd"
                    | "pwsh"
                    | "powershell"
                    | "rm"
                    | "mkfs"
                    | "dd"
                    | "shutdown"
                    | "reboot"
            )
            || words
                .iter()
                .flat_map(|s| s.split('='))
                .any(|word| inspection::sensitive_source(&word.replace('\\', "/")))
        {
            return None;
        }
        let action = call.switch_action_id().map(str::to_owned);
        match mode {
            AiPolicyMode::Standard => Some(Self::SameCommand {
                command: command.clone(),
                action,
            }),
            AiPolicyMode::Open if protected => Some(Self::ProductionCommands { action }),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use AiPolicyMode::{Open, ReadOnly, Standard, Strict};

    fn command(text: &str, action: Option<&str>) -> AiToolCall {
        AiToolCall::ExecCommand {
            command: text.into(),
            switch_action_id: action.map(str::to_owned),
            reason: String::new(),
        }
    }

    #[test]
    fn production_confirmation_can_be_granted_for_this_task_and_identity() {
        let start = command("systemctl start app", None);
        let stop = command("systemctl stop app", None);
        let admin = command("systemctl stop app", Some("admin"));
        let open = TaskGrant::for_call(&start, Open, true);
        assert!(open.is_some());
        assert!(open == TaskGrant::for_call(&stop, Open, true));
        assert!(open != TaskGrant::for_call(&admin, Open, true));
        assert!(TaskGrant::for_call(&admin, Open, true).is_some());
        assert!(TaskGrant::for_call(&start, Open, false).is_none());
        for mode in [Strict, ReadOnly] {
            assert!(TaskGrant::for_call(&start, mode, true).is_none());
        }
        for protected in [false, true] {
            let grant = TaskGrant::for_call(&start, Standard, protected);
            assert!(grant.is_some());
            assert!(grant == TaskGrant::for_call(&start, Standard, protected));
            assert!(grant != TaskGrant::for_call(&stop, Standard, protected));
            assert!(
                grant
                    != TaskGrant::for_call(
                        &command("systemctl start app", Some("admin")),
                        Standard,
                        protected
                    )
            );
        }
    }

    #[test]
    fn production_elevated_reads_never_grant_changes_or_another_account() {
        for mode in [Open, Standard] {
            let read = TaskGrant::for_call(&command("pwd", Some("ops")), mode, true);
            assert!(matches!(&read, Some(TaskGrant::ElevatedReads(_))));
            assert!(read == TaskGrant::for_call(&command("df -h", Some("ops")), mode, true));
            assert!(read != TaskGrant::for_call(&command("pwd", Some("root")), mode, true));
            assert!(read != TaskGrant::for_call(&command("touch file", Some("ops")), mode, true));
        }
    }

    #[test]
    fn one_time_reviews_cannot_be_remembered_or_reused() {
        for call in [
            command("rm -rf /tmp/test", None),
            command("cat ~/.ssh/config", None),
            command("sudo systemctl stop app", None),
            command("/bin/sh -c 'echo change'", None),
            command("rm -r -f /tmp/test", None),
            command("echo check && su ops", None),
            command("echo password=sample", Some("ops")),
            AiToolCall::ReadFile {
                remote_path: "/home/test/.pgpass".into(),
                switch_action_id: Some("ops".into()),
                reason: String::new(),
                max_bytes: None,
            },
            AiToolCall::WriteFile {
                remote_path: "/app/test".into(),
                content: String::new(),
                switch_action_id: None,
                backup: true,
                overwrite: true,
                reason: String::new(),
            },
            AiToolCall::ProposeMemory {
                note: "test".into(),
            },
        ] {
            for mode in [Standard, Open] {
                assert!(
                    TaskGrant::for_call(&call, mode, true).is_none(),
                    "{}",
                    call.name()
                );
            }
        }
    }
}
