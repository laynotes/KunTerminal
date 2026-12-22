//! A window-independent visual preference. No connection fields are changed.
use super::*;
use crate::persistence::{DesktopRuntime, TabColor};
use crate::views::controls::warning_notification;
use gpui_kit::component::WindowExt;

pub(super) fn current(key: &str, cx: &App) -> TabColor {
    cx.try_global::<DesktopRuntime>()
        .map(|rt| rt.group_color(key))
        .unwrap_or_default()
}

pub(crate) fn save(
    old: Option<&str>,
    key: &str,
    choice: Option<TabColor>,
    window: &mut Window,
    cx: &mut App,
) {
    let runtime = cx.global_mut::<DesktopRuntime>();
    if !runtime.record_group_color(old, key, choice) {
        return;
    }
    if let Err(error) = runtime.flush() {
        window.push_notification(
            warning_notification(format!("{} {error}", tr("保存窗口布局失败。")), cx),
            cx,
        );
    }
    cx.refresh_windows();
}

pub(super) fn submenu(
    menu: gpui_kit::component::menu::PopupMenu,
    key: String,
    disabled: bool,
    window: &mut Window,
    cx: &mut Context<gpui_kit::component::menu::PopupMenu>,
) -> gpui_kit::component::menu::PopupMenu {
    let current = current(&key, cx);
    let label = if crate::i18n::english() {
        "Group color"
    } else {
        "分组颜色"
    };
    menu.submenu_with_icon(
        Some(Icon::new(IconName::Palette)),
        label,
        window,
        cx,
        move |sub, _, _| {
            TabColor::COLORS.into_iter().fold(
                sub.check_side(gpui_kit::component::Side::Right),
                |sub, color| {
                    let color_key = key.clone();
                    let icon = match color.color() {
                        Some(c) => Icon::new(IconName::Circle).text_color(c),
                        None => Icon::new(IconName::CircleDashed),
                    };
                    sub.item(
                        PopupMenuItem::new(color.label())
                            .icon(icon)
                            .checked(current == color)
                            .disabled(disabled)
                            .on_click(move |_, window, cx| {
                                save(None, &color_key, Some(color), window, cx);
                            }),
                    )
                },
            )
        },
    )
}

pub(super) fn palette(
    current: TabColor,
    theme: &KunTheme,
    select: impl Fn(TabColor, &mut Window, &mut App) + 'static,
) -> gpui_kit::Div {
    let select = Rc::new(select);
    let label = if crate::i18n::english() {
        "Group color"
    } else {
        "分组颜色"
    };
    div()
        .flex()
        .flex_col()
        .gap(px(5.))
        .text_xs()
        .text_color(theme.secondary_text())
        .child(label)
        .child(
            div().flex().items_center().gap(px(3.)).children(
                TabColor::COLORS
                    .into_iter()
                    .enumerate()
                    .map(|(index, color)| {
                        let name = color.label();
                        let select = select.clone();
                        let swatch = if let Some(tint) = color.color() {
                            div()
                                .size(px(13.))
                                .rounded_full()
                                .bg(tint)
                                .into_any_element()
                        } else {
                            Icon::new(IconName::Eraser).size(px(13.)).into_any_element()
                        };
                        div()
                            .id(("group-color", index))
                            .role(Role::Button)
                            .aria_label(name)
                            .aria_selected(color == current)
                            .tab_index(0)
                            .cursor_pointer()
                            .flex()
                            .items_center()
                            .justify_center()
                            .size(px(24.))
                            .rounded(px(6.))
                            .border_1()
                            .border_color(gpui_kit::transparent_black())
                            .when(color == current, |el| {
                                el.border_color(theme.primary).bg(theme.primary_soft)
                            })
                            .hover(|el| el.bg(theme.surface_hover))
                            .focus_visible(|el| el.border_color(theme.primary))
                            .tooltip(move |window, cx| Tooltip::new(name).build(window, cx))
                            .on_click(move |_, window, cx| {
                                cx.stop_propagation();
                                select(color, window, cx);
                            })
                            .test_support()
                            .child(swatch)
                    }),
            ),
        )
}
