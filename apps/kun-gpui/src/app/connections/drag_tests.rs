use super::*;
use crate::app::ai_settings::AiProviders;
use crate::persistence::DesktopRuntime;
use gpui_kit::{
    Modifiers, MouseButton, TestAppContext, VisualTestContext,
    base::Root,
    point, px, size,
    test::{TestEventExt, TestWindowExt},
};
use kun_core::ConfigStore;

struct List {
    _dir: tempfile::TempDir,
    store: ConfigStore,
    app: Entity<KunTerminalApp>,
}

impl List {
    fn new(
        cx: &mut TestAppContext,
        length: usize,
        extra_groups: usize,
    ) -> (Self, &mut VisualTestContext) {
        let dir = tempfile::tempdir().unwrap();
        let store = ConfigStore::at(dir.path().join("config.json"));
        store.add_connection_group("Test").unwrap();
        for i in 0..extra_groups {
            store.add_connection_group(&format!("Extra {i}")).unwrap();
        }
        for i in 0..length {
            let id = format!("c{i}");
            store
                .save_connection(Connection {
                    id: id.clone(),
                    name: id.clone(),
                    host: format!("{id}.invalid"),
                    username: "operator".into(),
                    group: "Prod".into(),
                    ..Default::default()
                })
                .unwrap();
        }
        cx.update(|cx| {
            cx.set_global(DesktopRuntime::with_config(store.clone()));
            cx.set_global(AiProviders::default());
            gpui_kit::init(cx);
            cx.set_reduce_motion(true);
        });
        let mut app = None;
        let (_, cx) = cx.add_window_view(|window, cx| {
            let view = cx.new(|cx| {
                let mut app = KunTerminalApp::new(None, None, window, cx);
                app.current_tab = MainTab::Connections;
                app
            });
            app = Some(view.clone());
            Root::new(view, window, cx)
        });
        cx.simulate_resize(size(px(1290.), px(694.)));
        (
            Self {
                _dir: dir,
                store,
                app: app.unwrap(),
            },
            cx,
        )
    }

    fn order(&self) -> Vec<String> {
        self.store
            .load_readonly()
            .state
            .connections
            .into_iter()
            .map(|c| c.id)
            .collect()
    }
}

#[gpui_kit::test]
fn drag_moves_the_visible_selection_and_can_be_cancelled_and_undone(cx: &mut TestAppContext) {
    let (list, cx) = List::new(cx, 3, 0);
    cx.update(|window, cx| {
        window.render_frame(cx);
        window.click("connection-open-c0", cx);
        window.click_with_modifiers("connection-open-c1", Modifiers::shift(), cx);
        assert_eq!(list.app.read(cx).connection_ui.selected.len(), 2);
        let source = window.find("connection-open-c1").bounds();
        let start = point(source.right() - px(5.), source.center().y);
        let group = window.find("connection-group-0").bounds().center();
        window.pointer_move(start, None, cx);
        window.pointer_down(start, MouseButton::Left, cx);
        window.pointer_move(group, Some(MouseButton::Left), cx);
        assert!(cx.has_active_drag());
        let preview = window.find("connection-drag-preview");
        assert!(preview.label().unwrap().contains("Test"));
        assert!(preview.visible());
        window.press("escape", cx);
        assert!(!cx.has_active_drag());
        window.pointer_up(group, MouseButton::Left, cx);
        assert_eq!(list.app.read(cx).connection_ui.selected.len(), 2);
        assert!(
            list.store
                .load_readonly()
                .state
                .connections
                .iter()
                .all(|c| c.group == "Prod")
        );

        let favorites = window.find("connection-nav-favorites").bounds().center();
        window.drag(start, favorites, cx);
        let rows = list.store.load_readonly().state.connections;
        assert!(rows[0].marks.favorite && rows[1].marks.favorite && !rows[2].marks.favorite);
        assert!(rows.iter().all(|c| c.group == "Prod"));
        window.render_frame(cx);
        let start = window.find("connection-open-c0").bounds().center();
        window.drag(start, group, cx);
        let groups = || {
            list.store
                .load_readonly()
                .state
                .connections
                .into_iter()
                .map(|c| c.group)
                .collect::<Vec<_>>()
        };
        assert_eq!(groups(), ["Test", "Test", "Prod"]);
        window.click("connection-undo", cx);
        assert_eq!(groups(), ["Prod", "Prod", "Prod"]);
    });
}

#[gpui_kit::test]
fn row_and_group_drop_halves_persist_and_preserve_pinned_and_sorted_sections(
    cx: &mut TestAppContext,
) {
    let (list, cx) = List::new(cx, 4, 0);
    cx.update(|window, cx| {
        window.render_frame(cx);
        let first = window.find("connection-group-0").bounds();
        let second = window.find("connection-group-1").bounds();
        window.drag(
            first.center(),
            point(second.center().x, second.bottom() - px(6.)),
            cx,
        );
        assert_eq!(
            list.store.load_readonly().state.connection_groups,
            ["Prod", "Test"]
        );
        window.render_frame(cx);
        let first = window.find("connection-open-c0").bounds();
        let third = window.find("connection-open-c2").bounds();
        window.drag(
            first.center(),
            point(third.center().x, third.bottom() - px(8.)),
            cx,
        );
        assert_eq!(list.order(), ["c1", "c2", "c0", "c3"]);
        window.render_frame(cx);
        window.drag(
            third.center(),
            point(first.center().x, first.top() + px(8.)),
            cx,
        );
        assert_eq!(list.order(), ["c0", "c1", "c2", "c3"]);
        window.click("connection-select-c0", cx);
        window.render_frame(cx);
        window.click("connections-batch-pin", cx);
        window.render_frame(cx);
        window.click("connections-clear-selection", cx);
        window.render_frame(cx);
        let first = window.find("connection-open-c0").bounds();
        let third = window.find("connection-open-c2").bounds();
        window.drag(first.center(), third.center(), cx);
        assert_eq!(list.order(), ["c0", "c1", "c2", "c3"]);
        window.click("connection-sort-name", cx);
        let second = window.find("connection-open-c1").bounds();
        window.drag(
            second.center(),
            point(third.center().x, third.bottom() - px(8.)),
            cx,
        );
        assert_eq!(list.order(), ["c0", "c1", "c2", "c3"]);
    });
}

#[gpui_kit::test]
fn dragging_at_the_bottom_scrolls_and_stops_on_escape(cx: &mut TestAppContext) {
    let (list, cx) = List::new(cx, 18, 0);
    cx.update(|window, cx| {
        window.render_frame(cx);
        let first = window.find("connection-open-c0").bounds();
        let handle = list.app.read(cx).connection_ui.drag.rows.clone();
        let bottom = point(first.center().x, handle.bounds().bottom() - px(3.));
        window.pointer_move(first.center(), None, cx);
        window.pointer_down(first.center(), MouseButton::Left, cx);
        window.pointer_move(bottom, Some(MouseButton::Left), cx);
        for _ in 0..5 {
            window.simulate_next_frame(cx);
            window.render_frame(cx);
        }
        window.press("escape", cx);
        let position = handle.offset();
        assert!(position.y < -px(20.));
        window.pointer_up(bottom, MouseButton::Left, cx);
        window.simulate_next_frame(cx);
        window.render_frame(cx);
        assert_eq!(handle.offset(), position);
        assert_eq!(list.order()[0], "c0");
    });
}

#[gpui_kit::test]
fn dragging_to_sidebar_reveals_groups_without_scrolling_the_table(cx: &mut TestAppContext) {
    let (list, cx) = List::new(cx, 14, 12);
    cx.update(|window, cx| {
        window.render_frame(cx);
        let start = window.find("connection-open-c0").bounds().center();
        let handles = list.app.read(cx).connection_ui.drag.clone();
        let viewport = handles.groups.bounds();
        let bottom = point(viewport.center().x, viewport.bottom() - px(4.));
        window.pointer_move(start, None, cx);
        window.pointer_down(start, MouseButton::Left, cx);
        window.pointer_move(bottom, Some(MouseButton::Left), cx);
        for _ in 0..10 {
            window.simulate_next_frame(cx);
            window.render_frame(cx);
        }
        assert!(handles.groups.offset().y < -px(36.));
        assert_eq!(handles.rows.offset().y, px(0.));
        let target = window.find("connection-group-4").bounds().center();
        window.pointer_move(target, Some(MouseButton::Left), cx);
        assert!(
            window
                .find("connection-drag-preview")
                .label()
                .unwrap()
                .contains("Extra 3")
        );
        window.pointer_up(target, MouseButton::Left, cx);
        assert_eq!(
            list.store.load_readonly().state.connections[0].group,
            "Extra 3"
        );
    });
}

#[gpui_kit::test]
fn group_colors_are_local_preferences_and_follow_group_edits(cx: &mut TestAppContext) {
    use crate::persistence::TabColor;
    let (list, cx) = List::new(cx, 1, 0);
    let stored = || DesktopRuntime::with_config(list.store.clone());
    cx.update(|window, cx| {
        window.render_frame(cx);
        window.click("connection-group-menu-Prod", cx);
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        window.render_frame(cx);
        // Group color submenu -> Teal (index 2).
        window.press("down", cx);
        window.render_frame(cx);
        window.press("right", cx);
        window.render_frame(cx);
        window.press("down", cx);
        window.press("down", cx);
        window.press("enter", cx);
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        assert_eq!(stored().group_color("Prod"), TabColor::Teal);
        assert!(
            !list.store.load_readonly().state.connections[0]
                .marks
                .production
        );
        list.app.update(cx, |app, cx| {
            app.handle_connection_action(
                ConnectionAction::OpenRenameGroup("Prod".into()),
                window,
                cx,
            )
        });
        window.render_frame(cx);
        window.click(("group-color", 4usize), cx);
        window.click("group-editor-cancel", cx);
        assert_eq!(stored().group_color("Prod"), TabColor::Teal);
        list.app.update(cx, |app, cx| {
            app.handle_connection_action(
                ConnectionAction::OpenRenameGroup("Prod".into()),
                window,
                cx,
            )
        });
        let input = list
            .app
            .read(cx)
            .connection_ui
            .group_editor
            .as_ref()
            .unwrap()
            .name
            .clone();
        input.update(cx, |input, cx| input.set_value("Renamed", window, cx));
        window.click("group-editor-save", cx);
        let runtime = stored();
        assert_eq!(runtime.group_color("Prod"), TabColor::Default);
        assert_eq!(runtime.group_color("Renamed"), TabColor::Teal);
        window.render_frame(cx);
        window.click("connection-group-menu-Renamed", cx);
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        window.render_frame(cx);
        // Group color submenu -> Default (index 0).
        window.press("down", cx);
        window.render_frame(cx);
        window.press("right", cx);
        window.render_frame(cx);
        window.press("enter", cx);
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        assert_eq!(stored().group_color("Renamed"), TabColor::Default);
        window.render_frame(cx);
        window.right_click("connection-group-menu-Renamed", cx);
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        window.render_frame(cx);
        // New connection, shared forward, edit, group color -> Blue (index 1).
        for _ in 0..4 {
            window.press("down", cx);
        }
        window.render_frame(cx);
        window.press("right", cx);
        window.render_frame(cx);
        window.press("down", cx);
        window.press("enter", cx);
    });
    cx.run_until_parked();
    assert_eq!(stored().group_color("Renamed"), TabColor::Blue);
}

#[gpui_kit::test]
fn slim_scrollbars_keep_the_full_drag_target_and_do_not_move_rows(cx: &mut TestAppContext) {
    use gpui_kit::component::{Theme, scroll::ScrollbarMode};
    let (list, cx) = List::new(cx, 24, 20);
    cx.update(|window, cx| {
        // Keep the system visibility setting deterministic in a headless window.
        Theme::set_scrollbar_mode(ScrollbarMode::Always, cx);
        window.render_frame(cx);
        let scroll = list.app.read(cx).connection_ui.drag.clone();
        let expected = list.order();
        for handle in [&scroll.groups, &scroll.rows] {
            let bounds = handle.bounds();
            assert!(handle.max_offset().y > px(0.));
            // The visible thumb ends 9px from the edge when expanded.
            // Grabbing 13px from the edge must still start a native scroll.
            let start = point(bounds.right() - px(13.), bounds.top() + px(20.));
            let end = point(start.x, start.y + px(60.));
            window.pointer_move(start, None, cx);
            window.render_frame(cx);
            window.pointer_down(start, MouseButton::Left, cx);
            window.pointer_move(end, Some(MouseButton::Left), cx);
            window.render_frame(cx);
            assert!(!cx.has_active_drag(), "scrollbar started a list reorder");
            window.pointer_up(end, MouseButton::Left, cx);
            window.render_frame(cx);
            assert!(handle.offset().y < -px(20.), "failed to scroll {bounds:?}");
            assert_eq!(handle.bounds(), bounds);
        }
        assert_eq!(list.order(), expected);
        assert!(list.app.read(cx).connection_ui.selected.is_empty());
    });
}
