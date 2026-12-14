mod button;

pub(crate) use button::Button;

use std::time::Duration;

use gpui_kit::assets::IconName;
use gpui_kit::base::animation::EffectTransition;
use gpui_kit::component::button::{Button as NativeButton, ButtonVariants};
use gpui_kit::component::{Icon, Sizable};
use gpui_kit::{
    AnyElement, App, Div, ElementId, FontWeight, Hsla, SharedString, div, prelude::*, px,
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

pub(crate) fn toolbar_icon(button: Button, theme: &KunTheme, highlight: Hsla) -> Button {
    button
        .text_color(theme.secondary_text())
        .tint(theme.surface_hover, highlight)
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

pub(crate) fn action_button(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Button {
    compact_button(id, label)
        .xsmall()
        .h(px(34.0))
        .min_w(px(76.0))
        .px(px(13.0))
        .font_weight(FontWeight::BOLD)
}

pub(crate) fn compact_button(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Button {
    Button::new(
        NativeButton::new(id)
            .small()
            .h(px(28.0))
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
            ),
    )
    .outline()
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
