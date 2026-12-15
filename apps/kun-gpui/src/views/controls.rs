mod button;

pub(crate) use button::Button;

use std::time::Duration;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button as NativeButton, ButtonVariants};
use gpui_kit::component::{ActiveTheme, Icon, Selectable, Sizable};
use gpui_kit::{
    Animation, AnimationExt, AnyElement, App, BoxShadow, Div, ElementId, FontWeight, Hsla,
    SharedString, Styled, div, hsla, prelude::*, px,
};

use crate::theme::KunTheme;

fn enter_animation(duration: Duration, cx: &App) -> Animation {
    let easing = cx.theme().motion_tokens().easing_enter.clone();
    Animation::new(duration).with_easing(move |delta| easing.sample(delta).clamp(0.0, 1.0))
}

pub(crate) fn enter_backdrop(
    element: impl IntoElement + Styled + 'static,
    id: impl Into<ElementId>,
    cx: &App,
) -> AnyElement {
    if cx.reduce_motion() {
        return element.into_any_element();
    }
    let duration = cx.theme().motion_tokens().duration_normal;
    element
        .with_animation(id, enter_animation(duration, cx), |el, delta| {
            el.opacity(delta)
        })
        .into_any_element()
}

pub(crate) fn enter_dialog(element: impl IntoElement + Styled + 'static, cx: &App) -> AnyElement {
    if cx.reduce_motion() {
        return element.shadow_lg().into_any_element();
    }
    let duration = cx.theme().motion_tokens().duration_normal;
    element
        .with_animation("dialog-enter", enter_animation(duration, cx), |el, delta| {
            let strength = (delta * delta * delta).clamp(0.0, 1.0);
            let ink = hsla(0.0, 0.0, 0.0, 0.14 * strength);
            el.top(px(8.0 * (1.0 - delta)))
                .opacity(delta)
                .shadow(vec![
                    BoxShadow::new(px(0.0), px(10.0), ink)
                        .blur_radius(px(7.5))
                        .spread_radius(px(-3.0)),
                    BoxShadow::new(px(0.0), px(4.0), ink)
                        .blur_radius(px(3.0))
                        .spread_radius(px(-4.0)),
                ])
        })
        .into_any_element()
}

pub(crate) fn enter_panel(
    element: impl IntoElement + Styled + 'static,
    id: impl Into<ElementId>,
    cx: &App,
) -> AnyElement {
    if cx.reduce_motion() {
        return element.into_any_element();
    }
    element
        .with_animation(
            id,
            enter_animation(Duration::from_millis(160), cx),
            |el, delta| el.left(px(12.0 * (1.0 - delta))).opacity(delta),
        )
        .into_any_element()
}

pub(crate) fn enter_popover(
    element: impl IntoElement + Styled + 'static,
    id: impl Into<ElementId>,
    cx: &App,
) -> AnyElement {
    if cx.reduce_motion() {
        return element.into_any_element();
    }
    element
        .with_animation(
            id,
            enter_animation(Duration::from_millis(140), cx),
            |el, delta| el.top(px(-6.0 * (1.0 - delta))).opacity(delta),
        )
        .into_any_element()
}

pub(crate) fn enter_feedback(
    element: impl IntoElement + Styled + 'static,
    id: impl Into<ElementId>,
    cx: &App,
) -> AnyElement {
    if cx.reduce_motion() {
        return element.into_any_element();
    }
    element
        .with_animation(
            id,
            enter_animation(Duration::from_millis(140), cx),
            |el, delta| el.top(px(-4.0 * (1.0 - delta))).opacity(delta),
        )
        .into_any_element()
}

pub(crate) fn toolbar_icon(button: Button, theme: &KunTheme, highlight: Hsla) -> Button {
    button
        .text_color(theme.secondary_text())
        .tint(theme.surface_hover, highlight)
}

pub(crate) fn small_icon_button(
    id: impl Into<ElementId>,
    icon: IconName,
    label: &'static str,
) -> Button {
    Button::new(
        NativeButton::new(id)
            .xsmall()
            .w(px(24.0))
            .h(px(24.0))
            .rounded(px(5.0))
            .tooltip(label)
            .tooltip_show_delay(Duration::from_millis(300))
            .accessibility_label(label),
    )
    .icon(icon)
    .ghost()
}

pub(crate) fn icon_button(id: impl Into<ElementId>, icon: IconName, label: &'static str) -> Button {
    Button::new(
        NativeButton::new(id)
            .small()
            .w(px(28.0))
            .h(px(28.0))
            .rounded(px(6.0))
            .tooltip(label)
            .tooltip_show_delay(Duration::from_millis(300))
            .accessibility_label(label),
    )
    .icon(icon)
    .ghost()
}

pub(crate) fn micro_button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
) -> Button {
    Button::new(
        NativeButton::new(id)
            .xsmall()
            .h(px(24.0))
            .px(px(8.0))
            .rounded(px(5.0))
            .font_weight(FontWeight::MEDIUM)
            .label(label),
    )
}

pub(crate) fn compact_button(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Button {
    Button::new(
        NativeButton::new(id)
            .xsmall()
            .h(px(28.0))
            .px(px(10.0))
            .rounded(px(6.0))
            .font_weight(FontWeight::SEMIBOLD)
            .label(label),
    )
}

pub(crate) fn action_button(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Button {
    Button::new(
        NativeButton::new(id)
            .small()
            .h(px(32.0))
            .min_w(px(76.0))
            .px(px(14.0))
            .rounded(px(6.0))
            .font_weight(FontWeight::SEMIBOLD)
            .label(label),
    )
}

pub(crate) fn list_button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    icon: Option<IconName>,
) -> Button {
    let label = label.into();
    Button::new(
        NativeButton::new(id)
            .xsmall()
            .h(px(28.0))
            .rounded(px(6.0))
            .accessibility_label(label.clone())
            .child(
                div()
                    .flex()
                    .items_center()
                    .w_full()
                    .min_w_0()
                    .gap(px(5.0))
                    .when_some(icon, |el, icon| {
                        el.child(Icon::new(icon).size(px(14.0)).flex_shrink_0())
                    })
                    .child(div().min_w_0().truncate().child(label)),
            ),
    )
    .outline()
}

pub(crate) fn toggle_button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    selected: bool,
    theme: &KunTheme,
) -> Button {
    compact_button(id, label)
        .border_1()
        .selected(selected)
        .when(!selected, |el| el.border_color(theme.line))
        .when(selected, |el| {
            el.bg(theme.primary_soft)
                .text_color(theme.accent_text())
                .border_color(theme.primary)
        })
}

pub(crate) fn ghost_toggle_button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    selected: bool,
    theme: &KunTheme,
) -> Button {
    compact_button(id, label)
        .ghost()
        .border_1()
        .selected(selected)
        .when(!selected, |el| el.border_color(gpui_kit::transparent_black()))
        .when(selected, |el| {
            el.bg(theme.primary_soft)
                .text_color(theme.accent_text())
                .border_color(theme.primary)
        })
}

pub(crate) fn icon_tile(theme: &KunTheme, icon: IconName) -> Div {
    div()
        .size(px(28.0))
        .flex_shrink_0()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(6.0))
        .bg(theme.primary_soft)
        .child(
            Icon::new(icon)
                .size(px(15.0))
                .text_color(theme.accent_text()),
        )
}
