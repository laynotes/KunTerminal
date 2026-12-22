use gpui_kit::assets::IconName;
use gpui_kit::base::Button;
use gpui_kit::component::input::Input;
use gpui_kit::component::popover::Popover;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{Icon, Sizable};
use gpui_kit::{
    AnyElement, App, Context, Focusable, FontWeight, Pixels, SharedString, WeakEntity, div,
    prelude::*, px,
};
use kun_proto::Connection;

use crate::app::KunTerminalApp;
use crate::app::sftp::{
    BrowsePath, SftpAction, SftpUi, Side, display_local_path, endpoint_address, endpoint_name,
};
use crate::theme::KunTheme;
use crate::views::connections::marks;
use kun_core::sftp::local_drives;

use super::{MONO_FONT, dispatch, toolbar_action};
use crate::views::controls::{enter_feedback, enter_popover, small_icon_button};

pub(super) fn picker(
    side: Side,
    width: Pixels,
    profiles: &[Connection],
    state: &SftpUi,
    ssh_busy: bool,
    theme: &KunTheme,
    app: &WeakEntity<KunTerminalApp>,
    cx: &Context<KunTerminalApp>,
) -> AnyElement {
    let endpoints: Vec<_> = marks::ordered(profiles)
        .into_iter()
        .map(|profile| {
            let title = endpoint_name(profile).to_owned();
            let subtitle = endpoint_address(&profile.username, &profile.host, profile.port);
            let searchable = format!("{title} {subtitle} {}", profile.group).to_lowercase();
            (
                profile.id.clone(),
                title,
                subtitle,
                searchable,
                profile.marks,
            )
        })
        .collect();
    let pane = state.pane(side);
    let active = pane.remote.as_ref().map(|conn| conn.id.clone());
    let production = profiles
        .iter()
        .any(|profile| active.as_ref() == Some(&profile.id) && profile.marks.production);
    let address = pane.remote.as_ref().map(|conn| conn.address.clone());
    let is_local = pane.is_local;
    let title = if pane.connecting {
        crate::i18n::tr("连接中...").into()
    } else if is_local {
        crate::i18n::tr("本地文件系统").into()
    } else {
        pane.remote.as_ref().map_or_else(
            || crate::i18n::tr("选择端点").into(),
            |conn| conn.name.clone(),
        )
    };
    let search = state.endpoint_search.clone();
    let reset_search = search.clone();
    let search_focus = search.read(cx).focus_handle(cx);
    let app = app.clone();
    let theme_copy = theme.clone();

    surface(side.id(), width, theme)
        .track_focus(&search_focus)
        .trigger(trigger(
            "remote-endpoint",
            (title, address, production),
            is_local || active.is_some(),
            pane.connecting,
            ssh_busy || !state.can_choose_server(side),
            width,
            theme,
        ))
        .on_open_change(move |open, window, cx| {
            if !open {
                reset_search.update(cx, |input, cx| input.set_value("", window, cx));
            }
        })
        .content(move |_, _, cx| {
            let query = search.read(cx).value().trim().to_lowercase();
            let popover = cx.weak_entity();
            let theme = &theme_copy;
            let mut options = div()
                .id("sftp-endpoint-options")
                .max_h(px(248.0))
                .overflow_y_scroll()
                .flex()
                .flex_col();
            if query.is_empty() {
                let local_app = app.clone();
                let local_popover = popover.clone();
                options = options.child(
                    option(
                        "local",
                        crate::i18n::tr("本地文件系统").into(),
                        "localhost".into(),
                        is_local,
                        theme,
                    )
                    .on_click(move |_, window, cx| {
                        let _ = local_popover.update(cx, |popover, cx| popover.dismiss(window, cx));
                        dispatch(&local_app, SftpAction::LocalHome(side), window, cx);
                    }),
                );
                if is_local {
                    options = options.children(local_drives().into_iter().map(|drive| {
                        let id = display_local_path(&drive);
                        let app = app.clone();
                        let popover = popover.clone();
                        option(
                            SharedString::from(id.clone()),
                            id,
                            crate::i18n::tr("本地文件系统").into(),
                            false,
                            theme,
                        )
                        .on_click(move |_, window, cx| {
                            let _ = popover.update(cx, |popover, cx| popover.dismiss(window, cx));
                            dispatch(
                                &app,
                                SftpAction::Open(side, BrowsePath::Local(drive.clone())),
                                window,
                                cx,
                            );
                        })
                    }));
                }
                let app = app.clone();
                let popover = popover.clone();
                options = options.child(
                    option(
                        "empty",
                        crate::i18n::tr("选择端点").into(),
                        match side {
                            Side::Left => crate::i18n::tr("请选择左侧端点"),
                            Side::Right => crate::i18n::tr("请选择右侧端点"),
                        }
                        .into(),
                        !is_local && active.is_none(),
                        theme,
                    )
                    .on_click(move |_, window, cx| {
                        let _ = popover.update(cx, |popover, cx| popover.dismiss(window, cx));
                        dispatch(&app, SftpAction::Disconnect(side), window, cx);
                    }),
                );
            }
            let matches: Vec<_> = endpoints
                .iter()
                .filter(|(_, _, _, text, _)| text.contains(&query))
                .collect();
            if matches.is_empty() && !query.is_empty() {
                options = options.child(
                    div()
                        .px(px(12.0))
                        .py(px(20.0))
                        .text_center()
                        .text_size(px(12.0))
                        .text_color(theme.secondary_text())
                        .child(crate::i18n::tr("未找到匹配的端点")),
                );
            }
            options =
                options.children(matches.into_iter().map(|(id, title, subtitle, _, flags)| {
                    let selected = active.as_ref() == Some(id);
                    let action = SftpAction::Connect(side, id.clone());
                    let app = app.clone();
                    let popover = popover.clone();
                    option(
                        SharedString::from(id.clone()),
                        title.clone(),
                        subtitle.clone(),
                        selected,
                        theme,
                    )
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
                    .when(flags.production, |el| {
                        el.child(marks::production_badge(format!("sftp-prod-{id}"), theme))
                    })
                    .on_click(move |_, window, cx| {
                        let _ = popover.update(cx, |popover, cx| popover.dismiss(window, cx));
                        dispatch(&app, action.clone(), window, cx);
                    })
                }));

            enter_popover(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .child(
                        div()
                            .border_1()
                            .border_color(theme.line)
                            .rounded(px(6.0))
                            .bg(theme.canvas)
                            .child(
                                Input::new(&search)
                                    .appearance(false)
                                    .small()
                                    .aria_label(crate::i18n::tr("搜索文件端点"))
                                    .text_size(px(12.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.text)
                                    .prefix(
                                        Icon::new(IconName::Search)
                                            .size(px(14.0))
                                            .text_color(theme.muted),
                                    ),
                            ),
                    )
                    .child(options),
                SharedString::from(format!("sftp-endpoint-enter-{}", side.id())),
                cx,
            )
        })
        .into_any_element()
}

fn surface(id: &'static str, width: Pixels, theme: &KunTheme) -> Popover {
    Popover::new(id)
        .appearance(false)
        .offset(px(8.0))
        .w(width)
        .p(px(4.0))
        .rounded(px(8.0))
        .border_1()
        .border_color(theme.line)
        .bg(theme.surface)
        .text_color(theme.text)
        .shadow_lg()
}

fn trigger(
    id: &'static str,
    label: (String, Option<String>, bool),
    online: bool,
    connecting: bool,
    disabled: bool,
    width: Pixels,
    theme: &KunTheme,
) -> Button {
    let (title, address, production) = label;
    Button::new(id)
        .accessibility_label(title.clone())
        .w(width)
        .h(px(36.0))
        .px(px(12.0))
        .min_w_0()
        .disabled(disabled)
        .flex()
        .items_center()
        .gap(px(8.0))
        .rounded(px(6.0))
        .border_1()
        .border_color(theme.line)
        .bg(theme.surface)
        .text_color(theme.text)
        .text_size(px(12.0))
        .font_weight(FontWeight::SEMIBOLD)
        .when(!disabled, |el| {
            el.cursor_pointer()
                .hover(|el| el.bg(theme.surface_hover))
                .active(|el| el.bg(theme.primary_soft))
        })
        .child(
            div()
                .flex_shrink_0()
                .when(connecting, |el| {
                    el.child(Spinner::new().small().color(theme.accent_text()))
                })
                .when(!connecting, |el| {
                    el.child(div().size(px(6.0)).rounded_full().bg(if online {
                        theme.accent_text()
                    } else {
                        theme.muted
                    }))
                }),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(2.0))
                .child(div().truncate().line_height(px(14.0)).child(title))
                .children(address.map(|address| {
                    div()
                        .truncate()
                        .font_family(MONO_FONT)
                        .font_weight(FontWeight::NORMAL)
                        .text_size(px(10.0))
                        .line_height(px(12.0))
                        .text_color(theme.secondary_text())
                        .child(address)
                })),
        )
        .when(production, |el| {
            el.child(marks::production_badge("sftp-prod-active".into(), theme))
        })
        .child(
            Icon::new(IconName::ChevronDown)
                .size(px(16.0))
                .text_color(theme.text),
        )
}

fn option(
    id: impl Into<gpui_kit::ElementId>,
    title: String,
    subtitle: String,
    selected: bool,
    theme: &KunTheme,
) -> Button {
    Button::new(id)
        .accessibility_label(title.clone())
        .w_full()
        .flex_shrink_0()
        .px(px(12.0))
        .py(px(10.0))
        .rounded(px(6.0))
        .flex()
        .items_center()
        .gap(px(8.0))
        .min_w_0()
        .when(selected, |el| {
            el.bg(theme.primary_soft).text_color(theme.accent_text())
        })
        .when(!selected, |el| el.hover(|el| el.bg(theme.surface_hover)))
        .active(|el| el.bg(theme.primary_soft))
        .child(div().size(px(16.0)).flex_shrink_0().when(selected, |el| {
            el.child(Icon::new(IconName::Check).size(px(16.0)))
        }))
        .child(
            div()
                .min_w_0()
                .flex_1()
                .flex()
                .flex_col()
                .gap(px(2.0))
                .child(
                    div()
                        .truncate()
                        .text_size(px(12.0))
                        .font_weight(FontWeight::BOLD)
                        .child(title),
                )
                .child(
                    div()
                        .truncate()
                        .font_family(MONO_FONT)
                        .text_size(px(11.0))
                        .text_color(theme.secondary_text())
                        .child(subtitle),
                ),
        )
}

pub(super) fn failure(
    side: Side,
    state: &SftpUi,
    theme: &KunTheme,
    app: &WeakEntity<KunTerminalApp>,
    cx: &App,
) -> Option<AnyElement> {
    let pane = state.pane(side);
    let feedback = pane
        .feedback
        .as_ref()
        .filter(|feedback| !feedback.success)?;
    let active = pane.remote.as_ref().map(|conn| {
        let label = match side {
            Side::Left => crate::i18n::tr("左侧仍连接"),
            Side::Right => crate::i18n::tr("右侧仍连接"),
        };
        format!("{label} {} · {}", conn.name, conn.address)
    });
    Some(enter_feedback(
        div()
            .id("sftp-endpoint-error")
            .mb(px(12.0))
            .px(px(10.0))
            .py(px(8.0))
            .flex()
            .items_start()
            .gap(px(8.0))
            .flex_shrink_0()
            .rounded(px(6.0))
            .bg(theme.danger_soft)
            .text_color(theme.error_text())
            .text_size(px(12.0))
            .child(
                Icon::new(IconName::CircleAlert)
                    .size(px(14.0))
                    .flex_shrink_0(),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(div().child(feedback.message.text()))
                    .children(active.map(|address| {
                        div()
                            .mt(px(2.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.text)
                            .child(address)
                    })),
            )
            .child(toolbar_action(
                small_icon_button(
                    "dismiss-sftp-endpoint-error",
                    IconName::X,
                    crate::i18n::tr("关闭端点提示"),
                )
                .flex_shrink_0(),
                SftpAction::DismissEndpointFeedback(side),
                app,
            )),
        SharedString::from(format!("sftp-endpoint-error-{}", side.id())),
        cx,
    ))
}

pub(super) fn status(side: Side, state: &SftpUi, theme: &KunTheme) -> impl IntoElement {
    let pane = state.pane(side);
    let ready = pane.is_local || pane.remote.is_some();
    let color = if pane.connecting || ready {
        theme.accent_text()
    } else {
        theme.secondary_text()
    };
    div()
        .flex_shrink_0()
        .flex()
        .items_center()
        .gap(px(6.0))
        .font_family(MONO_FONT)
        .text_size(px(10.0))
        .text_color(color)
        .child(div().size(px(6.0)).rounded_full().bg(color))
        .child(if pane.connecting {
            crate::i18n::tr("连接中...")
        } else if ready {
            crate::i18n::tr("就绪")
        } else {
            crate::i18n::tr("离线")
        })
}
