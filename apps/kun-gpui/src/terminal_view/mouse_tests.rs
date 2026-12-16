// GPUI's TestAppContext owns an isolated clipboard. No OS clipboard, PTY or
// SSH connection is used for these pointer sequences.
use std::sync::Mutex;

use super::*;
use gpui_kit::test::{TestEventExt, TestWindowExt};
use gpui_kit::{InputEvent, TestAppContext, VisualTestContext};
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
    let (pane, cx) = cx.add_window_view(|_, cx| {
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
