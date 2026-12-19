use super::*;
use crate::theme::KunTheme;
use crate::views::controls::{Button, compact_button, enter_panel, icon_button};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::ButtonVariants;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{Disableable, Icon, Sizable};
use gpui_kit::{AnyElement, FontWeight, SharedString, Window, div, prelude::*, px, relative};

const CURRENT_NOTES: &str = include_str!("../../../../../packaging/release-notes.md");
const CURRENT_NOTES_EN: &str = include_str!("../../../../../packaging/release-notes.en.md");

fn current_notes() -> &'static str {
    if crate::i18n::english() {
        CURRENT_NOTES_EN
    } else {
        CURRENT_NOTES
    }
}

fn localized_notes(update: &Update) -> &str {
    update.localized_notes(crate::i18n::english())
}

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

fn mirror_order(state: &Center, theme: &KunTheme) -> impl IntoElement {
    let mirrors = update::mirrors::resolve_order(&state.prefs.mirror_order);
    let customized = mirrors
        .iter()
        .map(|mirror| mirror.id)
        .ne(update::mirrors::builtin().iter().map(|mirror| mirror.id));
    let total = mirrors.len();
    let secondary = theme.secondary_text();
    let rows = mirrors.into_iter().enumerate().map(move |(index, mirror)| {
        let up = SharedString::from(format!("update-mirror-up-{}", mirror.id));
        let down = SharedString::from(format!("update-mirror-down-{}", mirror.id));
        div()
            .flex()
            .items_center()
            .gap(px(8.))
            .py(px(5.))
            .child(
                div()
                    .w(px(16.))
                    .flex_shrink_0()
                    .text_color(secondary)
                    .child(format!("{}", index + 1)),
            )
            .child(div().flex_1().min_w_0().truncate().child(mirror.name))
            .child(
                icon_button(up, IconName::ChevronUp, t("上移", "Move up"))
                    .w(px(24.))
                    .h(px(24.))
                    .disabled(index == 0)
                    .on_click(move |_, _, cx| {
                        if cx.global_mut::<Center>().configure(|prefs| {
                            prefs.move_mirror(index, -1);
                        }) {
                            cx.refresh_windows();
                        }
                    }),
            )
            .child(
                icon_button(down, IconName::ChevronDown, t("下移", "Move down"))
                    .w(px(24.))
                    .h(px(24.))
                    .disabled(index + 1 >= total)
                    .on_click(move |_, _, cx| {
                        if cx.global_mut::<Center>().configure(|prefs| {
                            prefs.move_mirror(index, 1);
                        }) {
                            cx.refresh_windows();
                        }
                    }),
            )
    });
    div()
        .pt(px(4.))
        .pb(px(10.))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.))
                .pb(px(4.))
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(t("加速镜像顺序", "Mirror order")),
                )
                .when(customized, |el| {
                    el.child(
                        compact_button(
                            "update-mirrors-reset",
                            t("恢复默认顺序", "Restore default order"),
                        )
                        .ghost()
                        .icon(IconName::RotateCw)
                        .on_click(|_, _, cx| {
                            if cx
                                .global_mut::<Center>()
                                .configure(|prefs| prefs.mirror_order.clear())
                            {
                                cx.refresh_windows();
                            }
                        }),
                    )
                }),
        )
        .children(rows)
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
            accent,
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
            accent,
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
    let notes: &str = match offer {
        Some(release) => localized_notes(release),
        None => current_notes(),
    };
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
    let mirrors_enabled = state.prefs.mirrors_enabled();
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
                "启动 1 分钟后首次检查，之后每 2 小时检查一次。",
                "First check one minute after launch, then every two hours.",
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
        ))
        .child(div().h(px(1.)).bg(theme.line_soft))
        .child(preference(
            t("国内加速镜像", "Release mirrors"),
            t(
                "GitHub 直连失败时按下方顺序尝试加速镜像；镜像仅作传输加速，更新清单与安装包仍校验签名。",
                "Try these mirrors in order when GitHub is unreachable. Mirrors only accelerate transport; manifests and packages are still signature-verified.",
            ),
            Switch::new("update-use-mirrors")
                .small()
                .checked(mirrors_enabled)
                .on_change(|value, _, cx| {
                    cx.global_mut::<Center>()
                        .configure(|p| p.use_mirrors = Some(*value));
                    cx.refresh_windows();
                }),
            theme,
        ))
        .when(mirrors_enabled, |card| card.child(mirror_order(state, theme)));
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

/// Renders a compact update notification anchored to the bottom-right corner,
/// matching the appearance of other desktop update toasts. Background checks
/// raise it as soon as an offer arrives; Help -> Check for Updates opens it
/// explicitly, and closing it quiets that version for this window.
pub(crate) fn render_popup(
    app: &KunTerminalApp,
    theme: &KunTheme,
    window: &mut Window,
    cx: &mut Context<KunTerminalApp>,
) -> Option<AnyElement> {
    // The Settings > About page already shows the full update card.
    if app.current_tab == crate::app::MainTab::Settings
        && app.settings_tab == crate::app::SettingsTab::About
    {
        return None;
    }
    let (offered, checking, downloading, in_place, package_ready, problem, checked, skipped, offer, primary_button) = {
        let state = cx.try_global::<Center>()?;
        let offered = state.offer.as_ref().map(|release| release.version.clone());
        let auto_show = offered
            .as_deref()
            .is_some_and(|version| app.update_popup_dismissed.as_deref() != Some(version));
        if !app.update_popup_open && !auto_show {
            return None;
        }
        let downloading = match &state.activity {
            Activity::Downloading { bytes, .. } => Some((
                *bytes,
                state.offer.as_ref().map_or(1, |release| release.size.max(1)),
            )),
            _ => None,
        };
        (
            offered,
            matches!(state.activity, Activity::Checking),
            downloading,
            state.in_place,
            state.package.is_some(),
            state.problem.clone(),
            state.checked,
            state.prefs.skipped.clone(),
            state.offer.is_some(),
            primary(state),
        )
    };
    let version = offered
        .clone()
        .unwrap_or_else(|| VERSION.to_string());
    let notes = cx
        .try_global::<Center>()
        .and_then(|state| state.offer.as_ref())
        .map(|release| localized_notes(release).to_owned())
        .filter(|notes| !notes.trim().is_empty())
        .unwrap_or_default();

    let (title, headline, detail) = if checking {
        (
            t("检查更新", "Check for Updates"),
            format!(
                "KunTerminal v{VERSION} · {}",
                t("正在检查更新…", "Checking for updates…")
            ),
            String::new(),
        )
    } else if let Some((received, total)) = downloading {
        (
            t("正在下载更新", "Downloading update"),
            format!(
                "KunTerminal v{version} · {}",
                t("正在下载…", "Downloading…")
            ),
            format!(
                "{}  {} / {}  ·  {}%",
                t("正在下载", "Downloading"),
                bytes(received),
                bytes(total),
                received.saturating_mul(100) / total.max(1)
            ),
        )
    } else if let Some(problem) = problem {
        (
            if offer {
                t("更新失败", "Update failed")
            } else {
                t("无法检查更新", "Update check failed")
            },
            format!("KunTerminal v{}", VERSION),
            problem,
        )
    } else if package_ready {
        (
            t("可用更新", "Update available"),
            format!(
                "KunTerminal v{version} {}",
                t("已准备就绪", "is ready")
            ),
            t(
                "更新期间您的终端会话不会中断。",
                "Your terminal sessions keep running during the update.",
            )
            .to_string(),
        )
    } else if offer {
        (
            t("可用更新", "Update available"),
            format!(
                "KunTerminal v{version} {}",
                t("可以更新", "is available")
            ),
            if in_place {
                t(
                    "更新期间您的终端会话不会中断。",
                    "Your terminal sessions keep running during the update.",
                )
                .to_string()
            } else {
                t(
                    "此版本需通过包管理器或 GitHub 手动升级。",
                    "Update this edition using the package manager or GitHub.",
                )
                .to_string()
            },
        )
    } else if let Some(skipped) = skipped.filter(|_| checked) {
        (
            t("已跳过此版本", "Version skipped"),
            format!("KunTerminal v{skipped}"),
            String::new(),
        )
    } else if checked {
        (
            t("已是最新版本", "Up to date"),
            format!(
                "KunTerminal v{VERSION} {}",
                t("已是最新", "is up to date")
            ),
            String::new(),
        )
    } else {
        (
            t("检查更新", "Check for Updates"),
            format!("KunTerminal v{}", VERSION),
            t(
                "从 GitHub Releases 获取更新",
                "Updates from GitHub Releases",
            )
            .to_string(),
        )
    };

    let header = div()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(8.))
        .child(
            div()
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(if offer || package_ready {
                    theme.accent_text()
                } else {
                    theme.secondary_text()
                })
                .child(title),
        )
        .child(
            icon_button("update-popup-close", IconName::X, t("关闭", "Close"))
                .on_click(cx.listener(|app, _, _, cx| app.close_update_popup(cx))),
        );

    let mut body = div()
        .flex()
        .flex_col()
        .gap(px(4.))
        .child(
            div()
                .text_sm()
                .font_weight(FontWeight::BOLD)
                .child(headline),
        );
    if !detail.is_empty() {
        body = body.child(
            div()
                .text_xs()
                .line_height(px(18.))
                .text_color(theme.secondary_text())
                .child(detail),
        );
    }
    if let Some((received, total)) = downloading {
        body = body.child(
            div()
                .w_full()
                .h(px(5.))
                .mt(px(6.))
                .rounded_full()
                .bg(theme.line_soft)
                .overflow_hidden()
                .child(
                    div()
                        .h_full()
                        .w(relative((received as f32 / total as f32).clamp(0., 1.)))
                        .rounded_full()
                        .bg(theme.primary),
                ),
        );
    }

    let notes_section = if notes.is_empty() {
        None
    } else {
        let key = SharedString::from(format!("update-toast-notes-{version}"));
        let expanded = window.use_keyed_state(key, cx, |_, _| false);
        let open = *expanded.read(cx);
        Some(
            div()
                .flex()
                .flex_col()
                .gap(px(6.))
                .child(
                    compact_button("update-notes-link", t("发行说明", "Release notes"))
                        .ghost()
                        .icon(if open {
                            IconName::ChevronUp
                        } else {
                            IconName::ChevronDown
                        })
                        .on_click(move |_, window, cx| {
                            expanded.update(cx, |value, cx| {
                                *value = !*value;
                                cx.notify();
                            });
                            window.refresh();
                        }),
                )
                .when(open, |el| {
                    el.child(
                        div()
                            .id("update-toast-notes-scroll")
                            .max_h(px(190.))
                            .overflow_y_scroll()
                            .rounded(px(8.))
                            .border_1()
                            .border_color(theme.line_soft)
                            .bg(theme.canvas)
                            .p(px(10.))
                            .child(super::notes::render(
                                "update-toast-notes",
                                &notes,
                                theme,
                                cx,
                            )),
                    )
                }),
        )
    };

    let card = div()
        .id("update-popup-card")
        .w(px(340.))
        .max_w_full()
        .flex()
        .flex_col()
        .gap(px(10.))
        .p(px(14.))
        .rounded(px(12.))
        .border_1()
        .border_color(theme.line)
        .bg(theme.surface)
        .shadow_lg()
        .occlude()
        .child(header)
        .child(body)
        .when_some(notes_section, |el, notes| el.child(notes))
        .child(
            primary_button
                .w_full()
                .h(px(34.))
                .rounded(px(8.)),
        );

    Some(
        div()
            .absolute()
            .bottom(px(18.))
            .right(px(18.))
            .w(px(340.))
            .max_w_full()
            .child(enter_panel(card, "update-toast", cx))
            .into_any_element(),
    )
}
