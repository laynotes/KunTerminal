mod button;

pub(crate) use button::Button;

use std::time::Duration;

use gpui_kit::assets::IconName;
use gpui_kit::base::{Checkbox, CheckboxState};
use gpui_kit::component::button::{Button as NativeButton, ButtonVariants};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::{ActiveTheme, Icon, Selectable, Sizable};
use gpui_kit::{
    Animation, AnimationExt, AnyElement, App, AvailableSpace, BoxShadow, Div, ElementId,
    FontWeight, Hsla, Pixels, SharedString, Styled, div, hsla, prelude::*, px, size,
};

use crate::brand::Brand;
use crate::theme::{KunTheme, ThemeMode};

pub(crate) fn styled_checkbox(
    id: impl Into<ElementId>,
    state: CheckboxState,
    disabled: bool,
    theme: &KunTheme,
) -> Checkbox {
    let checked = state != CheckboxState::Unchecked;
    Checkbox::new(id)
        .state(state)
        .disabled(disabled)
        .flex()
        .items_center()
        .rounded(px(2.0))
        .child(
            div()
                .size(px(13.0))
                .flex_shrink_0()
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(2.0))
                .border_1()
                .border_color(if checked { theme.primary } else { theme.muted })
                .bg(if checked {
                    theme.primary
                } else if theme.mode == ThemeMode::Dark {
                    theme.surface_strong
                } else {
                    theme.surface
                })
                .opacity(if disabled { 0.6 } else { 1.0 })
                .when(checked, |el| {
                    el.child(
                        Icon::new(if state == CheckboxState::Indeterminate {
                            IconName::Minus
                        } else {
                            IconName::Check
                        })
                        .size(px(11.0))
                        .text_color(theme.text_inverse),
                    )
                }),
        )
}

/// Marks resources that can be requested by an external client.
pub(crate) fn mcp_badge(theme: &KunTheme, policy: Option<kun_proto::McpPolicy>) -> Div {
    let open = policy == Some(kun_proto::McpPolicy::Open);
    div()
        .flex_shrink_0()
        .px(px(5.0))
        .py(px(1.0))
        .rounded(px(4.0))
        .text_size(px(10.0))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(if open {
            theme.warning_text()
        } else {
            theme.accent_text()
        })
        .bg(if open {
            theme.warning_soft
        } else {
            theme.primary_soft
        })
        .child(match policy {
            Some(mode) => format!("MCP {}", crate::app::mcp::policy_label(mode)),
            None => "MCP".to_owned(),
        })
}

/// An icon a control can paint: either a bundled Lucide icon or a brand mark.
#[derive(Clone, Copy)]
pub(crate) enum UiIcon {
    Named(IconName),
    Brand(Brand),
}

impl From<IconName> for UiIcon {
    fn from(icon: IconName) -> Self {
        Self::Named(icon)
    }
}

impl From<Brand> for UiIcon {
    fn from(brand: Brand) -> Self {
        Self::Brand(brand)
    }
}

impl UiIcon {
    /// Build the icon for use inside controls, preserving the caller's
    /// foreground for single-color marks while keeping brand accents.
    pub(crate) fn into_icon(self) -> Icon {
        match self {
            Self::Named(icon) => Icon::new(icon),
            Self::Brand(brand) => {
                let icon = Icon::default().data(brand.svg());
                match brand.tint() {
                    Some(color) => icon.text_color(color),
                    None => icon,
                }
            }
        }
    }

    pub(crate) fn with_color(self, color: Hsla) -> Icon {
        match self {
            Self::Named(icon) => Icon::new(icon).text_color(color),
            Self::Brand(brand) => Icon::default()
                .data(brand.svg())
                .text_color(brand.tint().unwrap_or(color)),
        }
    }
}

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
        .with_animation(
            "dialog-enter",
            enter_animation(duration, cx),
            |el, delta| {
                let strength = (delta * delta * delta).clamp(0.0, 1.0);
                let ink = hsla(0.0, 0.0, 0.0, 0.14 * strength);
                el.top(px(8.0 * (1.0 - delta))).opacity(delta).shadow(vec![
                    BoxShadow::new(px(0.0), px(10.0), ink)
                        .blur_radius(px(7.5))
                        .spread_radius(px(-3.0)),
                    BoxShadow::new(px(0.0), px(4.0), ink)
                        .blur_radius(px(3.0))
                        .spread_radius(px(-4.0)),
                ])
            },
        )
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

fn enter_popover_offset(
    element: impl IntoElement + Styled + 'static,
    id: impl Into<ElementId>,
    offset_y: f32,
    cx: &App,
) -> AnyElement {
    if cx.reduce_motion() {
        return element.into_any_element();
    }
    element
        .with_animation(
            id,
            enter_animation(Duration::from_millis(140), cx),
            move |el, delta| el.top(px(offset_y * (1.0 - delta))).opacity(delta),
        )
        .into_any_element()
}

pub(crate) fn enter_popover(
    element: impl IntoElement + Styled + 'static,
    id: impl Into<ElementId>,
    cx: &App,
) -> AnyElement {
    enter_popover_offset(element, id, -6.0, cx)
}

pub(crate) fn enter_popover_above(
    element: impl IntoElement + Styled + 'static,
    id: impl Into<ElementId>,
    cx: &App,
) -> AnyElement {
    enter_popover_offset(element, id, 6.0, cx)
}

fn enter_floating_popover_offset(
    element: impl IntoElement + Styled + 'static,
    id: impl Into<ElementId>,
    offset_y: f32,
    cx: &App,
) -> AnyElement {
    if cx.reduce_motion() {
        return element.shadow_lg().into_any_element();
    }
    element
        .with_animation(
            id,
            enter_animation(Duration::from_millis(140), cx),
            move |el, delta| {
                let strength = (delta * delta * delta).clamp(0.0, 1.0);
                let ink = hsla(0.0, 0.0, 0.0, 0.14 * strength);
                el.top(px(offset_y * (1.0 - delta)))
                    .opacity(delta)
                    .shadow(vec![
                        BoxShadow::new(px(0.0), px(10.0), ink)
                            .blur_radius(px(14.0))
                            .spread_radius(px(-3.0)),
                        BoxShadow::new(px(0.0), px(4.0), ink)
                            .blur_radius(px(6.0))
                            .spread_radius(px(-2.0)),
                    ])
            },
        )
        .into_any_element()
}

pub(crate) fn enter_floating_popover(
    element: impl IntoElement + Styled + 'static,
    id: impl Into<ElementId>,
    cx: &App,
) -> AnyElement {
    enter_floating_popover_offset(element, id, -6.0, cx)
}

pub(crate) fn enter_floating_popover_above(
    element: impl IntoElement + Styled + 'static,
    id: impl Into<ElementId>,
    cx: &App,
) -> AnyElement {
    enter_floating_popover_offset(element, id, 6.0, cx)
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
    icon: impl Into<UiIcon>,
    label: impl Into<SharedString>,
) -> Button {
    let label = label.into();
    Button::new(
        NativeButton::new(id)
            .xsmall()
            .w(px(24.0))
            .h(px(24.0))
            .rounded(px(5.0))
            .tooltip(label.clone())
            .tooltip_show_delay(Duration::from_millis(300))
            .accessibility_label(label),
    )
    .icon(icon)
    .ghost()
}

pub(crate) fn icon_button(
    id: impl Into<ElementId>,
    icon: impl Into<UiIcon>,
    label: &'static str,
) -> Button {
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

pub(crate) fn micro_button(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Button {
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
    icon: Option<impl Into<UiIcon>>,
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
                        el.child(icon.into().into_icon().size(px(14.0)).flex_shrink_0())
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

pub(crate) fn icon_tile(theme: &KunTheme, icon: impl Into<UiIcon>) -> Div {
    div()
        .size(px(28.0))
        .flex_shrink_0()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(6.0))
        .bg(theme.primary_soft)
        .child(
            icon.into()
                .with_color(theme.accent_text())
                .size(px(15.0))
                .into_any_element(),
        )
}

/// A flexible icon-only button used by composite toolbars and popovers.
pub(crate) fn brand_icon(brand: Brand, size: Pixels, theme: &KunTheme) -> Icon {
    let icon = UiIcon::Brand(brand).into_icon().size(size);
    match brand.tint() {
        Some(_) => icon,
        None => icon.text_color(theme.text),
    }
}

pub(crate) fn custom_brand_initial(name: &str) -> Option<String> {
    let trimmed = name.trim();
    if trimmed.is_empty()
        || trimmed.eq_ignore_ascii_case("custom")
        || trimmed == "自定义"
    {
        return None;
    }
    let ch = trimmed
        .chars()
        .find(|c| c.is_alphanumeric())
        .or_else(|| trimmed.chars().next())?;
    Some(ch.to_uppercase().collect())
}

pub(crate) fn provider_mark(
    brand: Brand,
    name: &str,
    size: Pixels,
    theme: &KunTheme,
) -> AnyElement {
    if brand == Brand::Custom
        && let Some(initial) = custom_brand_initial(name)
    {
        let raw = f32::from(size);
        let radius = (raw * 0.28).clamp(3.0, 6.0);
        let font = (raw * 0.60).clamp(9.0, 14.0);
        return div()
            .flex_shrink_0()
            .size(size)
            .rounded(px(radius))
            .bg(theme.primary_soft)
            .border_1()
            .border_color(theme.primary.opacity(0.28))
            .flex()
            .items_center()
            .justify_center()
            .text_size(px(font))
            .line_height(size)
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(theme.accent_text())
            .child(initial)
            .into_any_element();
    }
    brand_icon(brand, size, theme)
        .flex_shrink_0()
        .into_any_element()
}

fn styled_toast(
    message: impl Into<SharedString>,
    icon: IconName,
    accent: Hsla,
    border: Hsla,
) -> Notification {
    let message = message.into();
    let padding = px(11.0);
    Notification::new()
        .max_w_full()
        .mx_auto()
        .py(px(8.0))
        .px(padding)
        .rounded(px(9.0))
        .gap(px(0.0))
        .items_center()
        .border_color(border)
        .content(move |toast, window, cx| {
            let foreground = cx.theme().foreground;
            let content = || {
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .pr(px(16.0))
                    .child(
                        div()
                            .size(px(20.0))
                            .flex_shrink_0()
                            .rounded_full()
                            .bg(accent.opacity(0.14))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(Icon::new(icon).size(px(13.0)).text_color(accent)),
                    )
                    .child(
                        div()
                            .flex_auto()
                            .min_w_0()
                            .whitespace_normal()
                            .text_xs()
                            .line_height(px(16.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(foreground)
                            .child(message.clone()),
                    )
                    .into_any_element()
            };
            // Measure the whole row, including the space reserved for the hover close button.
            let natural = content().layout_as_root(
                size(AvailableSpace::MaxContent, AvailableSpace::MaxContent),
                window,
                cx,
            );
            let width = natural.width + (padding + px(1.0)) * 2.0;
            let margins = &cx.theme().notification.margins;
            let available = window.fully_visible_bounds().size.width - margins.left - margins.right;
            toast.style().size.width = Some(width.min(available.max(px(0.0))).into());
            content()
        })
}

pub(crate) fn notice_notification(message: impl Into<SharedString>, cx: &App) -> Notification {
    let theme = cx.theme();
    styled_toast(message, IconName::CircleCheck, theme.info, theme.border)
}

pub(crate) fn warning_notification(message: impl Into<SharedString>, cx: &App) -> Notification {
    let theme = cx.theme();
    styled_toast(
        message,
        IconName::TriangleAlert,
        theme.warning,
        theme.warning.opacity(0.45),
    )
}

pub(crate) fn error_notification(message: impl Into<SharedString>, cx: &App) -> Notification {
    let theme = cx.theme();
    styled_toast(
        message,
        IconName::CircleAlert,
        theme.danger,
        theme.danger.opacity(0.45),
    )
}

#[cfg(test)]
mod tests {
    use super::custom_brand_initial;

    #[test]
    fn custom_brand_initial_extracts_first_alphanumeric_char() {
        assert_eq!(custom_brand_initial("workbuddy").as_deref(), Some("W"));
        assert_eq!(custom_brand_initial("公司代理").as_deref(), Some("公"));
        assert_eq!(custom_brand_initial("  one-api").as_deref(), Some("O"));
        assert_eq!(custom_brand_initial("自定义"), None);
        assert_eq!(custom_brand_initial("Custom"), None);
        assert_eq!(custom_brand_initial(""), None);
    }
}
