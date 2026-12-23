use super::*;
use crate::app::ai_settings::AiProviders;
use gpui_kit::{
    MouseButton, TestAppContext, VisualTestContext,
    base::Root,
    point, px, size,
    test::{TestEventExt, TestWindowExt},
};
use kun_core::ConfigStore;
use kun_proto::PortForwardScope;

fn profile(id: &str, group: &str) -> Connection {
    Connection {
        id: id.into(),
        name: id.into(),
        username: "operator".into(),
        host: format!("{id}.invalid"),
        port: 22,
        group: group.into(),
        protocol: "ssh".into(),
        ..Default::default()
    }
}

struct Fixture {
    _dir: tempfile::TempDir,
    store: ConfigStore,
    app: Entity<KunTerminalApp>,
}
impl Fixture {
    fn setup(cx: &mut TestAppContext) -> (Self, &mut VisualTestContext) {
        let dir = tempfile::tempdir().unwrap();
        let store = ConfigStore::at(dir.path().join("config.json"));
        for (id, group) in [
            ("a", "Prod"),
            ("b", "Lab"),
            ("c", "Prod"),
            ("gateway", "Ops"),
        ] {
            store.save_connection(profile(id, group)).unwrap();
        }
        store.add_connection_group("Protected").unwrap();
        store
            .set_group_jump_host("Protected", Some("gateway"))
            .unwrap();
        cx.update(|app| {
            app.set_global(DesktopRuntime::with_config(store.clone()));
            app.set_global(AiProviders::default());
            gpui_kit::init(app);
            app.set_reduce_motion(true);
        });
        let (app, cx) = Self::open_window(cx);
        (
            Self {
                _dir: dir,
                store,
                app,
            },
            cx,
        )
    }

    fn open_window(cx: &mut TestAppContext) -> (Entity<KunTerminalApp>, &mut VisualTestContext) {
        let mut entity = None;
        let (_, cx) = cx.add_window_view(|window, cx| {
            let view = cx.new(|cx| {
                let mut app = KunTerminalApp::new(None, None, window, cx);
                app.current_tab = MainTab::Connections;
                app
            });
            entity = Some(view.clone());
            Root::new(view, window, cx)
        });
        cx.simulate_resize(size(px(1480.), px(820.)));
        (entity.unwrap(), cx)
    }

    fn groups(&self) -> Vec<String> {
        self.store
            .load_readonly()
            .state
            .connections
            .into_iter()
            .map(|conn| conn.group)
            .collect()
    }
}

fn show_group(app: &Entity<KunTerminalApp>, name: &str, window: &mut Window, cx: &mut App) {
    app.update(cx, |app, cx| {
        app.handle_connection_action(
            ConnectionAction::Filter(ConnectionFilter::Group(name.to_owned())),
            window,
            cx,
        );
    });
    window.render_frame(cx);
}

fn rename_group(
    app: &Entity<KunTerminalApp>,
    from: &str,
    to: &str,
    window: &mut Window,
    cx: &mut App,
) {
    app.update(cx, |app, cx| {
        app.handle_connection_action(ConnectionAction::OpenRenameGroup(from.into()), window, cx);
        let editor = app.connection_ui.group_editor.as_ref().unwrap();
        editor
            .name
            .update(cx, |input, cx| input.set_value(to.to_owned(), window, cx));
        app.handle_connection_action(ConnectionAction::SaveGroupDialog, window, cx);
        assert!(app.connection_ui.group_editor.is_none());
    });
    window.render_frame(cx);
}

#[gpui_kit::test]
fn group_sort_follows_rename_and_is_removed_on_delete(cx: &mut TestAppContext) {
    let (f, cx) = Fixture::setup(cx);
    cx.update(|window, cx| {
        show_group(&f.app, "Prod", window, cx);
        window.click("connection-sort-host", cx);
        window.render_frame(cx);
        window.click("connection-sort-host", cx);
        assert_eq!(f.app.read(cx).visible_connection_ids(cx), ["c", "a"]);
        rename_group(&f.app, "Prod", "Live", window, cx);
        let ui = &f.app.read(cx).connection_ui;
        assert_eq!(ui.selected_group(), Some("Live"));
        assert!(!ui.columns.is_manual(&ui.filter));
        assert!(
            ui.columns
                .is_manual(&ConnectionFilter::Group("Prod".into()))
        );
        assert_eq!(f.app.read(cx).visible_connection_ids(cx), ["c", "a"]);

        f.app.update(cx, |app, cx| {
            app.handle_connection_action(ConnectionAction::DeleteGroup("Live".into()), window, cx);
            app.handle_connection_action(ConnectionAction::Confirm, window, cx);
        });
        let ui = &f.app.read(cx).connection_ui;
        assert_eq!(ui.filter, ConnectionFilter::All);
        assert!(ui.columns.is_manual(&ui.filter));
        cx.global_mut::<DesktopRuntime>().flush().unwrap();
        let saved = DesktopRuntime::with_config(f.store.clone()).columns();
        for group in ["Prod", "Live", ""] {
            assert!(saved.is_manual(&ConnectionFilter::Group(group.into())));
        }
    });
}

#[gpui_kit::test]
fn group_merge_keeps_destination_sort_or_inherits_source_when_unset(cx: &mut TestAppContext) {
    let (f, cx) = Fixture::setup(cx);
    cx.update(|window, cx| {
        show_group(&f.app, "Lab", window, cx);
        window.click("connection-sort-host", cx);
        window.render_frame(cx);
        window.click("connection-sort-host", cx);
        show_group(&f.app, "Prod", window, cx);
        window.click("connection-sort-host", cx);
        assert_eq!(f.app.read(cx).visible_connection_ids(cx), ["a", "c"]);
        rename_group(&f.app, "Prod", "Lab", window, cx);
        assert_eq!(f.app.read(cx).visible_connection_ids(cx), ["c", "b", "a"]);
        rename_group(&f.app, "Lab", "Ops", window, cx);
        assert_eq!(
            f.app.read(cx).visible_connection_ids(cx),
            ["gateway", "c", "b", "a"]
        );
        let ui = &f.app.read(cx).connection_ui;
        assert!(
            ui.columns
                .is_manual(&ConnectionFilter::Group("Prod".into()))
        );
        assert!(ui.columns.is_manual(&ConnectionFilter::Group("Lab".into())));
        assert!(!ui.columns.is_manual(&ConnectionFilter::Group("Ops".into())));
    });
}

#[gpui_kit::test]
fn sibling_windows_update_group_sorts_without_overwriting_each_other(cx: &mut TestAppContext) {
    let (f, first) = Fixture::setup(cx);
    let mut sibling_cx = first.cx.clone();
    let (other, second) = Fixture::open_window(&mut sibling_cx);
    second.update(|window, cx| show_group(&other, "Lab", window, cx));
    first.update(|window, cx| {
        show_group(&f.app, "Prod", window, cx);
        window.click("connection-sort-host", cx);
        window.render_frame(cx);
        window.click("connection-sort-host", cx);
    });
    first.run_until_parked();
    second.update(|window, cx| {
        let ui = &other.read(cx).connection_ui;
        assert_eq!(ui.selected_group(), Some("Lab"));
        assert!(ui.columns.is_manual(&ui.filter));
        assert!(
            !ui.columns
                .is_manual(&ConnectionFilter::Group("Prod".into()))
        );
        window.render_frame(cx);
        window.click("connection-sort-recent", cx);
        show_group(&other, "Prod", window, cx);
        assert_eq!(other.read(cx).visible_connection_ids(cx), ["c", "a"]);
    });
    second.run_until_parked();
    first.update(|_, cx| {
        let ui = &f.app.read(cx).connection_ui;
        assert_eq!(ui.selected_group(), Some("Prod"));
        assert!(!ui.columns.is_manual(&ConnectionFilter::Group("Lab".into())));
        assert_eq!(f.app.read(cx).visible_connection_ids(cx), ["c", "a"]);
        cx.global_mut::<DesktopRuntime>().flush().unwrap();
        let saved = DesktopRuntime::with_config(f.store.clone()).columns();
        assert!(!saved.is_manual(&ConnectionFilter::Group("Lab".into())));
        assert!(!saved.is_manual(&ConnectionFilter::Group("Prod".into())));
        assert!(saved.is_manual(&ConnectionFilter::All));
    });
}

#[gpui_kit::test]
fn click_range_toggle_blank_and_select_all_use_visible_order(cx: &mut TestAppContext) {
    let (f, cx) = Fixture::setup(cx);
    cx.update(|window, cx| {
        window.render_frame(cx);
        let toggle = if cfg!(target_os = "macos") {
            Modifiers::command()
        } else {
            Modifiers::control()
        };
        window.click("connection-open-a", cx);
        window.click_with_modifiers("connection-open-c", toggle, cx);
        assert_eq!(f.app.read(cx).connection_ui.selected.len(), 2);
        window.click("connections-batch-favorite", cx);
        assert_eq!(
            f.store
                .load_readonly()
                .state
                .connections
                .iter()
                .map(|c| c.marks.favorite)
                .collect::<Vec<_>>(),
            [true, false, true, false]
        );
        window.click("connection-nav-favorites", cx);
        assert!(f.app.read(cx).connection_ui.selected.is_empty());
        window.press(
            if cfg!(target_os = "macos") {
                "cmd-a"
            } else {
                "ctrl-a"
            },
            cx,
        );
        assert_eq!(f.app.read(cx).connection_ui.selected.len(), 2);
        window.click("connections-batch-pin", cx);
        assert_eq!(
            f.store
                .load_readonly()
                .state
                .connections
                .iter()
                .filter(|c| c.marks.pinned)
                .count(),
            2
        );
        window.press("escape", cx);
        assert!(f.app.read(cx).connection_ui.selected.is_empty());
        window.click("connection-nav-all", cx);
        window.click("connection-open-a", cx);
        window.click_with_modifiers("connection-open-b", Modifiers::shift(), cx);
        assert_eq!(f.app.read(cx).connection_ui.selected.len(), 3);
        window.pointer_down(point(px(630.), px(625.)), MouseButton::Left, cx);
        window.pointer_up(point(px(630.), px(625.)), MouseButton::Left, cx);
        assert!(f.app.read(cx).connection_ui.selected.is_empty());
    });
}

#[gpui_kit::test]
fn connection_checkboxes_select_only_visible_profiles(cx: &mut TestAppContext) {
    let (f, cx) = Fixture::setup(cx);
    const ALL: &str = "connections-select-all";
    cx.update(|window, cx| {
        window.render_frame(cx);
        let row = window.find("connection-open-a").bounds();
        assert_eq!(window.find(ALL).checked(), Some(false));
        window.click("connection-select-a", cx);
        window.render_frame(cx);
        assert_eq!(window.find("connection-open-a").bounds(), row);
        assert_eq!(window.find("connection-select-a").checked(), Some(true));
        assert_eq!(window.find(ALL).indeterminate(), Some(true));
        window.click("connection-select-c", cx);
        assert_eq!(f.app.read(cx).connection_ui.selected.len(), 2);
        window.click("connection-select-a", cx);
        assert_eq!(f.app.read(cx).connection_ui.selected.len(), 1);
        window.click("connections-batch-favorite", cx);
        assert!(f.app.read(cx).saved_connection("c").unwrap().marks.favorite);
        assert!(!f.app.read(cx).saved_connection("a").unwrap().marks.favorite);

        window.render_frame(cx);
        window.click("connection-select-a", cx);
        window.click_with_modifiers("connection-select-c", Modifiers::shift(), cx);
        assert_eq!(f.app.read(cx).connection_ui.selected.len(), 2);
        window.click_with_modifiers("connection-select-b", Modifiers::shift(), cx);
        assert_eq!(f.app.read(cx).connection_ui.selected.len(), 3);
        window.click(ALL, cx);
        window.render_frame(cx);
        assert_eq!(window.find(ALL).checked(), Some(true));
        assert_eq!(f.app.read(cx).connection_ui.selected.len(), 4);
        window.click(ALL, cx);
        assert!(f.app.read(cx).connection_ui.selected.is_empty());

        window.click("connection-nav-favorites", cx);
        window.click(ALL, cx);
        assert_eq!(f.app.read(cx).connection_ui.selected, ["c".into()].into());
        let input = f.app.read(cx).connection_ui.search.clone();
        input.update(cx, |field, cx| field.replace_all("gateway", window, cx));
    });
    cx.update(|window, cx| {
        window.render_frame(cx);
        assert_eq!(window.find(ALL).disabled(), Some(true));
        assert!(f.app.read(cx).connection_ui.selected.is_empty());
        window.click("connection-nav-all", cx);
        window.click(ALL, cx);
        assert_eq!(
            f.app.read(cx).connection_ui.selected,
            ["gateway".into()].into()
        );
        window.press("escape", cx);
        assert!(f.app.read(cx).connection_ui.selected.is_empty());
    });
}

#[gpui_kit::test]
fn first_selection_preserves_row_position_in_narrow_windows(cx: &mut TestAppContext) {
    let (_fixture, cx) = Fixture::setup(cx);
    for width in [860., 900., 960., 1024., 1100., 1160.] {
        cx.simulate_resize(size(px(width), px(580.)));
        cx.update(|window, cx| {
            window.render_frame(cx);
            let row = window.find("connection-select-a").bounds();
            window.click("connection-select-a", cx);
            window.render_frame(cx);
            assert_eq!(
                window.find("connection-select-a").bounds(),
                row,
                "window width {width}"
            );
            window.press("escape", cx);
        });
    }
}

#[gpui_kit::test]
fn inherited_route_requires_confirmation_and_undo_returns_each_original_group(
    cx: &mut TestAppContext,
) {
    let (f, cx) = Fixture::setup(cx);
    let move_to_protected = |window: &mut Window, cx: &mut App| {
        f.app.update(cx, |app, cx| {
            app.move_connections(vec!["a".into(), "b".into()], "Protected".into(), window, cx)
        });
    };
    cx.update(move_to_protected);
    assert!(cx.has_pending_prompt());
    cx.simulate_prompt_answer(tr("取消"));
    cx.run_until_parked();
    assert_eq!(f.groups(), ["Prod", "Lab", "Prod", "Ops"]);
    cx.update(move_to_protected);
    cx.simulate_prompt_answer(t("确认移动", "Move"));
    cx.run_until_parked();
    assert_eq!(f.groups(), ["Protected", "Protected", "Prod", "Ops"]);
    cx.update(|window, cx| {
        window.render_frame(cx);
        window.click("connection-undo", cx);
    });
    cx.simulate_prompt_answer(t("撤销移动", "Undo move"));
    cx.run_until_parked();
    assert_eq!(f.groups(), ["Prod", "Lab", "Prod", "Ops"]);
}

#[gpui_kit::test]
fn stale_confirmation_cannot_move_an_edited_profile(cx: &mut TestAppContext) {
    let (f, cx) = Fixture::setup(cx);
    cx.update(|window, cx| {
        f.app.update(cx, |app, cx| {
            app.move_connections(vec!["a".into()], "Protected".into(), window, cx)
        })
    });
    let mut changed = profile("a", "Prod");
    changed.host = "other.invalid".into();
    f.store.save_connection(changed).unwrap();
    cx.simulate_prompt_answer(t("确认移动", "Move"));
    cx.run_until_parked();
    assert_eq!(f.groups()[0], "Prod");
    cx.update(|_, cx| {
        let app = f.app.read(cx);
        assert_eq!(app.saved_connection("a").unwrap().host, "other.invalid");
        assert!(app.connection_ui.undo_move.is_none());
        assert!(!app.connection_ui.feedback.as_ref().unwrap().success);
    });
}

#[test]
fn equal_forward_counts_in_distinct_groups_still_need_confirmation() {
    let mut state = LegacyConfigState::default();
    state.connections.push(profile("a", "Old"));
    for group in ["Old", "New"] {
        state.port_forwards.push(PortForwardRule {
            scope: PortForwardScope::Shared,
            id: group.into(),
            group: group.into(),
            ..Default::default()
        });
    }
    let changes = [("a".into(), "Old".into(), "New".into())];
    assert!(moves::impact(&state, &changes).unwrap().is_some());
    state.port_forwards.clear();
    assert!(moves::impact(&state, &changes).unwrap().is_none());
}

#[test]
fn copied_ssh_command_uses_jump_route_and_never_contains_credentials() {
    let mut hop = profile("bastion", "Ops");
    hop.host = "2001:db8::8".into();
    hop.port = 2201;
    let mut target = profile("db", "Prod");
    target.password = "fixture-password".into();
    target.port = 8320;
    assert_eq!(
        ssh_command(&target, &[hop]).unwrap(),
        "ssh -p 8320 -J operator@[2001:db8::8]:2201 operator@db.invalid"
    );
    target.host = "bad; ignored".into();
    assert!(ssh_command(&target, &[]).is_none());
    target.host = "-oProxyCommand=ignored".into();
    assert!(ssh_command(&target, &[]).is_none());
}

#[gpui_kit::test]
fn batch_open_has_separate_tabs_for_unmeasured_profiles_and_waits_for_confirmation(
    cx: &mut TestAppContext,
) {
    let (f, cx) = Fixture::setup(cx);
    let slots = Arc::new(tokio::sync::Semaphore::new(0));
    let initial = cx.update(|window, cx| {
        f.app.update(cx, |app, cx| {
            let prior = app.terminal_workspace.read(cx).tab_count();
            // Keep the connections queued throughout the test. Never access the network.
            app.connection_ui.batch_slots = slots.clone();
            app.run_batch(
                vec!["a".into(), "c".into()],
                BatchAction::Connect,
                window,
                cx,
            );
            prior
        })
    });
    assert!(cx.has_pending_prompt());
    cx.simulate_prompt_answer(tr("取消"));
    cx.run_until_parked();
    cx.update(|window, cx| {
        f.app.update(cx, |app, cx| {
            assert_eq!(app.terminal_workspace.read(cx).tab_count(), initial);
            app.run_batch(
                vec!["a".into(), "c".into()],
                BatchAction::Connect,
                window,
                cx,
            );
        });
    });
    cx.simulate_prompt_answer(tr("连接"));
    cx.run_until_parked();
    cx.update(|_, cx| {
        let app = f.app.read(cx);
        assert_eq!(app.current_tab, MainTab::Terminal);
        let ws = app.terminal_workspace.read(cx);
        assert_eq!(ws.tab_count(), initial + 2);
        let mut ids = ws.ssh_profiles(TerminalSessionStatus::Connecting, cx);
        ids.sort();
        assert_eq!(ids, ["a", "c"]);
    });
    slots.close();
    cx.run_until_parked();
}

#[gpui_kit::test]
fn menu_can_copy_the_target_ssh_command_without_starting_a_connection(cx: &mut TestAppContext) {
    let (f, cx) = Fixture::setup(cx);
    cx.update(|window, cx| {
        window.render_frame(cx);
        window.click("connection-open-a", cx);
        window.right_click("connection-open-b", cx);
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        window.render_frame(cx);
        // Walk up from Delete past Edit and Duplicate to Copy SSH.
        for _ in 0..4 {
            window.press("up", cx);
        }
        window.press("enter", cx);
        assert_eq!(
            cx.read_from_clipboard()
                .and_then(|item| item.text())
                .as_deref(),
            Some("ssh operator@b.invalid")
        );
        assert_eq!(f.app.read(cx).current_tab, MainTab::Connections);
        assert!(f.app.read(cx).connection_ui.editor.is_none());
    });
}

#[gpui_kit::test]
fn batch_ssh_preferences_require_confirmation_and_leave_other_profiles_alone(
    cx: &mut TestAppContext,
) {
    let (f, cx) = Fixture::setup(cx);
    f.store
        .update_commands(|s| {
            s.commands.push(CustomCommand {
                id: "saved".into(),
                title: "Login helper".into(),
                command: "pwd".into(),
                ..Default::default()
            })
        })
        .unwrap();
    let ids = vec!["a".to_owned(), "c".to_owned()];
    for action in [
        BatchAction::Jump(JumpHostMode::Custom, "gateway".into()),
        BatchAction::Login("saved".into()),
    ] {
        cx.update(|window, cx| {
            f.app
                .update(cx, |app, cx| app.run_batch(ids.clone(), action, window, cx))
        });
        assert!(cx.has_pending_prompt());
        cx.simulate_prompt_answer(tr("保存"));
        cx.run_until_parked();
    }
    cx.update(|window, cx| {
        f.app.update(cx, |app, cx| {
            app.run_batch(ids.clone(), BatchAction::Reconnect(Some(false)), window, cx)
        })
    });
    for conn in f.store.load_readonly().state.connections {
        let selected = ids.contains(&conn.id);
        assert_eq!(conn.auto_reconnect, selected.then_some(false));
        assert_eq!(conn.jump_host_id, if selected { "gateway" } else { "" });
        assert_eq!(conn.login_command_id, if selected { "saved" } else { "" });
    }
}

fn advance_feedback(cx: &mut VisualTestContext, ms: u64) {
    cx.executor().advance_clock(Duration::from_millis(ms));
    cx.run_until_parked();
}

#[gpui_kit::test]
fn new_group_notice_expires_at_five_seconds_and_releases_table_space(cx: &mut TestAppContext) {
    let (f, cx) = Fixture::setup(cx);
    let top = cx.update(|window, cx| {
        window.render_frame(cx);
        window.click("connection-group-add", cx);
        let input = f
            .app
            .read(cx)
            .connection_ui
            .group_editor
            .as_ref()
            .unwrap()
            .name
            .clone();
        input.update(cx, |field, cx| field.set_value("10000", window, cx));
        window.click("group-editor-save", cx);
        window.render_frame(cx);
        let ui = &f.app.read(cx).connection_ui;
        let result = ui.feedback.as_ref().unwrap();
        assert!(result.success && result.message.text().contains("10000"));
        window.find("connection-sort-host").bounds().top()
    });
    advance_feedback(cx, 4_999);
    cx.update(|window, cx| {
        window.render_frame(cx);
        assert!(f.app.read(cx).connection_ui.feedback.is_some());
        assert_eq!(window.find("connection-sort-host").bounds().top(), top);
    });
    advance_feedback(cx, 1);
    cx.update(|window, cx| {
        window.render_frame(cx);
        let ui = &f.app.read(cx).connection_ui;
        assert!(ui.feedback.is_none());
        assert_eq!(ui.selected_group(), Some("10000"));
        assert!(window.find("connection-sort-host").bounds().top() < top);
        assert!(
            f.store
                .load_readonly()
                .state
                .connection_groups
                .contains(&"10000".to_string())
        );
    });
}

#[gpui_kit::test]
fn replacing_a_banner_restarts_only_its_own_clock(cx: &mut TestAppContext) {
    let (f, cx) = Fixture::setup(cx);
    let report = |app: &mut KunTerminalApp, cx: &mut Context<KunTerminalApp>| {
        app.report_connection_result(false, "same message".into(), false, cx);
    };
    cx.update(|_, cx| {
        f.app.update(cx, |app, cx| {
            report(app, cx);
            app.report_endpoint_result(Side::Left, false, "left".into(), cx);
            app.ide.feedback(true, "saved", cx);
        })
    });
    advance_feedback(cx, 4_000);
    cx.update(|_, cx| {
        f.app.update(cx, |app, cx| {
            report(app, cx);
            app.report_endpoint_result(Side::Right, false, "right".into(), cx);
            app.ide.busy = true;
        })
    });
    advance_feedback(cx, 1_000);
    cx.update(|_, cx| {
        let app = f.app.read(cx);
        assert!(app.connection_ui.feedback.is_some());
        assert!(app.sftp.pane(Side::Left).feedback.is_none());
        assert!(app.sftp.pane(Side::Right).feedback.is_some());
        assert!(app.ide.message.is_none());
        assert!(app.ide.busy);
    });
    advance_feedback(cx, 4_000);
    cx.update(|_, cx| {
        let app = f.app.read(cx);
        assert!(app.connection_ui.feedback.is_none());
        assert!(app.sftp.pane(Side::Right).feedback.is_none());
    });
}

#[gpui_kit::test]
fn expiring_move_notice_keeps_the_move_and_open_form(cx: &mut TestAppContext) {
    let (f, cx) = Fixture::setup(cx);
    cx.update(|window, cx| {
        f.app.update(cx, |app, cx| {
            app.move_connections(vec!["a".into()], "Lab".into(), window, cx);
            assert!(app.connection_ui.undo_move.is_some());
            app.handle_connection_action(ConnectionAction::OpenNewGroup, window, cx);
            app.handle_connection_action(ConnectionAction::SaveGroupDialog, window, cx);
        });
    });
    advance_feedback(cx, 5_000);
    cx.update(|_, cx| {
        let ui = &f.app.read(cx).connection_ui;
        assert!(ui.undo_move.is_none());
        assert!(ui.group_editor.as_ref().unwrap().error.is_some());
        assert_eq!(f.groups()[0], "Lab");
    });
}

#[gpui_kit::test]
fn mcp_grant_requires_confirmation_and_revocation_is_immediate(cx: &mut TestAppContext) {
    let (f, cx) = Fixture::setup(cx);
    let change = |ids: Vec<String>, access, cx: &mut VisualTestContext| {
        cx.update(|window, cx| {
            f.app.update(cx, |app, cx| {
                app.run_batch(ids, BatchAction::Mcp(access), window, cx)
            });
        });
    };
    let access = || {
        f.store
            .load_readonly()
            .state
            .connections
            .iter()
            .map(|c| c.mcp_allowed)
            .collect::<Vec<_>>()
    };
    let selection = vec!["a".to_owned(), "b".to_owned()];
    change(selection.clone(), McpAccess::Inherit, cx);
    assert!(cx.has_pending_prompt());
    cx.simulate_prompt_answer(tr("取消"));
    cx.run_until_parked();
    assert_eq!(access(), [false; 4]);
    change(selection, McpAccess::Inherit, cx);
    cx.simulate_prompt_answer(tr("保存"));
    cx.run_until_parked();
    assert_eq!(access(), [true, true, false, false]);
    change(vec!["a".into()], McpAccess::Deny, cx);
    assert!(!cx.has_pending_prompt());
    assert_eq!(access(), [false, true, false, false]);
}

#[gpui_kit::test]
fn mcp_toolbar_only_changes_selected_visible_ssh_profiles(cx: &mut TestAppContext) {
    let (f, cx) = Fixture::setup(cx);
    let mut ftp = profile("ftp", "Prod");
    ftp.protocol = "ftp".into();
    ftp.port = 21;
    f.store.save_connection(ftp).unwrap();
    cx.update(|window, cx| {
        f.app.update(cx, |app, cx| {
            app.refresh_list(cx);
            app.connection_ui.filter = ConnectionFilter::Group("Prod".into());
        });
        window.render_frame(cx);
        assert_eq!(window.find("connections-batch-mcp").disabled(), Some(true));
        window.click("connection-select-ftp", cx);
        window.render_frame(cx);
        assert_eq!(window.find("connections-batch-mcp").disabled(), Some(true));
        window.click("connections-select-all", cx);
        window.render_frame(cx);
        assert_eq!(f.app.read(cx).connection_ui.selected.len(), 3);
        window.click("connections-batch-mcp", cx);
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        window.render_frame(cx);
        // Use default, Strict, Standard, Open.
        for _ in 0..4 {
            window.press("down", cx);
        }
        window.press("enter", cx);
    });
    cx.run_until_parked();
    let (title, details) = cx.pending_prompt().expect("missing mode confirmation");
    assert!(title.contains(policy_label(McpPolicy::Open)) && title.contains('2'));
    assert!(details.contains(policy_hint(McpPolicy::Open)));
    assert!(details.contains("a.invalid") && details.contains("c.invalid"));
    assert!(!details.contains("ftp.invalid") && !details.contains("b.invalid"));
    cx.simulate_prompt_answer(t("启用放开模式", "Enable open mode"));
    cx.run_until_parked();
    let modes = || {
        f.store
            .load_readonly()
            .state
            .connections
            .into_iter()
            .filter(|c| c.mcp_allowed)
            .map(|c| (c.id, c.mcp_policy))
            .collect::<Vec<_>>()
    };
    assert_eq!(
        modes(),
        [
            ("a".into(), Some(McpPolicy::Open)),
            ("c".into(), Some(McpPolicy::Open))
        ]
    );
    cx.update(|window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("connection-mcp-ftp").is_none());
        assert!(window.try_find("connection-mcp-a").is_some());
        window.click("connection-open-a", cx);
        window.click("connections-batch-mcp", cx);
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        window.render_frame(cx);
        for _ in 0..3 {
            window.press("down", cx);
        }
        window.press("enter", cx);
    });
    cx.run_until_parked();
    let (title, _) = cx.pending_prompt().expect("missing standard confirmation");
    assert!(title.contains(policy_label(McpPolicy::Standard)));
    cx.simulate_prompt_answer(tr("保存"));
    cx.run_until_parked();
    assert_eq!(
        modes(),
        [
            ("a".into(), Some(McpPolicy::Standard)),
            ("c".into(), Some(McpPolicy::Open))
        ]
    );
    // A mixed selection must support revoking all its grants at once.
    cx.update(|window, cx| {
        window.render_frame(cx);
        window.click("connection-select-c", cx);
        window.click("connections-batch-mcp", cx);
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        window.render_frame(cx);
        window.press("up", cx);
        window.press("enter", cx);
    });
    cx.run_until_parked();
    assert!(!cx.has_pending_prompt());
    assert!(modes().is_empty());
    assert!(
        f.store
            .load_readonly()
            .state
            .connections
            .iter()
            .all(|conn| conn.mcp_policy.is_none())
    );
}

#[gpui_kit::test]
fn mcp_all_switch_preserves_manual_modes_and_blocks_stale_choices(cx: &mut TestAppContext) {
    let (f, cx) = Fixture::setup(cx);
    f.store
        .apply_connection_change(&ConnectionChange::McpPolicy(
            vec!["a".into()],
            McpPolicy::Strict,
        ))
        .unwrap();
    cx.update(|window, cx| {
        f.app.update(cx, |app, cx| {
            app.refresh_list(cx);
            app.run_batch(
                vec!["b".into()],
                BatchAction::Mcp(McpAccess::Mode(McpPolicy::Standard)),
                window,
                cx,
            );
        });
    });
    assert!(cx.has_pending_prompt());
    cx.update(|window, cx| {
        f.app
            .update(cx, |app, cx| app.set_mcp_allow_all_ssh(true, window, cx));
    });
    cx.run_until_parked();
    cx.simulate_prompt_answer(tr("保存"));
    cx.run_until_parked();
    cx.update(|window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("connection-mcp-a").is_some());
        assert!(window.try_find("connection-mcp-b").is_some());
        f.app.update(cx, |app, cx| {
            app.run_batch(
                vec!["a".into()],
                BatchAction::Mcp(McpAccess::Deny),
                window,
                cx,
            );
            app.run_batch(
                vec!["b".into()],
                BatchAction::Mcp(McpAccess::Inherit),
                window,
                cx,
            );
            app.set_mcp_allow_all_ssh(false, window, cx);
        });
    });
    assert!(!cx.has_pending_prompt());
    cx.run_until_parked();
    cx.update(|window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("connection-mcp-a").is_some());
        assert!(window.try_find("connection-mcp-b").is_none());
    });
    let connections = f.store.load_readonly().state.connections;
    assert_eq!(
        connections
            .iter()
            .map(|c| c.mcp_allowed)
            .collect::<Vec<_>>(),
        [true, false, false, false]
    );
    assert_eq!(connections[0].mcp_policy, Some(McpPolicy::Strict));
}

#[gpui_kit::test]
fn group_context_menu_goes_from_shared_forward_to_rename(cx: &mut TestAppContext) {
    let (f, cx) = Fixture::setup(cx);
    cx.simulate_resize(size(px(860.), px(520.)));
    cx.update(|window, cx| {
        window.render_frame(cx);
        window.right_click("connection-group-menu-Prod", cx);
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        window.render_frame(cx);
        // New connection, shared forward, rename group.
        for _ in 0..3 {
            window.press("down", cx);
        }
        window.press("enter", cx);
    });
    cx.run_until_parked();
    assert!(!cx.has_pending_prompt());
    cx.update(|_, cx| {
        assert!(f.app.read(cx).connection_ui.group_editor.is_some());
    });
}

#[gpui_kit::test]
fn sorting_menu_changes_only_current_view_and_can_restore_its_priority(cx: &mut TestAppContext) {
    let (f, cx) = Fixture::setup(cx);
    cx.update(|window, cx| {
        show_group(&f.app, "Prod", window, cx);
        f.app
            .update(cx, |app, cx| app.record_connection_time("c", cx));
        window.render_frame(cx);
        assert_eq!(f.app.read(cx).visible_connection_ids(cx), ["c", "a"]);
        window.click("connection-sort-host", cx);
        window.render_frame(cx);
        assert_eq!(f.app.read(cx).visible_connection_ids(cx), ["a", "c"]);
        assert!(window.find("connections-sort-menu").visible());
        window.click("connections-sort-menu", cx);
        window.render_frame(cx);
        window.press("down", cx);
        window.press("down", cx);
        window.press("enter", cx);
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        window.render_frame(cx);
        assert_eq!(f.app.read(cx).visible_connection_ids(cx), ["c", "a"]);
        show_group(&f.app, "Lab", window, cx);
        let ui = &f.app.read(cx).connection_ui;
        assert!(ui.columns.is_manual(&ui.filter));
        window.click("connection-sort-host", cx);
        show_group(&f.app, "Prod", window, cx);
        assert_eq!(f.app.read(cx).visible_connection_ids(cx), ["c", "a"]);
        window.click("connections-sort-menu", cx);
        window.render_frame(cx);
        window.press("down", cx);
        window.press("enter", cx);
    });
    cx.run_until_parked();
    cx.update(|_, cx| {
        let ui = &f.app.read(cx).connection_ui;
        assert!(ui.columns.is_manual(&ui.filter));
        assert!(!ui.columns.is_manual(&ConnectionFilter::Group("Lab".into())));
    });
}

#[gpui_kit::test]
fn latest_connection_moves_up_in_sibling_group_without_resetting_other_orders(
    cx: &mut TestAppContext,
) {
    let (f, first) = Fixture::setup(cx);
    let mut sibling_cx = first.cx.clone();
    let (other, second) = Fixture::open_window(&mut sibling_cx);
    second.update(|window, cx| {
        show_group(&other, "Prod", window, cx);
        assert_eq!(other.read(cx).visible_connection_ids(cx), ["a", "c"]);
    });
    first.update(|window, cx| {
        show_group(&f.app, "Lab", window, cx);
        window.click("connection-sort-host", cx);
        f.app
            .update(cx, |app, cx| app.record_connection_time("c", cx));
    });
    first.run_until_parked();
    second.update(|_, cx| {
        let app = other.read(cx);
        assert_eq!(app.visible_connection_ids(cx), ["c", "a"]);
        let stamp = &app.saved_connection("c").unwrap().last_connected;
        assert_eq!(stamp.len(), 23);
        assert_eq!(
            f.store
                .load_readonly()
                .state
                .connections
                .iter()
                .find(|c| c.id == "c")
                .unwrap()
                .last_connected,
            *stamp
        );
        assert!(
            !app.connection_ui
                .columns
                .is_manual(&ConnectionFilter::Group("Lab".into()))
        );
    });
}

#[gpui_kit::test]
fn sort_menu_and_search_remain_accessible_in_both_languages(cx: &mut TestAppContext) {
    let (f, cx) = Fixture::setup(cx);
    let original = if crate::i18n::english() { "en" } else { "zh" };
    for lang in ["zh", "en"] {
        for width in [620., 750., 900., 1200., 1512.] {
            cx.simulate_resize(size(px(width), px(650.)));
            cx.update(|window, cx| {
                crate::i18n::set_language(lang, cx);
                show_group(&f.app, "Prod", window, cx);
                let controls = [
                    "connection-search-area",
                    "connections-sort-menu",
                    "connections-columns",
                    "connection-add",
                ];
                let mut bounds = Vec::<gpui_kit::Bounds<gpui_kit::Pixels>>::new();
                for id in controls {
                    let el = window.find(id);
                    let rect = el.bounds();
                    assert!(
                        el.visible() && rect.left() >= px(0.) && rect.right() <= px(width + 1.),
                        "clipped {id} {lang} {width}: {rect:?}"
                    );
                    for prior in &bounds {
                        assert!(
                            prior.right() <= rect.left() || prior.bottom() <= rect.top(),
                            "overlap {id} {lang} {width}: {rect:?} vs {prior:?}"
                        );
                    }
                    bounds.push(rect);
                }
                window.click("connections-sort-menu", cx);
                window.render_frame(cx);
                let menu = window.find("popup-menu").bounds();
                assert!(menu.left() >= px(0.) && menu.right() <= px(width + 1.));
                window.press("escape", cx);
            });
            cx.run_until_parked();
        }
    }
    cx.update(|_, cx| crate::i18n::set_language(original, cx));
}
