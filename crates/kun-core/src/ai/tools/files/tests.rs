use super::*;
use kun_proto::{
    Connection, CustomCommand, LegacyConfigState, ResourceScope, SwitchStrategy, SwitchUserSpec,
};

fn write() -> AiToolCall {
    parse_openai_tool_call(
        "write_file",
        r#"{"remote_path":"/srv/app","content":"new","switch_action_id":"switch","backup":false}"#,
    )
    .unwrap()
}

fn target() -> ToolTarget {
    ToolTarget {
        known_hosts: "known_hosts".into(),
        route: SavedSshRoute {
            target: Connection {
                id: "host".into(),
                host: "server".into(),
                username: "login".into(),
                password: "login-secret".into(),
                protocol: "ssh".into(),
                ..Default::default()
            },
            hops: vec![],
            keepalive: 0,
            port_forwards: vec![],
        },
        switch: Some((
            switch_user::SwitchPlan::new(SwitchStrategy::Sudo, "deploy"),
            Some("switch-secret".into()),
        )),
    }
}

#[test]
fn saved_action_is_optional_and_participates_in_policy() {
    for name in ["list_files", "read_file", "write_file"] {
        let definitions = openai_tool_definitions(true, true);
        let function = &definitions
            .iter()
            .find(|d| d["function"]["name"] == name)
            .unwrap()["function"];
        assert_eq!(
            function["parameters"]["properties"]["switch_action_id"]["type"],
            "string"
        );
        let mut call = parse_openai_tool_call(name, r#"{"remote_path":"/srv/app","path":"/srv","content":"new","switch_action_id":"switch"}"#).unwrap();
        assert!(call.is_file_tool());
        assert_eq!(call.switch_action_id(), Some("switch"));
        assert!(matches!(
            evaluate_tool_policy(&call, AiPolicyMode::Standard, true, false),
            ToolApprovalDecision::NeedsConfirmation {
                elevated: true,
                production: true,
                ..
            }
        ));
        call.set_file_switch_action_id(None);
        assert_eq!(call.switch_action_id(), None);
        assert!(
            parse_openai_tool_call(
                name,
                r#"{"remote_path":"/srv/app","path":"/srv","content":"new","switch_action_id":42}"#
            )
            .is_none()
        );
    }
    assert!(matches!(
        write(),
        AiToolCall::WriteFile { backup: true, .. }
    ));
    let legacy: AiToolCall =
        serde_json::from_str(r#"{"tool":"list_files","path":"/srv"}"#).unwrap();
    assert_eq!(legacy.switch_action_id(), None);
}

#[test]
fn missing_or_out_of_scope_action_never_falls_back_to_login() {
    let dir = tempfile::tempdir().unwrap();
    let store = ConfigStore::at(dir.path().join("config.json"));
    let mut state = LegacyConfigState::default();
    let mut profile = target().route.target;
    profile.password.clear();
    state.connections.push(profile);
    let resolves = |state: &LegacyConfigState| {
        std::fs::write(store.path(), serde_json::to_vec(state).unwrap()).unwrap();
        ToolTarget::resolve(&store, "host", &write()).is_ok()
    };
    assert!(!resolves(&state));
    state.commands.commands.push(CustomCommand {
        id: "switch".into(),
        scope: ResourceScope::Private,
        connection_id: "other".into(),
        switch_user: Some(SwitchUserSpec {
            strategy: SwitchStrategy::Sudo,
            target_user: "deploy".into(),
            ..Default::default()
        }),
        ..Default::default()
    });
    assert!(!resolves(&state));
    state.commands.commands[0].connection_id = "host".into();
    assert!(resolves(&state));
    state.commands.commands[0].switch_user = None;
    assert!(!resolves(&state));
}

#[tokio::test]
async fn approval_binds_identity_route_path_content_and_is_mandatory() {
    let mut target = target();
    let mut call = write();
    let approved = binding(&target, &call);
    let cancel = AtomicBool::new(false);
    let missing_preview = execute(&target, &call, &cancel, None).await.unwrap_err();
    assert!(missing_preview.preflight);
    if let AiToolCall::WriteFile {
        content,
        remote_path,
        ..
    } = &mut call
    {
        *content = "different".into();
        *remote_path = "/srv/other".into();
    }
    assert_ne!(approved, binding(&target, &call));
    call = write();
    call.set_file_switch_action_id(Some("different".into()));
    assert_ne!(approved, binding(&target, &call));
    target.switch.as_mut().unwrap().0.target = "root".into();
    assert_ne!(approved, binding(&target, &write()));
    target.switch.as_mut().unwrap().0.target = "deploy".into();
    target.route.hops.push(Connection::default());
    assert_ne!(approved, binding(&target, &write()));
    cancel.store(true, Ordering::Release);
    assert_eq!(
        preview(&target, &call, &cancel).await.unwrap_err(),
        "已取消执行。"
    );
}

#[test]
fn file_context_and_output_keep_transport_restrictions_and_redact_secrets() {
    for blocked in [
        "relative",
        "/root/.ssh/config",
        "/srv/.env",
        "/etc/shadow",
        "/srv/../file",
        "/proc/self/status",
    ] {
        assert!(validate_ai_file_path(blocked).is_err());
    }
    assert!(validate_ai_file_path("/srv/config").is_ok());
    assert!(parse_openai_tool_call("read_file", r#"{"remote_path":"/srv/file "}"#).is_none());
    let safe = safe_text(
        &target(),
        "visible login-secret switch-secret\n{\"password\":\"quoted key\"}\n-----BEGIN PRIVATE KEY-----\ntruncated key",
    );
    assert!(safe.contains("visible"));
    for secret in [
        "login-secret",
        "switch-secret",
        "quoted key",
        "truncated key",
    ] {
        assert!(!safe.contains(secret));
    }
}

#[test]
fn approval_rejects_new_redactions_instead_of_overwriting_actual_credentials() {
    let original = "token=real\nexample=[REDACTED]\n";
    for replacement in [
        "[REDACTED]",
        "[redacted private key]",
        "[REDACTED API KEY]",
        "<redacted>",
        "… (file truncated)",
    ] {
        assert!(reject_placeholders(original, &format!("token={replacement}\n")).is_err());
    }
    assert!(reject_placeholders(original, "example=[REDACTED]\nexample=[REDACTED]\n").is_err());
    assert!(reject_placeholders(original, "example=[REDACTED]\nvisible=updated").is_ok());
}
