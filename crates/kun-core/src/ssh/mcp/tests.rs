use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use kun_proto::{Connection, CustomCommand, Settings};
use russh::ChannelId;
use russh::keys::{PrivateKey, ssh_key::private::Ed25519Keypair};
use russh::server::{self, Auth, Msg, Server as _, Session};
use tokio::net::TcpListener;

use super::*;
use crate::known_hosts::accept_known_host_at;
use crate::mcp::{Call, Event, Service, request};
use crate::{ConfigStore, ConnectionChange};

const METRICS: &str = "2500 1400\n2600 1480\n8000 6000\n61%\n0.1 0.2 0.3\n";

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
        assert_eq!(health_command(Some(invalid)), Err("INVALID_SERVICE"));
    }
    let cmd = health_command(Some("backend@blue-01")).unwrap();
    let args = shell_words::split(&cmd).unwrap();
    assert_eq!(&args[..2], &["/bin/sh", "-c"]);
    assert_eq!(args.len(), 3);
    assert!(args[2].ends_with("-- 'backend@blue-01.service'"));
    assert_eq!(
        health_command(Some("backend@blue-01.service")).unwrap(),
        cmd
    );
}

#[test]
fn malformed_metrics_and_untrusted_text_are_rejected() {
    for invalid in [
        METRICS.replace("2600", "2400"),
        METRICS.replace("1480", "1580"),
        METRICS.replace("8000", "0"),
        METRICS.replace("61%", "101%"),
        METRICS.replace("0.2", "NaN"),
        METRICS.replace("0.2", "-1"),
        format!("{METRICS}PRIVATE"),
    ] {
        assert_eq!(parse_metrics(invalid.as_bytes(), false), Err(BAD_METRICS));
    }
    let invalid = format!("{METRICS}ActiveState=PRIVATE LoadState=loaded");
    assert_eq!(parse_metrics(invalid.as_bytes(), true), Err(BAD_METRICS));
    let missing = format!("{METRICS}ActiveState=inactive LoadState=not-found");
    assert_eq!(
        parse_metrics(missing.as_bytes(), true).unwrap()["serviceState"],
        "not_found"
    );
}

#[cfg(unix)]
#[test]
fn health_script_reads_linux_fixtures() {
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
systemctl() { echo "LoadState=loaded"; echo "ActiveState=active"; }"#;
    for service in [None, Some("nginx")] {
        std::fs::write(
            dir.path().join("stat"),
            "cpu 1000 0 100 1400 0 0 0 0 40 0\n",
        )
        .unwrap();
        let cmd = health_command(service)
            .unwrap()
            .replace("/proc/", "./")
            .replace("set -e", fixtures);
        let out = std::process::Command::new("/bin/sh")
            .current_dir(dir.path())
            .args(["-c", &cmd])
            .output()
            .unwrap();
        assert!(out.status.success());
        let parsed = parse_metrics(&out.stdout, service.is_some()).unwrap();
        assert_eq!(parsed["cpuUsedPct"], 20.0);
        assert_eq!(parsed["memoryUsedPct"], 25.0);
        assert_eq!(parsed.get("serviceState").is_some(), service.is_some());
    }
}

#[derive(Default, Clone)]
struct Peer(Arc<AtomicUsize>);

impl server::Server for Peer {
    type Handler = Self;

    fn new_client(&mut self, _: Option<std::net::SocketAddr>) -> Self {
        self.clone()
    }
}

impl server::Handler for Peer {
    type Error = russh::Error;

    async fn auth_password(&mut self, user: &str, password: &str) -> Result<Auth, Self::Error> {
        Ok(if user == "mock" && password == "secret" {
            Auth::Accept
        } else {
            Auth::reject()
        })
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
        session.extended_data(id, 1, "PRIVATE")?;
        if command == health_command(Some("nginx")).unwrap().as_bytes() {
            session.data(id, METRICS)?;
            session.data(id, "LoadState=loaded\nActiveState=active\n")?;
        } else if command == b"large" {
            // Combined stdout and stderr size exceeds the cap.
            session.data(id, vec![b'x'; MAX_OUTPUT])?;
        } else {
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
    let mut peer = Peer(count.clone());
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
    (target, public, count, server)
}

#[tokio::test]
async fn loopback_exec_requires_trust_and_approval_and_limits_results() {
    let dir = tempfile::tempdir().unwrap();
    let known = dir.path().join("known_hosts");
    let (mut target, public, count, server) = loopback().await;
    let port = target.port as u16;
    target.login_command_id = "must-not-run".into();
    let route = || SavedSshRoute {
        target: target.clone(),
        hops: vec![],
        keepalive: 0,
        port_forwards: vec![],
    };
    let check = || Operation::Check {
        service: Some("nginx".into()),
    };
    let call = |op, allowed| execute(route(), &known, op, move || allowed);

    assert_eq!(call(check(), true).await, Err("HOST_KEY_REQUIRED"));
    assert!(!known.exists());
    accept_known_host_at(&known, "127.0.0.1", port, host_key().public_key()).unwrap();
    assert_eq!(call(check(), true).await, Err("HOST_KEY_REQUIRED"));
    accept_known_host_at(&known, "127.0.0.1", port, &public).unwrap();
    assert_eq!(call(check(), false).await, Err("NOT_AVAILABLE"));
    assert_eq!(count.load(Ordering::SeqCst), 0);

    assert_eq!(
        call(check(), true).await.unwrap(),
        json!({
            "cpuUsedPct": 20.0, "memoryTotalKiB": 8000, "memoryAvailableKiB": 6000,
            "memoryUsedPct": 25.0, "rootDiskUsedPct": 61, "load1m": 0.1, "load5m": 0.2,
            "load15m": 0.3, "serviceState": "active",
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
async fn desktop_ipc_lists_checks_and_confirms_only_saved_actions() {
    let dir = tempfile::tempdir().unwrap();
    let config = ConfigStore::at(dir.path().join("config.json"));
    let (target, public, count, server) = loopback().await;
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
                ..Default::default()
            },
            &["mcpEnabled"],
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
            "id": server_id, "name": "Gateway",
            "actions": [{"id":action_id, "name":"Restart gateway"}]
        }]})
    );
    assert!(matches!(event().await, Event::Record(r) if r.tool == "list_servers"));

    let check = call(Call::CheckServer {
        server_id: server_id.into(),
        service: Some("nginx".into()),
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
        });
        let Event::Confirm(approval) = event().await else {
            panic!("missing approval")
        };
        assert_eq!(approval.command, COMMAND);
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
