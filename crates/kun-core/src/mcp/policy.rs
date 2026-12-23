//! Desktop-only approval decisions. Neither the preset nor an "approved"
//! flag is accepted from the MCP client. All tools keep their validators.
use super::{ApprovalKind, upload, valid_command};
use kun_proto::McpPolicy;

impl ApprovalKind {
    pub(super) fn requires_confirmation(&self, policy: McpPolicy) -> bool {
        match policy {
            McpPolicy::Strict => true,
            McpPolicy::Open => false,
            McpPolicy::Standard => match self {
                Self::Journal { .. } | Self::ReadFile { .. } => false,
                Self::WriteFile { overwrite, .. }
                | Self::Upload { overwrite, .. }
                | Self::Download { overwrite, .. } => *overwrite,
                Self::Action {
                    command,
                    switch_user,
                    in_terminal,
                } => *in_terminal || switch_user.is_some() || !routine_command(command),
                Self::Exec {
                    command,
                    switch_user,
                    ..
                } => switch_user.is_some() || !routine_command(command),
                Self::TerminalOpen { .. }
                | Self::TerminalInput { .. }
                | Self::SwitchUser { .. } => true,
            },
        }
    }
}

// Recognize a narrow, explicit set of inspection commands. Unknown programs,
// wrappers, shell expansions and option combinations require a decision. Do
// not try to approximate general shell semantics with a list of dangerous verbs.
pub(crate) fn routine_command(line: &str) -> bool {
    if !valid_command(line)
        || crate::sensitive_command(line)
        || !line
            .chars()
            .all(|c| c.is_alphanumeric() || " /._:@,+-%=".contains(c))
    {
        return false;
    }
    let mut words = line.split_ascii_whitespace();
    let Some(exe) = words.next() else {
        return false;
    };
    let name = exe
        .strip_prefix("/usr/bin/")
        .or_else(|| exe.strip_prefix("/bin/"))
        .unwrap_or(exe);
    let args: Vec<_> = words.collect();
    let flags = |alphabet: &str| {
        args.iter().all(|arg| {
            arg.strip_prefix('-')
                .is_some_and(|v| !v.is_empty() && v.chars().all(|ch| alphabet.contains(ch)))
        })
    };
    let file = |arg: &&str| {
        if arg.starts_with('-') || arg.is_empty() {
            return false;
        }
        let path = if arg.starts_with('/') {
            arg.to_string()
        } else {
            format!("/{arg}")
        };
        path == "/" || upload::validate_remote_access(path.trim_end_matches('/')).is_ok()
    };
    let files_and_flags = |alphabet: &str| {
        args.iter().all(|arg| {
            file(arg)
                || arg
                    .strip_prefix('-')
                    .is_some_and(|v| !v.is_empty() && v.chars().all(|ch| alphabet.contains(ch)))
        })
    };
    match name {
        "whoami" | "pwd" | "uptime" | "hostname" | "nproc" => args.is_empty(),
        "date" => args.is_empty() || args.as_slice() == ["-u"] || args.as_slice() == ["-Iseconds"],
        "uname" => flags("asnrvmpio"),
        "id" => flags("ugGnrz"),
        "free" => flags("bkmgtphwV"),
        "df" => files_and_flags("ahHiklmPTx"),
        "du" => files_and_flags("achklsmxd") && !args.contains(&"-d"),
        "ls" => files_and_flags("aAlhitrRSsFnd1"),
        "stat" | "wc" | "cat" => !args.is_empty() && args.iter().all(file),
        "head" | "tail" => match args.as_slice() {
            [path] => file(path),
            ["-n", count, path] => {
                count.parse::<u16>().is_ok_and(|v| (1..=1000).contains(&v)) && file(path)
            }
            _ => false,
        },
        "ps" => matches!(
            args.as_slice(),
            [] | ["aux"] | ["-ef"] | ["-e"] | ["-eo", "pid,comm"]
        ),
        "systemctl" => {
            let mut parts = args.iter().copied().filter(|s| *s != "--no-pager");
            matches!(
                parts.next(),
                Some("status" | "is-active" | "is-enabled" | "is-failed")
            ) && parts.next().is_some_and(super::ssh::valid_service)
                && parts.next().is_none()
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kun_proto::{Connection, Settings};
    use serde_json::json;

    #[test]
    fn mcp_presets_round_trip_and_unknown_values_fail_closed() {
        let legacy: Settings = serde_json::from_value(json!({"mcpEnabled":true})).unwrap();
        assert_eq!(legacy.mcp_policy, McpPolicy::Standard);
        assert!(!legacy.mcp_allow_all_ssh);
        assert_eq!(
            serde_json::from_value::<McpPolicy>(json!("unexpected")).unwrap(),
            McpPolicy::Strict
        );
        for (key, policy) in [
            ("strict", McpPolicy::Strict),
            ("standard", McpPolicy::Standard),
            ("open", McpPolicy::Open),
        ] {
            let settings: Settings =
                serde_json::from_value(json!({"mcpPolicy":key,"mcpAllowAllSsh":true})).unwrap();
            assert_eq!(settings.mcp_policy, policy);
            let saved = serde_json::to_value(settings).unwrap();
            assert_eq!(saved["mcpPolicy"], key);
            assert_eq!(saved["mcpAllowAllSsh"], true);
        }
    }

    #[test]
    fn standard_auto_runs_only_recognized_inspection_commands() {
        for safe in [
            "uptime",
            "id -un",
            "whoami",
            "df -h /",
            "ls -lat /srv",
            "free -h",
            "ps aux",
            "cat /etc/os-release",
            "tail -n 40 /var/log/app.log",
            "/usr/bin/uname -a",
            "systemctl --no-pager is-active nginx.service",
        ] {
            assert!(routine_command(safe), "{safe}");
        }
        for risky in [
            "sudo uptime",
            "systemctl restart nginx",
            "systemctl status --other",
            "df -h && uptime",
            "df > /tmp/output",
            "bash -c uptime",
            "hostname new-name",
            "date -s tomorrow",
            "uptime\nls",
            "echo $USER",
            "cat .env",
            "cat /home/user/.ssh/config",
            "cat /etc/shadow",
            "tail -f /var/log/app",
            "cat ../config",
            "/tmp/ls",
            "unknown",
            "ls; hostname",
            "df | head",
            "df --help",
        ] {
            assert!(!routine_command(risky), "{risky}");
        }
    }

    #[test]
    fn same_rules_for_saved_and_temporary_commands_and_all_file_tools() {
        let verify = |kind: ApprovalKind, standard: bool| {
            assert!(kind.requires_confirmation(McpPolicy::Strict));
            assert_eq!(kind.requires_confirmation(McpPolicy::Standard), standard);
            assert!(!kind.requires_confirmation(McpPolicy::Open));
        };
        for (command, manual) in [("uptime", false), ("systemctl restart nginx", true)] {
            verify(
                ApprovalKind::Action {
                    command: command.into(),
                    switch_user: None,
                    in_terminal: false,
                },
                manual,
            );
            verify(
                ApprovalKind::Action {
                    command: command.into(),
                    switch_user: Some(("Switch deploy".into(), "deploy".into())),
                    in_terminal: false,
                },
                true,
            );
            verify(
                ApprovalKind::Action {
                    command: command.into(),
                    switch_user: None,
                    in_terminal: true,
                },
                true,
            );
            verify(
                ApprovalKind::Exec {
                    command: command.into(),
                    return_output: true,
                    sensitive: false,
                    switch_user: None,
                },
                manual,
            );
            verify(
                ApprovalKind::Exec {
                    command: command.into(),
                    return_output: true,
                    sensitive: false,
                    switch_user: Some(("Switch deploy".into(), "deploy".into())),
                },
                true,
            );
        }
        for overwrite in [false, true] {
            verify(
                ApprovalKind::WriteFile {
                    overwrite,
                    remote_path: "/srv/app.log".into(),
                    preview: String::new(),
                    bytes: 0,
                },
                overwrite,
            );
            verify(
                ApprovalKind::Upload {
                    overwrite,
                    local_path: "a".into(),
                    remote_path: "b".into(),
                },
                overwrite,
            );
            verify(
                ApprovalKind::Download {
                    overwrite,
                    local_path: "a".into(),
                    remote_path: "b".into(),
                },
                overwrite,
            );
        }
        verify(
            ApprovalKind::ReadFile {
                remote_path: "/srv/app.log".into(),
                max_bytes: 100,
            },
            false,
        );
        verify(
            ApprovalKind::Journal {
                unit: "app".into(),
                lines: 1,
            },
            false,
        );
        verify(ApprovalKind::TerminalOpen { switch_user: None }, true);
        verify(
            ApprovalKind::TerminalOpen {
                switch_user: Some(("Switch deploy".into(), "deploy".into())),
            },
            true,
        );
        verify(
            ApprovalKind::SwitchUser {
                action_name: "Switch deploy".into(),
                target_user: "deploy".into(),
            },
            true,
        );
        verify(
            ApprovalKind::TerminalInput {
                input: "pwd".into(),
            },
            true,
        );
    }

    #[test]
    fn all_ssh_is_an_overlay_not_an_implicit_permanent_grant() {
        let mut settings = Settings::default();
        let mut conn = Connection {
            id: "ssh-1".into(),
            protocol: "ssh".into(),
            host: "example.invalid".into(),
            port: 22,
            username: "mock".into(),
            ..Default::default()
        };
        assert!(!super::super::shared(&conn, &settings));
        settings.mcp_allow_all_ssh = true;
        assert!(super::super::shared(&conn, &settings));
        conn.protocol = "ftp".into();
        assert!(!super::super::shared(&conn, &settings));
        conn.protocol = "ssh".into();
        settings.mcp_allow_all_ssh = false;
        assert!(!super::super::shared(&conn, &settings));
        conn.mcp_allowed = true;
        assert!(super::super::shared(&conn, &settings));
    }

    #[test]
    fn all_ssh_honors_only_manually_granted_policy_overrides() {
        use crate::mcp::Broker;
        use kun_proto::{CustomCommand, LegacyConfigState};
        let mut state: LegacyConfigState = serde_json::from_value(json!({
            "settings": {"mcpAllowAllSsh":true, "mcpPolicy":"strict"},
            "connections":[
                {"id":"one","host":"one.invalid","username":"mock","mcpAllowed":true,"mcpPolicy":"open"},
                {"id":"two","host":"two.invalid","username":"mock","mcpAllowed":true},
                {"id":"three","host":"three.invalid","username":"mock","mcpAllowed":false,"mcpPolicy":"open"}
            ]
        }))
        .unwrap();
        let grant = |id: &str| {
            Broker::resolve_grant(
                &state,
                |c| c.id == id,
                None::<fn(&CustomCommand) -> bool>,
                None::<fn(&CustomCommand) -> bool>,
            )
            .unwrap()
        };
        let one = grant("one");
        let two = grant("two");
        assert_eq!(one.policy, McpPolicy::Open);
        assert_eq!(two.policy, McpPolicy::Strict);
        assert_eq!(grant("three").policy, McpPolicy::Strict);
        state.connections[0].mcp_policy = Some(McpPolicy::Standard);
        assert_eq!(Broker::verify(&state, &one), Err("AUTHORIZATION_CHANGED"));
        assert_eq!(Broker::verify(&state, &two), Ok(()));
    }
}
