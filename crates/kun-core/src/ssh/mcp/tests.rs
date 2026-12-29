mod live;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use kun_proto::{Connection, CustomCommand, Settings};
use russh::ChannelId;
use russh::keys::{PrivateKey, ssh_key::private::Ed25519Keypair};
use russh::server::{self, Auth, Msg, Server as _, Session};
use tokio::net::TcpListener;

use super::*;
use crate::known_hosts::accept_known_host_at;
use crate::mcp::{Approval, ApprovalKind, Call, Event, Service, request};
use crate::{ConfigStore, ConnectionChange};

const METRICS: &str = "cpu 2500 1400\ncpu 2600 1480\nmem 8000 6000\ndisk / 61%\nload 0.1 0.2 0.3\n";
const SERVICE: &str = "svc nginx LoadState=loaded ActiveState=active\n";

fn services(services: &[&str]) -> CheckRequest {
    CheckRequest {
        services: services.iter().map(|name| (*name).to_owned()).collect(),
        ..Default::default()
    }
}

#[test]
fn service_is_one_literal_unit() {
    for invalid in [
        "",
        "nginx;id",
        "-p",
        "sshd*",
        "/nginx",
        "a..b",
        "../",
        "a b",
        "a'b",
        "a\nb",
        "a=b",
        "$(id)",
        "a|b",
        "a$HOME",
        "a\\b",
        "a\0b",
        &"a".repeat(121),
    ] {
        assert_eq!(
            health_command(&services(&[invalid])),
            Err("INVALID_SERVICE")
        );
    }
    let cmd = health_command(&services(&["backend@blue-01"])).unwrap();
    let args = shell_words::split(&cmd).unwrap();
    assert_eq!(&args[..2], &["/bin/sh", "-c"]);
    assert_eq!(args.len(), 3);
    assert!(args[2].contains("-- backend@blue-01.service"));
    assert!(
        health_command(&services(&["backend@blue-01.service"]))
            .unwrap()
            .contains("-- backend@blue-01.service")
    );
}

#[test]
fn extra_checks_are_validated_and_quoted() {
    for invalid in [
        "",
        "etc",
        "/srv/../root",
        "/srv/a b",
        "/srv//a",
        "relative",
        "/a;b",
    ] {
        assert!(!valid_mount(invalid), "{invalid}");
        let req = CheckRequest {
            mounts: vec![invalid.to_owned()],
            ..Default::default()
        };
        assert_eq!(health_command(&req), Err("INVALID_MOUNT"));
    }
    for valid in ["/", "/var", "/srv/data-1", "/mnt/a_b.c"] {
        assert!(valid_mount(valid), "{valid}");
    }
    let req = CheckRequest {
        services: vec!["nginx".into()],
        mounts: vec!["/var".into()],
        top_processes: Some(5),
        journal: Some(Journal {
            unit: "nginx".into(),
            lines: 20,
        }),
        ..Default::default()
    };
    let cmd = health_command(&req).unwrap();
    let script = shell_words::split(&cmd).unwrap().remove(2);
    assert!(script.contains("df -Pk /var"));
    assert!(script.contains("-- nginx.service"));
    assert!(script.contains("NR<=5"));
    assert!(script.contains("journalctl --no-pager -n 20 -o cat -u nginx.service"));
    assert_eq!(
        health_command(&CheckRequest {
            top_processes: Some(0),
            ..Default::default()
        }),
        Err("INVALID_CHECK")
    );
    assert_eq!(
        health_command(&CheckRequest {
            journal: Some(Journal {
                unit: "nginx".into(),
                lines: 0
            }),
            ..Default::default()
        }),
        Err("INVALID_CHECK")
    );
    assert_eq!(
        health_command(&CheckRequest {
            services: vec!["nginx".into()],
            mounts: vec!["/".into()],
            top_processes: Some(2),
            journal: Some(Journal {
                unit: "nginx".into(),
                lines: 3
            }),
            ..Default::default()
        })
        .unwrap()
        .matches("nginx.service")
        .count(),
        2
    );
}

#[test]
fn malformed_metrics_and_untrusted_text_are_rejected() {
    let none = CheckRequest::default();
    for invalid in [
        METRICS.replace("2600", "2500"),
        METRICS.replace("1480", "1580"),
        METRICS.replace("8000", "0"),
        METRICS.replace("6000", "9000"),
        METRICS.replace("61%", "101%"),
        METRICS.replace("0.2", "NaN"),
        METRICS.replace("0.3", "-1"),
        format!("{METRICS}PRIVATE\n"),
    ] {
        assert_eq!(parse_metrics(invalid.as_bytes(), &none), Err(BAD_METRICS));
    }
    let req = CheckRequest {
        primary: Some("nginx".into()),
        ..services(&["nginx"])
    };
    let invalid = format!("{METRICS}svc nginx LoadState=loaded ActiveState=PRIVATE\n");
    assert_eq!(parse_metrics(invalid.as_bytes(), &req), Err(BAD_METRICS));
    for invalid in [
        "LoadState=loaded ActiveState=active ActiveState=failed",
        "LoadState=loaded LoadState=not-found ActiveState=active",
        "LoadState= ActiveState=active",
    ] {
        let data = format!("{METRICS}svc nginx {invalid}\n");
        assert_eq!(parse_metrics(data.as_bytes(), &req), Err(BAD_METRICS));
    }
    // A requested service that produced no line is a failed check.
    assert_eq!(parse_metrics(METRICS.as_bytes(), &req), Err(BAD_METRICS));
    let missing = format!("{METRICS}svc nginx LoadState=not-found ActiveState=inactive\n");
    assert_eq!(
        parse_metrics(missing.as_bytes(), &req).unwrap()["serviceState"],
        "not_found"
    );
    let extra = format!("{METRICS}top 1 2.0 3.0 bash\n");
    assert_eq!(parse_metrics(extra.as_bytes(), &none), Err(BAD_METRICS));
    let top = CheckRequest {
        top_processes: Some(1),
        ..Default::default()
    };
    assert_eq!(
        parse_metrics(extra.as_bytes(), &top).unwrap()["topProcesses"],
        json!([{"pid": 1, "cpuPct": 2.0, "memoryPct": 3.0, "name": "bash"}])
    );
    let logs = format!("{METRICS}journal\none\ntwo");
    let journal = CheckRequest {
        journal: Some(Journal {
            unit: "nginx".into(),
            lines: 2,
        }),
        ..Default::default()
    };
    assert_eq!(
        parse_metrics(logs.as_bytes(), &journal).unwrap()["logs"],
        "one\ntwo"
    );
    assert_eq!(parse_metrics(logs.as_bytes(), &none), Err(BAD_METRICS));
}

#[test]
fn health_responses_must_match_requested_fields() {
    let req = CheckRequest {
        mounts: vec!["/var".into()],
        top_processes: Some(2),
        journal: Some(Journal {
            unit: "nginx".into(),
            lines: 2,
        }),
        ..Default::default()
    };
    let extra = format!("{METRICS}disk /var 10%\ntop 1 0.1 0.2 ps\njournal\n");
    let empty = parse_metrics(extra.as_bytes(), &req).unwrap();
    assert_eq!(empty["logs"], "");
    let misleading = format!("{extra}disk /backup 99%\n{SERVICE}");
    let parsed = parse_metrics(misleading.as_bytes(), &req).unwrap();
    assert_eq!(parsed["disks"].as_array().unwrap().len(), 2);
    assert!(parsed.get("services").is_none());
    assert!(parsed["logs"].as_str().unwrap().starts_with("disk /backup"));

    for bad in [
        extra.replace("disk /var 10%\n", ""),
        extra.replace("/var", "/backup"),
        extra.replace("top 1 0.1 0.2 ps\n", ""),
        extra.replace("journal\n", ""),
        extra.replace("journal\n", "journal\na\nb\nc\n"),
        format!("{SERVICE}{extra}"),
        format!("disk /var 1%\n{extra}"),
        format!("disk /other 1%\n{extra}"),
    ] {
        assert_eq!(parse_metrics(bad.as_bytes(), &req), Err(BAD_METRICS));
    }
}

#[cfg(unix)]
fn run_health_fixture(request: &CheckRequest, overrides: &str) -> std::process::Output {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("meminfo"),
        "MemTotal: 8000 kB\nMemFree: 100 kB\nMemAvailable: 6000 kB\n",
    )
    .unwrap();
    std::fs::write(dir.path().join("loadavg"), "0.1 0.2 0.3 2/25 1600\n").unwrap();
    let fixtures = r#"set -e
sleep() { echo "cpu 1020 0 100 1480 0 0 0 0 50 0" >stat; }
df() { echo "header"; echo "/dev/root 100 61 39 61% /"; }
systemctl() { echo "LoadState=loaded"; echo "ActiveState=active"; }
ps() { echo "1 2.0 3.0 ps"; echo "2 1.0 1.0 busybox"; }
journalctl() { return 0; }"#;
    std::fs::write(
        dir.path().join("stat"),
        "cpu 1000 0 100 1400 0 0 0 0 40 0\n",
    )
    .unwrap();
    // Inject shell fixtures into the unquoted script, before any outer shell
    // quoting. Otherwise single quotes in a fixture can change its arguments.
    let cmd = shell_words::split(&health_command(request).unwrap())
        .unwrap()
        .remove(2)
        .replace("/proc/", "./")
        .replace("set -e", &format!("{fixtures}\n{overrides}"));
    std::process::Command::new("/bin/sh")
        .current_dir(dir.path())
        .args(["-c", &cmd])
        .output()
        .unwrap()
}

#[cfg(unix)]
#[test]
fn health_script_reads_linux_fixtures() {
    for service in [None, Some("nginx")] {
        let request = CheckRequest {
            primary: service.map(str::to_owned),
            services: service.iter().map(|name| (*name).to_owned()).collect(),
            ..Default::default()
        };
        let out = run_health_fixture(&request, "");
        assert!(out.status.success());
        let parsed = parse_metrics(&out.stdout, &request).unwrap();
        assert_eq!(parsed["cpuUsedPct"], 20.0);
        assert_eq!(parsed["memoryUsedPct"], 25.0);
        assert_eq!(parsed["disks"], json!([{"mount": "/", "usedPct": 61}]));
        assert_eq!(parsed.get("serviceState").is_some(), service.is_some());
    }
}

#[cfg(unix)]
#[test]
fn failed_health_probes_do_not_look_like_empty_or_partial_successes() {
    let req = CheckRequest {
        services: vec!["app".to_owned()],
        mounts: vec!["/var".into()],
        top_processes: Some(1),
        journal: Some(Journal {
            unit: "nginx".into(),
            lines: 2,
        }),
        ..Default::default()
    };
    let out = run_health_fixture(&req, "");
    assert!(out.status.success());
    let result = parse_metrics(&out.stdout, &req).unwrap();
    assert_eq!(result["logs"], "");
    assert_eq!(result["topProcesses"].as_array().unwrap().len(), 1);
    assert_eq!(result["disks"][1]["mount"], "/var");
    let out = run_health_fixture(
        &req,
        r#"systemctl() { echo "LoadState=not-found"; echo "ActiveState=inactive"; return 4; }
journalctl() { echo 'event one'; echo 'second event'; }"#,
    );
    assert!(out.status.success());
    let result = parse_metrics(&out.stdout, &req).unwrap();
    assert_eq!(result["services"][0]["state"], "not_found");
    assert_eq!(result["logs"], "event one\nsecond event\n");
    for failure in [
        "echo 'MemTotal: 123 kB' >meminfo",
        "df() { return 127; }",
        r#"df() { if [ "$2" = /var ]; then return 1; fi; echo header; echo "/dev/root 100 61 39 61% /"; }"#,
        "systemctl() { echo 'LoadState=loaded'; echo 'ActiveState=active'; return 1; }",
        "ps() { echo '1 2.0 3.0 ps'; return 1; }",
        "journalctl() { return 127; }",
        "journalctl() { echo PRIVATE >&2; return 1; }",
    ] {
        let out = run_health_fixture(&req, failure);
        assert!(!out.status.success(), "{failure}");
        assert!(!String::from_utf8_lossy(&out.stdout).contains("PRIVATE"));
    }
}

#[derive(Default, Clone)]
struct Peer(Arc<AtomicUsize>, Arc<AtomicUsize>);

impl server::Server for Peer {
    type Handler = Self;

    fn new_client(&mut self, _: Option<std::net::SocketAddr>) -> Self {
        self.clone()
    }
}

impl server::Handler for Peer {
    type Error = russh::Error;

    async fn auth_password(&mut self, user: &str, password: &str) -> Result<Auth, Self::Error> {
        self.1.fetch_add(1, Ordering::SeqCst);
        Ok(if user == "mock" && password == "secret" {
            Auth::Accept
        } else {
            Auth::reject()
        })
    }

    async fn pty_request(
        &mut self,
        id: ChannelId,
        _: &str,
        _: u32,
        _: u32,
        _: u32,
        _: u32,
        _: &[(russh::Pty, u32)],
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        session.channel_success(id)
    }

    async fn shell_request(
        &mut self,
        id: ChannelId,
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        session.channel_success(id)?;
        session.data(id, "welcome\n")?;
        Ok(())
    }

    async fn data(
        &mut self,
        id: ChannelId,
        data: &[u8],
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        session.data(id, format!("echo:{}", String::from_utf8_lossy(data)))?;
        Ok(())
    }

    async fn channel_open_session(
        &mut self,
        _channel: Channel<Msg>,
        reply: server::ChannelOpenHandle,
        _session: &mut Session,
    ) -> Result<(), Self::Error> {
        reply.accept().await;
        Ok(())
    }

    async fn exec_request(
        &mut self,
        id: ChannelId,
        command: &[u8],
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        self.0.fetch_add(1, Ordering::SeqCst);
        if command == b"refused" {
            return session.channel_failure(id);
        }
        session.channel_success(id)?;
        if command == b"uptime" {
            session.data(id, "up 15 days\npass")?;
            session.data(id, "word=not-for-sharing\n")?;
            session.extended_data(id, 1, "warning\n")?;
        } else {
            session.extended_data(id, 1, "PRIVATE")?;
        }
        if command == health_command(&services(&["nginx"])).unwrap().as_bytes() {
            session.data(id, METRICS)?;
            session.data(id, SERVICE)?;
        } else if command
            == health_command(&CheckRequest {
                journal: Some(Journal {
                    unit: "nginx".into(),
                    lines: 1,
                }),
                ..Default::default()
            })
            .unwrap()
            .as_bytes()
        {
            session.data(id, METRICS)?;
            session.data(id, "journal\nready\n")?;
        } else if command == b"large" {
            // Combined stdout and stderr size exceeds the cap.
            session.data(id, vec![b'x'; MAX_OUTPUT])?;
        } else if command == b"large-utf8" {
            // 25,000 CJK chars (75,000 bytes) crosses the 64 KiB cap mid-codepoint.
            session.data(id, "你".repeat(25_000).into_bytes())?;
        } else if command == b"slow" {
            session.data(id, "partial line\n")?;
            let handle = session.handle();
            tokio::spawn(async move {
                tokio::time::sleep(Duration::from_secs(2)).await;
                let _ = handle.eof(id).await;
                let _ = handle.exit_status_request(id, 0).await;
                let _ = handle.close(id).await;
            });
            return Ok(());
        } else if command != b"uptime" {
            session.data(id, "PRIVATE")?;
        }
        // OpenSSH may deliver EOF before status.
        session.eof(id)?;
        if command != b"no-status" {
            session.exit_status_request(id, if command == b"fail" { 7 } else { 0 })?;
        }
        session.close(id)
    }
}

fn host_key() -> PrivateKey {
    PrivateKey::from(Ed25519Keypair::from_seed(&rand::random()))
}

async fn loopback() -> (
    Connection,
    russh::keys::PublicKey,
    Arc<AtomicUsize>,
    Arc<AtomicUsize>,
    tokio::task::JoinHandle<()>,
) {
    let key = host_key();
    let public = key.public_key().clone();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let cfg = Arc::new(server::Config {
        keys: vec![key],
        ..Default::default()
    });
    let count = Arc::<AtomicUsize>::default();
    let auths = Arc::<AtomicUsize>::default();
    let mut peer = Peer(count.clone(), auths.clone());
    let server = tokio::spawn(async move {
        peer.run_on_socket(cfg, &listener).await.unwrap();
    });
    let target = Connection {
        name: "Gateway".into(),
        host: "127.0.0.1".into(),
        port: port.into(),
        username: "mock".into(),
        password: "secret".into(),
        protocol: "ssh".into(),
        auth_type: "password".into(),
        ..Default::default()
    };
    (target, public, count, auths, server)
}

#[tokio::test]
async fn loopback_exec_requires_trust_and_approval_and_limits_results() {
    let dir = tempfile::tempdir().unwrap();
    let known = dir.path().join("known_hosts");
    let (mut target, public, count, _auths, server) = loopback().await;
    let port = target.port as u16;
    target.login_command_id = "must-not-run".into();
    let route = || SavedSshRoute {
        target: target.clone(),
        hops: vec![],
        keepalive: 0,
        port_forwards: vec![],
    };
    let request = CheckRequest {
        primary: Some("nginx".into()),
        ..services(&["nginx"])
    };
    let call = |op, allowed| execute(route(), &known, op, move || allowed, None);

    assert_eq!(
        call(Operation::Check { request: &request }, true).await,
        Err("HOST_KEY_REQUIRED")
    );
    assert!(!known.exists());
    accept_known_host_at(&known, "127.0.0.1", port, host_key().public_key()).unwrap();
    assert_eq!(
        call(Operation::Check { request: &request }, true).await,
        Err("HOST_KEY_REQUIRED")
    );
    accept_known_host_at(&known, "127.0.0.1", port, &public).unwrap();
    assert_eq!(
        call(Operation::Check { request: &request }, false).await,
        Err("NOT_AVAILABLE")
    );
    assert_eq!(count.load(Ordering::SeqCst), 0);

    assert_eq!(
        call(Operation::Check { request: &request }, true)
            .await
            .unwrap(),
        json!({
            "cpuUsedPct": 20.0, "memoryTotalKiB": 8000, "memoryAvailableKiB": 6000,
            "memoryUsedPct": 25.0, "rootDiskUsedPct": 61,
            "disks": [{"mount": "/", "usedPct": 61}],
            "load1m": 0.1, "load5m": 0.2, "load15m": 0.3,
            "services": [{"name": "nginx", "state": "active"}],
            "serviceState": "active",
        })
    );
    let action = |command: &str| {
        call(
            Operation::Action {
                command: command.to_owned(),
            },
            true,
        )
    };
    assert_eq!(
        action("success").await,
        Ok(json!({"exitCode": 0, "success": true}))
    );
    assert_eq!(
        action("fail").await,
        Ok(json!({"exitCode": 7, "success": false}))
    );
    assert_eq!(action("large").await, Err(UNKNOWN));
    assert_eq!(action("no-status").await, Err(UNKNOWN));
    assert_eq!(action("refused").await, Err("EXEC_REFUSED"));
    assert_eq!(count.load(Ordering::SeqCst), 6);
    server.abort();
}

#[tokio::test]
async fn ai_exec_truncates_large_output_and_reports_timeout_with_partial_preview() {
    let dir = tempfile::tempdir().unwrap();
    let known = dir.path().join("known_hosts");
    let (target, public, _count, _auths, server) = loopback().await;
    accept_known_host_at(&known, "127.0.0.1", target.port as u16, &public).unwrap();
    let route = SavedSshRoute {
        target,
        hops: vec![],
        keepalive: 0,
        port_forwards: vec![],
    };

    for cmd in ["large", "large-utf8"] {
        let mut preview = Preview {
            ai_exec: true,
            ..Default::default()
        };
        let out = execute_tracked(
            &route,
            &known,
            Operation::Exec {
                command: cmd.into(),
                preview: Some(&mut preview),
            },
            || true,
            None,
            None,
        )
        .await;
        assert_eq!(out, Ok(json!({"exitCode": 0, "success": true})), "{cmd}");
        assert!(preview.truncated, "{cmd}");
        assert!(
            preview.text.contains("[输出较长，已截断]"),
            "{cmd}: {}",
            preview.text
        );
        if cmd == "large-utf8" {
            assert!(preview.text.contains('你'));
        }
    }

    let mut ai_preview = Preview {
        ai_exec: true,
        ..Default::default()
    };
    let timeout_res = execute_tracked_with_timeout(
        &route,
        &known,
        Operation::Exec {
            command: "slow".into(),
            preview: Some(&mut ai_preview),
        },
        || true,
        None,
        None,
        Duration::from_millis(400),
    )
    .await;
    assert_eq!(timeout_res, Err(COMMAND_TIMEOUT));
    assert!(
        ai_preview.text.contains("partial line"),
        "{}",
        ai_preview.text
    );

    let mut mcp_preview = Preview::default();
    let mcp_timeout = execute_tracked_with_timeout(
        &route,
        &known,
        Operation::Exec {
            command: "slow".into(),
            preview: Some(&mut mcp_preview),
        },
        || true,
        None,
        None,
        Duration::from_millis(400),
    )
    .await;
    assert_eq!(mcp_timeout, Err(UNKNOWN));
    server.abort();
}

#[tokio::test]
async fn desktop_ipc_lists_checks_and_confirms_only_saved_actions() {
    let dir = tempfile::tempdir().unwrap();
    let config = ConfigStore::at(dir.path().join("config.json"));
    let (target, public, count, _auths, server) = loopback().await;
    let endpoint = format!("mock@127.0.0.1:{}", target.port);
    accept_known_host_at(
        &dir.path().join("known_hosts"),
        &target.host,
        target.port as u16,
        &public,
    )
    .unwrap();

    let profile = config.save_connection(target).unwrap();
    let grant = |allow| {
        config
            .apply_connection_change(&ConnectionChange::Mcp(vec![profile.id.clone()], allow))
            .unwrap()
    };
    grant(true);
    config
        .save_preferences(
            &Settings {
                mcp_enabled: true,
                mcp_policy: kun_proto::McpPolicy::Strict,
                ..Default::default()
            },
            &["mcpEnabled", "mcpPolicy"],
        )
        .unwrap();
    const COMMAND: &str = "/usr/bin/systemctl restart nginx.service";
    config
        .update_commands(|commands| {
            commands.commands.push(CustomCommand {
                id: "internal-id".into(),
                title: "Restart gateway".into(),
                command: COMMAND.into(),
                ..Default::default()
            })
        })
        .unwrap();
    config
        .update_commands(|commands| commands.commands[0].mcp_allowed = true)
        .unwrap();

    let (_service, events) = Service::start(config.clone()).unwrap();
    let call = |method| {
        let store = config.clone();
        tokio::task::spawn_blocking(move || request(&store, method, &AtomicBool::new(false)))
    };
    let event = || async {
        timeout(Duration::from_secs(5), events.recv())
            .await
            .unwrap()
            .unwrap()
    };
    let list = call(Call::ListServers).await.unwrap().unwrap();
    let item = &list["servers"][0];
    let server_id = item["id"].as_str().unwrap();
    let action_id = item["actions"][0]["id"].as_str().unwrap();
    assert_ne!(server_id, profile.id);
    assert_ne!(action_id, "internal-id");
    assert_eq!(
        list,
        json!({"servers":[{
            "id": server_id, "name": "Gateway", "host":"127.0.0.1","ip":"127.0.0.1","port":profile.port,
            "actions": [{"id":action_id, "name":"Restart gateway", "kind":"command"}]
        }]})
    );
    assert!(matches!(event().await, Event::Record(r) if r.tool == "list_servers"));

    let check = call(Call::CheckServer {
        server_id: server_id.into(),
        service: Some("nginx".into()),
        services: vec![],
        mounts: vec![],
        top_processes: None,
        journal: None,
    })
    .await
    .unwrap()
    .unwrap();
    assert_eq!(check["serviceState"], "active");
    assert_eq!(check["cpuUsedPct"], 20.0);
    assert!(!check.to_string().contains("PRIVATE"));
    assert!(matches!(event().await, Event::Record(r) if r.tool == "check_server"));

    for (allow, revoke, expected) in [
        (false, false, Err("DENIED".to_owned())),
        (true, false, Ok(json!({"exitCode":0,"success":true}))),
        (true, true, Err("NOT_AVAILABLE".to_owned())),
    ] {
        let pending = call(Call::RunAction {
            server_id: server_id.into(),
            action_id: action_id.into(),
            terminal_id: None,
            switch_action_id: None,
        });
        let Event::Confirm(approval) = event().await else {
            panic!("missing approval")
        };
        assert!(matches!(&approval.kind, ApprovalKind::Action{command, ..} if command == COMMAND));
        assert_eq!(approval.server, "Gateway");
        assert_eq!(approval.endpoint, endpoint);
        assert!(approval.pending());
        if revoke {
            grant(false);
        } else if allow {
            config.touch_connection(&profile.id, "2026-12-21").unwrap();
        }
        approval.respond(allow);
        assert_eq!(pending.await.unwrap(), expected);
        let Event::Record(record) = event().await else {
            panic!("missing audit")
        };
        assert_eq!(record.tool, "run_action");
        assert_eq!(record.server.as_deref(), Some("Gateway"));
        assert_eq!(
            record.status,
            expected.as_ref().err().map_or("OK", String::as_str)
        );
    }
    assert_eq!(count.load(Ordering::SeqCst), 2);
    assert_eq!(
        call(Call::ListServers).await.unwrap().unwrap(),
        json!({"servers":[]})
    );
    server.abort();
}

#[test]
fn preview_suppresses_credentials_and_never_truncates_inside_utf8() {
    let mut route = SavedSshRoute {
        target: Connection {
            password: "match-me".into(),
            ..Default::default()
        },
        hops: vec![Connection {
            passphrase: "hop-pass".into(),
            ..Default::default()
        }],
        keepalive: 0,
        port_forwards: vec![],
    };
    let source = "ok\nmatch-me\nhop-pass\n\x1b[31mred\ntoken=123\nend";
    let preview = Preview::from_bytes(source.as_bytes(), &route);
    assert_eq!(
        preview.text,
        "ok\n[REDACTED]\n[REDACTED]\n[REDACTED]\n[REDACTED]\nend"
    );
    assert!(!preview.truncated);
    route.hops.clear();
    let long = Preview::from_bytes("你好".repeat(6000).as_bytes(), &route);
    assert!(long.truncated && long.text.len() <= 16 * 1024 && long.text.ends_with('…'));
    for bytes in [
        b"\x00raw" as &[u8],
        b"\xff",
        b"-----BEGIN RSA PRIVATE KEY-----\nraw",
    ] {
        assert!(Preview::from_bytes(bytes, &route).text.is_empty());
    }
}

#[tokio::test]
async fn strict_exec_uses_one_approval_including_filtered_output() {
    let dir = tempfile::tempdir().unwrap();
    let store = ConfigStore::at(dir.path().join("config.json"));
    let (target, public, count, _auths, peer) = loopback().await;
    accept_known_host_at(
        &dir.path().join("known_hosts"),
        &target.host,
        target.port as u16,
        &public,
    )
    .unwrap();
    let profile = store.save_connection(target).unwrap();
    let grant = |on| {
        store
            .apply_connection_change(&ConnectionChange::Mcp(vec![profile.id.clone()], on))
            .unwrap()
    };
    grant(true);
    store
        .save_preferences(
            &Settings {
                mcp_enabled: true,
                mcp_policy: kun_proto::McpPolicy::Strict,
                ..Default::default()
            },
            &["mcpEnabled", "mcpPolicy"],
        )
        .unwrap();
    let (_service, events) = Service::start(store.clone()).unwrap();
    let call = |method| {
        let store = store.clone();
        tokio::task::spawn_blocking(move || request(&store, method, &AtomicBool::new(false)))
    };
    let event = || async {
        timeout(Duration::from_secs(5), events.recv())
            .await
            .unwrap()
            .unwrap()
    };
    let list = call(Call::ListServers).await.unwrap().unwrap();
    let id = list["servers"][0]["id"].as_str().unwrap();
    assert!(matches!(event().await, Event::Record(_)));
    for stage in ["deny", "status", "share"] {
        let want_output = stage != "status";
        let task = call(Call::ExecCommand {
            server_id: id.into(),
            command: "uptime".into(),
            return_output: want_output,
            session_id: None,
            switch_action_id: None,
        });
        let Event::Confirm(review) = event().await else {
            panic!("expected command")
        };
        assert!(
            matches!(&review.kind, ApprovalKind::Exec{command,return_output,sensitive, ..} if command=="uptime" && *return_output==want_output && !*sensitive)
        );
        review.respond(stage != "deny");
        let result = task.await.unwrap();
        match stage {
            "deny" => assert_eq!(result, Err("DENIED".into())),
            "share" => assert_eq!(
                result,
                Ok(
                    json!({"exitCode":0,"success":true,"outputStatus":"shared","output":"up 15 days\n[REDACTED]\nwarning","truncated":false})
                )
            ),
            _ => assert_eq!(
                result,
                Ok(json!({"exitCode":0,"success":true,"outputStatus":"not_requested"}))
            ),
        }
        assert!(matches!(event().await,Event::Record(record) if record.tool=="exec_command"));
    }
    assert_eq!(count.load(Ordering::SeqCst), 2);
    peer.abort();
}

async fn next_confirm(events: &async_channel::Receiver<Event>) -> Approval {
    loop {
        match events.recv().await {
            Ok(Event::Confirm(approval)) => return approval,
            Ok(_) => continue,
            Err(_) => panic!("missing approval"),
        }
    }
}

async fn enable_mcp(store: &ConfigStore, target: Connection) -> String {
    let profile = store.save_connection(target).unwrap();
    store
        .apply_connection_change(&ConnectionChange::Mcp(vec![profile.id.clone()], true))
        .unwrap();
    store
        .save_preferences(
            &Settings {
                mcp_enabled: true,
                mcp_policy: kun_proto::McpPolicy::Strict,
                ..Default::default()
            },
            &["mcpEnabled", "mcpPolicy"],
        )
        .unwrap();
    profile.id
}

#[tokio::test]
async fn sessions_reuse_one_connection_until_closed_or_revoked() {
    let dir = tempfile::tempdir().unwrap();
    let store = ConfigStore::at(dir.path().join("config.json"));
    let (target, public, count, auths, peer) = loopback().await;
    let known = dir.path().join("known_hosts");
    accept_known_host_at(&known, &target.host, target.port as u16, &public).unwrap();
    let profile = enable_mcp(&store, target).await;
    let (_service, events) = Service::start(store.clone()).unwrap();
    let call = |method| {
        let store = store.clone();
        tokio::task::spawn_blocking(move || request(&store, method, &AtomicBool::new(false)))
    };
    let mut list = call(Call::ListServers).await.unwrap().unwrap();
    assert!(matches!(events.recv().await, Ok(Event::Record(_))));
    let id = list["servers"][0]["id"].as_str().unwrap().to_owned();
    list["servers"][0]["id"] = json!("changed");
    assert_eq!(list["servers"][0]["id"], "changed");

    let opened = call(Call::OpenSession {
        server_id: id.clone(),
    })
    .await
    .unwrap()
    .unwrap();
    let session = opened["sessionId"].as_str().unwrap().to_owned();
    assert_eq!(auths.load(Ordering::SeqCst), 1);
    assert_eq!(count.load(Ordering::SeqCst), 0);
    assert!(matches!(events.recv().await, Ok(Event::Record(r)) if r.tool == "open_session"));

    let task = call(Call::ExecCommand {
        server_id: id.clone(),
        command: "uptime".into(),
        return_output: false,
        session_id: Some(session.clone()),
        switch_action_id: None,
    });
    let approval = next_confirm(&events).await;
    assert!(matches!(approval.kind, ApprovalKind::Exec { .. }));
    approval.respond(true);
    assert_eq!(
        task.await.unwrap(),
        Ok(json!({"exitCode": 0, "success": true, "outputStatus": "not_requested"}))
    );
    assert_eq!(
        auths.load(Ordering::SeqCst),
        1,
        "must reuse the session connection"
    );
    assert_eq!(count.load(Ordering::SeqCst), 1);

    assert_eq!(
        call(Call::ExecCommand {
            server_id: id.clone(),
            command: "uptime".into(),
            return_output: true,
            session_id: Some("missing".into()),
            switch_action_id: None,
        })
        .await
        .unwrap(),
        Err("SESSION_NOT_FOUND".into())
    );

    store
        .apply_connection_change(&ConnectionChange::Mcp(vec![profile], false))
        .unwrap();
    assert_eq!(
        call(Call::ExecCommand {
            server_id: id,
            command: "uptime".into(),
            return_output: true,
            session_id: Some(session.clone()),
            switch_action_id: None,
        })
        .await
        .unwrap(),
        Err("NOT_AVAILABLE".into())
    );
    assert_eq!(
        call(Call::CloseSession {
            session_id: session.clone(),
        })
        .await
        .unwrap()
        .unwrap(),
        json!({"success": true, "closed": true})
    );
    assert_eq!(
        call(Call::CloseSession {
            session_id: session,
        })
        .await
        .unwrap()
        .unwrap(),
        json!({"success": true, "closed": false})
    );
    peer.abort();
}

#[tokio::test]
async fn terminal_inputs_require_confirmation_after_an_approved_open() {
    let dir = tempfile::tempdir().unwrap();
    let store = ConfigStore::at(dir.path().join("config.json"));
    let (target, public, _count, auths, peer) = loopback().await;
    let known = dir.path().join("known_hosts");
    accept_known_host_at(&known, &target.host, target.port as u16, &public).unwrap();
    let _profile = enable_mcp(&store, target).await;
    let (_service, events) = Service::start(store.clone()).unwrap();
    let call = |method| {
        let store = store.clone();
        tokio::task::spawn_blocking(move || request(&store, method, &AtomicBool::new(false)))
    };
    let list = call(Call::ListServers).await.unwrap().unwrap();
    let id = list["servers"][0]["id"].as_str().unwrap().to_owned();
    let _ = events.recv().await;

    let pending = call(Call::OpenTerminal {
        server_id: id,
        switch_action_id: None,
    });
    let approval = next_confirm(&events).await;
    assert!(matches!(approval.kind, ApprovalKind::TerminalOpen { .. }));
    approval.respond(true);
    let opened = pending.await.unwrap().unwrap();
    let terminal = opened["terminalId"].as_str().unwrap().to_owned();
    assert_eq!(auths.load(Ordering::SeqCst), 1);

    let pending = call(Call::SendTerminalInput {
        terminal_id: terminal.clone(),
        input: "ls\n".into(),
    });
    let approval = next_confirm(&events).await;
    assert!(matches!(&approval.kind, ApprovalKind::TerminalInput { input } if input == "ls\n"));
    approval.respond(true);
    let sent = pending.await.unwrap().unwrap();
    assert_eq!(sent["success"], true);
    assert_eq!(sent["closed"], false);
    let text = sent["output"].as_str().unwrap();
    assert!(text.contains("welcome"), "{text}");
    assert!(text.contains("echo:ls"), "{text}");

    let read = call(Call::ReadTerminalOutput {
        terminal_id: terminal.clone(),
    })
    .await
    .unwrap()
    .unwrap();
    assert_eq!(read["success"], true);

    assert_eq!(
        call(Call::CloseTerminal {
            terminal_id: terminal.clone(),
        })
        .await
        .unwrap()
        .unwrap(),
        json!({"success": true, "closed": true})
    );
    assert_eq!(
        call(Call::CloseTerminal {
            terminal_id: terminal,
        })
        .await
        .unwrap()
        .unwrap(),
        json!({"success": true, "closed": false})
    );
    peer.abort();
}
