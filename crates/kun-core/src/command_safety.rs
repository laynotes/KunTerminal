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

/// Saved actions require a name, a single bounded command line, and no
/// interactive or password steps. The broker applies the desktop preset to
/// the saved command text and to one-off commands using the same rules.
pub fn mcp_command_eligible(command: &CustomCommand) -> bool {
    let title = if command.title.trim().is_empty() {
        &command.name
    } else {
        &command.title
    };
    let line = &command.command;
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
    !command.id.trim().is_empty()
        && command.steps.is_empty()
        && !title.trim().is_empty()
        && title.len() <= 256
        && clean(title)
        && !line.trim().is_empty()
        && line.len() <= 4096
        && clean(line)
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
