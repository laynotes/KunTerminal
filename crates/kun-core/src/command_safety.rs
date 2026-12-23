use kun_proto::CustomCommand;

// Prefer dropping a command over retaining a partially redacted credential
// which might later be pasted back into a different shell.
pub fn sensitive_command(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    [
        "password",
        "passwd",
        "passphrase",
        "--pass",
        "--auth",
        "--proxy-user",
        "--from-literal",
        "--header",
        "access_key",
        "access-key",
        "secret",
        "token",
        "api_key",
        "apikey",
        "api-key",
        "authorization",
        "bearer ",
        "cookie",
        "private key",
        "id_rsa",
        "id_ed25519",
        ".env",
        "-----begin",
        "ghp_",
        "github_pat_",
        "sk-",
        "xoxb-",
        "密码",
        "口令",
        "验证码",
        "密钥",
        "kun:",
        "kunsu",
        "__kun_",
        "enc:v1:",
    ]
    .iter()
    .any(|hint| lower.contains(hint))
        || lower.split_whitespace().any(|w| {
            (w.contains("://") && w.contains('@'))
                || (w.len() >= 32
                    && w.bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"+/=_-".contains(&b)))
        })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum McpCommandKind {
    Command,
    SwitchUser { target: String },
}

/// Saved actions require a name and either a single bounded command line or
/// the standard 3-step switch-user template. Arbitrary multi-step sequences
/// remain excluded.
pub fn mcp_command_kind(command: &CustomCommand) -> Option<McpCommandKind> {
    let title = if command.title.trim().is_empty() {
        &command.name
    } else {
        &command.title
    };
    let clean = |text: &str| {
        !text.chars().any(|c| {
            c.is_control()
                || matches!(
                    c,
                    '\u{ad}' | '\u{061c}' | '\u{200b}'..='\u{200f}'
                        | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}'
                )
        })
    };
    if command.id.trim().is_empty() || title.trim().is_empty() || title.len() > 256 || !clean(title)
    {
        return None;
    }
    if command.switch_user.is_some() || !command.steps.is_empty() {
        crate::switch_user::su_target(command).map(|target| McpCommandKind::SwitchUser {
            target: target.to_owned(),
        })
    } else {
        let line = &command.command;
        (!line.trim().is_empty() && line.len() <= 4096 && clean(line))
            .then_some(McpCommandKind::Command)
    }
}

pub fn mcp_command_eligible(command: &CustomCommand) -> bool {
    mcp_command_kind(command).is_some()
}

#[cfg(test)]
mod tests {
    use super::*;
    use kun_proto::CommandStep;

    #[test]
    fn mcp_actions_require_a_named_single_command_and_allow_shell_syntax() {
        let mut cmd = CustomCommand {
            id: "action".into(),
            title: "重启网关".into(),
            command: "/usr/bin/systemctl restart nginx.service".into(),
            ..Default::default()
        };
        assert!(mcp_command_eligible(&cmd));
        cmd.steps.push(CommandStep::default());
        assert!(!mcp_command_eligible(&cmd));
        cmd.steps = vec![
            CommandStep {
                send: "su - root".into(),
                ..Default::default()
            },
            CommandStep {
                wait_for: "Password:".into(),
                secret: true,
                ..Default::default()
            },
            CommandStep {
                wait_for: "#".into(),
                send: "su - deploy".into(),
                ..Default::default()
            },
        ];
        assert_eq!(
            mcp_command_kind(&cmd),
            Some(McpCommandKind::SwitchUser {
                target: "deploy".into()
            })
        );
        assert!(mcp_command_eligible(&cmd));
        cmd.steps[0].send = "sudo -i".into();
        assert!(!mcp_command_eligible(&cmd));
        cmd.steps.clear();
        for line in [
            "uptime",
            "cmd && whoami",
            "get $USER",
            "cat /etc/os-release | grep -E '^(NAME|VERSION)='",
            "docker exec -it server bash",
            "sudo -S cmd",
            "echo --password test",
            "deploy --token value",
            &format!("echo {}", "界".repeat(1000)),
        ] {
            cmd.command = line.into();
            assert!(mcp_command_eligible(&cmd), "{line}");
        }
        for line in ["", "  ", "pwd\necho bad", "pwd\u{202e}"] {
            cmd.command = line.into();
            assert!(!mcp_command_eligible(&cmd), "{line}");
        }
        cmd.command = "uptime".into();
        cmd.title = "API_KEY".into();
        assert!(mcp_command_eligible(&cmd));
        cmd.title = "bad\u{7f}title".into();
        assert!(!mcp_command_eligible(&cmd));
    }
}
