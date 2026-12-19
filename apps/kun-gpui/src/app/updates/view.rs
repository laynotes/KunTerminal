use super::*;
use crate::theme::KunTheme;
use crate::views::controls::{Button, compact_button, enter_dialog, icon_button};
use gpui_kit::assets::IconName;
use gpui_kit::base::FocusTrapElement;
use gpui_kit::component::button::ButtonVariants;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{Disableable, Icon, Sizable};
use gpui_kit::{
    AnyElement, FontWeight, KeyDownEvent, MouseButton, Role, SharedString, Window, div, prelude::*,
    px, relative,
};

const CURRENT_NOTES: &str = include_str!("../../../../../packaging/release-notes.md");

fn bytes(n: u64) -> String {
    format!("{:.1} MB", n as f64 / 1_048_576.)
}

fn platform() -> String {
    let os = match std::env::consts::OS {
        "macos" => "macOS",
        "windows" => "Windows",
        "linux" => "Linux",
        other => other,
    };
    let arch = match std::env::consts::ARCH {
        "aarch64" => "ARM64",
        "x86_64" => "x64",
        other => other,
    };
    format!("{os} {arch}")
}

fn card(theme: &KunTheme) -> gpui_kit::Div {
    div()
        .w_full()
        .flex()
        .flex_col()
        .min_w_0()
        .flex_shrink_0()
        .rounded(px(9.))
        .border_1()
        .border_color(theme.line)
        .bg(theme.surface)
        .text_xs()
        .text_color(theme.text)
}

fn preference(
    title: &'static str,
    description: &'static str,
    toggle: Switch,
    theme: &KunTheme,
) -> impl IntoElement {
    div()
        .flex()
        .items_center()
        .gap(px(14.))
        .py(px(12.))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(4.))
                .child(div().font_weight(FontWeight::SEMIBOLD).child(title))
                .child(
                    div()
                        .text_color(theme.secondary_text())
                        .line_height(px(17.))
                        .child(description),
                ),
        )
        .child(toggle)
}

fn last_check(stamp: u64) -> Option<String> {
    let time = jiff::Timestamp::from_second(i64::try_from(stamp).ok()?).ok()?;
    (stamp != 0).then(|| {
        time.to_zoned_datetime(jiff::tz::TimeZone::system())
            .strftime("%Y-%m-%d %H:%M")
            .to_string()
    })
}

fn status(state: &Center, theme: &KunTheme) -> (IconName, gpui_kit::Hsla, String) {
    let accent = theme.accent_text();
    let ok = theme.success_text();
    let muted = theme.secondary_text();
    match &state.activity {
        Activity::Checking => (
            IconName::RefreshCw,
            accent,
            t("正在检查更新…", "Checking for updates…").into(),
        ),
        Activity::Downloading {
            bytes: received,
            cancel,
        } => {
            let size = state.offer.as_ref().map_or(0, |release| release.size);
            let label = if cancel.load(Ordering::Acquire) {
                t("正在取消下载…", "Cancelling download…").into()
            } else if *received >= size {
                t("正在验证更新包…", "Verifying package…").into()
            } else {
                format!(
                    "{}  {} / {}  ·  {}%",
                    t("正在下载", "Downloading"),
                    bytes(*received),
                    bytes(size),
                    received.saturating_mul(100) / size.max(1)
                )
            };
            (IconName::Download, accent, label)
        }
        Activity::Confirming => (
            IconName::Info,
            muted,
            t("等待确认安装", "Waiting for confirmation").into(),
        ),
        Activity::Preparing => (
            IconName::RefreshCw,
            accent,
            t("正在准备安装…", "Preparing installation…").into(),
        ),
        Activity::Restarting => (
            IconName::RotateCw,
            accent,
            t("正在重启…", "Restarting…").into(),
        ),
        Activity::Idle if state.problem.is_some() => (
            IconName::CircleAlert,
            theme.error_text(),
            state.problem.clone().unwrap_or_default(),
        ),
        Activity::Idle if state.package.is_some() => (
            IconName::CircleCheck,
            ok,
            t("更新包已验证，可以安装", "Verified and ready to install").into(),
        ),
        Activity::Idle if state.offer.is_some() => (
            IconName::ArrowUp,
            accent,
            t("有新版本可用", "Update available").into(),
        ),
        Activity::Idle if state.prefs.skipped.is_some() => (
            IconName::Info,
            muted,
            format!(
                "{} v{}",
                t("已跳过", "Skipped"),
                state.prefs.skipped.as_deref().unwrap_or_default()
            ),
        ),
        Activity::Idle if state.checked => (
            IconName::CircleCheck,
            ok,
            t("暂无可用更新", "No updates available").into(),
        ),
        Activity::Idle => (
            IconName::Cloud,
            muted,
            t(
                "从 GitHub Releases 获取更新",
                "Updates from GitHub Releases",
            )
            .into(),
        ),
    }
}

fn action(id: &'static str, caption: &'static str) -> Button {
    compact_button(id, caption)
        .h(px(30.))
        .px(px(11.))
        .rounded(px(6.))
}

fn primary(state: &Center) -> Button {
    let busy = state.busy();
    match &state.activity {
        Activity::Downloading { cancel, .. } => {
            action("update-cancel", t("取消下载", "Cancel download"))
                .outline()
                .icon(IconName::X)
                .disabled(cancel.load(Ordering::Acquire))
                .on_click(|_, _, cx| cx.global_mut::<Center>().cancel())
        }
        Activity::Checking => action("update-check", t("检查中", "Checking"))
            .primary()
            .loading(true)
            .disabled(true),
        _ if state.package.is_some() => action(
            "update-install",
            if cfg!(windows) {
                t("打开安装程序", "Open installer")
            } else {
                t("安装并重启", "Install and restart")
            },
        )
        .icon(IconName::RotateCw)
        .primary()
        .loading(matches!(
            state.activity,
            Activity::Preparing | Activity::Restarting
        ))
        .disabled(busy)
        .on_click(|_, window, cx| Center::request_install(window, cx)),
        _ if state.offer.is_some() && !state.in_place => {
            action("update-download", t("前往下载", "View downloads"))
                .primary()
                .icon(IconName::Download)
                .disabled(busy)
                .on_click(|_, _, cx| cx.open_url(RELEASES))
        }
        _ if state.offer.is_some() => action(
            "update-download",
            if state.problem.is_some() {
                t("重新下载", "Retry download")
            } else {
                t("下载更新", "Download update")
            },
        )
        .primary()
        .icon(IconName::Download)
        .disabled(busy)
        .on_click(|_, _, cx| Center::start_download(cx)),
        _ => action("update-check", t("检查更新", "Check for updates"))
            .primary()
            .icon(IconName::RefreshCw)
            .on_click(|_, _, cx| Center::start_check(true, cx)),
    }
}

fn heading(state: &Center, theme: &KunTheme) -> impl IntoElement {
    let (icon, color, label) = status(state, theme);
    let meta = format!("{}  ·  {}", platform(), t("稳定版", "Stable"));
    let show_offer = state.offer.is_some();
    let actions = div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(px(8.))
        .child(
            action("update-history", t("历史版本", "Releases"))
                .outline()
                .icon(IconName::ClockArrowLeft)
                .on_click(|_, _, cx| cx.open_url(RELEASES)),
        )
        .child(primary(state));
    let mut content = card(theme)
        .id("about-updates")
        .px(px(16.))
        .py(px(15.))
        .gap(px(13.))
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap(px(12.))
                .child(
                    div()
                        .flex()
                        .min_w_0()
                        .items_center()
                        .gap(px(12.))
                        .child(
                            div()
                                .flex_shrink_0()
                                .size(px(42.))
                                .rounded(px(11.))
                                .bg(theme.primary_soft)
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_color(theme.accent_text())
                                .child(Icon::new(IconName::SquareTerminal).size(px(24.))),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .min_w_0()
                                .gap(px(4.))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(8.))
                                        .flex_wrap()
                                        .child(
                                            div()
                                                .text_size(px(17.))
                                                .font_weight(FontWeight::BOLD)
                                                .child("KunTerminal"),
                                        )
                                        .child(
                                            div()
                                                .px(px(6.))
                                                .py(px(1.))
                                                .rounded(px(4.))
                                                .text_color(theme.accent_text())
                                                .bg(theme.primary_soft)
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .child(format!("v{VERSION}")),
                                        ),
                                )
                                .child(div().text_color(theme.secondary_text()).child(meta)),
                        ),
                )
                .child(actions),
        )
        .child(div().w_full().h(px(1.)).bg(theme.line_soft))
        .child(
            div()
                .flex()
                .items_center()
                .flex_wrap()
                .justify_between()
                .gap(px(8.))
                .child(
                    div()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .text_color(color)
                        .gap(px(6.))
                        .child(Icon::new(icon).size(px(14.)).flex_shrink_0())
                        .child(div().min_w_0().child(label)),
                )
                .when(show_offer && !state.busy(), |row| {
                    row.child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(4.))
                            .child(
                                compact_button("update-skip", t("跳过此版本", "Skip version"))
                                    .ghost()
                                    .on_click(|_, _, cx| cx.global_mut::<Center>().skip()),
                            )
                            .child(
                                compact_button("update-recheck", t("重新检查", "Check again"))
                                    .ghost()
                                    .on_click(|_, _, cx| Center::start_check(true, cx)),
                            ),
                    )
                })
                .when(!show_offer && !state.busy(), |row| {
                    row.when_some(last_check(state.prefs.last_check), |el, at| {
                        el.child(
                            div()
                                .text_color(theme.secondary_text())
                                .child(format!("{}  {at}", t("上次检查", "Last checked"))),
                        )
                    })
                }),
        );
    if let Activity::Downloading { bytes, .. } = state.activity {
        let total = state.offer.as_ref().map_or(1, |r| r.size.max(1));
        content = content.child(
            div()
                .w_full()
                .h(px(5.))
                .rounded_full()
                .bg(theme.line_soft)
                .overflow_hidden()
                .child(
                    div()
                        .h_full()
                        .w(relative((bytes as f32 / total as f32).clamp(0., 1.)))
                        .rounded_full()
                        .bg(theme.primary),
                ),
        );
    }
    content
}

pub(crate) fn render(theme: &KunTheme, window: &mut Window, cx: &mut App) -> AnyElement {
    let Some(state) = cx.try_global::<Center>() else {
        return div().into_any_element();
    };
    let version = state
        .offer
        .as_ref()
        .map_or(VERSION, |update| update.version.as_str())
        .to_string();
    let key = SharedString::from(format!("update-notes-{version}"));
    // Key by version so collapsing the installed notes never hides a new release.
    let collapsed = window.use_keyed_state(key, cx, |_, _| false);
    let closed = *collapsed.read(cx);
    let state = cx.global::<Center>();
    let offer = state.offer.as_ref();
    let notes = offer.map_or(CURRENT_NOTES, |r| r.notes.as_str());
    let details = offer.map(|r| {
        format!(
            "{}  ·  {}",
            r.pub_date.split('T').next().unwrap_or_default(),
            bytes(r.size)
        )
    });
    let notes_panel =
        card(theme)
            .px(px(16.))
            .py(px(12.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .flex_wrap()
                    .gap(px(8.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .flex_wrap()
                            .gap(px(8.))
                            .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).child(
                                format!(
                                    "{}  v{version}",
                                    if offer.is_some() {
                                        t("新版说明", "What's new")
                                    } else {
                                        t("当前版本说明", "Release notes")
                                    }
                                ),
                            ))
                            .when_some(details, |el, details| {
                                el.child(div().text_color(theme.secondary_text()).child(details))
                            }),
                    )
                    .child(
                        compact_button(
                            "update-notes-toggle",
                            if closed {
                                t("展开", "Expand")
                            } else {
                                t("收起", "Collapse")
                            },
                        )
                        .ghost()
                        .icon(if closed {
                            IconName::ChevronDown
                        } else {
                            IconName::ChevronUp
                        })
                        .aria_expanded(!closed)
                        .on_click(move |_, window, cx| {
                            collapsed.update(cx, |value, cx| {
                                *value = !*value;
                                cx.notify();
                            });
                            window.refresh();
                        }),
                    ),
            )
            .when(!closed, |panel| {
                panel.child(div().pt(px(8.)).min_w_0().child(super::notes::render(
                    "update-notes",
                    notes,
                    theme,
                    cx,
                )))
            });
    let prefs = card(theme)
        .px(px(16.))
        .pt(px(14.))
        .child(
            div()
                .text_sm()
                .font_weight(FontWeight::SEMIBOLD)
                .child(t("更新设置", "Update settings")),
        )
        .child(preference(
            t("自动检查更新", "Check automatically"),
            t(
                "每天检查一次，启动 15 秒后开始。",
                "Check daily, starting 15 seconds after launch.",
            ),
            Switch::new("update-auto-check")
                .small()
                .checked(state.prefs.auto_check)
                .on_change(|v, _, cx| {
                    cx.global_mut::<Center>().configure(|p| p.auto_check = *v);
                }),
            theme,
        ))
        .child(div().h(px(1.)).bg(theme.line_soft))
        .child(preference(
            t("自动下载更新", "Download automatically"),
            if !state.in_place {
                t(
                    "此版本需通过包管理器或 GitHub 手动升级。",
                    "Update this edition using the package manager or GitHub.",
                )
            } else {
                t(
                    "仅下载已签名的更新，安装前会询问。",
                    "Download signed updates only. Ask before installing.",
                )
            },
            Switch::new("update-auto-download")
                .small()
                .checked(state.prefs.auto_download && state.in_place)
                .disabled(!state.in_place)
                .on_change(|v, _, cx| {
                    cx.global_mut::<Center>()
                        .configure(|p| p.auto_download = *v);
                }),
            theme,
        ));
    div()
        .w_full()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(12.))
        .child(heading(state, theme))
        .when(!notes.trim().is_empty(), |el| el.child(notes_panel))
        .child(prefs)
        .into_any_element()
}

/// Renders the update card as a centered overlay so menu and shortcut
/// invocations can check for updates without leaving the current page.
pub(crate) fn render_popup(
    app: &KunTerminalApp,
    theme: &KunTheme,
    window: &mut Window,
    cx: &mut Context<KunTerminalApp>,
) -> Option<AnyElement> {
    if !app.update_popup_open {
        return None;
    }
    let title = t("检查更新", "Check for Updates");
    let panel = div()
        .id("update-popup-dialog")
        .role(Role::Dialog)
        .aria_label(title)
        .focus_trap("update-popup-focus", &app.update_popup_focus)
        .w(px(620.))
        .max_w_full()
        .max_h_full()
        .flex()
        .flex_col()
        .rounded(px(12.))
        .border_1()
        .border_color(theme.line)
        .bg(theme.surface)
        .text_color(theme.text)
        .overflow_hidden()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .capture_key_down(cx.listener(|app, event: &KeyDownEvent, window, cx| {
            if event.keystroke.key == "escape" {
                cx.stop_propagation();
                app.close_update_popup(window, cx);
            }
        }))
        .child(
            div()
                .flex_shrink_0()
                .flex()
                .items_center()
                .gap(px(8.))
                .px(px(16.))
                .py(px(12.))
                .bg(theme.surface_strong)
                .border_b_1()
                .border_color(theme.line_soft)
                .child(
                    Icon::new(IconName::RefreshCw)
                        .size(px(15.))
                        .text_color(theme.accent_text()),
                )
                .child(
                    div()
                        .flex_1()
                        .text_sm()
                        .font_weight(FontWeight::BOLD)
                        .child(title),
                )
                .child(
                    icon_button("update-popup-close", IconName::X, t("关闭", "Close")).on_click(
                        cx.listener(|app, _, window, cx| app.close_update_popup(window, cx)),
                    ),
                ),
        )
        .child(
            div()
                .id("update-popup-body")
                .min_h_0()
                .flex_1()
                .overflow_y_scroll()
                .p(px(14.))
                .child(render(theme, window, cx)),
        );
    Some(
        div()
            .absolute()
            .inset_0()
            .occlude()
            .flex()
            .items_center()
            .justify_center()
            .p(px(24.))
            .bg(theme.overlay)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|app, _, window, cx| app.close_update_popup(window, cx)),
            )
            .child(enter_dialog(panel, cx))
            .into_any_element(),
    )
}
