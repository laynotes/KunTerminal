use std::time::Duration;

use gpui_kit::assets::IconName;
use gpui_kit::base::{animation::EffectTransition, motion};
use gpui_kit::component::button::{Button, ButtonCustomVariant, ButtonVariants};
use gpui_kit::component::{Icon, Sizable};
use gpui_kit::{
    AnyElement, App, Div, ElementId, FontWeight, Hsla, SharedString, Window, div, prelude::*, px,
};

use crate::theme::KunTheme;

pub(crate) fn enter_dialog(element: impl IntoElement + Styled + 'static, cx: &App) -> AnyElement {
    if cx.reduce_motion() {
        return element.into_any_element();
    }
    EffectTransition::new(Duration::from_millis(240))
        .slide_y(px(10.0), px(0.0))
        .fade(0.0, 1.0)
        .apply(element, "dialog-enter")
        .into_any_element()
}

pub(crate) fn enter_panel(element: impl IntoElement + Styled + 'static, cx: &App) -> AnyElement {
    if cx.reduce_motion() {
        return element.into_any_element();
    }
    EffectTransition::new(Duration::from_millis(160))
        .slide_x(px(8.0), px(0.0))
        .fade(0.35, 1.0)
        .apply(element, "panel-enter")
        .into_any_element()
}

/// Keep the hit area fixed while interpolating the icon and background.
pub(crate) fn toolbar_icon(
    mut button: Button,
    theme: &KunTheme,
    highlight: Hsla,
    window: &mut Window,
    cx: &mut App,
) -> Button {
    let Some(id) = button.interactivity().element_id.clone() else {
        return button;
    };
    let (hovered, amount) = window.with_id(id, |window| {
        let hovered = window.use_state(cx, |_, _| false);
        let amount = motion::transition(
            "toolbar-hover",
            if *hovered.read(cx) { 1.0_f32 } else { 0.0 },
            motion::Transition::new(Duration::from_millis(140)),
            window,
            cx,
        );
        (hovered, amount)
    });
    let bg = theme.surface_hover.opacity(amount);
    let fg = theme.secondary_text().blend(highlight.opacity(amount));
    button
        .cursor_pointer()
        .custom(
            ButtonCustomVariant::new(cx)
                .foreground(fg)
                .hover(bg)
                .active(theme.primary_soft),
        )
        .bg(bg)
        .on_hover(move |over, _, cx| {
            hovered.update(cx, |hovered, cx| {
                *hovered = *over;
                cx.notify();
            });
        })
}

pub(crate) fn icon_button(id: impl Into<ElementId>, icon: IconName, label: &'static str) -> Button {
    Button::new(id)
        .ghost()
        .small()
        .w(px(28.0))
        .h(px(28.0))
        .rounded(px(6.0))
        .icon(icon)
        .tooltip(label)
        .tooltip_show_delay(Duration::from_millis(300))
        .accessibility_label(label)
}

pub(crate) fn action_button(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Button {
    compact_button(id, label)
        .xsmall()
        .h(px(34.0))
        .min_w(px(76.0))
        .px(px(13.0))
        .font_weight(FontWeight::BOLD)
}

pub(crate) fn compact_button(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Button {
    Button::new(id)
        .small()
        .h(px(28.0))
        .rounded(px(6.0))
        .font_weight(FontWeight::SEMIBOLD)
        .label(label)
}

pub(crate) fn list_button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    icon: Option<IconName>,
) -> Button {
    let label = label.into();
    Button::new(id)
        .outline()
        .small()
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
        )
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
