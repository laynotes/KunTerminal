use super::{ConnectionChange::*, *};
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
        .update_commands(|s| s.commands[0].command = "echo $TOKEN".into())
        .unwrap();
    allow();
    assert!(!command().mcp_allowed);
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
    let allow = Mcp(vec!["app".into(), "other".into()], true);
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
