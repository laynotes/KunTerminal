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

/// MCP can request an existing, named action by ID only. Keep the command
/// readable in the local confirmation prompt, without dynamic expansion,
/// substitutions, compound commands, interactive steps or obvious credentials.
/// This filter supplements the user's review, it cannot infer a script's effects.
pub fn mcp_command_eligible(command: &CustomCommand) -> bool {
    let title = if command.title.trim().is_empty() {
        &command.name
    } else {
        &command.title
    };
    let line = &command.command;
    if command.id.trim().is_empty()
        || !command.steps.is_empty()
        || title.trim().is_empty()
        || title.len() > 256
        || title.chars().any(char::is_control)
        || sensitive_command(title)
        || line.is_empty()
        || line.len() > 512
        || !line
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b" /_-.+@".contains(&b))
        || sensitive_command(line)
    {
        return false;
    }
    let mut words = line.split_ascii_whitespace();
    let Some(program) = words.next().and_then(|s| s.rsplit('/').next()) else {
        return false;
    };
    !program.is_empty()
        && !matches!(
            program,
            "sh" | "bash"
                | "zsh"
                | "fish"
                | "dash"
                | "ksh"
                | "eval"
                | "exec"
                | "su"
                | "sudo"
                | "doas"
                | "ssh"
                | "sshpass"
                | "login"
                | "read"
                | "env"
                | "printenv"
                | "export"
                | "history"
                | "mysql"
                | "psql"
                | "redis-cli"
        )
        && !words.any(|arg| {
            matches!(
                arg,
                "-i" | "-it" | "-ti" | "--interactive" | "--user" | "-u" | "-p" | "login"
            )
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use kun_proto::CommandStep;

    #[test]
    fn mcp_actions_require_a_fixed_named_command_without_credentials() {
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
            "",
            "   ",
            "pwd\necho bad",
            "cmd && whoami",
            "get $USER",
            "cat .env",
            "docker exec -it server bash",
            "su - admin",
            "sudo -S cmd",
            "echo --password test",
            "bash -c test",
            "curl -u user",
            "deploy --token value",
            "cat id_rsa",
        ] {
            cmd.command = line.into();
            assert!(!mcp_command_eligible(&cmd), "{line}");
        }
        cmd.command = "uptime".into();
        cmd.title = "API_KEY".into();
        assert!(!mcp_command_eligible(&cmd));
    }
}
