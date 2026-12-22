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
            return_output: false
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
            server_id: f.server_id.clone()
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
    });
    let review = f.approval().await;
    assert!(matches!(review.kind, ApprovalKind::TerminalOpen));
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
            action_id: "not-authorized".into()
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
