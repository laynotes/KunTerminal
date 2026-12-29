use super::*;
use crate::ai::{AiPolicyMode, AiToolCall, ToolApprovalDecision, evaluate_tool_policy};

fn command(text: &str) -> AiToolCall {
    AiToolCall::ExecCommand {
        command: text.to_owned(),
        switch_action_id: None,
        reason: String::new(),
    }
}

#[test]
fn common_inspections_and_bounded_filters_are_read_only() {
    for line in [
        "df -h /",
        "ps aux | grep nginx",
        "ps -ef|grep -v grep|grep '[n]ginx'|wc -l",
        "/bin/df -h | /usr/bin/grep -E 'data|root' | head",
        "tail -n 100 /var/log/service.log | grep -i 'disk full' | tail -20",
        "head -n20 '/var/log/application log' | grep -n \"运行失败\"",
        "grep -Ein -m 10 'error|warn' /var/log/app.log",
        "cat /etc/os-release | grep -E '^(NAME|VERSION)='",
        "wc -l /var/log/worker.log",
        "journalctl -u nginx.service -n 80 --no-pager",
        "journalctl --unit=app@alpha.service --lines=200 -p err | head -n 20",
    ] {
        let call = command(line);
        assert!(call.is_read_only(), "{line}");
        assert_eq!(
            evaluate_tool_policy(&call, AiPolicyMode::Standard, false, false),
            ToolApprovalDecision::AutoApprove,
            "{line}"
        );
        assert!(
            matches!(
                evaluate_tool_policy(&call, AiPolicyMode::Strict, false, false),
                ToolApprovalDecision::NeedsConfirmation { .. }
            ),
            "{line}"
        );
    }
}

#[test]
fn every_stage_must_be_a_recognized_source_or_filter() {
    for line in [
        "",
        "| head",
        "ps aux || grep nginx",
        "df | | head",
        "df | ",
        "df | head | head | head | head",
        "df -h && pwd",
        "df -h; grep foo /tmp/log",
        "ps aux\n| grep nginx",
        "curl https://example.invalid | grep nginx",
        "ps aux | sh",
        "ps aux | tee /tmp/out",
        "ps aux | grep nginx | systemctl restart nginx",
        "df -h | grep root > /tmp/report",
        "ps aux | grep nginx 2>&1",
        "ps aux | grep $(hostname)",
        "ps aux | grep \"$(hostname)\"",
        "ps aux | grep $USER",
        "ps aux | grep \u{60}hostname\u{60}",
        "ps aux | grep <(cat /tmp/file)",
        "ps aux | grep --color=auto foo",
        "ps aux | grep -f /tmp/file",
        "ps aux | grep --file=/tmp/file",
        "ps aux | grep --exclude-from=/tmp/file error",
        "ps aux | grep -R nginx",
        "ps aux | grep -m all foo",
        "ps aux | grep -r nginx",
        "ps aux | grep nginx /etc/hosts",
        "ps aux | grep 'word'foo",
        "ps aux | grep \"open",
        "df | grep foo # trailing",
        "LANG=C df -h | tail",
        "sudo ps aux | grep foo",
        "/tmp/ps aux | grep nginx",
        "ps aux | /tmp/grep foo",
        "grep -E foo *.log",
        "cat /tmp/log | awk '{print}'",
        "tail -f /var/log/service.log | grep error",
        "tail -n +1 /var/log/service.log",
        "head -n 0 /tmp/log",
        "df -h | tail -n 1001",
        "journalctl --no-pager",
        "journalctl -n 20",
        "journalctl -f -n 10 | head",
        "journalctl -n 10 --no-pager --follow",
        "journalctl --lines=all --no-pager",
        "journalctl --no-pager -n +1",
        "journalctl --no-pager -n 10 --lines=all",
        "journalctl --no-pager -n 10 --relinquish-var",
        "journalctl -n all --no-pager",
        "journalctl --lines=all | head",
        "journalctl -n 10 -n all | tail",
        "journalctl -n 1001 | head",
        "journalctl --no-pager -n 10 --sync",
        "journalctl --no-pager -n 10 --flush",
        "journalctl --no-pager -n 10 --update-catalog",
        "journalctl --no-pager --vacuum-size=100M -n 20",
        "journalctl --rotate -n 20 | grep err",
        "journalctl --file=/tmp/log -n 20 --no-pager",
        "journalctl -u --rotate -n 10 --no-pager",
        "grep foo",
        "grep foo /etc/shadow",
        "grep foo '/etc/shadow'",
        "grep foo /etc/gshadow",
        "cat /root/.bash_history | grep -i run",
        "tail /root/.zsh_history",
        "grep token /tmp/log",
        "head -10 /proc/self/environ | wc -l",
        "wc -l /root/.ssh/config",
        "grep x ../app",
        "cat .env | grep value",
        "ps aux | grep 'private key'",
        "grep foo /tmp/key.pem",
    ] {
        let call = command(line);
        assert!(!call.is_read_only(), "{line}");
        assert!(
            matches!(
                evaluate_tool_policy(&call, AiPolicyMode::Standard, false, false),
                ToolApprovalDecision::NeedsConfirmation { .. }
            ),
            "{line}"
        );
    }
}

#[test]
fn credential_files_and_repositories_require_review_in_every_form() {
    for path in [
        ".pgpass",
        "/home/alice/.pgpass.bak",
        "/root/.my.cnf",
        "/etc/my.cnf",
        "/root/.MYLOGIN.CNF",
        ".pypirc",
        ".git/config",
        "/srv/repo/.git/config",
        "/srv/bare.git/config",
        ".config/gh/hosts.yml",
        "/home/alice/.config/glab-cli/config.yml",
        "/home/alice/.config/gcloud/application_default_credentials.json",
        "/root/.cargo/credentials.toml",
        ".m2/settings.xml",
        ".gradle/gradle.properties",
        "/home/alice/.codex/auth.json",
    ] {
        for line in [
            format!("cat {path}"),
            format!("head -n 2 '{path}'"),
            format!("grep -i host \"{path}\" | tail -n 1"),
            format!("cat {path} | wc -l"),
        ] {
            let call = command(&line);
            assert!(!call.is_read_only(), "{line}");
            assert!(
                matches!(
                    evaluate_tool_policy(&call, AiPolicyMode::Standard, false, false),
                    ToolApprovalDecision::NeedsConfirmation { .. }
                ),
                "{line}"
            );
        }
    }
    for safe in [
        "cat /etc/nginx/nginx.conf",
        "cat /srv/app.gitbook/setup.txt",
        "cat /srv/.config/gh-pages/index.txt | grep host",
    ] {
        assert!(is_read_only(safe), "{safe}");
    }
}

#[test]
fn recognition_is_scoped_to_the_desktop_and_only_read_authorizations() {
    let line = "ps aux | grep nginx";
    assert!(!routine_command(line));
    let mut read = command(line);
    let AiToolCall::ExecCommand {
        switch_action_id, ..
    } = &mut read
    else {
        unreachable!()
    };
    *switch_action_id = Some("example-switch".into());
    assert!(matches!(
        evaluate_tool_policy(&read, AiPolicyMode::Standard, false, false),
        ToolApprovalDecision::NeedsConfirmation { elevated: true, .. }
    ));
    assert_eq!(
        evaluate_tool_policy(&read, AiPolicyMode::Standard, false, true),
        ToolApprovalDecision::AutoApprove
    );
    assert!(matches!(
        evaluate_tool_policy(&read, AiPolicyMode::Open, true, false),
        ToolApprovalDecision::NeedsConfirmation {
            production: true,
            ..
        }
    ));
}

#[test]
fn diagnostic_script_classifier_allows_compound_probes_only_for_recovery() {
    let ob_probe = r#"cd /home/admin/myoceanbase/oceanbase_name/log; ls -la --time-style=+%F_%T observer.log* 2>/dev/null | awk '{print $6, $7}' | sort | tail -8; echo "=== files containing 12-29 09:3x/09:4x ==="; grep -l "2026-12-29 09:4" observer.log* 2>/dev/null | head"#;
    assert!(!command(ob_probe).is_read_only());
    assert!(is_diagnostic_script(ob_probe));

    for ok in [
        "timeout 10s grep -n ERROR /var/log/app.log | head -20",
        "systemctl status nginx; journalctl -u nginx -n 50 --no-pager",
        "awk '$3 > 100 {print $1, $3}' access.log",
        "awk '{if ($3 > 100) print $1}' access.log",
        "awk '/err|warn/ {print $0}' app.log",
        "awk '{print}' /var/log/filesystem.log",
        "sed -n '1,20p' /var/log/app.log",
        "sed 's/error/WARN/g' /var/log/app.log",
        "LC_ALL=C ps aux | grep -v grep | awk '{print $2}' 2>&1 | head -n 5",
    ] {
        assert!(is_diagnostic_script(ok), "{ok}");
    }

    for denied in [
        "systemctl restart nginx",
        "sed -i 's/a/b/' /etc/app.conf",
        "sed 's/a/b/w /tmp/out' /etc/hosts",
        "sed 's/.*/id/e' /etc/hosts",
        "sed -n '1w /tmp/out' /etc/hosts",
        "sed -f /tmp/script /etc/hosts",
        "awk '{system(\"id\")}' /etc/passwd",
        "awk 'BEGIN { system\t(\"id\") }'",
        "awk 'BEGIN { print \"x\" > \"/tmp/a\" }'",
        "awk 'BEGIN { print \"x\" >> \"/tmp/a\" }'",
        "awk 'BEGIN { print \"id\" | \"sh\" }'",
        "awk 'BEGIN { \"id\" | getline }'",
        "find /var/log -name '*.log' -delete",
        "echo hi > /tmp/out",
        "cat a >> /tmp/out",
        "ls $(id)",
        "ls `id`",
        "sysctl -w net.ipv4.ip_forward=1",
        "ip route del default",
        "env rm /tmp/a",
        "command rm /tmp/a",
        "sort -o /tmp/out /tmp/in",
        "fuser -k 8080/tcp",
        "date -s 2026-01-01",
    ] {
        assert!(!is_diagnostic_script(denied), "{denied}");
    }
}
