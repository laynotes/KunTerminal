use std::time::Duration;

use gpui_kit::{Animation, AnimationExt, IntoElement, Role, div, prelude::*, px};

use crate::theme::KunTheme;

fn pulse(phase: f32, index: usize) -> f32 {
    // Each dot settles before the loop wraps. GPUI holds repeating animations
    // at phase zero when reduced motion is enabled, leaving three level dots.
    let t = ((phase - index as f32 * 0.18) / 0.52).clamp(0.0, 1.0);
    (1.0 - (t * std::f32::consts::TAU).cos()) * 0.5
}

pub(super) fn indicator_with_label(
    theme: &KunTheme,
    label: &'static str,
) -> impl IntoElement + use<> {
    let accent = theme.accent_text();
    let dots = div()
        .relative()
        .flex_shrink_0()
        .w(px(20.0))
        .h(px(14.0))
        .with_animation(
            "ai-reply-dots",
            Animation::new(Duration::from_millis(1100))
                .repeat()
                .with_max_fps(24.0),
            move |slot, phase| {
                slot.children((0..3).map(|index| {
                    let level = pulse(phase, index);
                    div()
                        .absolute()
                        .left(px(index as f32 * 8.0))
                        .top(px(6.0 - 3.5 * level))
                        .size(px(4.0))
                        .rounded_full()
                        .bg(accent.opacity(0.45 + 0.55 * level))
                }))
            },
        );

    div()
        .id("ai-reply-waiting")
        .role(Role::Status)
        .aria_label(label)
        .flex_shrink_0()
        .flex()
        .items_center()
        .gap(px(7.0))
        .text_xs()
        .text_color(theme.secondary_text())
        .child(dots)
        .child(label)
}

#[cfg(test)]
pub(super) fn indicator(theme: &KunTheme) -> impl IntoElement + use<> {
    indicator_with_label(theme, crate::i18n::tr("正在生成回复…"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::test::TestWindowExt;
    use gpui_kit::{Context, Render, TestAppContext, VisualTestContext, Window};

    #[test]
    fn dots_peak_in_order_and_settle_at_the_loop_boundary() {
        for (index, peak) in [0.26, 0.44, 0.62].into_iter().enumerate() {
            assert_eq!(pulse(0.0, index), 0.0);
            assert_eq!(pulse(1.0, index), 0.0);
            assert!(pulse(peak, index) > 0.99);
            for other in (0..3).filter(|other| *other != index) {
                assert!(pulse(peak, other) < 0.5);
            }
        }
    }

    struct Waiting;

    impl Render for Waiting {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            indicator(&KunTheme::light())
        }
    }

    fn frame(cx: &mut VisualTestContext) -> Vec<(f32, f32, f32)> {
        cx.update(|window, app| {
            window.render_frame(app);
            let side = px(4.0).scale(window.scale_factor());
            let accent = KunTheme::light().accent_text();
            let mut dots: Vec<_> = window
                .painted_quads()
                .into_iter()
                .filter(|quad| quad.bounds.size.width == side && quad.bounds.size.height == side)
                .filter_map(|quad| {
                    let color = quad.background.as_solid()?;
                    let pos = quad.bounds.origin;
                    (color.h == accent.h).then_some((pos.x.0, pos.y.0, color.a))
                })
                .collect();
            dots.sort_by(|a, b| a.0.total_cmp(&b.0));
            // GPUI paints a rounded quad in pieces with identical bounds and fill.
            dots.dedup();
            dots
        })
    }

    #[gpui_kit::test]
    fn waiting_animates_in_place_and_respects_reduced_motion(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        cx.update(|app| app.set_reduce_motion(false));
        let (_, cx) = cx.add_window_view(|_, _| Waiting);
        let rest = frame(cx);
        assert_eq!(rest.len(), 3);
        cx.executor().advance_clock(Duration::from_millis(286));
        let active = frame(cx);
        assert_eq!(active.len(), 3);
        assert!(active[0].1 < rest[0].1 && active[0].2 > rest[0].2);
        assert!(active.iter().zip(&rest).all(|(a, b)| a.0 == b.0));

        cx.update(|_, app| app.set_reduce_motion(true));
        let still = frame(cx);
        assert_eq!(still.len(), 3);
        assert!(still.iter().all(|dot| dot.1 == still[0].1));
        cx.executor().advance_clock(Duration::from_millis(300));
        assert_eq!(frame(cx), still);
    }
}
