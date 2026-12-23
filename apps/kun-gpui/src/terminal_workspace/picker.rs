use gpui_kit::assets::IconName;
use gpui_kit::base::{Button, Popover, TestSupportExt};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{Icon, Selectable, Sizable};
use gpui_kit::{
    Anchor, AnyElement, Bounds, Context, ElementId, Entity, Focusable, FontWeight, SharedString,
    WeakEntity, Window, div, point, prelude::*, px, size,
};
use kun_layout::SplitDirection;
use kun_proto::Connection;

use crate::app::connections::is_ftp;
use crate::app::{KunTerminalApp, SIDEBAR_WIDTH};
use crate::theme::KunTheme;
use crate::views::connections::marks;
use crate::views::controls::{enter_popover, icon_button, small_icon_button};

use super::TerminalWorkspace;

const MONO_FONT: &str = if cfg!(target_os = "macos") {
    "Menlo"
} else if cfg!(target_os = "windows") {
    "Consolas"
} else {
    "DejaVu Sans Mono"
};

pub(super) fn ordered_profiles(profiles: &[Connection]) -> Vec<&Connection> {
    marks::ordered(profiles)
        .into_iter()
        .filter(|conn| !is_ftp(conn))
        .collect()
}

pub(super) struct TerminalPicker {
    app: WeakEntity<KunTerminalApp>,
    search: Entity<InputState>,
}

impl TerminalPicker {
    pub fn new(
        app: WeakEntity<KunTerminalApp>,
        window: &mut Window,
        cx: &mut Context<TerminalWorkspace>,
    ) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx));
        crate::i18n::placeholder(&search, "搜索服务器、IP、用户名...", window, cx);
        cx.subscribe(&search, |_, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        })
        .detach();
        Self { app, search }
    }

    pub fn render(
        &self,
        has_active_tab: bool,
        theme: &KunTheme,
        window: &Window,
        cx: &Context<TerminalWorkspace>,
    ) -> impl IntoElement {
        let viewport = window.viewport_size();
        let left = px(SIDEBAR_WIDTH + 8.0);
        let available = (viewport.width - left - px(8.0)).max(px(1.0));
        let width = available.min(px(360.0));
        let titlebar = if cfg!(target_os = "macos") && !window.is_fullscreen() {
            38.0
        } else {
            0.0
        };
        let max_height = (viewport.height - px(titlebar + 36.0 + 8.0 + 12.0)).max(px(64.0));
        let focus = self.search.read(cx).focus_handle(cx);
        let search = self.search.clone();
        let reset_search = search.clone();
        let app = self.app.clone();
        let theme = theme.clone();
        let trigger_theme = theme.clone();

        // Anchor to the measured button, not its padded toolbar cell. Align with
        // the button's left edge when it trails a short tab strip, and clamp into
        // the workspace boundary when the button is pinned near the right edge.
        let picker = Popover::new("terminal-picker")
            .anchor(Anchor::TopLeft)
            .boundary(Bounds::new(
                point(left, px(0.0)),
                size(available, viewport.height),
            ))
            .offset(px(8.0))
            .track_focus(&focus)
            .trigger_with(move |open, _, _| {
                icon_button(
                    "new-terminal-tab-btn",
                    IconName::Plus,
                    crate::i18n::tr("连接服务器"),
                )
                .selected(open)
                .tint(trigger_theme.surface_hover, trigger_theme.primary)
                .text_color(if open {
                    trigger_theme.accent_text()
                } else {
                    trigger_theme.secondary_text()
                })
                .when(open, |button| button.bg(trigger_theme.primary_soft))
                .into_any_element()
            })
            .on_open_change(move |open, window, cx| {
                if !open {
                    reset_search.update(cx, |input, cx| input.set_value("", window, cx));
                }
            })
            .content(move |_, _, cx| {
                let query = search.read(cx).value().trim().to_lowercase();
                let choices = app
                    .read_with(cx, |app, cx| {
                        let (profiles, connected, connecting) = app.terminal_picker_profiles(cx);
                        ordered_profiles(profiles)
                            .into_iter()
                            .filter(|conn| {
                                query.is_empty()
                                    || [&conn.name, &conn.host, &conn.username, &conn.group]
                                        .into_iter()
                                        .any(|field| field.to_lowercase().contains(&query))
                            })
                            .map(|conn| {
                                let port = if (1..=65535).contains(&conn.port) {
                                    conn.port
                                } else {
                                    22
                                };
                                let host = if conn.host.contains(':') && !conn.host.starts_with('[')
                                {
                                    format!("[{}]", conn.host)
                                } else {
                                    conn.host.clone()
                                };
                                let name = if conn.name.trim().is_empty() {
                                    conn.host.clone()
                                } else {
                                    conn.name.clone()
                                };
                                (
                                    conn.id.clone(),
                                    name,
                                    format!("{}@{host}:{port}", conn.username),
                                    connected.contains(&conn.id),
                                    connecting.contains(&conn.id),
                                    conn.marks,
                                )
                            })
                            .collect::<Vec<_>>()
                    })
                    .unwrap_or_default();

                let popover = cx.weak_entity();
                let local_picker = popover.clone();
                let local_app = app.clone();
                let local_split_h_picker = popover.clone();
                let local_split_h_app = app.clone();
                let local_split_v_picker = popover.clone();
                let local_split_v_app = app.clone();
                enter_popover(
                    div()
                        .id("terminal-picker-panel")
                        .test_support()
                        .w(width)
                        .max_h(max_height)
                        .flex()
                        .flex_col()
                        .overflow_hidden()
                        .rounded(px(8.0))
                        .bg(theme.surface)
                        .text_color(theme.text)
                        .border_1()
                        .border_color(theme.line)
                        .shadow_lg()
                        .child(
                            div()
                                .p(px(8.0))
                                .flex_shrink_0()
                                .border_b_1()
                                .border_color(theme.line)
                                .child(
                                    div()
                                        .h(px(30.0))
                                        .flex()
                                        .items_center()
                                        .rounded(px(6.0))
                                        .border_1()
                                        .border_color(theme.primary.opacity(0.4))
                                        .bg(theme.canvas)
                                        .px(px(6.0))
                                        .child(
                                            Input::new(&search)
                                                .small()
                                                .appearance(false)
                                                .aria_label(crate::i18n::tr("搜索服务器"))
                                                .text_size(px(12.0))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(theme.text),
                                        ),
                                ),
                        )
                        .child(
                            div()
                                .id("terminal-picker-options")
                                .test_support()
                                .p(px(4.0))
                                .flex()
                                .flex_col()
                                .min_h_0()
                                .overflow_y_scroll()
                                .child(
                                    div()
                                        .group("picker-row")
                                        .w_full()
                                        .flex_shrink_0()
                                        .flex()
                                        .items_center()
                                        .gap(px(2.0))
                                        .rounded(px(6.0))
                                        .hover(|style| style.bg(theme.surface_hover))
                                        .child(
                                            row(
                                                "terminal-picker-local",
                                                crate::i18n::tr("本地终端").into(),
                                                "localhost".into(),
                                                crate::i18n::tr("本地"),
                                                Default::default(),
                                                &theme,
                                                Icon::new(IconName::Terminal)
                                                    .size(px(16.0))
                                                    .text_color(theme.accent_text())
                                                    .into_any_element(),
                                            )
                                            .flex_1()
                                            .min_w_0()
                                            .on_click(move |_, window, cx| {
                                                let _ = local_picker.update(cx, |picker, cx| {
                                                    picker.dismiss(window, cx)
                                                });
                                                let _ = local_app.update(cx, |app, cx| {
                                                    app.open_terminal_from_picker(None, window, cx)
                                                });
                                            }),
                                        )
                                        .when(has_active_tab, |el| {
                                            el.child(
                                                div()
                                                    .pr(px(6.0))
                                                    .flex_shrink_0()
                                                    .flex()
                                                    .items_center()
                                                    .gap(px(2.0))
                                                    .opacity(0.0)
                                                    .group_hover("picker-row", |el| {
                                                        el.opacity(1.0)
                                                    })
                                                    .focus_visible(|el| el.opacity(1.0))
                                                    .child(
                                                        small_icon_button(
                                                            "terminal-picker-split-h-local",
                                                            IconName::Columns2,
                                                            crate::i18n::tr("在右侧分屏打开"),
                                                        )
                                                        .text_color(theme.secondary_text())
                                                        .on_click(move |_, window, cx| {
                                                            let _ = local_split_h_picker.update(
                                                                cx,
                                                                |picker, cx| {
                                                                    picker.dismiss(window, cx)
                                                                },
                                                            );
                                                            let _ = local_split_h_app.update(
                                                                cx,
                                                                |app, cx| {
                                                                    app.split_terminal_from_picker(
                                                                        None,
                                                                        SplitDirection::Horizontal,
                                                                        window,
                                                                        cx,
                                                                    )
                                                                },
                                                            );
                                                        }),
                                                    )
                                                    .child(
                                                        small_icon_button(
                                                            "terminal-picker-split-v-local",
                                                            IconName::Rows2,
                                                            crate::i18n::tr("在下方分屏打开"),
                                                        )
                                                        .text_color(theme.secondary_text())
                                                        .on_click(move |_, window, cx| {
                                                            let _ = local_split_v_picker.update(
                                                                cx,
                                                                |picker, cx| {
                                                                    picker.dismiss(window, cx)
                                                                },
                                                            );
                                                            let _ = local_split_v_app.update(
                                                                cx,
                                                                |app, cx| {
                                                                    app.split_terminal_from_picker(
                                                                        None,
                                                                        SplitDirection::Vertical,
                                                                        window,
                                                                        cx,
                                                                    )
                                                                },
                                                            );
                                                        }),
                                                    ),
                                            )
                                        }),
                                )
                                .child(div().my(px(4.0)).h(px(1.0)).flex_shrink_0().bg(theme.line))
                                .when(choices.is_empty(), |list| {
                                    list.child(
                                        div()
                                            .px(px(12.0))
                                            .py(px(32.0))
                                            .text_center()
                                            .text_size(px(12.0))
                                            .text_color(theme.secondary_text())
                                            .child(crate::i18n::tr("没有匹配的服务器")),
                                    )
                                })
                                .children(choices.into_iter().map(
                                    |(id, title, subtitle, connected, connecting, flags)| {
                                        let picker = popover.clone();
                                        let app = app.clone();
                                        let split_h_picker = popover.clone();
                                        let split_h_app = app.clone();
                                        let split_h_id = id.clone();
                                        let split_v_picker = popover.clone();
                                        let split_v_app = app.clone();
                                        let split_v_id = id.clone();
                                        let (badge, status) = if connecting {
                                            (
                                                crate::i18n::tr("连接中..."),
                                                Spinner::new()
                                                    .with_size(px(12.0))
                                                    .color(theme.warning_text())
                                                    .into_any_element(),
                                            )
                                        } else {
                                            let color = if connected {
                                                theme.primary
                                            } else {
                                                theme.muted
                                            };
                                            (
                                                if connected {
                                                    crate::i18n::tr("已打开")
                                                } else {
                                                    crate::i18n::tr("连接")
                                                },
                                                div()
                                                    .size(px(8.0))
                                                    .rounded_full()
                                                    .bg(color)
                                                    .into_any_element(),
                                            )
                                        };
                                        let split_h_btn_id =
                                            SharedString::from(format!(
                                                "terminal-picker-split-h-{id}"
                                            ));
                                        let split_v_btn_id =
                                            SharedString::from(format!(
                                                "terminal-picker-split-v-{id}"
                                            ));
                                        let row_id = SharedString::from(format!(
                                            "terminal-picker-profile-{id}"
                                        ));
                                        div()
                                            .group("picker-row")
                                            .w_full()
                                            .flex_shrink_0()
                                            .flex()
                                            .items_center()
                                            .gap(px(2.0))
                                            .rounded(px(6.0))
                                            .hover(|style| style.bg(theme.surface_hover))
                                            .child(
                                                row(
                                                    row_id, title, subtitle, badge, flags, &theme,
                                                    status,
                                                )
                                                .flex_1()
                                                .min_w_0()
                                                .on_click(move |_, window, cx| {
                                                    let _ = picker.update(cx, |picker, cx| {
                                                        picker.dismiss(window, cx)
                                                    });
                                                    let _ = app.update(cx, |app, cx| {
                                                        app.open_terminal_from_picker(
                                                            Some(&id),
                                                            window,
                                                            cx,
                                                        )
                                                    });
                                                }),
                                            )
                                            .when(has_active_tab, |el| {
                                                el.child(
                                                    div()
                                                        .pr(px(6.0))
                                                        .flex_shrink_0()
                                                        .flex()
                                                        .items_center()
                                                        .gap(px(2.0))
                                                        .opacity(0.0)
                                                        .group_hover("picker-row", |el| {
                                                            el.opacity(1.0)
                                                        })
                                                        .focus_visible(|el| el.opacity(1.0))
                                                        .child(
                                                            small_icon_button(
                                                                split_h_btn_id,
                                                                IconName::Columns2,
                                                                crate::i18n::tr(
                                                                    "在右侧分屏打开",
                                                                ),
                                                            )
                                                            .text_color(theme.secondary_text())
                                                            .on_click(move |_, window, cx| {
                                                                let _ = split_h_picker.update(
                                                                    cx,
                                                                    |picker, cx| {
                                                                        picker.dismiss(window, cx)
                                                                    },
                                                                );
                                                                let _ = split_h_app.update(
                                                                    cx,
                                                                    |app, cx| {
                                                                        app.split_terminal_from_picker(
                                                                            Some(&split_h_id),
                                                                            SplitDirection::Horizontal,
                                                                            window,
                                                                            cx,
                                                                        )
                                                                    },
                                                                );
                                                            }),
                                                        )
                                                        .child(
                                                            small_icon_button(
                                                                split_v_btn_id,
                                                                IconName::Rows2,
                                                                crate::i18n::tr(
                                                                    "在下方分屏打开",
                                                                ),
                                                            )
                                                            .text_color(theme.secondary_text())
                                                            .on_click(move |_, window, cx| {
                                                                let _ = split_v_picker.update(
                                                                    cx,
                                                                    |picker, cx| {
                                                                        picker.dismiss(window, cx)
                                                                    },
                                                                );
                                                                let _ = split_v_app.update(
                                                                    cx,
                                                                    |app, cx| {
                                                                        app.split_terminal_from_picker(
                                                                            Some(&split_v_id),
                                                                            SplitDirection::Vertical,
                                                                            window,
                                                                            cx,
                                                                        )
                                                                    },
                                                                );
                                                            }),
                                                        ),
                                                )
                                            })
                                    },
                                )),
                        ),
                    "terminal-picker-enter",
                    cx,
                )
            });
        div()
            .h_full()
            .px(px(4.0))
            .flex_shrink_0()
            .flex()
            .items_center()
            .child(picker)
    }
}

fn row(
    id: impl Into<ElementId>,
    title: String,
    subtitle: String,
    badge: &'static str,
    flags: kun_proto::ConnectionMarks,
    theme: &KunTheme,
    icon: AnyElement,
) -> Button {
    Button::new(id)
        .accessibility_label(if flags.production {
            format!("{} · {title}", marks::production_label())
        } else {
            title.clone()
        })
        .cursor_pointer()
        .flex()
        .items_center()
        .gap(px(12.0))
        .px(px(12.0))
        .py(px(10.0))
        .rounded(px(6.0))
        .active(|style| style.bg(theme.primary_soft))
        .focus_visible(|style| style.bg(theme.primary_soft))
        .child(div().flex_shrink_0().child(icon))
        .child(
            div()
                .min_w_0()
                .flex_1()
                .flex()
                .flex_col()
                .gap(px(4.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(4.0))
                        .when(flags.production, |el| {
                            el.child(marks::production_badge("prod-picker".into(), theme))
                        })
                        .when(flags.pinned, |el| {
                            el.child(
                                Icon::new(IconName::Pin)
                                    .size(px(12.))
                                    .text_color(theme.accent_text()),
                            )
                        })
                        .when(flags.favorite, |el| {
                            el.child(
                                Icon::new(IconName::StarFill)
                                    .size(px(12.))
                                    .text_color(theme.warning_text()),
                            )
                        })
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_size(px(14.0))
                                .font_weight(FontWeight::BOLD)
                                .child(title),
                        ),
                )
                .child(
                    div()
                        .truncate()
                        .text_size(px(11.0))
                        .font_family(MONO_FONT)
                        .text_color(theme.secondary_text())
                        .child(subtitle),
                ),
        )
        .child(
            div()
                .flex_shrink_0()
                .rounded(px(4.0))
                .bg(theme.primary_soft)
                .text_color(theme.accent_text())
                .px(px(8.0))
                .py(px(4.0))
                .text_size(px(10.0))
                .font_weight(FontWeight::BOLD)
                .child(badge),
        )
}

#[cfg(test)]
mod tests;
