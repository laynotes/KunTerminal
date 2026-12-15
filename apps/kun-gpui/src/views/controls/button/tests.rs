use super::*;
use crate::views::controls::action_button;
use gpui_kit::assets::IconName;
use gpui_kit::test::{TestEventExt, TestWindowExt};
use gpui_kit::{Context, Render, TestAppContext, VisualTestContext, div, point, px};

#[derive(Default)]
struct Panel {
    clicks: usize,
    disabled: bool,
    loading: bool,
}

impl Render for Panel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .flex()
            .items_start()
            .p_4()
            .tab_group()
            .child(
                action_button("save", "Save")
                    .primary()
                    .disabled(self.disabled)
                    .loading(self.loading)
                    .on_click(cx.listener(|view, _, _, _| view.clicks += 1)),
            )
    }
}

fn draw(cx: &mut VisualTestContext) {
    cx.update(|window, app| window.render_frame(app));
}

fn current_color(cx: &mut VisualTestContext) -> Hsla {
    cx.update(|window, _| {
        let bounds = window.find("save").bounds();
        window
            .painted_quads()
            .iter()
            .find(|quad| quad.bounds == bounds.scale(window.scale_factor()))
            .and_then(|quad| quad.background.as_solid())
            .expect("button surface")
    })
}

#[gpui_kit::test]
fn pointer_feedback_interpolates_without_moving_or_delaying_clicks(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (panel, cx) = cx.add_window_view(|_, _| Panel::default());
    cx.update(|window, _| window.activate_window());
    cx.run_until_parked();
    draw(cx);
    cx.update(|window, app| {
        assert!(window.is_window_active());
        app.set_reduce_motion(false);
        window.render_frame(app);
    });
    let bounds = cx.update(|window, _| window.find("save").bounds());
    let rest = current_color(cx);
    cx.update(|window, app| window.hover("save", app));
    draw(cx);
    cx.executor().advance_clock(Duration::from_millis(40));
    draw(cx);
    let between = current_color(cx);
    cx.executor().advance_clock(Duration::from_millis(150));
    draw(cx);
    let over = current_color(cx);
    assert_ne!(rest, over);
    assert_ne!(between, rest);
    assert_ne!(between, over);
    cx.update(|window, app| window.pointer_down(bounds.center(), MouseButton::Left, app));
    draw(cx);
    cx.executor().advance_clock(Duration::from_millis(80));
    draw(cx);
    assert_ne!(current_color(cx), over);
    cx.update(|window, app| {
        assert_eq!(bounds, window.find("save").bounds());
        window.pointer_up(bounds.center(), MouseButton::Left, app);
        assert_eq!(panel.read(app).clicks, 1);
        window.click("save", app);
        assert_eq!(panel.read(app).clicks, 2);
    });
    draw(cx);
    cx.executor().advance_clock(Duration::from_millis(150));
    draw(cx);
    assert_eq!(current_color(cx), over);
    cx.update(|window, app| window.pointer_move(point(px(1.), px(1.)), None, app));
    draw(cx);
    cx.executor().advance_clock(Duration::from_millis(200));
    draw(cx);
    assert_eq!(current_color(cx), rest);
}

#[gpui_kit::test]
fn release_outside_disabled_and_loading_do_not_trigger_actions(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (panel, cx) = cx.add_window_view(|_, _| Panel::default());
    cx.update(|window, _| window.activate_window());
    cx.run_until_parked();
    draw(cx);
    let rest = current_color(cx);
    cx.update(|window, app| {
        app.set_reduce_motion(true);
        window.render_frame(app);
        let at = window.find("save").bounds().center();
        window.pointer_move(at, None, app);
        window.pointer_down(at, MouseButton::Left, app);
        let outside = point(px(1.), px(1.));
        window.pointer_move(outside, Some(MouseButton::Left), app);
        window.pointer_up(outside, MouseButton::Left, app);
        assert_eq!(panel.read(app).clicks, 0);
    });
    draw(cx);
    assert_eq!(current_color(cx), rest);
    cx.update(|window, app| {
        for (disabled, loading) in [(true, false), (false, true)] {
            panel.update(app, |panel, cx| {
                panel.disabled = disabled;
                panel.loading = loading;
                cx.notify();
            });
            window.render_frame(app);
            window.click("save", app);
            assert_eq!(panel.read(app).clicks, 0);
        }
    });
    draw(cx);
}

#[gpui_kit::test]
fn keyboard_and_reduced_motion_keep_the_same_button_behavior(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (panel, cx) = cx.add_window_view(|_, _| Panel::default());
    cx.update(|window, _| window.activate_window());
    cx.run_until_parked();
    cx.update(|window, app| {
        app.set_reduce_motion(true);
        window.render_frame(app);
        window.hover("save", app);
    });
    draw(cx);
    let hover = current_color(cx);
    assert_eq!(hover, cx.update(|_, app| app.theme().button_primary_hover));
    cx.executor().advance_clock(Duration::from_millis(200));
    draw(cx);
    assert_eq!(current_color(cx), hover);
    cx.update(|window, app| {
        assert_eq!(window.find("save").role(), Some(gpui_kit::Role::Button));
        window.focus_next(app);
        window.render_frame(app);
        assert_eq!(window.find("save").focused(), Some(true));
        window.press("enter", app);
        window.press("space", app);
        assert_eq!(panel.read(app).clicks, 2);
    });
    assert_eq!(Phase::Press.target().icon_scale(true), 1.0);
    assert!(Phase::Press.target().icon_scale(false) < 1.0);
    assert_eq!(Phase::Hover.target().icon_scale(false), 1.0);
}

struct Rows;

impl Render for Rows {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .flex()
            .flex_col()
            .items_start()
            .gap_2()
            .p_4()
            .children(["alice", "bob"].map(|name| {
                div()
                    .id(name)
                    .child(action_button("connect", name).primary())
            }))
    }
}

#[gpui_kit::test]
fn repeated_row_actions_have_independent_transitions(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (_, cx) = cx.add_window_view(|_, _| Rows);
    cx.update(|window, _| window.activate_window());
    cx.run_until_parked();
    draw(cx);
    cx.update(|window, app| {
        let rows = window.find_all("connect");
        assert_eq!(rows.len(), 2);
        window.pointer_move(rows[0].bounds().center(), None, app);
    });
    draw(cx);
    cx.executor().advance_clock(Duration::from_millis(180));
    draw(cx);
    cx.update(|window, _| {
        let background = |bounds| {
            window
                .painted_quads()
                .into_iter()
                .find(|quad| quad.bounds == bounds)
                .unwrap()
                .background
        };
        let rows = window.find_all("connect");
        let first = background(rows[0].bounds().scale(window.scale_factor()));
        let second = background(rows[1].bounds().scale(window.scale_factor()));
        assert_ne!(first, second);
    });
}

#[gpui_kit::test]
fn outline_ghost_icon_button_draws_border_and_selected_keeps_clicking(cx: &mut TestAppContext) {
    use crate::views::controls::icon_button;

    struct Toolbar {
        clicks: usize,
        selected: bool,
    }

    impl Render for Toolbar {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            div()
                .size_full()
                .flex()
                .gap_2()
                .p_4()
                .child(icon_button("dec", IconName::Minus, "Dec").outline())
                .child(
                    action_button("tab", "Tab")
                        .selected(self.selected)
                        .on_click(cx.listener(|this, _, _, _| this.clicks += 1)),
                )
        }
    }

    cx.update(gpui_kit::init);
    let (toolbar, cx) = cx.add_window_view(|_, _| Toolbar {
        clicks: 0,
        selected: true,
    });
    cx.update(|window, _| window.activate_window());
    cx.run_until_parked();
    draw(cx);

    cx.update(|window, app| {
        let scale = window.scale_factor();
        let bounds = window.find("dec").bounds().scale(scale);
        let expected_border = app.theme().input;
        let quad = window
            .painted_quads()
            .into_iter()
            .find(|quad| quad.bounds == bounds && quad.border_widths.top > px(0.0).scale(scale))
            .expect("outline icon button border quad");
        assert_eq!(quad.border_color, expected_border);

        window.click("tab", app);
        assert_eq!(toolbar.read(app).clicks, 1);
    });
    assert!((Phase::Press.target().icon_scale(false) - 0.95).abs() < 1e-5);
}
