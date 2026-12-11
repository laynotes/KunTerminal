use gpui_kit::assets::IconName;
use gpui_kit::base::{Button, Popover};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{Icon, Sizable};
use gpui_kit::{
    AnyElement, Bounds, Context, ElementId, Entity, Focusable, FontWeight, SharedString,
    WeakEntity, Window, div, point, prelude::*, px, size,
};

use crate::app::connections::is_ftp;
use crate::app::{KunTerminalApp, SIDEBAR_WIDTH};
use crate::theme::KunTheme;

use super::TerminalWorkspace;

const MONO_FONT: &str = if cfg!(target_os = "macos") {
    "Menlo"
} else if cfg!(target_os = "windows") {
    "Consolas"
} else {
    "DejaVu Sans Mono"
};

pub(crate) enum PickerStatus {
    Connecting(&'static str),
    Failed(String),
}

pub(super) struct TerminalPicker {
    app: WeakEntity<KunTerminalApp>,
    search: Entity<InputState>,
    pub status: Option<PickerStatus>,
}

impl TerminalPicker {
    pub fn new(
        app: WeakEntity<KunTerminalApp>,
        window: &mut Window,
        cx: &mut Context<TerminalWorkspace>,
    ) -> Self {
        let search =
            cx.new(|cx| InputState::new(window, cx).placeholder(crate::i18n::tr("搜索服务器、IP、用户名...")));
        cx.subscribe(&search, |_, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        })
        .detach();
        Self {
            app,
            search,
            status: None,
        }
    }

    pub fn render(
        &self,
        theme: &KunTheme,
        window: &Window,
        cx: &Context<TerminalWorkspace>,
    ) -> impl IntoElement {
        let viewport = window.viewport_size();
        let left = px(SIDEBAR_WIDTH);
        let width = (viewport.width - left - px(8.0)).clamp(px(1.0), px(360.0));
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

        Popover::new("terminal-picker")
            .flex_shrink_0()
            // Constrain the panel to the workspace's leading edge, as in the original tab strip.
            .boundary(Bounds::new(
                point(left, px(0.0)),
                size(width, viewport.height),
            ))
            .offset(px(8.0))
            .track_focus(&focus)
            .trigger_with(move |open, _, _| {
                Button::new("new-terminal-tab-btn")
                    .size(px(36.0))
                    .border_r_1()
                    .border_color(trigger_theme.line)
                    .text_color(if open {
                        trigger_theme.primary
                    } else {
                        trigger_theme.muted
                    })
                    .when(open, |button| button.bg(trigger_theme.primary_soft))
                    .hover(|style| {
                        let background = if open {
                            trigger_theme.primary_soft
                        } else {
                            trigger_theme.surface_hover
                        };
                        style.bg(background).text_color(trigger_theme.primary)
                    })
                    .accessibility_label(crate::i18n::tr("连接服务器"))
                    .child(Icon::new(IconName::Plus).size(px(16.0)))
                    .into_any_element()
            })
            .on_open_change(move |open, window, cx| {
                if !open {
                    reset_search.update(cx, |input, cx| input.set_value("", window, cx));
                }
            })
            .content(move |_, _, cx| {
                let query = search.read(cx).value().trim().to_lowercase();
                let (choices, busy) = app
                    .read_with(cx, |app, _| {
                        let (profiles, connected, busy) = app.terminal_picker_profiles();
                        let choices = profiles
                            .iter()
                            .filter(|conn| {
                                !is_ftp(conn)
                                    && (query.is_empty()
                                        || [&conn.name, &conn.host, &conn.username, &conn.group]
                                            .into_iter()
                                            .any(|field| field.to_lowercase().contains(&query)))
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
                                )
                            })
                            .collect::<Vec<_>>();
                        (choices, busy)
                    })
                    .unwrap_or_default();

                let popover = cx.weak_entity();
                let local_picker = popover.clone();
                let local_app = app.clone();
                div()
                    .id("terminal-picker-panel")
                    .w(width)
                    .max_h(max_height)
                    .flex()
                    .flex_col()
                    .overflow_hidden()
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
                                    .h(px(36.0))
                                    .flex()
                                    .items_center()
                                    .border_1()
                                    .border_color(theme.primary.opacity(0.4))
                                    .bg(theme.canvas)
                                    .px(px(5.0))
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
                            .p(px(4.0))
                            .flex()
                            .flex_col()
                            .min_h_0()
                            .overflow_y_scroll()
                            .child(
                                row(
                                    "terminal-picker-local",
                                    crate::i18n::tr("本地终端").into(),
                                    "localhost".into(),
                                    "LOCAL",
                                    &theme,
                                    Icon::new(IconName::Terminal)
                                        .size(px(16.0))
                                        .text_color(theme.primary)
                                        .into_any_element(),
                                )
                                .on_click(move |_, window, cx| {
                                    let _ = local_picker
                                        .update(cx, |picker, cx| picker.dismiss(window, cx));
                                    let _ = local_app.update(cx, |app, cx| {
                                        app.open_terminal_from_picker(None, window, cx)
                                    });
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
                                |(id, title, subtitle, connected)| {
                                    let picker = popover.clone();
                                    let app = app.clone();
                                    let dot = div().size(px(8.0)).rounded_full().bg(if connected {
                                        theme.primary
                                    } else {
                                        theme.muted
                                    });
                                    row(
                                        SharedString::from(format!("terminal-picker-profile-{id}")),
                                        title,
                                        subtitle,
                                        if connected { crate::i18n::tr("已打开") } else { crate::i18n::tr("连接") },
                                        &theme,
                                        dot.into_any_element(),
                                    )
                                    .disabled(busy && !connected)
                                    .on_click(
                                        move |_, window, cx| {
                                            let _ = picker.update(cx, |picker, cx| {
                                                picker.dismiss(window, cx)
                                            });
                                            let _ = app.update(cx, |app, cx| {
                                                app.open_terminal_from_picker(Some(&id), window, cx)
                                            });
                                        },
                                    )
                                },
                            )),
                    )
            })
    }

    pub fn render_status(
        &self,
        theme: &KunTheme,
        cx: &Context<TerminalWorkspace>,
    ) -> Option<AnyElement> {
        let status = self.status.as_ref()?;
        let (message, failed) = match status {
            PickerStatus::Connecting(message) => ((*message).to_owned(), false),
            PickerStatus::Failed(message) => (message.clone(), true),
        };
        Some(
            div()
                .px(px(12.0))
                .py(px(7.0))
                .flex_shrink_0()
                .flex()
                .items_center()
                .gap(px(8.0))
                .text_xs()
                .border_b_1()
                .border_color(theme.line)
                .bg(if failed {
                    theme.danger_soft
                } else {
                    theme.surface
                })
                .when(failed, |el| {
                    el.child(
                        Icon::new(IconName::CircleAlert)
                            .size(px(14.0))
                            .text_color(theme.error_text()),
                    )
                })
                .when(!failed, |el| {
                    el.child(Spinner::new().small().color(theme.primary))
                })
                .child(div().min_w_0().flex_1().child(message))
                .when(failed, |el| {
                    el.child(
                        Button::new("terminal-picker-dismiss-error")
                            .size(px(20.0))
                            .accessibility_label(crate::i18n::tr("关闭错误提示"))
                            .on_click(cx.listener(|ws, _, _, cx| ws.set_picker_status(None, cx)))
                            .child(Icon::new(IconName::X).size(px(13.0))),
                    )
                })
                .into_any_element(),
        )
    }
}

fn row(
    id: impl Into<ElementId>,
    title: String,
    subtitle: String,
    badge: &'static str,
    theme: &KunTheme,
    icon: AnyElement,
) -> Button {
    Button::new(id)
        .w_full()
        .flex_shrink_0()
        .flex()
        .items_center()
        .gap(px(12.0))
        .px(px(12.0))
        .py(px(10.0))
        .hover(|style| style.bg(theme.surface_hover))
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
                        .truncate()
                        .text_size(px(14.0))
                        .font_weight(FontWeight::BOLD)
                        .child(title),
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
