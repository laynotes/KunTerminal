use super::{ConnectionChange::*, *};
use kun_proto::McpPolicy as Policy;
use serde_json::json;

fn fixture(state: Value) -> (tempfile::TempDir, ConfigStore) {
    let temp = tempfile::tempdir().unwrap();
    let store = ConfigStore::at(temp.path().join("config.json"));
    fs::write(store.path(), state.to_string()).unwrap();
    assert!(store.load_readonly().loaded_from_disk);
    (temp, store)
}

fn disk(store: &ConfigStore) -> Value {
    serde_json::from_slice(&fs::read(store.path()).unwrap()).unwrap()
}

fn unchanged(store: &ConfigStore, change: ConnectionChange) {
    let before = fs::read(store.path()).unwrap();
    assert!(store.apply_connection_change(&change).is_err());
    assert_eq!(before, fs::read(store.path()).unwrap());
}

#[test]
fn multi_group_move_and_undo_preserve_opaque_fields_and_ciphertext() {
    let (_dir, store) = fixture(json!({
        "connectionGroups":["prod"],
        "connections":[
            {"id":"one","group":"dev","password":"enc:v1:legacy","extension":[1,2,3]},
            {"id":"two","passphrase":"enc:v1:opaque","pinned":true,"group":""}
        ],
        "unrelated":{"a":true}
    }));
    let original = disk(&store);
    let grouped = Move(vec![
        ("one".into(), "dev".into(), "prod".into()),
        ("two".into(), "".into(), "prod".into()),
    ]);
    let undo = Move(vec![
        ("one".into(), "prod".into(), "dev".into()),
        ("two".into(), "prod".into(), "".into()),
    ]);
    let preview = store.load_readonly().state;
    store.touch_connection("one", "2026-12-18").unwrap();
    store
        .apply_connection_change_checked(&grouped, &preview)
        .unwrap();
    let saved = store.load_readonly().state;
    assert!(
        saved
            .connections
            .iter()
            .all(|c| c.group == "prod" && c.password.is_empty() && c.passphrase.is_empty())
    );
    assert_eq!(saved.connection_groups, ["prod", "dev"]);
    unchanged(&store, grouped);
    store
        .apply_connection_change_checked(&undo, &saved)
        .unwrap();
    let mut restored = disk(&store);
    assert_eq!(restored["connections"][0]["lastConnected"], "2026-12-18");
    restored["connections"][0]
        .as_object_mut()
        .unwrap()
        .remove("lastConnected");
    assert_eq!(restored["connections"], original["connections"]);
    assert_eq!(restored["unrelated"], original["unrelated"]);
}

#[test]
fn move_revalidates_inheritance_before_committing() {
    let (_dir, store) = fixture(json!({
        "connectionGroups":["prod"],
        "connections":[{"id":"gateway"},{"id":"client"}]
    }));
    let change = Move(vec![("client".into(), "".into(), "prod".into())]);
    let confirm = store.load_readonly().state;
    store.set_group_jump_host("prod", Some("gateway")).unwrap();
    let with_jump = store.load_readonly().state;
    assert!(
        store
            .apply_connection_change_checked(&change, &confirm)
            .is_err()
    );
    store
        .update_port_forwards(|rules| {
            rules.push(PortForwardRule {
                scope: PortForwardScope::Shared,
                group: "prod".into(),
                name: "db".into(),
                remote_port: 5432,
                local_port: 5433,
                ..Default::default()
            })
        })
        .unwrap();
    let before = fs::read(store.path()).unwrap();
    assert!(
        store
            .apply_connection_change_checked(&change, &with_jump)
            .is_err()
    );
    assert_eq!(fs::read(store.path()).unwrap(), before);
    unchanged(
        &store,
        Move(vec![("client".into(), "".into(), "removed".into())]),
    );
}

#[test]
fn move_detects_a_cycle_only_created_by_the_combined_move() {
    let (_dir, store) = fixture(json!({
        "connections":[{"id":"a"},{"id":"b"},{"id":"independent"}],
        "groupJumpHosts":{"one":"b","two":"a"}
    }));
    unchanged(
        &store,
        Move(vec![
            ("independent".into(), "".into(), "one".into()),
            ("a".into(), "".into(), "one".into()),
            ("b".into(), "".into(), "two".into()),
        ]),
    );
    // A bastion belonging to its own group is allowed and self-skips.
    store
        .apply_connection_change(&Move(vec![("a".into(), "".into(), "two".into())]))
        .unwrap();
    assert_eq!(store.load_readonly().state.connections[0].group, "two");
}

#[test]
fn reorders_selected_rows_stably_in_their_own_slots() {
    let (_dir, store) = fixture(json!({"connections":[
        {"id":"a","group":"g","futureData":10},
        {"id":"x","group":"other"},
        {"id":"b","group":"g"},
        {"id":"c","group":"g"},
        {"id":"p","group":"g","pinned":true},
        {"id":"d","group":"g","password":"enc:v1:original"}
    ]}));
    let reorder = |list: &[&str], anchor: &str, after| Reorder {
        ids: list.iter().map(|s| s.to_string()).collect(),
        anchor: anchor.into(),
        after,
    };
    for bad in [
        reorder(&["b", "a"], "p", true),
        reorder(&["x"], "a", true),
        reorder(&["a", "b"], "b", false),
        reorder(&["a", "a"], "b", false),
        reorder(&["a", "absent"], "b", false),
        reorder(&[], "b", false),
    ] {
        unchanged(&store, bad);
    }
    let ids = || {
        store
            .load_readonly()
            .state
            .connections
            .into_iter()
            .map(|c| c.id)
            .collect::<Vec<_>>()
    };
    store
        .apply_connection_change(&reorder(&["c", "a"], "d", true))
        .unwrap();
    assert_eq!(ids(), ["b", "x", "d", "a", "p", "c"]);
    store
        .apply_connection_change(&reorder(&["d", "c"], "b", false))
        .unwrap();
    assert_eq!(ids(), ["d", "x", "c", "b", "p", "a"]);
    let actual = disk(&store);
    assert_eq!(actual["connections"][5]["futureData"], 10);
    assert_eq!(actual["connections"][0]["password"], "enc:v1:original");
}

#[test]
fn reorder_groups_preserves_explicit_empty_groups_and_includes_implicit_ones() {
    let (_dir, store) = fixture(json!({
        "connectionGroups":["zeta","alpha"],
        "connections":[{"id":"a","group":"dev"},{"id":"b"}],
        "groupJumpHosts":{"office":"b"},
        "portForwards":[{"scope":"shared","group":"prod"}]
    }));
    let reorder = |g: &str, a: &str, after| ReorderGroup {
        group: g.into(),
        anchor: a.into(),
        after,
    };
    unchanged(&store, reorder("", "zeta", false));
    unchanged(&store, reorder("gone", "dev", false));
    store
        .apply_connection_change(&reorder("office", "zeta", false))
        .unwrap();
    assert_eq!(
        store.load_readonly().state.connection_groups,
        ["office", "zeta", "alpha", "dev", "prod"]
    );
    store
        .apply_connection_change(&reorder("zeta", "prod", true))
        .unwrap();
    assert_eq!(
        store.load_readonly().state.connection_groups,
        ["office", "alpha", "dev", "prod", "zeta"]
    );
}

#[test]
fn batch_ssh_changes_are_atomic_and_can_be_cleared() {
    let (_dir, store) = fixture(json!({
        "connections":[{"id":"a"},{"id":"b"},{"id":"ftp","protocol":"ftp"},{"id":"jump"}],
        "commands":{"commands":[{"id":"hello","command":"pwd"}]}
    }));
    let ids = vec!["a".into(), "b".into()];
    for bad in [
        Jump(ids.clone(), JumpHostMode::Custom, "b".into()),
        Jump(ids.clone(), JumpHostMode::Custom, "gone".into()),
        Jump(ids.clone(), JumpHostMode::Custom, "ftp".into()),
        Login(ids.clone(), "unknown".into()),
        Login(vec!["a".into(), "ftp".into()], "hello".into()),
        Reconnect(vec!["a".into(), "ftp".into()], Some(false)),
        Marks(vec![
            ("a".into(), ConnectionMarks::default()),
            ("gone".into(), ConnectionMarks::default()),
        ]),
    ] {
        unchanged(&store, bad);
    }
    let flags = ConnectionMarks {
        favorite: true,
        production: true,
        ..Default::default()
    };
    for change in [
        Jump(ids.clone(), JumpHostMode::Custom, "jump".into()),
        Login(ids.clone(), "hello".into()),
        Reconnect(ids.clone(), Some(false)),
        Marks(ids.iter().cloned().map(|id| (id, flags)).collect()),
    ] {
        store
            .apply_connection_change_checked(&change, &store.load_readonly().state)
            .unwrap();
    }
    for c in &store.load_readonly().state.connections[..2] {
        assert_eq!(c.jump_mode, JumpHostMode::Custom);
        assert_eq!(c.jump_host_id, "jump");
        assert_eq!(c.login_command_id, "hello");
        assert_eq!(c.auto_reconnect, Some(false));
        assert_eq!(c.marks, flags);
    }
    for change in [
        Jump(ids.clone(), JumpHostMode::Inherit, "jump".into()),
        Login(ids.clone(), String::new()),
        Reconnect(ids, None),
    ] {
        store.apply_connection_change(&change).unwrap();
    }
    let state = disk(&store);
    for row in &state["connections"].as_array().unwrap()[..2] {
        for key in ["jumpMode", "jumpHostId", "loginCommandId", "autoReconnect"] {
            assert!(row.get(key).is_none());
        }
    }
}

#[test]
fn changed_command_or_profile_cannot_receive_an_old_batch_binding() {
    let (_dir, store) = fixture(json!({
        "connections":[{"id":"a","host":"old.invalid"}],
        "commands":{"commands":[{"id":"cmd","command":"pwd"}]}
    }));
    let bind = Login(vec!["a".into()], "cmd".into());
    let preview = store.load_readonly().state;
    store
        .update_commands(|state| state.commands[0].command = "whoami".into())
        .unwrap();
    assert!(
        store
            .apply_connection_change_checked(&bind, &preview)
            .is_err()
    );
    let updated = store.load_readonly().state;
    let mut target = disk(&store);
    target["connections"][0]["host"] = json!("new.invalid");
    fs::write(store.path(), target.to_string()).unwrap();
    assert!(
        store
            .apply_connection_change_checked(&bind, &updated)
            .is_err()
    );
    assert_eq!(disk(&store), target);
}

#[test]
fn moved_bastion_must_leave_valid_routes_for_existing_dependents() {
    let mut rows = vec![
        json!({"id":"client","jumpMode":"custom","jumpHostId":"0"}),
        // An old broken route must not prevent changes to an unrelated chain.
        json!({"id":"legacy","jumpMode":"custom","jumpHostId":"gone"}),
        json!({"id":"last"}),
    ];
    for i in 0..crate::jump::MAX_JUMP_DEPTH {
        let mut conn = json!({"id":i.to_string()});
        if i + 1 < crate::jump::MAX_JUMP_DEPTH {
            conn["jumpMode"] = json!("custom");
            conn["jumpHostId"] = json!((i + 1).to_string());
        }
        rows.push(conn);
    }
    let (_dir, store) = fixture(json!({
        "connections":rows,
        "connectionGroups":["plain"],
        "groupJumpHosts":{"extra":"last"},
    }));
    let end = (crate::jump::MAX_JUMP_DEPTH - 1).to_string();
    unchanged(&store, Move(vec![(end.clone(), "".into(), "extra".into())]));
    store
        .apply_connection_change(&Move(vec![(end, "".into(), "plain".into())]))
        .unwrap();
}

#[test]
fn mcp_grants_are_explicit_atomic_and_bound_to_the_saved_target() {
    let (_dir, store) = fixture(json!({"connections":[
        {"id":"a","name":"A","host":"host-a","port":22,"username":"ops","protocol":"ssh",
            "authType":"password","password":"enc:v1:opaque","unknown":true},
        {"id":"b","host":"host-b","port":22,"username":"ops"},
        {"id":"ftp","protocol":"ftp","port":21}
    ]}));
    let before = store.load_readonly().state;
    assert!(before.connections.iter().all(|c| !c.mcp_allowed));
    unchanged(&store, Mcp(vec!["a".into(), "ftp".into()], true));
    unchanged(&store, Mcp(vec!["a".into(), "gone".into()], true));
    let allow = Mcp(vec!["a".into(), "b".into()], true);
    store
        .apply_connection_change_checked(&allow, &before)
        .unwrap();
    let mut granted = store.load_readonly().state.connections.remove(0);
    assert!(granted.mcp_allowed);
    assert_eq!(disk(&store)["connections"][1]["mcpAllowed"], true);
    assert_eq!(disk(&store)["connections"][0]["unknown"], true);
    assert_eq!(disk(&store)["connections"][0]["password"], "enc:v1:opaque");
    granted.name = "Renamed".into();
    assert!(store.save_connection(granted.clone()).unwrap().mcp_allowed);
    let mut copy = granted.clone();
    copy.id.clear();
    assert!(!store.save_connection(copy).unwrap().mcp_allowed);
    store
        .apply_connection_change(&Mcp(vec!["a".into()], false))
        .unwrap();
    // A second window opened the editor before access was revoked.
    assert!(!store.save_connection(granted.clone()).unwrap().mcp_allowed);
    store.apply_connection_change(&allow).unwrap();
    granted.host = "another-host".into();
    assert!(!store.save_connection(granted).unwrap().mcp_allowed);
    assert!(
        store
            .apply_connection_change_checked(&allow, &before)
            .is_err()
    );
}

#[test]
fn mcp_policy_is_part_of_the_grant_and_only_changes_on_selected_ssh_rows() {
    let (_dir, store) = fixture(json!({"connections":[
        {"id":"a","password":"enc:v1:opaque","extra":42},
        {"id":"b","mcpAllowed":true},
        {"id":"c","mcpAllowed":true,"mcpPolicy":"strict"},
        {"id":"demo","demo":true},
        {"id":"ftp","protocol":"ftp"}
    ]}));
    let preview = store.load_readonly().state;
    assert_eq!(preview.connections[1].mcp_policy, None);
    for invalid in ["ftp", "demo", "a", "missing"] {
        unchanged(
            &store,
            McpPolicy(vec!["a".into(), invalid.into()], Policy::Open),
        );
    }
    let ids = vec!["a".into(), "b".into()];
    let open = McpPolicy(ids.clone(), Policy::Open);
    store
        .apply_connection_change_checked(&open, &preview)
        .unwrap();
    let saved = disk(&store);
    assert_eq!(saved["connections"][0]["password"], "enc:v1:opaque");
    assert_eq!(saved["connections"][0]["extra"], 42);
    assert_eq!(saved["connections"][2]["mcpPolicy"], "strict");
    for row in &saved["connections"].as_array().unwrap()[..2] {
        assert_eq!(row["mcpAllowed"], true);
        assert_eq!(row["mcpPolicy"], "open");
    }
    let granted = store.load_readonly().state;
    store
        .apply_connection_change(&McpPolicy(ids.clone(), Policy::Standard))
        .unwrap();
    assert!(
        store
            .apply_connection_change_checked(&open, &granted)
            .is_err()
    );
    store
        .apply_connection_change(&Mcp(vec!["a".into()], true))
        .unwrap();
    let saved = disk(&store);
    assert_eq!(saved["connections"][0]["mcpAllowed"], true);
    assert!(saved["connections"][0].get("mcpPolicy").is_none());
    assert_eq!(saved["connections"][1]["mcpPolicy"], "standard");
    store.apply_connection_change(&Mcp(ids, false)).unwrap();
    assert!(disk(&store)["connections"][1].get("mcpPolicy").is_none());
}

#[test]
fn mcp_stale_editors_and_copies_cannot_restore_an_override() {
    let (_dir, store) = fixture(json!({"connections":[
        {"id":"a","name":"A","host":"host-a","port":22,"username":"ops","protocol":"ssh",
            "authType":"password","mcpAllowed":true,"mcpPolicy":"open"}
    ]}));
    let mut stale = store.load_readonly().state.connections.remove(0);
    let mut copy = stale.clone();
    copy.id.clear();
    let copy = store.save_connection(copy).unwrap();
    assert!(!copy.mcp_allowed && copy.mcp_policy.is_none());
    store
        .apply_connection_change(&McpPolicy(vec!["a".into()], Policy::Standard))
        .unwrap();
    stale.name = "Renamed".into();
    let saved = store.save_connection(stale.clone()).unwrap();
    assert_eq!(saved.mcp_policy, Some(Policy::Standard));
    stale.username = "different".into();
    let changed = store.save_connection(stale).unwrap();
    assert!(!changed.mcp_allowed && changed.mcp_policy.is_none());
    assert!(disk(&store)["connections"][0].get("mcpPolicy").is_none());
}

#[test]
fn mcp_manual_policy_is_protected_by_global_scope_and_stale_confirmation_checks() {
    let (_dir, store) = fixture(json!({"connections":[
        {"id":"a","mcpAllowed":true,"mcpPolicy":"standard"},
        {"id":"b"}
    ]}));
    let preview = store.load_readonly().state;
    let mut next = Settings {
        mcp_policy: Policy::Open,
        ..Default::default()
    };
    store.save_preferences(&next, &["mcpPolicy"]).unwrap();
    let inherit = Mcp(vec!["a".into()], true);
    assert!(
        store
            .apply_connection_change_checked(&inherit, &preview)
            .is_err()
    );
    next.mcp_allow_all_ssh = true;
    store.save_preferences(&next, &["mcpAllowAllSsh"]).unwrap();
    unchanged(&store, inherit);
    unchanged(&store, Mcp(vec!["a".into()], false));
    unchanged(&store, McpPolicy(vec!["a".into()], Policy::Open));
    assert!(store.set_all_mcp_connections(false).is_err());
    next.mcp_allow_all_ssh = false;
    store.save_preferences(&next, &["mcpAllowAllSsh"]).unwrap();
    store.set_all_mcp_connections(true).unwrap();
    let saved = store.load_readonly().state;
    assert_eq!(saved.connections[0].mcp_policy, Some(Policy::Standard));
    assert!(saved.connections[1].mcp_allowed && saved.connections[1].mcp_policy.is_none());
    store.set_all_mcp_connections(false).unwrap();
    assert!(disk(&store)["connections"][0].get("mcpPolicy").is_none());
}

#[test]
fn mcp_bulk_access_targets_only_saved_ssh_connections_and_keeps_other_settings() {
    let (_dir, store) = fixture(json!({
        "connections": [
            {"id":"one","protocol":"ssh","password":"enc:v1:opaque","extra":42},
            {"id":"two","port":22},
            {"id":"demo","demo":true},
            {"id":"ftp","protocol":"ftp"},
            {"id":"legacy-ftp","port":21},
            {"id":"unknown","protocol":"other"},
            {"id":""}
        ],
        "custom":{"field":"retained"}
    }));
    let mut expected = disk(&store);
    store.set_all_mcp_connections(true).unwrap();
    for row in &mut expected["connections"].as_array_mut().unwrap()[..2] {
        row["mcpAllowed"] = true.into();
    }
    assert_eq!(disk(&store), expected);
    expected["connections"][3]["mcpAllowed"] = true.into();
    fs::write(store.path(), expected.to_string()).unwrap();
    store.set_all_mcp_connections(false).unwrap();
    for index in [0, 1, 3] {
        expected["connections"][index]["mcpAllowed"] = false.into();
    }
    assert_eq!(disk(&store), expected);
}

#[test]
fn mcp_bulk_duplicate_ids_fail_before_writing() {
    let (_dir, store) = fixture(json!({"connections":[
        {"id":"same","host":"first","mcpAllowed":true},
        {"id":"same","host":"second"}
    ]}));
    let before = disk(&store);
    assert!(store.set_all_mcp_connections(true).is_err());
    assert_eq!(disk(&store), before);
    store.set_all_mcp_connections(false).unwrap();
    assert!(
        store
            .load_readonly()
            .state
            .connections
            .iter()
            .all(|c| !c.mcp_allowed)
    );
}

#[test]
fn mcp_commands_require_review_after_editing() {
    let (_dir, store) = fixture(json!({"commands":{"commands":[
        {"id":"action","title":"Nginx","command":"systemctl restart nginx.service"}
    ]}}));
    let command = || store.load_readonly().state.commands.commands.remove(0);
    assert!(!command().mcp_allowed);
    let allow = || {
        store
            .update_commands(|s| s.commands[0].mcp_allowed = true)
            .unwrap()
    };
    allow();
    assert!(command().mcp_allowed);
    store
        .update_commands(|s| s.commands[0].command = "uptime".into())
        .unwrap();
    assert!(!command().mcp_allowed);
    allow();
    assert!(command().mcp_allowed);
    store
        .update_commands(|s| s.commands[0].title = "Updated".into())
        .unwrap();
    assert!(!command().mcp_allowed);
    store
        .update_commands(|s| s.commands[0].command = "echo one\necho two".into())
        .unwrap();
    assert!(!command().mcp_allowed);
    allow();
    assert!(!command().mcp_allowed);
}

#[test]
fn mcp_switch_user_grants_require_unchanged_saved_steps_and_password() {
    let (_dir, store) = fixture(json!({}));
    let command: kun_proto::CustomCommand = serde_json::from_value(json!({
        "id":"switch","title":"Switch user","mcpAllowed":true,
        "steps":[
            {"id":"root","send":"su - root"},
            {"id":"password","waitFor":"Password:","secret":true,"send":"initial"},
            {"id":"target","waitFor":"#","send":"su - deploy"}
        ]
    }))
    .unwrap();
    let saved = store
        .update_commands(|state| state.commands.push(command))
        .unwrap();
    assert!(!saved.commands[0].mcp_allowed);
    let edit = |change: fn(&mut kun_proto::CustomCommand)| {
        let updated = store
            .update_commands(|state| change(&mut state.commands[0]))
            .unwrap();
        assert!(updated.commands[0].steps[1].send.is_empty());
        updated.commands[0].mcp_allowed
    };
    let grant = || edit(|cmd| cmd.mcp_allowed = true);
    assert!(grant());
    assert!(edit(|_| {}));
    assert!(!edit(|cmd| cmd.steps[2].send = "su - ops".into()));
    assert!(grant());
    assert!(!edit(|cmd| cmd.steps[1].wait_for = "密码：".into()));
    assert!(grant());
    assert!(!edit(|cmd| cmd.steps[1].send = "replacement".into()));
    assert!(grant());
    assert!(!edit(|cmd| cmd.steps[0].send = "sudo -i".into()));
    assert!(!grant());
}

#[test]
fn structured_switch_user_encrypts_secrets_supports_passwordless_sudo_and_revokes_mcp() {
    let (_dir, store) = fixture(json!({}));
    let command = kun_proto::CustomCommand {
        id: "sw-root".into(),
        title: "Switch root".into(),
        switch_user: Some(kun_proto::SwitchUserSpec {
            strategy: kun_proto::SwitchStrategy::DirectSu,
            target_user: "root".into(),
            password: "root-secret".into(),
            has_password: true,
        }),
        ..Default::default()
    };
    let saved = store
        .update_commands(|state| state.commands.push(command))
        .unwrap();
    let spec = saved.commands[0].switch_user.as_ref().unwrap();
    assert!(spec.password.is_empty());
    assert!(spec.has_password);
    assert_eq!(
        store
            .read_command_with_secrets("sw-root")
            .unwrap()
            .switch_user
            .unwrap()
            .password,
        "root-secret"
    );

    // Grant MCP and verify unchanged edit keeps consent, while strategy/target/password change revokes it.
    let edit = |change: fn(&mut kun_proto::CustomCommand)| {
        let updated = store
            .update_commands(|state| change(&mut state.commands[0]))
            .unwrap();
        updated.commands[0].mcp_allowed
    };
    let grant = || edit(|cmd| cmd.mcp_allowed = true);
    assert!(grant());
    assert!(edit(|_| {}));
    assert!(!edit(|cmd| {
        cmd.switch_user.as_mut().unwrap().target_user = "deploy".into();
    }));
    assert!(grant());
    assert!(!edit(|cmd| {
        cmd.switch_user.as_mut().unwrap().strategy = kun_proto::SwitchStrategy::Sudo;
    }));
    assert!(grant());
    assert!(!edit(|cmd| {
        cmd.switch_user.as_mut().unwrap().has_password = false;
    }));
    assert_eq!(
        store
            .read_command_with_secrets("sw-root")
            .unwrap()
            .switch_user
            .unwrap()
            .password,
        ""
    );
    assert!(
        !store
            .load_readonly()
            .state
            .commands
            .commands[0]
            .switch_user
            .as_ref()
            .unwrap()
            .has_password
    );
    // ViaRootSu cannot target root.
    assert!(
        store
            .update_commands(|state| {
                let spec = state.commands[0].switch_user.as_mut().unwrap();
                spec.strategy = kun_proto::SwitchStrategy::ViaRootSu;
                spec.target_user = "root".into();
                spec.password = "pw".into();
            })
            .is_err()
    );
}

#[test]
fn mcp_rechecks_inherited_and_transitive_jump_routes_after_edits() {
    let (_dir, store) = fixture(json!({
        "connections":[
            {"id":"app","group":"dev","host":"app"},
            {"id":"gateway","jumpMode":"custom","jumpHostId":"outer"},
            {"id":"outer","name":"Outer","host":"first","port":22,"username":"ops","protocol":"ssh","authType":"password"},
            {"id":"other","host":"other"}
        ],
        "groupJumpHosts":{"dev":"gateway"}
    }));
    let allow = McpPolicy(vec!["app".into(), "other".into()], Policy::Open);
    let shared = || {
        store
            .load_readonly()
            .state
            .connections
            .iter()
            .filter(|c| c.mcp_allowed)
            .map(|c| c.id.clone())
            .collect::<Vec<_>>()
    };
    store.apply_connection_change(&allow).unwrap();
    let mut outer = store.load_readonly().state.connections.remove(2);
    outer.name = "Display only".into();
    store.save_connection(outer.clone()).unwrap();
    assert_eq!(shared(), ["app", "other"]);
    outer.host = "replacement".into();
    store.save_connection(outer).unwrap();
    assert_eq!(shared(), ["other"]);
    assert!(disk(&store)["connections"][0].get("mcpPolicy").is_none());
    assert_eq!(disk(&store)["connections"][3]["mcpPolicy"], "open");
    store.apply_connection_change(&allow).unwrap();
    store.set_group_jump_host("dev", None).unwrap();
    assert_eq!(shared(), ["other"]);
    store.apply_connection_change(&allow).unwrap();
    store
        .apply_connection_change(&Jump(
            vec!["app".into()],
            JumpHostMode::Custom,
            "outer".into(),
        ))
        .unwrap();
    assert_eq!(shared(), ["other"]);
}
