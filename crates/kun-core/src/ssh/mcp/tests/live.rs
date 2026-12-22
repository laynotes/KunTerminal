use super::*;

struct Fixture {
    _dir: tempfile::TempDir,
    store: ConfigStore,
    service: Service,
    events: async_channel::Receiver<Event>,
    profile: String,
    server_id: String,
    auths: Arc<AtomicUsize>,
    peer: tokio::task::JoinHandle<()>,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        self.peer.abort();
    }
}

impl Fixture {
    async fn start(limit: usize, idle: Duration) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let store = ConfigStore::at(dir.path().join("config.json"));
        let (target, public, _, auths, peer) = loopback().await;
        let known = dir.path().join("known_hosts");
        accept_known_host_at(&known, &target.host, target.port as u16, &public).unwrap();
        let profile = enable_mcp(&store, target).await;
        let (service, events) = Service::start_with_limits(store.clone(), limit, idle).unwrap();
        let list = request(&store, Call::ListServers, &AtomicBool::new(false)).unwrap();
        let server_id = list["servers"][0]["id"].as_str().unwrap().to_string();
        Self {
            _dir: dir,
            store,
            service,
            events,
            profile,
            server_id,
            auths,
            peer,
        }
    }

    fn call(&self, call: Call) -> tokio::task::JoinHandle<Result<Value, String>> {
        let store = self.store.clone();
        tokio::task::spawn_blocking(move || request(&store, call, &AtomicBool::new(false)))
    }

    fn session(&self) -> Call {
        Call::OpenSession {
            server_id: self.server_id.clone(),
        }
    }

    async fn approval(&self) -> Approval {
        timeout(Duration::from_secs(4), next_confirm(&self.events))
            .await
            .unwrap()
    }

    async fn terminal(&self) -> String {
        let pending = self.call(Call::OpenTerminal {
            server_id: self.server_id.clone(),
            switch_action_id: None,
        });
        self.approval().await.respond(true);
        pending.await.unwrap().unwrap()["terminalId"]
            .as_str()
            .unwrap()
            .to_owned()
    }

    fn grant(&self, allowed: bool) {
        self.store
            .apply_connection_change(&ConnectionChange::Mcp(vec![self.profile.clone()], allowed))
            .unwrap();
        self.service.refresh_access();
    }
}

#[tokio::test]
async fn idle_timer_reaps_both_kinds_without_another_ipc_request() {
    let f = Fixture::start(2, Duration::from_secs(1)).await;
    f.call(f.session()).await.unwrap().unwrap();
    f.terminal().await;
    assert_eq!(f.service.live_count(), 2);
    assert_eq!(
        f.call(f.session()).await.unwrap(),
        Err("SESSION_LIMIT".into())
    );
    assert_eq!(f.auths.load(Ordering::SeqCst), 2);
    timeout(Duration::from_secs(5), async {
        while f.service.live_count() != 0 {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("idle entries must expire without a client");
    f.call(f.session()).await.unwrap().unwrap();
    assert_eq!(f.service.live_count(), 1);
}

#[tokio::test]
async fn revocation_then_regrant_cannot_reactivate_sessions_or_waiting_input() {
    let f = Fixture::start(2, Duration::from_secs(60)).await;
    let opened = f.call(f.session()).await.unwrap().unwrap();
    let terminal_id = f.terminal().await;
    let waiting = f.call(Call::SendTerminalInput {
        terminal_id: terminal_id.clone(),
        input: "ls\n".into(),
    });
    let approval = f.approval().await;
    f.grant(false);
    assert_eq!(f.service.live_count(), 0);
    f.grant(true);
    approval.respond(true);
    assert_eq!(waiting.await.unwrap(), Err("AUTHORIZATION_CHANGED".into()));
    assert_eq!(
        f.call(Call::ReadTerminalOutput { terminal_id })
            .await
            .unwrap(),
        Err("TERMINAL_NOT_FOUND".into())
    );
    assert_eq!(
        f.call(Call::ExecCommand {
            server_id: f.server_id.clone(),
            command: "uptime".into(),
            session_id: Some(opened["sessionId"].as_str().unwrap().to_owned()),
            return_output: false,
            switch_action_id: None,
        })
        .await
        .unwrap(),
        Err("SESSION_NOT_FOUND".into())
    );
    assert_eq!(f.auths.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn closing_a_terminal_invalidates_the_pending_input() {
    let f = Fixture::start(1, Duration::from_secs(60)).await;
    let terminal_id = f.terminal().await;
    let waiting = f.call(Call::SendTerminalInput {
        terminal_id: terminal_id.clone(),
        input: "ls\n".into(),
    });
    let approval = f.approval().await;
    let result = f
        .call(Call::CloseTerminal { terminal_id })
        .await
        .unwrap()
        .unwrap();
    assert_eq!(result["closed"], true);
    approval.respond(true);
    assert_eq!(waiting.await.unwrap(), Err("AUTHORIZATION_CHANGED".into()));
    assert_eq!(f.service.live_count(), 0);
}

#[tokio::test]
async fn session_closed_while_confirming_cannot_run_a_command() {
    let f = Fixture::start(1, Duration::from_secs(60)).await;
    let opened = f.call(f.session()).await.unwrap().unwrap();
    let session_id = opened["sessionId"].as_str().unwrap().to_owned();
    assert_eq!(
        f.call(Call::OpenTerminal {
            server_id: f.server_id.clone(),
            switch_action_id: None,
        })
        .await
        .unwrap(),
        Err("SESSION_LIMIT".into())
    );
    let task = f.call(Call::ExecCommand {
        server_id: f.server_id.clone(),
        session_id: Some(session_id.clone()),
        command: "uptime".into(),
        return_output: false,
        switch_action_id: None,
    });
    let approval = f.approval().await;
    assert!(matches!(approval.kind, ApprovalKind::Exec { .. }));
    let closed = f
        .call(Call::CloseSession { session_id })
        .await
        .unwrap()
        .unwrap();
    assert_eq!(closed["closed"], true);
    approval.respond(true);
    assert_eq!(task.await.unwrap(), Err("SESSION_NOT_FOUND".into()));
    assert_eq!(f.service.live_count(), 0);
    assert_eq!(f.auths.load(Ordering::SeqCst), 1);
}

impl Fixture {
    fn policy(&self, level: kun_proto::McpPolicy) {
        self.store
            .save_preferences(
                &Settings {
                    mcp_policy: level,
                    ..Default::default()
                },
                &["mcpPolicy"],
            )
            .unwrap();
        self.service.refresh_access();
    }

    fn exec(&self, command: &str) -> Call {
        Call::ExecCommand {
            server_id: self.server_id.clone(),
            command: command.into(),
            return_output: true,
            session_id: None,
            switch_action_id: None,
        }
    }

    // Auto-approved calls must complete without a UI consuming confirmation requests.
    async fn automatic(&self, method: Call) -> Result<Value, String> {
        let result = timeout(Duration::from_secs(5), self.call(method))
            .await
            .expect("operation unexpectedly required confirmation")
            .unwrap();
        while let Ok(event) = self.events.try_recv() {
            assert!(!matches!(event, Event::Confirm(_)), "unexpected approval");
        }
        result
    }
}

#[tokio::test]
async fn live_policy_changes_apply_to_commands_without_restarting_the_broker() {
    use kun_proto::McpPolicy;
    let f = Fixture::start(2, Duration::from_secs(60)).await;
    f.policy(McpPolicy::Standard);
    assert_eq!(f.automatic(f.exec("uptime")).await.unwrap()["exitCode"], 0);
    assert_eq!(f.automatic(f.exec("df -h /")).await.unwrap()["exitCode"], 0);
    let journal = || Call::CheckServer {
        server_id: f.server_id.clone(),
        service: None,
        services: vec![],
        mounts: vec![],
        top_processes: None,
        journal: Some(crate::mcp::JournalQuery {
            unit: "nginx".into(),
            lines: 1,
        }),
    };
    assert_eq!(f.automatic(journal()).await.unwrap()["logs"], "ready");
    let pending = f.call(Call::OpenTerminal {
        server_id: f.server_id.clone(),
        switch_action_id: None,
    });
    let review = f.approval().await;
    assert!(matches!(review.kind, ApprovalKind::TerminalOpen { .. }));
    review.respond(false);
    assert_eq!(pending.await.unwrap(), Err("DENIED".into()));
    for cmd in ["systemctl restart nginx.service", "uptime | cat"] {
        let pending = f.call(f.exec(cmd));
        let review = f.approval().await;
        assert!(matches!(&review.kind,ApprovalKind::Exec{command,..} if command == cmd));
        review.respond(false);
        assert_eq!(pending.await.unwrap(), Err("DENIED".into()));
    }
    f.policy(McpPolicy::Open);
    assert_eq!(
        f.automatic(f.exec("systemctl restart nginx.service"))
            .await
            .unwrap()["exitCode"],
        0
    );
    let open = f
        .automatic(Call::OpenTerminal {
            server_id: f.server_id.clone(),
            switch_action_id: None,
        })
        .await
        .unwrap();
    let terminal_id = open["terminalId"].as_str().unwrap().to_string();
    let written = f
        .automatic(Call::SendTerminalInput {
            terminal_id: terminal_id.clone(),
            input: "ls\n".into(),
        })
        .await
        .unwrap();
    assert!(written["output"].as_str().unwrap().contains("echo:ls"));
    f.automatic(Call::CloseTerminal { terminal_id })
        .await
        .unwrap();

    f.policy(McpPolicy::Strict);
    let pending = f.call(journal());
    let review = f.approval().await;
    assert!(matches!(review.kind, ApprovalKind::Journal { .. }));
    review.respond(false);
    assert_eq!(pending.await.unwrap(), Err("DENIED".into()));
    let pending = f.call(f.exec("uptime"));
    f.approval().await.respond(false);
    assert_eq!(pending.await.unwrap(), Err("DENIED".into()));
}

#[tokio::test]
async fn open_policy_still_checks_grants_and_trust_before_running() {
    use kun_proto::McpPolicy;
    let f = Fixture::start(2, Duration::from_secs(60)).await;
    f.policy(McpPolicy::Open);
    f.grant(false);
    assert_eq!(
        f.automatic(f.exec("uptime")).await,
        Err("NOT_AVAILABLE".into())
    );
    let all = |enabled| {
        f.store
            .save_preferences(
                &Settings {
                    mcp_allow_all_ssh: enabled,
                    ..Default::default()
                },
                &["mcpAllowAllSsh"],
            )
            .unwrap();
        f.service.refresh_access();
    };
    all(true);
    assert_eq!(
        f.automatic(Call::RunAction {
            server_id: f.server_id.clone(),
            action_id: "not-authorized".into(),
            terminal_id: None,
            switch_action_id: None,
        })
        .await,
        Err("NOT_AVAILABLE".into())
    );
    f.automatic(f.session()).await.unwrap();
    assert_eq!(f.service.live_count(), 1);
    all(false);
    assert_eq!(f.service.live_count(), 0);
    assert_eq!(
        f.automatic(f.exec("uptime")).await,
        Err("NOT_AVAILABLE".into())
    );
    all(true);
    std::fs::remove_file(f.store.config_dir().join("known_hosts")).unwrap();
    assert_eq!(
        f.automatic(f.exec("uptime")).await,
        Err("HOST_KEY_REQUIRED".into())
    );
    assert!(!f.store.config_dir().join("known_hosts").exists());
    assert_eq!(f.auths.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn switching_policy_invalidates_an_old_session_and_a_pending_command() {
    let f = Fixture::start(2, Duration::from_secs(60)).await;
    f.automatic(f.session()).await.unwrap();
    let pending = f.call(f.exec("uptime"));
    let review = f.approval().await;
    f.policy(kun_proto::McpPolicy::Open);
    assert_eq!(f.service.live_count(), 0);
    review.respond(true);
    assert_eq!(pending.await.unwrap(), Err("AUTHORIZATION_CHANGED".into()));
    assert_eq!(f.auths.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn profile_policy_controls_approvals_and_live_access_independently_of_the_default() {
    use kun_proto::McpPolicy;
    let f = Fixture::start(2, Duration::from_secs(60)).await;
    let set_profile_policy = |policy| {
        f.store
            .apply_connection_change(&ConnectionChange::McpPolicy(
                vec![f.profile.clone()],
                policy,
            ))
            .unwrap();
        f.service.refresh_access();
    };
    set_profile_policy(McpPolicy::Standard);
    // The fixture starts with a Strict default.
    f.automatic(f.exec("uptime")).await.unwrap();
    f.automatic(f.session()).await.unwrap();
    f.terminal().await;
    f.policy(McpPolicy::Open);
    assert_eq!(f.service.live_count(), 2);
    let pending = f.call(f.exec("uptime | cat"));
    let review = f.approval().await;
    set_profile_policy(McpPolicy::Open);
    assert_eq!(f.service.live_count(), 0);
    review.respond(true);
    assert_eq!(pending.await.unwrap(), Err("AUTHORIZATION_CHANGED".into()));

    f.policy(McpPolicy::Strict);
    f.automatic(f.exec("uptime | cat")).await.unwrap();
    f.grant(true); // Follow the default again.
    let pending = f.call(f.exec("uptime"));
    f.approval().await.respond(false);
    assert_eq!(pending.await.unwrap(), Err("DENIED".into()));
}

#[derive(Default, Clone)]
struct SuPeer {
    nonce: Arc<std::sync::Mutex<Option<(String, bool)>>>,
    saw_password: Arc<AtomicBool>,
}

impl server::Server for SuPeer {
    type Handler = Self;

    fn new_client(&mut self, _: Option<std::net::SocketAddr>) -> Self {
        self.clone()
    }
}

impl server::Handler for SuPeer {
    type Error = russh::Error;

    async fn auth_password(&mut self, user: &str, password: &str) -> Result<Auth, Self::Error> {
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

    async fn channel_open_session(
        &mut self,
        _channel: Channel<Msg>,
        reply: server::ChannelOpenHandle,
        _session: &mut Session,
    ) -> Result<(), Self::Error> {
        reply.accept().await;
        Ok(())
    }

    async fn data(
        &mut self,
        id: ChannelId,
        data: &[u8],
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        let text = String::from_utf8_lossy(data);
        if let Some(pos) = text.find("KunSu;") {
            let after = &text[pos + 6..];
            let nonce: String = after
                .chars()
                .take_while(|c| c.is_ascii_hexdigit())
                .collect();
            let is_exec = text.contains("TERM=dumb");
            *self.nonce.lock().unwrap() = Some((nonce.clone(), is_exec));
            session.data(id, format!("\x1b]777;KunSu;{nonce};R\x07"))?;
            return Ok(());
        }
        let pending = self.nonce.lock().unwrap().take();
        if let Some((nonce, is_exec)) = pending {
            if text.trim() == "root-pass-value" {
                self.saw_password.store(true, Ordering::SeqCst);
                if is_exec {
                    session.data(
                        id,
                        format!(
                            "\x1b]777;KunSu;{nonce};A\x07\x1b]777;KunSu;{nonce};B\x07uid=1001(deploy)\nleaked root-pass-value line\n\x1b]777;KunSu;{nonce};E;0\x07"
                        ),
                    )?;
                } else {
                    session.data(
                        id,
                        format!(
                            "\x1b]777;KunSu;{nonce};A\x07\x1b]777;KunSu;{nonce};V;deploy\x07$ "
                        ),
                    )?;
                }
            } else {
                session.data(id, format!("\x1b]777;KunSu;{nonce};X\x07"))?;
            }
            return Ok(());
        }
        session.data(id, format!("echo:{text}"))?;
        Ok(())
    }
}

#[tokio::test]
async fn switch_user_works_in_open_mode_for_terminal_and_exec_without_leaking_password() {
    use kun_proto::{CommandStep, CustomCommand, McpPolicy};
    let dir = tempfile::tempdir().unwrap();
    let store = ConfigStore::at(dir.path().join("config.json"));
    let key = host_key();
    let public = key.public_key().clone();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let cfg = Arc::new(server::Config {
        keys: vec![key],
        ..Default::default()
    });
    let mut peer = SuPeer::default();
    let saw_password = peer.saw_password.clone();
    let server = tokio::spawn(async move {
        peer.run_on_socket(cfg, &listener).await.unwrap();
    });
    accept_known_host_at(&dir.path().join("known_hosts"), "127.0.0.1", port, &public).unwrap();
    let target = Connection {
        name: "App".into(),
        host: "127.0.0.1".into(),
        port: port.into(),
        username: "mock".into(),
        password: "secret".into(),
        protocol: "ssh".into(),
        auth_type: "password".into(),
        ..Default::default()
    };
    let encrypted = crate::secrets::encrypt_secret(dir.path(), "root-pass-value").unwrap();
    let mut state = store.ssh_snapshot().unwrap();
    state.settings.mcp_enabled = true;
    state.settings.mcp_allow_all_ssh = true;
    state.settings.mcp_allow_all_commands = true;
    state.settings.mcp_policy = McpPolicy::Open;
    state.commands.commands.push(CustomCommand {
        id: "su-deploy".into(),
        title: "Switch deploy".into(),
        steps: vec![
            CommandStep {
                id: "s1".into(),
                send: "su - root".into(),
                ..Default::default()
            },
            CommandStep {
                id: "s2".into(),
                wait_for: "Password:".into(),
                send: encrypted,
                secret: true,
            },
            CommandStep {
                id: "s3".into(),
                wait_for: "#".into(),
                send: "su - deploy".into(),
                ..Default::default()
            },
        ],
        ..Default::default()
    });
    state.connections.push(Connection {
        id: "app".into(),
        login_command_id: "su-deploy".into(),
        ..target
    });
    std::fs::write(store.path(), serde_json::to_vec(&state).unwrap()).unwrap();
    let (_service, events) = Service::start(store.clone()).unwrap();
    let call = |method| {
        let store = store.clone();
        tokio::task::spawn_blocking(move || request(&store, method, &AtomicBool::new(false)))
    };

    let list = call(Call::ListServers).await.unwrap().unwrap();
    let srv = &list["servers"][0];
    let server_id = srv["id"].as_str().unwrap().to_owned();
    let switch_id = srv["defaultSwitchActionId"].as_str().unwrap().to_owned();
    assert_eq!(srv["actions"][0]["kind"], "switch_user");
    assert_eq!(srv["actions"][0]["targetUser"], "deploy");

    // 1. Exec command switched to deploy in Open mode (zero confirmations, password scrubbed).
    let exec_res = call(Call::ExecCommand {
        server_id: server_id.clone(),
        command: "id".into(),
        return_output: true,
        session_id: None,
        switch_action_id: Some(switch_id.clone()),
    })
    .await
    .unwrap()
    .unwrap();
    assert_eq!(exec_res["exitCode"], 0);
    assert_eq!(exec_res["switchedUser"], "deploy");
    let output = exec_res["output"].as_str().unwrap();
    assert!(output.contains("uid=1001(deploy)"), "{output}");
    assert!(output.contains("[REDACTED]"), "{output}");
    assert!(!output.contains("root-pass-value"), "{output}");
    assert!(saw_password.load(Ordering::SeqCst));

    // 2. Open terminal already switched via switchActionId.
    let opened = call(Call::OpenTerminal {
        server_id: server_id.clone(),
        switch_action_id: Some(switch_id.clone()),
    })
    .await
    .unwrap()
    .unwrap();
    let terminal_id = opened["terminalId"].as_str().unwrap().to_owned();
    assert_eq!(opened["currentUser"], "deploy");

    // 3. Switch again inside the open terminal via run_action.
    let switched = call(Call::RunAction {
        server_id,
        action_id: switch_id,
        terminal_id: Some(terminal_id.clone()),
        switch_action_id: None,
    })
    .await
    .unwrap()
    .unwrap();
    assert_eq!(switched["switchedUser"], "deploy");

    let _ = call(Call::CloseTerminal { terminal_id }).await.unwrap();
    while let Ok(event) = events.try_recv() {
        assert!(
            !matches!(event, Event::Confirm(_)),
            "unexpected prompt in Open mode"
        );
    }
    server.abort();
}
