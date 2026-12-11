use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::{Icon, Sizable};
use gpui_kit::{Div, ElementId, SharedString, div, prelude::*, px};

use crate::theme::KunTheme;

pub(crate) fn icon_button(id: impl Into<ElementId>, icon: IconName, label: &'static str) -> Button {
    Button::new(id)
        .ghost()
        .small()
        .size(px(26.0))
        .rounded(px(5.0))
        .icon(icon)
        .tooltip(label)
        .accessibility_label(label)
}

pub(crate) fn compact_button(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Button {
    Button::new(id)
        .small()
        .h(px(28.0))
        .rounded(px(5.0))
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
        .rounded(px(5.0))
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
