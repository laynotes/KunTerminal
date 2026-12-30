// GPUI's TestAppContext owns an isolated clipboard. No OS clipboard, PTY or
// SSH connection is used for these pointer sequences.
use std::sync::Mutex;

use super::*;
use crate::views::confirm::ConfirmTestExt;
use gpui_kit::test::{TestEventExt, TestWindowExt};
use gpui_kit::{InputEvent, Modifiers, TestAppContext, VisualTestContext};
use kun_terminal::PtyError;

#[derive(Default)]
struct TestTransport(Mutex<Vec<Vec<u8>>>);

impl TerminalTransport for TestTransport {
    fn write(&self, bytes: &[u8]) -> Result<(), PtyError> {
        self.0.lock().unwrap().push(bytes.to_vec());
        Ok(())
    }

    fn resize(&self, _: u16, _: u16) -> Result<(), PtyError> {
        Ok(())
    }
    fn close(&self) {}
}

fn terminal(
    cx: &mut TestAppContext,
) -> (
    Entity<TerminalView>,
    Arc<TestTransport>,
    &mut VisualTestContext,
) {
    cx.update(gpui_kit::init);
    let transport = Arc::new(TestTransport::default());
    let mut created = None;
    let (_, cx) = cx.add_window_view(|window, cx| {
        let pane = cx.new(|cx| {
            let mut view = TerminalView::new(
                "session".into(),
                "pane".into(),
                "host",
                Some("profile".into()),
                transport.clone(),
                ThemeSkin::Paper,
                14.0,
                cx,
            );
            view.status = TerminalSessionStatus::Active;
            view
        });
        created = Some(pane.clone());
        gpui_kit::base::Root::new(pane, window, cx)
    });
    let pane = created.unwrap();
    cx.update(|window, app| {
        window.render_frame(app);
        pane.update(app, |view, cx| {
            view.engine.feed("alpha beta\r\n中文 test".as_bytes());
            cx.notify();
        });
        window.render_frame(app);
        app.write_to_clipboard(ClipboardItem::new_string("untouched".into()));
    });
    (pane, transport, cx)
}

fn cell(view: &TerminalView, col: usize, row: usize) -> Point<Pixels> {
    let bounds = view.last_bounds.unwrap();
    point(
        bounds.left() + view.cell_width * (col as f32 + 0.5),
        bounds.top() + view.line_height * (row as f32 + 0.5),
    )
}

fn clipboard(cx: &App) -> String {
    cx.read_from_clipboard()
        .and_then(|item| item.text())
        .unwrap()
}

fn observe_ask_ai(
    pane: &Entity<TerminalView>,
    cx: &mut VisualTestContext,
) -> async_channel::Receiver<(String, String)> {
    let (send, events) = async_channel::unbounded();
    cx.update(|_, app| {
        app.subscribe(pane, move |_, event: &AskAiSelection, _| {
            send.try_send((event.session_id.clone(), event.text.clone()))
                .unwrap();
        })
        .detach();
    });
    events
}

#[gpui_kit::test]
fn ctrl_click_emits_file_path_and_location_in_ssh_terminal(cx: &mut TestAppContext) {
    let (pane, _, cx) = terminal(cx);
    let (send, events) = async_channel::unbounded();
    cx.update(|_, app| {
        app.subscribe(&pane, move |_, event: &OpenTerminalPath, _| {
            send.try_send(event.clone()).unwrap();
        })
        .detach();
        pane.update(app, |view, cx| {
            view.engine.feed(b"\x1b[Hsrc/main.rs:12:5: error");
            cx.notify();
        });
    });
    let at = cx.update(|_, app| cell(pane.read(app), 2, 0));
    cx.simulate_mouse_down(at, MouseButton::Left, Modifiers::control());
    cx.simulate_mouse_up(at, MouseButton::Left, Modifiers::control());
    cx.run_until_parked();
    assert_eq!(
        events.try_recv().unwrap(),
        OpenTerminalPath {
            session_id: "session".into(),
            path: "src/main.rs".into(),
            line: Some(12),
            column: Some(5),
        }
    );
}

#[gpui_kit::test]
fn ask_ai_pill_copies_immediately_but_only_emits_the_release_snapshot_on_click(
    cx: &mut TestAppContext,
) {
    let (pane, transport, cx) = terminal(cx);
    let events = observe_ask_ai(&pane, cx);
    cx.update(|window, app| {
        let start = cell(pane.read(app), 0, 0);
        let end = cell(pane.read(app), 9, 0);
        window.drag(start, end, app);
        assert_eq!(clipboard(app), "alpha beta");
        window.render_frame(app);
        let pill = window.find("terminal-ask-ai").bounds();
        let grid = pane.read(app).last_bounds.unwrap();
        assert_eq!(pill.size.height, px(24.));
        assert!(pill.top() > start.y && pill.bottom() <= grid.bottom());
        assert!(pill.left() >= grid.left() && pill.right() <= grid.right());
        assert!(pane.read(app).focus_handle.is_focused(window));
        // Neither changing output nor a later clipboard write can substitute
        // text for what the user actually highlighted.
        app.write_to_clipboard(ClipboardItem::new_string("new".into()));
        pane.update(app, |view, _| view.engine.feed(b"\x1b[Hreplaced!!"));
        assert!(events.is_empty());
        window.click("terminal-ask-ai", app);
        window.render_frame(app);
        assert!(window.find_all("terminal-ask-ai").is_empty());
        assert_eq!(clipboard(app), "new");
        assert!(pane.read(app).focus_handle.is_focused(window));
    });
    cx.run_until_parked();
    assert_eq!(
        events.try_recv().unwrap(),
        ("session".into(), "alpha beta".into())
    );
    assert!(events.is_empty());
    assert!(transport.0.lock().unwrap().is_empty());
}

#[gpui_kit::test]
fn selection_shortcut_accepts_a_short_drag_without_showing_the_pill(cx: &mut TestAppContext) {
    let (pane, transport, cx) = terminal(cx);
    let events = observe_ask_ai(&pane, cx);
    let chord = if cfg!(target_os = "macos") {
        "cmd-shift-l"
    } else {
        "ctrl-shift-l"
    };
    cx.update(|window, app| {
        app.bind_keys([KeyBinding::new(
            chord,
            crate::app::AskWithSelection,
            Some(TERMINAL_KEY_CONTEXT),
        )]);
        let start = cell(pane.read(app), 0, 1);
        let end = cell(pane.read(app), 3, 1);
        window.drag(start, end, app);
        window.render_frame(app);
        assert!(window.find_all("terminal-ask-ai").is_empty());
        window.press(chord, app);
    });
    cx.run_until_parked();
    assert_eq!(
        events.try_recv().unwrap(),
        ("session".into(), "中文".into())
    );
    assert!(events.is_empty());
    assert!(transport.0.lock().unwrap().is_empty());
}

#[gpui_kit::test]
fn selection_pill_hides_on_scroll_outside_click_typing_and_right_click(cx: &mut TestAppContext) {
    let (pane, transport, cx) = terminal(cx);
    let events = observe_ask_ai(&pane, cx);
    cx.update(|window, app| {
        let start = cell(pane.read(app), 8, 0);
        let end = cell(pane.read(app), 3, 1);
        for gesture in 0..4 {
            window.drag(start, end, app);
            window.render_frame(app);
            let pill = window.find("terminal-ask-ai").bounds();
            match gesture {
                0 => window.scroll(
                    "terminal-ask-ai",
                    gpui_kit::ScrollDelta::Lines(point(0., 1.)),
                    app,
                ),
                1 => {
                    window.pointer_down(start, MouseButton::Left, app);
                    window.pointer_up(start, MouseButton::Left, app);
                }
                2 => window.input("x", app),
                _ => {
                    app.write_to_clipboard(ClipboardItem::new_string("paste".into()));
                    window.pointer_down(pill.center(), MouseButton::Right, app);
                    window.pointer_up(pill.center(), MouseButton::Right, app);
                }
            }
            window.render_frame(app);
            assert!(
                window.find_all("terminal-ask-ai").is_empty(),
                "gesture {gesture}"
            );
        }
    });
    cx.run_until_parked();
    assert!(events.is_empty());
    assert_eq!(
        *transport.0.lock().unwrap(),
        [b"x".to_vec(), b"paste".to_vec()]
    );
}

#[gpui_kit::test]
fn scrolling_over_selection_pill_moves_terminal_history_once(cx: &mut TestAppContext) {
    let (pane, _, cx) = terminal(cx);
    cx.update(|window, app| {
        pane.update(app, |view, cx| {
            let lines = "history line\r\n".repeat(view.engine.rows() + 5);
            view.engine.feed(lines.as_bytes());
            cx.notify();
        });
        window.drag(cell(pane.read(app), 0, 0), cell(pane.read(app), 9, 0), app);
        window.render_frame(app);
        assert_eq!(pane.read(app).engine.scroll_position().0, 0);
        window.scroll(
            "terminal-ask-ai",
            gpui_kit::ScrollDelta::Lines(point(0., 1.)),
            app,
        );
        assert!(window.find_all("terminal-ask-ai").is_empty());
        assert_eq!(pane.read(app).engine.scroll_position().0, 1);
    });
}

#[gpui_kit::test]
fn double_click_long_word_and_blank_or_single_character_drags_only_copy(cx: &mut TestAppContext) {
    let (pane, _, cx) = terminal(cx);
    cx.update(|window, app| {
        pane.update(app, |view, _| view.engine.feed(b"\x1b[Habcdefghij"));
        let at = cell(pane.read(app), 4, 0);
        window.dispatch_event(
            MouseDownEvent {
                position: at,
                button: MouseButton::Left,
                click_count: 2,
                modifiers: Default::default(),
                first_mouse: false,
            }
            .to_platform_input(),
            app,
        );
        window.pointer_up(at, MouseButton::Left, app);
        assert_eq!(clipboard(app), "abcdefghij");
        assert!(pane.read(app).selection_offer.is_none());
        window.drag(cell(pane.read(app), 15, 0), cell(pane.read(app), 0, 1), app);
        assert!(pane.read(app).selection_offer.is_none());
        window.drag(cell(pane.read(app), 0, 2), cell(pane.read(app), 8, 3), app);
        assert!(pane.read(app).selection_offer.is_none());
        window.drag(cell(pane.read(app), 0, 0), cell(pane.read(app), 7, 0), app);
        assert_eq!(pane.read(app).selection_offer.as_deref(), Some("abcdefgh"));
    });
}

#[gpui_kit::test]
fn selection_copies_on_release_and_one_right_click_pastes_once(cx: &mut TestAppContext) {
    let (pane, transport, cx) = terminal(cx);
    cx.update(|window, app| {
        let start = cell(pane.read(app), 0, 0);
        let end = cell(pane.read(app), 4, 0);
        window.pointer_down(start, MouseButton::Left, app);
        window.pointer_move(end, Some(MouseButton::Left), app);
        assert_eq!(clipboard(app), "untouched");
        window.pointer_up(end, MouseButton::Left, app);
        assert_eq!(clipboard(app), "alpha");
        assert!(pane.read(app).selection.is_some());
        window.pointer_down(end, MouseButton::Right, app);
        window.pointer_up(end, MouseButton::Right, app);
        assert_eq!(*transport.0.lock().unwrap(), [b"alpha".to_vec()]);
        assert!(pane.read(app).selection.is_none());
    });
}

#[gpui_kit::test]
fn simple_click_leaves_clipboard_alone_and_fast_reverse_drag_copies(cx: &mut TestAppContext) {
    let (pane, _, cx) = terminal(cx);
    cx.update(|window, app| {
        let start = cell(pane.read(app), 0, 1);
        let end = cell(pane.read(app), 3, 1);
        window.pointer_down(start, MouseButton::Left, app);
        window.pointer_up(start, MouseButton::Left, app);
        assert_eq!(clipboard(app), "untouched");
        window.pointer_down(end, MouseButton::Left, app);
        // The platform can coalesce a fast drag into just down and up.
        window.pointer_up(start, MouseButton::Left, app);
        assert_eq!(clipboard(app), "中文");
    });
}

#[gpui_kit::test]
fn double_click_copies_the_word_and_right_click_respects_bracketed_paste(cx: &mut TestAppContext) {
    let (pane, transport, cx) = terminal(cx);
    cx.update(|window, app| {
        let at = cell(pane.read(app), 7, 0);
        window.dispatch_event(
            MouseDownEvent {
                position: at,
                button: MouseButton::Left,
                click_count: 2,
                modifiers: Default::default(),
                first_mouse: false,
            }
            .to_platform_input(),
            app,
        );
        window.pointer_up(at, MouseButton::Left, app);
        assert_eq!(clipboard(app), "beta");
        window.pointer_down(at, MouseButton::Left, app);
        window.pointer_up(at, MouseButton::Left, app);
        pane.update(app, |view, _| view.engine.feed(b"\x1b[?2004h"));
        app.write_to_clipboard(ClipboardItem::new_string("aa\r\nbb".into()));
        window.pointer_down(at, MouseButton::Right, app);
        window.pointer_up(at, MouseButton::Right, app);
        assert_eq!(
            *transport.0.lock().unwrap(),
            [b"\x1b[200~aa\rbb\x1b[201~".to_vec()]
        );
    });
}

#[gpui_kit::test]
fn latest_clipboard_wins_over_a_stale_highlight_and_padding_accepts_paste(cx: &mut TestAppContext) {
    let (pane, transport, cx) = terminal(cx);
    cx.update(|window, app| {
        let start = cell(pane.read(app), 0, 0);
        let end = cell(pane.read(app), 4, 0);
        window.pointer_down(start, MouseButton::Left, app);
        window.pointer_up(end, MouseButton::Left, app);
        assert_eq!(clipboard(app), "alpha");
        app.write_to_clipboard(ClipboardItem::new_string("new".into()));
        pane.update(app, |view, _| view.engine.feed(b"\x1b[Hother"));
        let pad = point(px(3.), start.y);
        window.pointer_down(pad, MouseButton::Right, app);
        window.pointer_up(pad, MouseButton::Right, app);
        window.pointer_down(end, MouseButton::Right, app);
        window.pointer_up(end, MouseButton::Right, app);
        assert_eq!(clipboard(app), "new");
        assert_eq!(
            *transport.0.lock().unwrap(),
            [b"new".to_vec(), b"new".to_vec()]
        );
    });
}

#[gpui_kit::test]
fn release_outside_copies_once_and_blank_selection_does_not_erase_it(cx: &mut TestAppContext) {
    let (pane, _, cx) = terminal(cx);
    cx.update(|window, app| {
        let start = cell(pane.read(app), 6, 0);
        let outside = point(
            pane.read(app).last_bounds.unwrap().right() + px(40.),
            start.y,
        );
        window.pointer_down(start, MouseButton::Left, app);
        window.pointer_up(outside, MouseButton::Left, app);
        assert_eq!(clipboard(app), "beta");
        let empty = cell(pane.read(app), 0, 2);
        let next = cell(pane.read(app), 8, 3);
        window.pointer_down(empty, MouseButton::Left, app);
        window.pointer_up(next, MouseButton::Left, app);
        assert_eq!(clipboard(app), "beta");
    });
}

#[gpui_kit::test]
fn right_click_skips_the_scrollbar_and_disconnected_sessions(cx: &mut TestAppContext) {
    let (pane, transport, cx) = terminal(cx);
    cx.update(|window, app| {
        let at = cell(pane.read(app), 2, 0);
        let track = point(pane.read(app).last_bounds.unwrap().right() + px(4.), at.y);
        window.pointer_down(track, MouseButton::Right, app);
        window.pointer_up(track, MouseButton::Right, app);
        pane.update(app, |view, _| view.status = TerminalSessionStatus::Closed);
        window.pointer_down(at, MouseButton::Right, app);
        window.pointer_up(at, MouseButton::Right, app);
        assert!(transport.0.lock().unwrap().is_empty());
        assert_eq!(clipboard(app), "untouched");
    });
}

#[gpui_kit::test]
fn right_click_focuses_the_target_pane_and_never_writes_to_its_sibling(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let left = Arc::new(TestTransport::default());
    let right = Arc::new(TestTransport::default());
    struct Split([Entity<TerminalView>; 2]);
    impl Render for Split {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().size_full().flex().children(
                self.0
                    .iter()
                    .map(|pane| div().flex_1().min_w_0().h_full().child(pane.clone())),
            )
        }
    }
    let (split, cx) = cx.add_window_view(|_, cx| {
        Split(
            [("one", left.clone()), ("two", right.clone())].map(|(id, transport)| {
                cx.new(|cx| {
                    let mut pane = TerminalView::new(
                        id.into(),
                        id.into(),
                        "host",
                        Some("profile".into()),
                        transport,
                        ThemeSkin::Graphite,
                        14.0,
                        cx,
                    );
                    pane.status = TerminalSessionStatus::Active;
                    pane
                })
            }),
        )
    });
    cx.update(|window, app| {
        window.render_frame(app);
        let [first, second] = split.read(app).0.clone();
        window.focus(&first.read(app).focus_handle.clone(), app);
        app.write_to_clipboard(ClipboardItem::new_string("hello".into()));
        let target = cell(second.read(app), 2, 0);
        window.pointer_down(target, MouseButton::Right, app);
        window.pointer_up(target, MouseButton::Right, app);
        assert!(second.read(app).focus_handle.is_focused(window));
        assert!(left.0.lock().unwrap().is_empty());
        assert_eq!(*right.0.lock().unwrap(), [b"hello".to_vec()]);
    });
}

#[gpui_kit::test]
fn copy_on_select_and_selection_ask_ai_are_independent(cx: &mut TestAppContext) {
    let (pane, _, cx) = terminal(cx);
    cx.update(|window, app| {
        pane.update(app, |view, cx| {
            view.apply_preferences(
                TerminalPreferences {
                    copy_on_select: false,
                    selection_ask_ai: true,
                    ..TerminalPreferences::default()
                },
                cx,
            );
        });
        window.drag(cell(pane.read(app), 0, 0), cell(pane.read(app), 9, 0), app);
        window.render_frame(app);
        assert_eq!(clipboard(app), "untouched");
        assert!(window.find("terminal-ask-ai").visible());

        pane.update(app, |view, cx| {
            view.apply_preferences(
                TerminalPreferences {
                    copy_on_select: true,
                    selection_ask_ai: false,
                    ..TerminalPreferences::default()
                },
                cx,
            );
        });
        window.drag(cell(pane.read(app), 0, 0), cell(pane.read(app), 9, 0), app);
        window.render_frame(app);
        assert_eq!(clipboard(app), "alpha beta");
        assert!(window.find_all("terminal-ask-ai").is_empty());
    });
}

#[gpui_kit::test]
fn right_click_none_and_menu_avoid_accidental_paste(cx: &mut TestAppContext) {
    let (pane, transport, cx) = terminal(cx);
    cx.update(|window, app| {
        app.write_to_clipboard(ClipboardItem::new_string("danger".into()));
        pane.update(app, |view, cx| {
            view.apply_preferences(
                TerminalPreferences {
                    right_click_action: kun_proto::TerminalRightClickAction::None,
                    ..TerminalPreferences::default()
                },
                cx,
            );
        });
        window.render_frame(app);
        let at = cell(pane.read(app), 2, 0);
        window.pointer_down(at, MouseButton::Right, app);
        window.pointer_up(at, MouseButton::Right, app);
        assert!(transport.0.lock().unwrap().is_empty());

        pane.update(app, |view, cx| {
            view.apply_preferences(
                TerminalPreferences {
                    right_click_action: kun_proto::TerminalRightClickAction::Menu,
                    ..TerminalPreferences::default()
                },
                cx,
            );
        });
        window.render_frame(app);
    });
    let at = cx.update(|_, app| cell(pane.read(app), 2, 0));
    cx.simulate_mouse_down(at, MouseButton::Right, Default::default());
    cx.simulate_mouse_up(at, MouseButton::Right, Default::default());
    cx.run_until_parked();
    cx.update(|window, app| {
        window.render_frame(app);
        assert!(transport.0.lock().unwrap().is_empty());
        assert!(window.find("popup-menu").visible());
    });
}

#[gpui_kit::test]
fn multiline_paste_confirmation_and_theme_and_visual_bell_work(cx: &mut TestAppContext) {
    let (pane, transport, cx) = terminal(cx);
    cx.update(|window, app| {
        pane.update(app, |view, cx| {
            view.apply_preferences(
                TerminalPreferences {
                    confirm_multiline_paste: true,
                    theme: "tokyo-night".into(),
                    bell: kun_proto::TerminalBellMode::Visual,
                    ..TerminalPreferences::default()
                },
                cx,
            );
            assert_eq!(
                view.palette(),
                KunTheme::for_skin(ThemeSkin::TokyoNight).terminal
            );
            view.engine.feed(b"\x07");
            assert!(view.engine.take_bell());
            view.trigger_bell(cx);
            assert!(view.bell_flash.is_some());
        });

        app.write_to_clipboard(ClipboardItem::new_string("single".into()));
        pane.update(app, |view, cx| view.paste_clipboard(window, cx));
        assert_eq!(*transport.0.lock().unwrap(), [b"single".to_vec()]);
        transport.0.lock().unwrap().clear();

        app.write_to_clipboard(ClipboardItem::new_string(format!("{}\necho 2", "a".repeat(61))));
        window.focus(&pane.read(app).focus_handle.clone(), app);
        pane.update(app, |view, cx| view.paste_clipboard(window, cx));
    });
    let (_, preview) = cx.pending_confirm().unwrap();
    assert!(preview.contains(&format!("{}…\necho 2", "a".repeat(60))));
    cx.answer_confirm(false);
    cx.run_until_parked();
    cx.update(|window, app| assert!(pane.read(app).focus_handle.is_focused(window)));
    assert!(transport.0.lock().unwrap().is_empty());

    cx.update(|window, app| {
        app.write_to_clipboard(ClipboardItem::new_string("echo 1\necho 2".into()));
        pane.update(app, |view, cx| view.paste_clipboard(window, cx));
    });
    cx.answer_confirm(true);
    cx.run_until_parked();
    assert_eq!(*transport.0.lock().unwrap(), [b"echo 1\recho 2".to_vec()]);
}
