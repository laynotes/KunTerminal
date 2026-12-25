use gpui_kit::assets::IconName;
use gpui_kit::base::{FocusTrapElement, TestSupportExt};
use gpui_kit::component::button::ButtonVariants;
use gpui_kit::component::{Icon, WindowExt};
use gpui_kit::{
    AnyElement, ClipboardItem, Context, FontWeight, KeyDownEvent, MouseButton, Window, div,
    prelude::*, px,
};

use super::{KunTerminalApp, MainTab};
use crate::i18n::tr;
use crate::theme::KunTheme;
use crate::views::controls::{
    compact_button, enter_backdrop, enter_dialog, notice_notification, small_icon_button,
};
use crate::views::settings::SettingsTab;

const VERSION: &str = env!("CARGO_PKG_VERSION");

fn t(zh: &'static str, en: &'static str) -> &'static str {
    if crate::i18n::english() { en } else { zh }
}

fn platform_label() -> String {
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

impl KunTerminalApp {
    pub(super) fn open_about_modal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.quick_open.visible() {
            self.dismiss_quick_open(window, cx);
        }
        if !self.about_modal_open {
            self.about_return_focus = window.focused(cx);
            self.about_modal_open = true;
        }
        window.focus(&self.about_focus, cx);
        self.sync_menus(cx);
        cx.notify();
    }

    pub(super) fn close_about_modal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.about_modal_open {
            return;
        }
        self.about_modal_open = false;
        if let Some(handle) = self.about_return_focus.take() {
            handle.focus(window, cx);
        }
        self.sync_menus(cx);
        cx.notify();
    }

    pub(super) fn render_about_modal(
        &self,
        theme: &KunTheme,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.about_modal_open {
            return None;
        }
        let platform = platform_label();
        let mode = if self.backend.is_daemon() {
            t("独立会话服务", "Background session service")
        } else {
            t("进程内会话", "In-process sessions")
        };
        let copy_text = format!(
            "KunTerminal v{VERSION}\nPlatform: {platform}\nSession mode: {mode}\nUI: GPUI (gpui-kit 1.0.0 / gpui 0.3.0)\nTerminal: alacritty_terminal 0.26.0"
        );
        let row = |label: &'static str, value: String| {
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(12.0))
                .text_xs()
                .child(div().text_color(theme.secondary_text()).child(label))
                .child(div().text_color(theme.text).child(value))
        };
        let card = enter_dialog(
            div()
                .id("about-modal-card")
                .test_support()
                .w(px(388.0))
                .max_w_full()
                .rounded(px(12.0))
                .bg(theme.surface)
                .border_1()
                .border_color(theme.line)
                .shadow_lg()
                .p(px(20.0))
                .flex()
                .flex_col()
                .gap(px(14.0))
                .occlude()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(
                    div()
                        .flex()
                        .items_start()
                        .justify_between()
                        .gap(px(12.0))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(12.0))
                                .child(
                                    div()
                                        .size(px(38.0))
                                        .rounded(px(10.0))
                                        .bg(theme.primary_soft)
                                        .border_1()
                                        .border_color(theme.primary.opacity(0.2))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .flex_shrink_0()
                                        .child(
                                            Icon::new(IconName::SquareTerminal)
                                                .size(px(20.0))
                                                .text_color(theme.accent_text()),
                                        ),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .flex_col()
                                        .gap(px(3.0))
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap(px(8.0))
                                                .child(
                                                    div()
                                                        .text_base()
                                                        .font_weight(FontWeight::BOLD)
                                                        .text_color(theme.text)
                                                        .child("KunTerminal"),
                                                )
                                                .child(
                                                    div()
                                                        .px(px(6.0))
                                                        .py(px(1.5))
                                                        .rounded(px(999.0))
                                                        .bg(theme.primary_soft)
                                                        .text_size(px(11.0))
                                                        .font_weight(FontWeight::SEMIBOLD)
                                                        .text_color(theme.accent_text())
                                                        .child(format!("v{VERSION}")),
                                                ),
                                        )
                                        .child(
                                            div()
                                                .text_xs()
                                                .text_color(theme.secondary_text())
                                                .child(t(
                                                    "GPU 加速的跨平台 SSH / SFTP / 本地终端",
                                                    "GPU-accelerated SSH, SFTP & local terminal",
                                                )),
                                        ),
                                ),
                        )
                        .child(
                            small_icon_button("about-modal-close", IconName::X, tr("关闭"))
                                .on_click(cx.listener(|app, _, window, cx| {
                                    app.close_about_modal(window, cx);
                                })),
                        ),
                )
                .child(
                    div()
                        .rounded(px(8.0))
                        .bg(theme.canvas)
                        .border_1()
                        .border_color(theme.line_soft)
                        .p(px(12.0))
                        .flex()
                        .flex_col()
                        .gap(px(8.0))
                        .child(row(t("运行平台", "Platform"), platform))
                        .child(row(t("会话模式", "Session mode"), mode.to_owned()))
                        .child(row(
                            t("界面框架", "UI framework"),
                            "GPUI (gpui-kit 1.0.0)".to_owned(),
                        ))
                        .child(row(
                            t("终端引擎", "Terminal engine"),
                            "alacritty_terminal 0.26.0".to_owned(),
                        )),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .flex_wrap()
                        .gap(px(8.0))
                        .child(
                            compact_button(
                                "about-modal-full-settings",
                                t("完整关于与许可", "Full info & licenses"),
                            )
                            .ghost()
                            .on_click(cx.listener(
                                |app, _, window, cx| {
                                    app.close_about_modal(window, cx);
                                    app.settings_tab = SettingsTab::About;
                                    app.switch_tab(MainTab::Settings, window, cx);
                                },
                            )),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.0))
                                .child(
                                    compact_button("about-modal-guide", t("功能导览", "Guide"))
                                        .icon(IconName::Info)
                                        .on_click(cx.listener(|app, _, window, cx| {
                                            app.close_about_modal(window, cx);
                                            app.open_interactive_guide(window, cx);
                                        })),
                                )
                                .child(
                                    compact_button(
                                        "about-modal-copy",
                                        t("复制版本信息", "Copy info"),
                                    )
                                    .icon(IconName::Copy)
                                    .on_click(
                                        move |_, window, cx| {
                                            cx.write_to_clipboard(ClipboardItem::new_string(
                                                copy_text.clone(),
                                            ));
                                            window.push_notification(
                                                notice_notification(
                                                    t("已复制版本信息", "Version info copied"),
                                                    cx,
                                                ),
                                                cx,
                                            );
                                        },
                                    ),
                                )
                                .child(
                                    compact_button(
                                        "about-modal-check-updates",
                                        t("检查更新…", "Check for Updates…"),
                                    )
                                    .icon(IconName::RefreshCw)
                                    .primary()
                                    .on_click(cx.listener(
                                        |app, _, window, cx| {
                                            app.close_about_modal(window, cx);
                                            app.open_update_popup(cx);
                                        },
                                    )),
                                ),
                        ),
                ),
            cx,
        );
        let backdrop = div()
            .id("about-modal-backdrop")
            .track_focus(&self.about_focus)
            .focus_trap("about-modal", &self.about_focus)
            .absolute()
            .inset_0()
            .bg(theme.overlay)
            .flex()
            .items_center()
            .justify_center()
            .p(px(20.0))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|app, _, window, cx| app.close_about_modal(window, cx)),
            )
            .on_key_down(cx.listener(|app, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    app.close_about_modal(window, cx);
                    cx.stop_propagation();
                }
            }))
            .child(card);
        Some(enter_backdrop(backdrop, "about-modal-enter", cx))
    }
}
