use super::*;
use serde_json::json;

fn sample() -> (tempfile::TempDir, ConfigStore) {
    let dir = tempfile::tempdir().unwrap();
    let store = ConfigStore::at(dir.path().join("config.json"));
    let config = json!({
        "settings": {"mcpEnabled":true},
        "connections":[
            {"id":"internal-id","name":"cluster","host":"private.invalid","protocol":"ssh","username":"ops",
                "password":"hidden","passphrase":"hidden","privateKeyPath":"/private","mcpAllowed":true},
            {"id":"unshared","name":"hidden","protocol":"ssh"},
            {"id":"ftp","name":"hidden","protocol":"ftp","mcpAllowed":true},
            {"id":"demo","name":"hidden","demo":true,"mcpAllowed":true}
        ],
        "commands":{"commands":[
            {"id":"cmd","title":"Release","command":"/usr/local/bin/deploy","mcpAllowed":true},
            {"id":"other","title":"hidden","command":"uptime"},
            {"id":"interactive","title":"hidden","command":"pwd","steps":[{"secret":true}],"mcpAllowed":true}
        ]}
    });
    fs::write(store.path(), config.to_string()).unwrap();
    (dir, store)
}

async fn next(events: &async_channel::Receiver<Event>) -> Event {
    tokio::time::timeout(Duration::from_secs(3), events.recv())
        .await
        .unwrap()
        .unwrap()
}

#[tokio::test]
async fn presence_is_authenticated_and_the_endpoint_is_replaced_on_restart() {
    let (_dir, store) = sample();
    let (service, events) = Service::start(store.clone()).unwrap();
    let path = endpoint(&store);
    let previous = fs::read(&path).unwrap();
    let mut wrong: Endpoint = serde_json::from_slice(&previous).unwrap();
    wrong.key[0] ^= 1;
    fs::write(&path, serde_json::to_vec(&wrong).unwrap()).unwrap();
    assert!(request(&store, Call::ListServers, &AtomicBool::new(false)).is_err());
    assert!(events.is_empty());
    fs::write(&path, &previous).unwrap();
    let client = open(&store, &[]).unwrap();
    assert!(matches!(next(&events).await, Event::Clients(list) if list.len() == 1));
    drop(client);
    assert!(matches!(next(&events).await, Event::Clients(list) if list.is_empty()));
    let result = request(&store, Call::ListServers, &AtomicBool::new(false)).unwrap();
    let item = &result["servers"][0];
    let id = item["id"].as_str().unwrap();
    assert_eq!(
        result,
        json!({"servers":[{"id":id,"name":"cluster","host":"private.invalid","ip":null,"port":22,"actions":[
            {"id": item["actions"][0]["id"], "name":"Release", "kind":"command"}
        ]}]})
    );
    assert!(!result.to_string().contains("internal-id"));
    drop(service);
    assert!(!path.exists());
    let (_second, _events) = Service::start(store.clone()).unwrap();
    assert_ne!(previous, fs::read(&path).unwrap());
    let check = Call::CheckServer {
        server_id: id.to_owned(),
        service: None,
        services: vec![],
        mounts: vec![],
        top_processes: None,
        journal: None,
    };
    assert_eq!(
        request(&store, check, &AtomicBool::new(false)),
        Err("NOT_AVAILABLE".into())
    );
    fs::write(store.path(), "{}").unwrap();
    assert_eq!(
        request(&store, Call::ListServers, &AtomicBool::new(false)),
        Err("MCP_DISABLED".into())
    );
}

#[tokio::test]
async fn cancellation_invalidates_pending_approval_and_never_replays_it() {
    let (_dir, store) = sample();
    store
        .save_preferences(
            &kun_proto::Settings {
                mcp_policy: kun_proto::McpPolicy::Strict,
                ..Default::default()
            },
            &["mcpPolicy"],
        )
        .unwrap();
    let (_service, events) = Service::start(store.clone()).unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let list = request(&store, Call::ListServers, &stop).unwrap();
    assert!(matches!(next(&events).await, Event::Record(_)));
    let action = || Call::RunAction {
        server_id: list["servers"][0]["id"].as_str().unwrap().into(),
        action_id: list["servers"][0]["actions"][0]["id"]
            .as_str()
            .unwrap()
            .into(),
        terminal_id: None,
        switch_action_id: None,
    };
    let request_stop = stop.clone();
    let config = store.clone();
    let call = action();
    let task = tokio::task::spawn_blocking(move || request(&config, call, &request_stop));
    let Event::Confirm(approval) = next(&events).await else {
        panic!("no approval")
    };
    // Concurrent requests enter the approval queue instead of immediately returning BUSY.
    let second_stop = Arc::new(AtomicBool::new(false));
    let second_stop_bg = second_stop.clone();
    let second_config = store.clone();
    let second_call = action();
    let second_task =
        tokio::task::spawn_blocking(move || request(&second_config, second_call, &second_stop_bg));
    let Event::Confirm(second_approval) = next(&events).await else {
        panic!("expected second queued approval")
    };
    assert_ne!(approval.id, second_approval.id);
    second_approval.respond(false);
    assert_eq!(second_task.await.unwrap(), Err("DENIED".into()));
    assert!(matches!(next(&events).await, Event::Record(record) if record.status == "DENIED"));
    stop.store(true, Ordering::Release);
    assert_eq!(task.await.unwrap(), Err("CANCELLED".into()));
    assert!(matches!(next(&events).await, Event::Record(record) if record.status == "CANCELLED"));
    assert!(!approval.pending());
    approval.respond(true);
    assert!(events.is_empty());
}

#[test]
fn action_titles_are_filtered_across_servers_and_never_echo_the_command() {
    let (_dir, store) = sample();
    let mut state = store.ssh_snapshot().unwrap();
    let mut other = state.connections[0].clone();
    other.id = "second".into();
    other.host = "second.invalid".into();
    other.name = "ops@second.invalid".into();
    state.connections.push(other);
    state.commands.commands[0].title = "Release private.invalid".into();
    let mut cmd = state.commands.commands[0].clone();
    cmd.id = "cmd2".into();
    cmd.command = "systemctl restart nginx".into();
    cmd.title = cmd.command.clone();
    state.commands.commands.push(cmd);
    fs::write(store.path(), serde_json::to_vec(&state).unwrap()).unwrap();
    let (_service, _events) = Service::start(store.clone()).unwrap();
    let list = request(&store, Call::ListServers, &AtomicBool::new(false)).unwrap();
    assert_eq!(list["servers"].as_array().unwrap().len(), 2);
    for server in list["servers"].as_array().unwrap() {
        assert_eq!(server["actions"][0]["name"], "Action");
        assert_eq!(server["actions"][1]["name"], "Action");
    }
    assert!(!list.to_string().contains("ops@"));
    assert!(!list.to_string().contains("Release private.invalid"));
    assert!(!list.to_string().contains("systemctl"));
}

#[test]
fn list_shares_only_authorized_addresses_and_distinguishes_dns_from_literals() {
    let (_dir, store) = sample();
    let mut state = store.ssh_snapshot().unwrap();
    for (host, name, port) in [
        ("192.0.2.1", "192.0.2.1", 8320),
        ("[2001:db8::1]", "IPv6 node", 0),
        ("app.example.org", "测试 app.example.org", 2200),
        ("ssh://user:private-info@unsafe.invalid", "bad URL", 22),
        ("user@other.invalid", "bad userinfo", 22),
        ("other.invalid", "bad port", 65536),
    ] {
        let mut target = state.connections[0].clone();
        target.id = host.into();
        target.name = name.into();
        target.port = port;
        target.host = host.into();
        state.connections.push(target);
    }
    state.connections[1].host = "hidden.invalid".into();
    fs::write(store.path(), serde_json::to_vec(&state).unwrap()).unwrap();
    let (_service, _events) = Service::start(store.clone()).unwrap();
    let result = request(&store, Call::ListServers, &AtomicBool::new(false)).unwrap();
    let rows = result["servers"].as_array().unwrap();
    assert_eq!(rows.len(), 4);
    assert_eq!(rows[1]["name"], "192.0.2.1");
    assert_eq!(rows[1]["host"], "192.0.2.1");
    assert_eq!(rows[1]["ip"], "192.0.2.1");
    assert_eq!(rows[1]["port"], 8320);
    assert_eq!(rows[2]["ip"], "2001:db8::1");
    assert_eq!(rows[2]["port"], 22);
    assert_eq!(rows[3]["name"], "测试 app.example.org");
    assert_eq!(rows[3]["host"], "app.example.org");
    assert_eq!(rows[3]["ip"], Value::Null);
    assert_eq!(rows[3]["port"], 2200);
    for marker in [
        "hidden",
        "private-info",
        "unsafe.invalid",
        "other.invalid",
        "username",
        "password",
        "passphrase",
        "internal-id",
        "/private",
        "ops",
    ] {
        assert!(!result.to_string().contains(marker), "returned {marker}");
    }
}

#[test]
fn broker_rejects_invalid_operations_before_approval_or_ssh() {
    let (_dir, store) = sample();
    let (_service, events) = Service::start(store.clone()).unwrap();
    let send = |call| request(&store, call, &AtomicBool::new(false));
    let id = send(Call::ListServers).unwrap()["servers"][0]["id"]
        .as_str()
        .unwrap()
        .to_string();
    for line in [
        "date\nls",
        "ls\u{202e}",
        &format!("echo {}", "a".repeat(4100)),
    ] {
        let call = Call::ExecCommand {
            server_id: id.clone(),
            command: line.into(),
            return_output: true,
            session_id: None,
            switch_action_id: None,
        };
        assert_eq!(send(call), Err("INVALID_COMMAND".into()));
    }
    assert_eq!(
        send(Call::UploadFile {
            server_id: id.clone(),
            local_path: "relative".into(),
            remote_path: "/tmp/app".into(),
            overwrite: true
        }),
        Err("INVALID_LOCAL_PATH".into())
    );
    assert_eq!(
        send(Call::ExecCommand {
            server_id: "unshared".into(),
            command: "uptime".into(),
            return_output: false,
            session_id: None,
            switch_action_id: None,
        }),
        Err("NOT_AVAILABLE".into())
    );
    while let Ok(event) = events.try_recv() {
        assert!(matches!(event, Event::Record(_)));
    }
}

#[test]
fn allow_all_commands_exposes_plain_and_switch_user_actions_without_secrets() {
    let (_dir, store) = sample();
    let mut saved = store.ssh_snapshot().unwrap();
    saved.settings.mcp_allow_all_commands = true;
    saved.commands.commands[0].mcp_allowed = false;
    saved.commands.commands.push(kun_proto::CustomCommand {
        id: "su-deploy".into(),
        title: "Switch deploy".into(),
        steps: vec![
            kun_proto::CommandStep {
                id: "s1".into(),
                send: "su - root".into(),
                ..Default::default()
            },
            kun_proto::CommandStep {
                id: "s2".into(),
                wait_for: "Password:".into(),
                send: "enc:v1:super-secret-value".into(),
                secret: true,
            },
            kun_proto::CommandStep {
                id: "s3".into(),
                wait_for: "#".into(),
                send: "su - deploy".into(),
                ..Default::default()
            },
        ],
        ..Default::default()
    });
    saved.connections[0].login_command_id = "su-deploy".into();
    fs::write(store.path(), serde_json::to_vec(&saved).unwrap()).unwrap();
    let (_service, _events) = Service::start(store.clone()).unwrap();
    let result = request(&store, Call::ListServers, &AtomicBool::new(false)).unwrap();
    let server = &result["servers"][0];
    let actions = server["actions"].as_array().unwrap();
    assert_eq!(actions.len(), 3);
    assert_eq!(actions[0]["kind"], "command");
    assert_eq!(actions[1]["kind"], "command");
    assert_eq!(actions[2]["kind"], "switch_user");
    assert_eq!(actions[2]["targetUser"], "deploy");
    assert_eq!(server["defaultSwitchActionId"], actions[2]["id"]);
    assert!(!result.to_string().contains("super-secret-value"));
    assert!(!result.to_string().contains("enc:v1:"));
    assert!(!result.to_string().contains("su - root"));
}

#[test]
fn scoped_actions_are_filtered_per_server_ordered_by_precedence_and_include_shells() {
    let (_dir, store) = sample();
    let mut saved = store.ssh_snapshot().unwrap();
    saved.settings.mcp_allow_all_commands = true;
    saved.connections[0].group = "dsc".into();
    saved.connections[1].host = "pay.example.invalid".into();
    saved.connections[1].username = "ops".into();
    saved.connections[1].mcp_allowed = true;
    saved.connections[1].group = "pay".into();
    saved.commands.commands = vec![
        kun_proto::CustomCommand {
            id: "c-global".into(),
            title: "Uptime".into(),
            command: "uptime".into(),
            scope: kun_proto::ResourceScope::Global,
            shells: vec!["posix".into()],
            ..Default::default()
        },
        kun_proto::CustomCommand {
            id: "c-dsc".into(),
            title: "DSC Check".into(),
            command: "systemctl status dsc".into(),
            scope: kun_proto::ResourceScope::Group,
            server_group: "dsc".into(),
            ..Default::default()
        },
        kun_proto::CustomCommand {
            id: "c-priv-0".into(),
            title: "Node0 Private".into(),
            command: "hostname".into(),
            scope: kun_proto::ResourceScope::Private,
            connection_id: saved.connections[0].id.clone(),
            shells: vec!["posix".into()],
            ..Default::default()
        },
        kun_proto::CustomCommand {
            id: "c-pay".into(),
            title: "Pay PS".into(),
            command: "Get-Process".into(),
            scope: kun_proto::ResourceScope::Group,
            server_group: "pay".into(),
            shells: vec!["powershell".into()],
            ..Default::default()
        },
    ];
    fs::write(store.path(), serde_json::to_vec(&saved).unwrap()).unwrap();
    let (_service, _events) = Service::start(store.clone()).unwrap();
    let result = request(&store, Call::ListServers, &AtomicBool::new(false)).unwrap();
    let servers = result["servers"].as_array().unwrap();
    let srv0 = &servers[0];
    let srv1 = &servers[1];
    fn names(s: &serde_json::Value) -> Vec<&str> {
        s["actions"]
            .as_array()
            .unwrap()
            .iter()
            .map(|a| a["name"].as_str().unwrap())
            .collect()
    }
    // Private > Group > Global ordering and strict per-server scope isolation.
    assert_eq!(names(srv0), ["Node0 Private", "DSC Check", "Uptime"]);
    assert_eq!(srv0["actions"][0]["shells"], json!(["posix"]));
    assert!(srv0["actions"][1].get("shells").is_none());
    assert_eq!(names(srv1), ["Pay PS", "Uptime"]);
    assert_eq!(srv1["actions"][0]["shells"], json!(["powershell"]));

    // Invoking srv0's private action on srv1 is rejected by resolve_grant.
    let priv_id = srv0["actions"][0]["id"].as_str().unwrap().to_owned();
    let srv1_id = srv1["id"].as_str().unwrap().to_owned();
    let denied = request(
        &store,
        Call::RunAction {
            server_id: srv1_id,
            action_id: priv_id,
            terminal_id: None,
            switch_action_id: None,
        },
        &AtomicBool::new(false),
    );
    assert_eq!(denied.unwrap_err(), "NOT_AVAILABLE");
}

#[test]
fn all_ssh_includes_new_profiles_and_restores_individual_grants_when_disabled() {
    let (_dir, store) = sample();
    let mut saved = store.ssh_snapshot().unwrap();
    for conn in &mut saved.connections[1..] {
        conn.host = "secondary.invalid".into();
        conn.username = "ops".into();
    }
    fs::write(store.path(), serde_json::to_vec(&saved).unwrap()).unwrap();
    let (service, _events) = Service::start(store.clone()).unwrap();
    let list = || {
        let result = request(&store, Call::ListServers, &AtomicBool::new(false)).unwrap();
        let mut names: Vec<_> = result["servers"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| row["name"].as_str().unwrap().to_owned())
            .collect();
        names.sort();
        names
    };
    let toggle = |on| {
        store
            .save_preferences(
                &kun_proto::Settings {
                    mcp_allow_all_ssh: on,
                    ..Default::default()
                },
                &["mcpAllowAllSsh"],
            )
            .unwrap();
        service.refresh_access();
    };
    let grants = || {
        store
            .ssh_snapshot()
            .unwrap()
            .connections
            .into_iter()
            .filter(|c| c.mcp_allowed)
            .map(|c| c.id)
            .collect::<Vec<_>>()
    };
    let before = grants();
    assert_eq!(list(), ["cluster"]);
    toggle(true);
    assert_eq!(list(), ["cluster", "hidden"]);
    store
        .save_connection(kun_proto::Connection {
            name: "added".into(),
            host: "new.invalid".into(),
            protocol: "ssh".into(),
            port: 22,
            username: "ops".into(),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(list(), ["added", "cluster", "hidden"]);
    assert_eq!(grants(), before);
    toggle(false);
    assert_eq!(list(), ["cluster"]);
    assert_eq!(grants(), before);
}

#[tokio::test]
async fn request_with_context_persists_mcp_log_with_trace_id_and_client() {
    let (dir, store) = sample();
    let (_service, events) = Service::start(store.clone()).unwrap();
    let trace_id = "S-ABCD1234".to_owned();
    let result = request_with_context(
        &store,
        Call::ListServers,
        Some(trace_id.clone()),
        Some("Codex".into()),
        &AtomicBool::new(false),
        None,
    )
    .unwrap();
    assert!(result["servers"].is_array());
    match next(&events).await {
        Event::Record(record) => {
            assert_eq!(record.trace_id.as_deref(), Some("S-ABCD1234"));
            assert_eq!(record.client.as_deref(), Some("Codex"));
            assert_eq!(record.tool, "list_servers");
        }
        _ => panic!("expected Event::Record"),
    }
    let entries = crate::call_logs::load(
        dir.path(),
        crate::call_logs::CallLogKind::Mcp,
        store.load_call_log_retention(),
    )
    .unwrap();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].trace_id.as_deref(), Some("S-ABCD1234"));
    assert_eq!(entries[0].client, "Codex");
    assert_eq!(entries[0].action, "list_servers");
    assert_eq!(entries[0].status, crate::call_logs::CallLogStatus::Success);
    assert_eq!(entries[0].raw_status.as_deref(), Some("OK"));
    assert_eq!(entries[0].transport.as_deref(), Some("stdio"));
}

#[tokio::test]
async fn streamable_http_enforces_token_origin_host_and_session_lifecycle() {
    use http_body_util::{BodyExt, Full};
    use hyper::{Method, Request, StatusCode, body::Bytes, header};
    use hyper_util::{client::legacy::Client, rt::TokioExecutor};

    let (dir, store) = sample();
    let probe = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let port = probe.local_addr().unwrap().port();
    drop(probe);

    store
        .save_preferences(
            &kun_proto::Settings {
                mcp_enabled: true,
                mcp_http_enabled: true,
                mcp_http_bind: "127.0.0.1".into(),
                mcp_http_port: port,
                mcp_http_origin_strict: true,
                mcp_http_allowed_origins: vec!["http://localhost:3000".into()],
                mcp_progress_enabled: true,
                ..Default::default()
            },
            &[
                "mcpEnabled",
                "mcpHttpEnabled",
                "mcpHttpBind",
                "mcpHttpPort",
                "mcpHttpOriginStrict",
                "mcpHttpAllowedOrigins",
                "mcpProgressEnabled",
            ],
        )
        .unwrap();

    let token = store.load_or_create_mcp_http_token().unwrap();
    assert!(token.starts_with("kt_mcp_"));
    let (service, events) = Service::start(store.clone()).unwrap();

    // Wait for Listening status
    loop {
        match next(&events).await {
            Event::HttpStatus(HttpStatus::Listening { port: p, .. }) => {
                assert_eq!(p, port);
                break;
            }
            Event::HttpStatus(HttpStatus::Error { message, .. }) => {
                panic!("http failed to bind: {message}");
            }
            _ => {}
        }
    }

    let client = Client::builder(TokioExecutor::new()).build_http::<Full<Bytes>>();
    let url = format!("http://127.0.0.1:{port}/mcp");

    // 1. Missing/bad Bearer token -> 401
    let req = Request::builder()
        .method(Method::POST)
        .uri(&url)
        .header(header::CONTENT_TYPE, "application/json")
        .body(Full::new(Bytes::from_static(
            br#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#,
        )))
        .unwrap();
    let resp = client.request(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);

    // 2. Disallowed Origin -> 403
    let req = Request::builder()
        .method(Method::POST)
        .uri(&url)
        .header(header::ORIGIN, "https://evil.example")
        .header(header::AUTHORIZATION, format!("Bearer {token}"))
        .header(header::CONTENT_TYPE, "application/json")
        .body(Full::new(Bytes::from_static(
            br#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#,
        )))
        .unwrap();
    let resp = client.request(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);

    // 3. Invalid Host (DNS rebinding) -> 403
    let req = Request::builder()
        .method(Method::POST)
        .uri(&url)
        .header(header::HOST, "attacker.example:39178")
        .header(header::AUTHORIZATION, format!("Bearer {token}"))
        .header(header::CONTENT_TYPE, "application/json")
        .body(Full::new(Bytes::from_static(
            br#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#,
        )))
        .unwrap();
    let resp = client.request(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);

    // 4. Allowed Origin + valid token initialize -> 200 + MCP-Session-Id
    let req = Request::builder()
        .method(Method::POST)
        .uri(&url)
        .header(header::ORIGIN, "http://localhost:3000")
        .header(header::AUTHORIZATION, format!("Bearer {token}"))
        .header(header::CONTENT_TYPE, "application/json")
        .body(Full::new(Bytes::from_static(
            br#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","clientInfo":{"name":"Claude Code"}}}"#,
        )))
        .unwrap();
    let resp = client.request(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let sid = resp
        .headers()
        .get("mcp-session-id")
        .unwrap()
        .to_str()
        .unwrap()
        .to_owned();
    assert!(sid.starts_with("http_"));
    assert_eq!(service.clients_snapshot().len(), 1);
    assert_eq!(service.clients_snapshot()[0].name, "Claude Code");

    // 5. tools/call(list_servers) with SSE Accept + progressToken -> text/event-stream
    let call_body = json!({
        "jsonrpc": "2.0",
        "id": 2,
        "method": "tools/call",
        "params": {
            "name": "list_servers",
            "arguments": {},
            "_meta": { "progressToken": "pt_1" }
        }
    });
    let req = Request::builder()
        .method(Method::POST)
        .uri(&url)
        .header(header::AUTHORIZATION, format!("Bearer {token}"))
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::ACCEPT, "application/json, text/event-stream")
        .header("mcp-session-id", &sid)
        .body(Full::new(Bytes::from(serde_json::to_vec(&call_body).unwrap())))
        .unwrap();
    let resp = client.request(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    assert!(
        resp.headers()
            .get(header::CONTENT_TYPE)
            .unwrap()
            .to_str()
            .unwrap()
            .starts_with("text/event-stream")
    );
    let sse_text = String::from_utf8(
        resp.into_body().collect().await.unwrap().to_bytes().to_vec(),
    )
    .unwrap();
    assert!(sse_text.contains("event: message"));
    assert!(sse_text.contains("cluster"));

    // 6. DELETE /mcp closes session and removes client from active list
    let req = Request::builder()
        .method(Method::DELETE)
        .uri(&url)
        .header(header::AUTHORIZATION, format!("Bearer {token}"))
        .header("mcp-session-id", &sid)
        .body(Full::new(Bytes::new()))
        .unwrap();
    let resp = client.request(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::NO_CONTENT);
    assert!(service.clients_snapshot().is_empty());

    // 7. Rotate token -> old token fails with 401, new token works
    let new_token = service.rotate_http_token().unwrap();
    assert_ne!(new_token, token);
    tokio::time::sleep(Duration::from_millis(80)).await;
    let req = Request::builder()
        .method(Method::POST)
        .uri(&url)
        .header(header::AUTHORIZATION, format!("Bearer {token}"))
        .header(header::CONTENT_TYPE, "application/json")
        .body(Full::new(Bytes::from_static(
            br#"{"jsonrpc":"2.0","id":3,"method":"ping"}"#,
        )))
        .unwrap();
    assert_eq!(client.request(req).await.unwrap().status(), StatusCode::UNAUTHORIZED);

    let req = Request::builder()
        .method(Method::POST)
        .uri(&url)
        .header(header::AUTHORIZATION, format!("Bearer {new_token}"))
        .header(header::CONTENT_TYPE, "application/json")
        .body(Full::new(Bytes::from_static(
            br#"{"jsonrpc":"2.0","id":4,"method":"ping"}"#,
        )))
        .unwrap();
    assert_eq!(client.request(req).await.unwrap().status(), StatusCode::OK);

    // 8. Verify 401 & 403 security blocks were persisted into logs/mcp/
    let entries = crate::call_logs::load(
        dir.path(),
        crate::call_logs::CallLogKind::Mcp,
        store.load_call_log_retention(),
    )
    .unwrap();
    assert!(entries.iter().any(|e| e.raw_status.as_deref() == Some("HTTP_401_TOKEN")));
    assert!(entries.iter().any(|e| e.raw_status.as_deref() == Some("HTTP_403_ORIGIN")));
}

#[tokio::test]
async fn http_custom_client_name_and_disconnect() {
    use http_body_util::Full;
    use hyper::{Method, Request, StatusCode, body::Bytes, header};
    use hyper_util::{client::legacy::Client, rt::TokioExecutor};

    let (_dir, store) = sample();
    let probe = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = probe.local_addr().unwrap().port();
    drop(probe);
    store
        .save_preferences(
            &kun_proto::Settings {
                mcp_enabled: true,
                mcp_http_enabled: true,
                mcp_http_bind: "127.0.0.1".into(),
                mcp_http_port: port,
                mcp_http_origin_strict: true,
                mcp_http_allowed_origins: Vec::new(),
                mcp_progress_enabled: true,
                ..Default::default()
            },
            &[
                "mcpEnabled",
                "mcpHttpEnabled",
                "mcpHttpBind",
                "mcpHttpPort",
                "mcpHttpOriginStrict",
                "mcpHttpAllowedOrigins",
                "mcpProgressEnabled",
            ],
        )
        .unwrap();

    let token = store.load_or_create_mcp_http_token().unwrap();
    let (service, events) = Service::start(store).unwrap();
    loop {
        if matches!(next(&events).await, Event::HttpStatus(HttpStatus::Listening { .. })) {
            break;
        }
    }

    let client = Client::builder(TokioExecutor::new()).build_http::<Full<Bytes>>();
    let url_query = format!(
        "http://127.0.0.1:{port}/mcp?client=Codex%20%E7%94%9F%E4%BA%A7%E5%B7%A1%E6%A3%80"
    );
    let init_body = br#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","clientInfo":{"name":"FallbackName"}}}"#;

    // 1. Query param overrides clientInfo.name with decoded UTF-8.
    let req = Request::builder()
        .method(Method::POST)
        .uri(&url_query)
        .header(header::AUTHORIZATION, format!("Bearer {token}"))
        .header(header::CONTENT_TYPE, "application/json")
        .body(Full::new(Bytes::from_static(init_body)))
        .unwrap();
    let resp = client.request(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let sid_q = resp
        .headers()
        .get("mcp-session-id")
        .unwrap()
        .to_str()
        .unwrap()
        .to_owned();

    // 2. X-Kun-Client-Name header takes priority over query param and clientInfo.name.
    let req = Request::builder()
        .method(Method::POST)
        .uri(&url_query)
        .header(header::AUTHORIZATION, format!("Bearer {token}"))
        .header(header::CONTENT_TYPE, "application/json")
        .header("x-kun-client-name", "HeaderClient")
        .body(Full::new(Bytes::from_static(init_body)))
        .unwrap();
    let resp = client.request(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let sid_h = resp
        .headers()
        .get("mcp-session-id")
        .unwrap()
        .to_str()
        .unwrap()
        .to_owned();

    let snaps = service.clients_snapshot();
    assert_eq!(snaps.len(), 2);
    let q_snap = snaps.iter().find(|c| c.id == sid_q).unwrap();
    assert_eq!(q_snap.name, "Codex 生产巡检");
    assert_eq!(q_snap.activity, ClientActivity::Active);
    assert!(q_snap.can_disconnect);

    let h_snap = snaps.iter().find(|c| c.id == sid_h).unwrap();
    assert_eq!(h_snap.name, "HeaderClient");
    assert_eq!(h_snap.activity, ClientActivity::Active);
    assert!(h_snap.can_disconnect);

    // 3. Disconnecting HTTP session succeeds and invalidates subsequent calls.
    assert!(service.disconnect_client(&sid_q));
    assert_eq!(service.clients_snapshot().len(), 1);

    let req = Request::builder()
        .method(Method::POST)
        .uri(format!("http://127.0.0.1:{port}/mcp"))
        .header(header::AUTHORIZATION, format!("Bearer {token}"))
        .header(header::CONTENT_TYPE, "application/json")
        .header("mcp-session-id", &sid_q)
        .body(Full::new(Bytes::from_static(
            br#"{"jsonrpc":"2.0","id":2,"method":"ping"}"#,
        )))
        .unwrap();
    assert_eq!(client.request(req).await.unwrap().status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn stdio_presence_identity_update_and_disconnect_revokes_trace() {
    let (_dir, store) = sample();
    let (service, events) = Service::start(store.clone()).unwrap();

    let hello = serde_json::to_vec(&PresenceHello {
        presence: true,
        trace_id: Some("S-TESTSTDIO".to_owned()),
        client: None,
    })
    .unwrap();
    let mut stream = open(&store, &hello).unwrap();
    let Event::Clients(list) = next(&events).await else {
        panic!("expected Event::Clients");
    };
    assert_eq!(list.len(), 1);
    let stdio_id = list[0].id.clone();
    assert_eq!(list[0].name, "stdio Client");
    assert_eq!(list[0].activity, ClientActivity::Active);
    assert!(list[0].can_disconnect);

    // Send real client name discovered on initialize.
    let mut update = serde_json::to_vec(&PresenceUpdate {
        client: "Codex CLI".to_owned(),
    })
    .unwrap();
    update.push(b'\n');
    stream.write_all(&update).unwrap();
    stream.flush().unwrap();

    let Event::Clients(updated) = next(&events).await else {
        panic!("expected updated Event::Clients");
    };
    assert_eq!(updated.len(), 1);
    assert_eq!(updated[0].id, stdio_id);
    assert_eq!(updated[0].name, "Codex CLI");

    // Disconnecting a stdio client removes it, sends a disconnect control frame,
    // and revokes its trace_id against reconnects and future tool calls.
    assert!(service.disconnect_client(&stdio_id));
    let Event::Clients(empty) = next(&events).await else {
        panic!("expected empty Event::Clients");
    };
    assert!(empty.is_empty());
    assert!(wait_presence_stream(stream));

    // Reconnecting with the revoked trace_id gets an immediate disconnect frame and is not registered.
    let reconnect = open(&store, &hello).unwrap();
    assert!(wait_presence_stream(reconnect));
    assert!(service.clients_snapshot().is_empty());

    // Subsequent tool calls carrying the revoked trace_id fail closed with SESSION_REVOKED.
    let call_err = request_with_context(
        &store,
        Call::ListServers,
        Some("S-TESTSTDIO".to_owned()),
        Some("Codex CLI".to_owned()),
        &AtomicBool::new(false),
        None,
    );
    assert_eq!(call_err, Err("SESSION_REVOKED".to_owned()));
    assert!(matches!(
        next(&events).await,
        Event::Record(record) if record.status == "SESSION_REVOKED"
    ));

    // A fresh stdio process with a new trace_id can still connect normally.
    let fresh_hello = serde_json::to_vec(&PresenceHello {
        presence: true,
        trace_id: Some("S-FRESH1234".to_owned()),
        client: Some("Codex CLI".to_owned()),
    })
    .unwrap();
    let fresh_stream = open(&store, &fresh_hello).unwrap();
    let Event::Clients(rejoined) = next(&events).await else {
        panic!("expected rejoined Event::Clients");
    };
    assert_eq!(rejoined.len(), 1);
    assert_eq!(rejoined[0].name, "Codex CLI");
    drop(fresh_stream);
}

#[test]
fn http_tick_transitions_active_to_idle_and_evicts() {
    let (tx, rx) = async_channel::bounded(16);
    let registry = ClientRegistry::new(tx);
    registry.register_http(
        "http_stateless".to_owned(),
        "Codex".to_owned(),
        "S-1".to_owned(),
        |_| false,
    );
    let first = rx.try_recv().unwrap();
    assert!(matches!(first, Event::Clients(list) if list[0].activity == ClientActivity::Active));

    registry.register_http(
        "http_stateful".to_owned(),
        "Workbuddy".to_owned(),
        "S-2".to_owned(),
        |_| false,
    );
    let _ = rx.try_recv().unwrap();

    // Backdate past HTTP_ACTIVE_WINDOW -> transitions Active -> Idle.
    {
        let mut entries = registry.entries.lock().unwrap();
        for entry in entries.iter_mut() {
            entry.last_active = Instant::now() - Duration::from_secs(65);
        }
    }
    let (evicted, emitted) = registry.tick_http(
        HTTP_STATELESS_IDLE,
        HTTP_SESSION_IDLE,
        |id| id == "http_stateful",
    );
    assert!(evicted.is_empty());
    assert!(emitted);
    let Event::Clients(idle_list) = rx.try_recv().unwrap() else {
        panic!("expected idle Event::Clients");
    };
    assert_eq!(idle_list.len(), 2);
    assert!(idle_list.iter().all(|c| c.activity == ClientActivity::Idle && c.idle_secs >= 65));

    // Backdate past stateless idle (3m) but below stateful idle (15m):
    // stateless session is evicted, stateful session holding SSH slots stays.
    {
        let mut entries = registry.entries.lock().unwrap();
        for entry in entries.iter_mut() {
            entry.last_active = Instant::now() - Duration::from_secs(4 * 60);
        }
    }
    let (evicted, emitted) = registry.tick_http(
        HTTP_STATELESS_IDLE,
        HTTP_SESSION_IDLE,
        |id| id == "http_stateful",
    );
    assert_eq!(evicted, vec!["http_stateless".to_owned()]);
    assert!(emitted);
    let Event::Clients(after) = rx.try_recv().unwrap() else {
        panic!("expected evicted Event::Clients");
    };
    assert_eq!(after.len(), 1);
    assert_eq!(after[0].id, "http_stateful");

    // Backdate past stateful session idle limit (15m) -> evicts remaining session.
    {
        let mut entries = registry.entries.lock().unwrap();
        entries[0].last_active = Instant::now() - Duration::from_secs(16 * 60);
    }
    let (evicted, emitted) = registry.tick_http(
        HTTP_STATELESS_IDLE,
        HTTP_SESSION_IDLE,
        |id| id == "http_stateful",
    );
    assert_eq!(evicted, vec!["http_stateful".to_owned()]);
    assert!(emitted);
    let Event::Clients(empty) = rx.try_recv().unwrap() else {
        panic!("expected empty Event::Clients");
    };
    assert!(empty.is_empty());
}

#[test]
fn http_reinitialize_supersedes_same_client_idle_stateless_and_manual_clear_idle() {
    let (tx, rx) = async_channel::bounded(16);
    let registry = ClientRegistry::new(tx);
    registry.register_http(
        "http_old_idle".to_owned(),
        "Workbuddy".to_owned(),
        "S-1".to_owned(),
        |_| false,
    );
    registry.register_http(
        "http_old_active".to_owned(),
        "Workbuddy".to_owned(),
        "S-2".to_owned(),
        |_| false,
    );
    registry.register_http(
        "http_other_idle".to_owned(),
        "DeepseekHarness".to_owned(),
        "S-3".to_owned(),
        |_| false,
    );
    {
        let mut entries = registry.entries.lock().unwrap();
        entries[0].last_active = Instant::now() - Duration::from_secs(60);
        entries[2].last_active = Instant::now() - Duration::from_secs(60);
    }
    while rx.try_recv().is_ok() {}

    // New initialize from Workbuddy supersedes only its own idle stateless session.
    registry.register_http(
        "http_new".to_owned(),
        "Workbuddy".to_owned(),
        "S-4".to_owned(),
        |_| false,
    );
    let snaps = registry.snapshots();
    let ids: Vec<&str> = snaps.iter().map(|c| c.id.as_str()).collect();
    assert_eq!(ids, ["http_old_active", "http_other_idle", "http_new"]);

    // Manual disconnect_idle_http clears only idle HTTP sessions.
    let removed = registry.disconnect_idle_http();
    assert_eq!(removed, vec!["http_other_idle".to_owned()]);
    let remaining: Vec<String> = registry.snapshots().into_iter().map(|c| c.id).collect();
    assert_eq!(remaining, ["http_old_active", "http_new"]);
}

#[tokio::test]
async fn stdio_identity_flushes_name_discovered_before_writer_attach() {
    let (_dir, store) = sample();
    let (_service, events) = Service::start(store.clone()).unwrap();

    let identity = StdioIdentity::new(None);
    let (hello, hello_name) = identity.hello_bytes();
    assert!(hello_name.is_none());

    // Simulate initialize discovering clientInfo.name while open() is in flight.
    identity.set_discovered_name("Antigravity".to_owned());
    let stream = open(&store, &hello).unwrap();
    let Event::Clients(initial) = next(&events).await else {
        panic!("expected initial Event::Clients");
    };
    assert_eq!(initial[0].name, "stdio Client");

    // Attaching the writer must immediately flush the discovered name.
    identity.attach_writer(stream.try_clone().unwrap(), hello_name);
    let Event::Clients(updated) = next(&events).await else {
        panic!("expected updated Event::Clients");
    };
    assert_eq!(updated.len(), 1);
    assert_eq!(updated[0].name, "Antigravity");

    identity.clear_writer();
    drop(stream);
}
