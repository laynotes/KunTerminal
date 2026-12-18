use super::*;
use crate::theme::KunTheme;
use crate::views::controls::{action_button, compact_button, micro_button};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::ButtonVariants;
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{Disableable, Icon, Sizable};
use gpui_kit::{AnyElement, FontWeight, div, prelude::*, px, relative};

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

fn preference(
    title: &'static str,
    description: &'static str,
    toggle: Switch,
    theme: &KunTheme,
) -> impl IntoElement {
    div()
        .w_full()
        .flex()
        .items_center()
        .gap(px(12.))
        .pt(px(12.))
        .border_t_1()
        .border_color(theme.line_soft)
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(3.))
                .child(div().font_weight(FontWeight::MEDIUM).child(title))
                .child(div().text_color(theme.secondary_text()).child(description)),
        )
        .child(toggle)
}

fn state_label(state: &Center) -> String {
    match &state.activity {
        Activity::Checking => t("正在检查更新…", "Checking for updates…").into(),
        Activity::Downloading {
            bytes: received,
            cancel,
        } => {
            if cancel.load(Ordering::Acquire) {
                return t("正在取消…", "Cancelling…").into();
            }
            let size = state.offer.as_ref().map_or(0, |offer| offer.size);
            if *received >= size {
                t("正在校验更新包…", "Verifying package…").into()
            } else {
                format!(
                    "{}  {} / {}",
                    t("正在下载", "Downloading"),
                    bytes(*received),
                    bytes(size)
                )
            }
        }
        Activity::Confirming => t("等待确认安装", "Waiting for confirmation").into(),
        Activity::Preparing => t("正在验证并准备安装…", "Preparing installation…").into(),
        Activity::Restarting => t("正在退出并安装更新…", "Quitting to install…").into(),
        Activity::Idle if state.package.is_some() => t(
            "下载完成，签名和文件校验通过",
            "Download verified and ready to install",
        )
        .into(),
        Activity::Idle if state.offer.is_some() => t("有新版本可用", "Update available").into(),
        Activity::Idle if state.problem.is_some() => t("检查未完成", "Check incomplete").into(),
        Activity::Idle if state.prefs.skipped.is_some() => format!(
            "{} v{}",
            t("已跳过", "Skipped"),
            state.prefs.skipped.as_deref().unwrap_or_default()
        ),
        Activity::Idle if state.checked => t("暂无可用更新", "No update available").into(),
        Activity::Idle => t(
            "从 GitHub Releases 获取稳定版",
            "Stable updates from GitHub Releases",
        )
        .into(),
    }
}

pub(crate) fn render(theme: &KunTheme, cx: &App) -> AnyElement {
    let Some(state) = cx.try_global::<Center>() else {
        return div().into_any_element();
    };
    let label = state_label(state);
    let ready = state.package.is_some();
    let busy = state.busy();
    let offer = state.offer.as_ref();
    let main = match state.activity {
        Activity::Downloading { ref cancel, .. } => {
            compact_button("update-cancel", t("取消下载", "Cancel download"))
                .disabled(cancel.load(Ordering::Acquire))
                .on_click(|_, _, cx| cx.global_mut::<Center>().cancel())
        }
        _ if ready => action_button(
            "update-install",
            if cfg!(windows) {
                t("打开安装程序", "Open installer")
            } else {
                t("安装并重启", "Install and restart")
            },
        )
        .primary()
        .disabled(busy)
        .on_click(|_, window, cx| Center::request_install(window, cx)),
        _ if offer.is_some() && !state.in_place => {
            action_button("update-download", t("前往下载", "View download"))
                .primary()
                .disabled(busy)
                .on_click(|_, _, cx| cx.open_url(RELEASES))
        }
        _ if offer.is_some() => action_button("update-download", t("下载更新", "Download update"))
            .icon(IconName::Download)
            .primary()
            .disabled(busy)
            .on_click(|_, _, cx| Center::start_download(cx)),
        _ => action_button("update-check", t("检查更新", "Check for updates"))
            .icon(IconName::RefreshCw)
            .primary()
            .disabled(busy)
            .on_click(|_, _, cx| Center::start_check(true, cx)),
    };
    div()
        .id("about-updates")
        .p(px(16.))
        .rounded(px(10.))
        .border_1()
        .border_color(theme.line)
        .bg(theme.surface)
        .flex()
        .flex_col()
        .gap(px(14.))
        .text_xs()
        .child(
            div()
                .flex()
                .items_center()
                .flex_wrap()
                .gap(px(12.))
                .child(
                    div()
                        .size(px(38.))
                        .rounded(px(9.))
                        .bg(theme.primary_soft)
                        .text_color(theme.accent_text())
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(Icon::new(IconName::SquareTerminal).size(px(22.))),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w(px(152.))
                        .flex()
                        .flex_col()
                        .gap(px(4.))
                        .child(
                            div()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_sm()
                                .child(format!("KunTerminal v{VERSION}")),
                        )
                        .child(div().text_color(theme.secondary_text()).child(format!(
                            "{}  ·  {}",
                            platform(),
                            t("稳定版", "Stable")
                        ))),
                )
                .child(main),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(8.))
                .p(px(12.))
                .rounded(px(7.))
                .bg(theme.canvas)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .flex_wrap()
                        .gap(px(6.))
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(120.))
                                .text_color(if ready {
                                    theme.success_text()
                                } else {
                                    theme.secondary_text()
                                })
                                .child(label),
                        )
                        .when(offer.is_some() && !busy, |row| {
                            row.child(
                                micro_button("update-skip", t("跳过此版本", "Skip version"))
                                    .ghost()
                                    .on_click(|_, _, cx| cx.global_mut::<Center>().skip()),
                            )
                        }),
                )
                .when_some(offer, |panel, update| {
                    let date = update
                        .pub_date
                        .split('T')
                        .next()
                        .unwrap_or_default()
                        .to_owned();
                    let panel =
                        panel.child(div().font_weight(FontWeight::SEMIBOLD).child(format!(
                            "v{}  ·  {}  ·  {}",
                            update.version,
                            date,
                            bytes(update.size)
                        )));
                    let panel = if let Activity::Downloading { bytes, .. } = state.activity {
                        let fraction = (bytes as f32 / update.size.max(1) as f32).clamp(0., 1.);
                        panel.child(
                            div()
                                .w_full()
                                .h(px(5.))
                                .rounded_full()
                                .bg(theme.line_soft)
                                .overflow_hidden()
                                .child(
                                    div()
                                        .h_full()
                                        .w(relative(fraction))
                                        .rounded_full()
                                        .bg(theme.primary),
                                ),
                        )
                    } else {
                        panel
                    };
                    panel.when(!update.notes.trim().is_empty(), |el| {
                        el.child(
                            div()
                                .id("update-notes")
                                .max_h(px(144.))
                                .overflow_y_scrollbar()
                                .pr(px(12.))
                                .child(
                                    div()
                                        .whitespace_normal()
                                        .line_height(px(18.))
                                        .child(update.notes.clone()),
                                ),
                        )
                    })
                })
                .when_some(state.problem.clone(), |el, problem| {
                    el.child(div().text_color(theme.error_text()).child(problem))
                }),
        )
        .child(preference(
            t("自动检查更新", "Automatically check for updates"),
            t(
                "启动 15 秒后检查，每天一次。",
                "Checks once a day, 15 seconds after launch.",
            ),
            Switch::new("update-auto-check")
                .small()
                .checked(state.prefs.auto_check)
                .on_change(|value, _, cx| {
                    cx.global_mut::<Center>()
                        .configure(|prefs| prefs.auto_check = *value);
                }),
            theme,
        ))
        .child(preference(
            t("自动下载更新", "Automatically download updates"),
            if !state.in_place {
                t(
                    "此安装方式请使用系统包管理器或从 GitHub 手动升级。",
                    "Update this edition through its package manager or GitHub.",
                )
            } else {
                t(
                    "仅下载已签名的更新，安装前始终需要确认。",
                    "Only signed updates are downloaded. Installing always requires confirmation.",
                )
            },
            Switch::new("update-auto-download")
                .small()
                .checked(state.prefs.auto_download && state.in_place)
                .disabled(!state.in_place)
                .on_change(|value, _, cx| {
                    cx.global_mut::<Center>()
                        .configure(|prefs| prefs.auto_download = *value);
                }),
            theme,
        ))
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap(px(8.))
                .child(
                    micro_button("update-history", t("查看历史版本", "View releases"))
                        .ghost()
                        .icon(IconName::ClockArrowLeft)
                        .on_click(|_, _, cx| cx.open_url(RELEASES)),
                )
                .when(offer.is_some() && !busy, |el| {
                    el.child(
                        micro_button("update-recheck", t("重新检查", "Check again"))
                            .ghost()
                            .on_click(|_, _, cx| Center::start_check(true, cx)),
                    )
                }),
        )
        .into_any_element()
}
