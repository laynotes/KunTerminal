use super::*;
use gpui_kit::{
    ScrollDelta, TestAppContext, VisualTestContext, WeakEntity, base::Root, point, size,
    test::TestWindowExt,
};
use std::sync::Arc;

fn command_panel(
    cx: &mut TestAppContext,
    _groups: usize,
    commands: usize,
) -> (
    Entity<TerminalWorkspace>,
    tempfile::TempDir,
    &mut VisualTestContext,
) {
    let dir = tempfile::tempdir().unwrap();
    let store = kun_core::ConfigStore::at(dir.path().join("config.json"));
    let state = store
        .update_commands(|state| {
            for i in 0..commands {
                state.commands.push(CustomCommand {
                    id: format!("c{i}"),
                    title: format!("Command {i}"),
                    command: "pwd".into(),
                    description: "Demo".into(),
                    scope: ResourceScope::Global,
                    ..Default::default()
                });
            }
            state.collapsed_groups.open_key = "scope-global".into();
        })
        .unwrap();
    cx.update(|app| {
        app.set_global(DesktopRuntime::with_config(store));
        gpui_kit::init(app);
        app.set_reduce_motion(true);
    });
    let mut ws = None;
    let (_, cx) = cx.add_window_view(|window, cx| {
        let view = cx.new(|cx| {
            let mut view = TerminalWorkspace::new(
                Arc::new(kun_core::InProcessBackend::new()),
                crate::theme::ThemeMode::Light,
                14.,
                state,
                WeakEntity::new_invalid(),
                window,
                cx,
            );
            view.drawer = Some(crate::terminal_workspace::Drawer::Commands);
            view
        });
        ws = Some(view.clone());
        Root::new(view, window, cx)
    });
    cx.simulate_resize(size(px(860.), px(436.)));
    (ws.unwrap(), dir, cx)
}

fn draw(window: &mut Window, cx: &mut App) {
    window.render_frame(cx);
    window.simulate_next_frame(cx);
    window.render_frame(cx);
}

fn scroll_to_bottom(window: &mut Window, cx: &mut App) {
    draw(window, cx);
    window.scroll(
        "toggle-scope-global",
        ScrollDelta::Lines(point(0., -300.)),
        cx,
    );
    draw(window, cx);
}

fn assert_visible(window: &Window, scroll: &gpui_kit::ScrollHandle, id: &'static str) {
    let viewport = scroll.bounds();
    let button = window.find(id).bounds();
    assert!(
        button.top() >= viewport.top() && button.bottom() <= viewport.bottom(),
        "{id}: {button:?} outside {viewport:?}"
    );
}

#[gpui_kit::test]
fn bottom_command_menu_reveals_both_buttons_then_restores_position(cx: &mut TestAppContext) {
    let (ws, _dir, cx) = command_panel(cx, 1, 20);
    cx.update(|window, cx| {
        let scroll = ws.read(cx).command_panel.scroll.handle.clone();
        scroll_to_bottom(window, cx);
        let before = window.find("command-run-c19").bounds();
        assert_visible(window, &scroll, "command-actions-c19");
        window.hover("command-run-c19", cx);
        window.click("command-actions-c19", cx);
        window.press("up", cx);
        window.press("enter", cx);
        draw(window, cx);
        assert_visible(window, &scroll, "cancel-delete-command-c19");
        assert_visible(window, &scroll, "confirm-delete-command-c19");
        assert_visible(window, &scroll, "command-actions-c19");
        window.click("cancel-delete-command-c19", cx);
        draw(window, cx);
        assert_eq!(window.find("command-run-c19").bounds(), before);
        assert!(ws.read(cx).command_panel.pending_delete.is_none());
    });
}

#[gpui_kit::test]
fn expanding_builtin_and_global_sections_reveals_selected_section(cx: &mut TestAppContext) {
    let (ws, _dir, cx) = command_panel(cx, 1, 12);
    cx.update(|window, cx| {
        let scroll = ws.read(cx).command_panel.scroll.handle.clone();
        scroll_to_bottom(window, cx);
        window.click("toggle-builtin", cx);
        draw(window, cx);
        assert_visible(window, &scroll, "toggle-builtin");
        assert_visible(window, &scroll, "command-run-pwd");
        window.scroll("toggle-builtin", ScrollDelta::Lines(point(0., 300.)), cx);
        draw(window, cx);
        window.click("toggle-scope-global", cx);
        draw(window, cx);
        assert_visible(window, &scroll, "toggle-scope-global");
        assert_visible(window, &scroll, "command-run-c0");
    });
}

#[gpui_kit::test]
fn visible_confirmation_does_not_jump_or_pin_the_list(cx: &mut TestAppContext) {
    let (ws, _dir, cx) = command_panel(cx, 1, 20);
    cx.update(|window, cx| {
        let scroll = ws.read(cx).command_panel.scroll.handle.clone();
        draw(window, cx);
        let pos = window.find("command-actions-c0").bounds();
        ws.update(cx, |ws, cx| {
            ws.request_delete(PendingDelete::Command("c0".into()), cx)
        });
        draw(window, cx);
        assert_visible(window, &scroll, "confirm-delete-command-c0");
        assert_eq!(window.find("command-actions-c0").bounds(), pos);
        scroll_to_bottom(window, cx);
        assert_visible(window, &scroll, "command-actions-c19");
        ws.update(cx, |ws, cx| {
            ws.command_panel.dismiss_delete();
            cx.notify();
        });
        draw(window, cx);
        assert_visible(window, &scroll, "command-actions-c19");
    });
}

#[gpui_kit::test]
fn wrapped_delete_reveals_buttons_without_jumping_to_list_end(cx: &mut TestAppContext) {
    let (ws, _dir, cx) = command_panel(cx, 1, 20);
    cx.update(|window, app| {
        let scroll = ws.read(app).command_panel.scroll.handle.clone();
        ws.update(app, |ws, cx| {
            ws.command_panel.state.commands[8].title = "很长的自定义命令名称".repeat(10);
            cx.notify();
        });
        draw(window, app);
        let row = window.find("command-run-c8").bounds();
        let offset = scroll.bounds().bottom() - row.bottom();
        scroll.set_offset(point(px(0.), offset));
        draw(window, app);
        ws.update(app, |ws, cx| {
            ws.request_delete(PendingDelete::Command("c8".into()), cx)
        });
        draw(window, app);
        assert_visible(window, &scroll, "confirm-delete-command-c8");
        assert!(scroll.offset().y < offset);
        assert!(scroll.offset().y > -scroll.max_offset().y);
        window.click("cancel-delete-command-c8", app);
        draw(window, app);
        assert_eq!(scroll.offset().y, offset);
        ws.update(app, |ws, cx| {
            ws.request_delete(PendingDelete::Command("c8".into()), cx)
        });
        draw(window, app);
        window.scroll(
            "cancel-delete-command-c8",
            ScrollDelta::Lines(point(0., 2.)),
            app,
        );
        draw(window, app);
        let manual = scroll.offset();
        assert_ne!(manual.y, offset);
        ws.update(app, |ws, cx| {
            ws.command_panel.dismiss_delete();
            cx.notify();
        });
        draw(window, app);
        assert_eq!(scroll.offset(), manual);
    });
}

#[gpui_kit::test]
fn saving_a_new_command_shows_its_card_below_a_long_group(cx: &mut TestAppContext) {
    let (ws, _dir, cx) = command_panel(cx, 1, 20);
    cx.update(|window, app| {
        ws.update(app, |ws, cx| {
            ws.open_command_draft(
                Some(CustomCommand {
                    title: "New command".into(),
                    command: "whoami".into(),
                    group_id: "g0".into(),
                    ..Default::default()
                }),
                None,
                window,
                cx,
            );
        });
        draw(window, app);
        window.click("commands-save", app);
        draw(window, app);
        let panel = &ws.read(app).command_panel;
        let saved = panel.state.commands.last().unwrap();
        assert_eq!(saved.title, "New command");
        let bounds = window
            .find(SharedString::from(format!("command-run-{}", saved.id)))
            .bounds();
        let viewport = panel.scroll.handle.bounds();
        assert!(bounds.top() >= viewport.top() && bounds.bottom() <= viewport.bottom());
    });
}

#[gpui_kit::test]
fn history_command_preserves_body_and_reveals_the_saved_card(cx: &mut TestAppContext) {
    let (ws, _dir, cx) = command_panel(cx, 12, 10);
    cx.update(|window, app| {
        let text = "/usr/bin/git status -sb\npwd";
        ws.update(app, |ws, cx| {
            ws.widths.commands_width = 300.;
            ws.command_panel
                .search
                .update(cx, |input, cx| input.set_value("docker", window, cx));
            ws.new_command_from_history(text.into(), "first", 3, window, cx);
            // A second conversion must not discard an unfinished draft.
            ws.new_command_from_history("other".into(), "second", 1, window, cx);
        });
        draw(window, app);
        window.click("commands-save", app);
        draw(window, app);
        let panel = &ws.read(app).command_panel;
        let saved = panel.state.commands.last().unwrap();
        assert_eq!(saved.title, "git");
        assert_eq!(saved.command, text);
        assert_eq!(saved.description, "来自 3 台主机的历史命令");
        assert!(panel.search.read(app).value().is_empty());
        let bounds = window
            .find(SharedString::from(format!("command-run-{}", saved.id)))
            .bounds();
        let viewport = panel.scroll.handle.bounds();
        assert!(bounds.top() >= viewport.top() && bounds.bottom() <= viewport.bottom());
    });
}

#[gpui_kit::test]
fn history_duplicates_require_an_explicit_copy_and_keep_matching_search(cx: &mut TestAppContext) {
    let (ws, _dir, cx) = command_panel(cx, 1, 1);
    cx.update(|window, app| {
        ws.update(app, |ws, cx| {
            ws.command_panel
                .search
                .update(cx, |input, cx| input.set_value("pwd", window, cx));
            ws.new_command_from_history("pwd".into(), "", 0, window, cx);
        });
        draw(window, app);
        let ctx = ws.read(app).command_context(app);
        let panel = &ws.read(app).command_panel;
        assert_eq!(panel.history_duplicate(&ctx, app), Some("Command 0"));
        let draft = panel.draft.as_ref().unwrap().command.as_ref().unwrap();
        let body = draft.body.clone();
        body.update(app, |_, cx| {
            cx.emit(InputEvent::PressEnter {
                secondary: true,
                shift: false,
            })
        });
    });
    cx.update(|window, app| {
        draw(window, app);
        let ctx = ws.read(app).command_context(app);
        let panel = &ws.read(app).command_panel;
        assert_eq!(panel.state.commands.len(), 1);
        let draft = panel.draft.as_ref().unwrap().command.as_ref().unwrap();
        let body = draft.body.clone();
        body.update(app, |input, cx| input.set_value("git diff", window, cx));
        assert_eq!(ws.read(app).command_panel.history_duplicate(&ctx, app), None);
        body.update(app, |input, cx| input.set_value("df -h", window, cx));
        assert_eq!(
            ws.read(app).command_panel.history_duplicate(&ctx, app),
            Some(tr("磁盘空间占用"))
        );
        body.update(app, |input, cx| input.set_value("pwd", window, cx));
        draw(window, app);
        window.click("commands-save", app);
        draw(window, app);
        let panel = &ws.read(app).command_panel;
        assert_eq!(panel.state.commands.len(), 2);
        assert_eq!(panel.search.read(app).value(), "pwd");
    });
}

#[gpui_kit::test]
fn validation_scrolls_to_the_missing_step_in_a_long_form(cx: &mut TestAppContext) {
    let (ws, _dir, cx) = command_panel(cx, 1, 0);
    cx.update(|window, app| {
        ws.update(app, |ws, cx| {
            let mut command = su_template();
            command.steps[1].id = "stored".into();
            command.steps.resize(20, command.steps[2].clone());
            command.steps[10].send.clear();
            command.steps[10].id = "missing".into();
            ws.open_command_draft(Some(command), None, window, cx);
        });
        draw(window, app);
        let before = window.find("command-remove-missing").bounds();
        assert!(before.top() > window.fully_visible_bounds().bottom());
        window.click("commands-save", app);
        draw(window, app);
        let panel = &ws.read(app).command_panel;
        assert!(panel.error.is_some());
        let draft = panel.draft.as_ref().unwrap().command.as_ref().unwrap();
        assert_eq!(draft.mode, CommandMode::Interactive);
        assert_visible(window, &draft.scroll.handle, "command-remove-missing");
        assert!(
            draft.scroll.handle.bounds().bottom() < window.find("commands-save").bounds().top()
        );
    });
}

#[gpui_kit::test]
fn header_and_group_entries_open_the_same_three_mode_editor(cx: &mut TestAppContext) {
    let (ws, _dir, cx) = command_panel(cx, 1, 0);
    cx.update(|window, app| {
        for button in [
            "commands-add",
            "group-add-scope-global",
            "empty-add-scope-global",
        ] {
            draw(window, app);
            if button.starts_with("group-") {
                window.hover("toggle-scope-global", app);
            }
            window.click(button, app);
            if button == "commands-add" {
                window.press("down", app);
                window.press("enter", app);
            }
            draw(window, app);
            let plain = window.find("command-plain").bounds();
            let switch = window.find("command-switch-user").bounds();
            let interactive = window.find("command-interactive").bounds();
            assert!(plain.right() <= switch.left() && switch.right() <= interactive.left());
            let draft = ws.read(app).command_panel.draft.as_ref().unwrap();
            let command = draft.command.as_ref().unwrap();
            assert_eq!(command.mode, CommandMode::Plain);
            assert_eq!(command.scope, ResourceScope::Global);
            let body = command.body.clone();
            draft
                .title
                .clone()
                .update(app, |input, cx| input.set_value("My switch", window, cx));
            body.update(app, |input, cx| input.set_value("whoami", window, cx));
            for (tab, mode) in [
                ("command-interactive", CommandMode::Interactive),
                ("command-switch-user", CommandMode::SwitchUser),
                ("command-plain", CommandMode::Plain),
            ] {
                draw(window, app);
                window.click(tab, app);
                draw(window, app);
                let draft = ws.read(app).command_panel.draft.as_ref().unwrap();
                let command = draft.command.as_ref().unwrap();
                assert_eq!(command.mode, mode);
                assert_eq!(command.scope, ResourceScope::Global);
                assert_eq!(draft.title.read(app).value().as_ref(), "My switch");
                assert_eq!(command.body.read(app).value().as_ref(), "whoami");
            }
            window.click("commands-cancel", app);
        }
    });
}

#[gpui_kit::test]
fn switch_user_created_in_a_populated_group_saves_there(cx: &mut TestAppContext) {
    use gpui_kit::{MouseButton, test::TestEventExt};
    let (ws, dir, cx) = command_panel(cx, 1, 1);
    cx.simulate_resize(size(px(860.), px(720.)));
    cx.update(|window, app| {
        draw(window, app);
        window.hover("toggle-scope-global", app);
        window.click("group-add-scope-global", app);
        draw(window, app);
        window.input("Switch account", app);
        window.click("command-switch-user", app);
        draw(window, app);
        let password = window
            .find_all("input-state")
            .last()
            .unwrap()
            .bounds()
            .center();
        window.pointer_down(password, MouseButton::Left, app);
        window.pointer_up(password, MouseButton::Left, app);
        window.input("only-for-test", app);
        draw(window, app);
        window.click("commands-save", app);
        draw(window, app);
        assert!(ws.read(app).command_panel.draft.is_none());
    });
    let store = kun_core::ConfigStore::at(dir.path().join("config.json"));
    let state = store.load_readonly().state.commands;
    assert_eq!(state.commands.len(), 2);
    let saved = &state.commands[1];
    assert_eq!(saved.title, "Switch account");
    assert_eq!(saved.scope, ResourceScope::Global);
    assert_eq!(crate::terminal_view::su_target(saved), Some("root"));
    assert!(saved.switch_user.as_ref().unwrap().password.is_empty());
    assert!(saved.switch_user.as_ref().unwrap().has_password);
    assert_eq!(
        store
            .read_command_with_secrets(&saved.id)
            .unwrap()
            .switch_user
            .unwrap()
            .password,
        "only-for-test"
    );
}

#[gpui_kit::test]
fn drawer_resize_switch_escape_and_scroll_are_independent(cx: &mut TestAppContext) {
    use crate::terminal_workspace::Drawer;
    let (ws, _dir, cx) = command_panel(cx, 1, 20);
    cx.update(|window, cx| {
        crate::terminal_view::history::History::init(cx);
        cx.set_global(crate::app::ai_settings::AiProviders::default());
        scroll_to_bottom(window, cx);
        let original = ws.read(cx).widths.commands_width;
        let handle = window.find("commands-resize").bounds();
        let grip = handle.center();
        assert_eq!(handle.size.width, px(5.));
        let edge = window.viewport_size().width - px(original);
        assert!(handle.left() < edge && edge < handle.right());
        window.drag(grip, point(grip.x - px(65.), grip.y), cx);
        draw(window, cx);
        let resized = ws.read(cx).widths.commands_width;
        assert!(resized > 400., "resized to {resized}");
        let offset = ws.read(cx).command_panel.scroll.handle.offset();
        assert!(offset.y < px(0.));
        for kind in [
            Drawer::History,
            Drawer::Ai,
            Drawer::Forwards,
            Drawer::Commands,
        ] {
            window.click(kind.button(), cx);
            draw(window, cx);
            assert_eq!(ws.read(cx).drawer, Some(kind));
            if kind == Drawer::Commands {
                assert_eq!(ws.read(cx).command_panel.scroll.handle.offset(), offset);
            }
            window.press("escape", cx);
            draw(window, cx);
            assert_eq!(ws.read(cx).drawer, None, "{kind:?}");
        }
        assert_eq!(ws.read(cx).widths.commands_width, resized);
        assert_eq!(ws.read(cx).widths.ai_width, 380.);
        window.click(Drawer::Commands.button(), cx);
        draw(window, cx);
        window.double_click("commands-resize", cx);
        assert_eq!(ws.read(cx).widths.commands_width, original);
    });
}

#[gpui_kit::test]
fn mcp_command_grant_is_confirmed_checked_for_staleness_and_revocable(cx: &mut TestAppContext) {
    let (ws, _dir, cx) = command_panel(cx, 1, 1);
    let store = cx.update(|_, cx| cx.global::<DesktopRuntime>().config.clone());
    let allowed = || store.load_readonly().state.commands.commands[0].mcp_allowed;
    let toggle = |allow, cx: &mut VisualTestContext| {
        cx.update(|window, cx| {
            ws.update(cx, |view, cx| {
                view.toggle_mcp_command("c0", allow, window, cx)
            });
        });
    };
    let confirm = if crate::i18n::english() {
        "Allow"
    } else {
        "允许"
    };
    toggle(true, cx);
    assert!(cx.has_pending_prompt());
    assert!(!allowed());
    store
        .update_commands(|s| s.commands[0].command = "uptime".into())
        .unwrap();
    cx.simulate_prompt_answer(confirm);
    cx.run_until_parked();
    assert!(!allowed());
    toggle(true, cx);
    cx.simulate_prompt_answer(confirm);
    cx.run_until_parked();
    assert!(allowed());
    toggle(false, cx);
    assert!(!allowed());
    assert!(!cx.has_pending_prompt());
}
