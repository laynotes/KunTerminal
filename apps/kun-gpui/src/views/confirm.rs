//! Window-local confirmations. Only explicit acceptance resolves to `Ok(true)`.
use crate::i18n::tr;
use gpui_kit::assets::IconName;
use gpui_kit::base::TestTextExt;
use gpui_kit::component::button::{Button, ButtonVariant, ButtonVariants};
use gpui_kit::component::dialog::{self, DialogEntrance, DialogFooter};
use gpui_kit::component::{ActiveTheme, Icon, WindowExt};
use gpui_kit::{
    App, FontWeight, InteractiveElement, ParentElement, SharedString, Styled, TestSupportExt,
    Window, div, px,
};

#[cfg(test)]
use gpui_kit::AppContext as _;
#[cfg(test)]
use gpui_kit::test::TestWindowExt as _;

pub(crate) struct Confirm {
    icon: IconName,
    title: SharedString,
    details: SharedString,
    target_version: Option<SharedString>,
    ok: SharedString,
    cancel: SharedString,
    danger: bool,
    panel: Option<SharedString>,
    counts: Vec<(&'static str, usize)>,
    warning: Option<SharedString>,
    code: Option<SharedString>,
    production: bool,
}

impl Confirm {
    pub(crate) fn new(
        icon: IconName,
        title: impl Into<SharedString>,
        details: &str,
        ok: impl Into<SharedString>,
    ) -> Self {
        Self {
            icon,
            title: title.into(),
            details: details.to_owned().into(),
            target_version: None,
            ok: ok.into(),
            cancel: tr("取消").into(),
            danger: false,
            panel: None,
            counts: Vec::new(),
            warning: None,
            code: None,
            production: false,
        }
    }

    pub(crate) fn danger(mut self) -> Self {
        self.danger = true;
        self
    }
    pub(crate) fn cancel(mut self, label: &'static str) -> Self {
        self.cancel = label.into();
        self
    }
    pub(crate) fn panel(mut self, text: impl Into<SharedString>) -> Self {
        self.panel = Some(text.into());
        self
    }
    pub(crate) fn target_version(mut self, version: &str) -> Self {
        self.target_version = Some(format!("v{version}").into());
        self
    }
    pub(crate) fn counts(mut self, rows: impl IntoIterator<Item = (&'static str, usize)>) -> Self {
        self.counts.extend(rows);
        self
    }
    pub(crate) fn warning(mut self, text: impl Into<SharedString>) -> Self {
        self.warning = Some(text.into());
        self
    }
    pub(crate) fn code(mut self, code: impl Into<SharedString>) -> Self {
        self.code = Some(code.into());
        self
    }
    pub(crate) fn production(mut self, production: bool) -> Self {
        self.production = production;
        self
    }

    pub(crate) fn open(
        self,
        window: &mut Window,
        cx: &mut App,
    ) -> impl Future<Output = Result<bool, async_channel::RecvError>> + use<> {
        let (sender, receiver) = async_channel::bounded(1);
        // Dispatch from each button, not the focused view underneath a stacked dialog.
        let cancel = cx.focus_handle();
        let accept = cx.focus_handle();
        window.open_alert_dialog(cx, move |alert, window, cx| {
            let theme = cx.theme();
            let narrow = window.viewport_size().width < px(450.);
            let width = if self.code.is_some() {
                560.
            } else if self.warning.is_some()
                || !self.counts.is_empty()
                || self.panel.as_ref().is_some_and(|text| text.contains('\n'))
                || self.details.chars().count() > 80
            {
                480.
            } else {
                400.
            };
            let accent = if self.danger {
                theme.danger
            } else {
                theme.primary
            };
            let mut body = div()
                .id("confirm-description")
                .test_support()
                .flex_shrink_0()
                .flex()
                .flex_col()
                .w_full()
                .min_w_0()
                .gap(px(12.))
                .pt(px(4.))
                .text_sm()
                .whitespace_normal()
                .text_color(theme.muted_foreground);
            let block = || {
                div()
                    .w_full()
                    .min_w_0()
                    .rounded(px(7.))
                    .bg(theme.muted)
                    .text_color(theme.foreground)
                    .px_3()
                    .py_2()
            };
            if let Some(version) = &self.target_version {
                body = body.child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_2()
                        .child(self.details.clone())
                        .child(
                            Icon::new(IconName::ArrowRight)
                                .size(px(14.))
                                .text_color(theme.muted_foreground),
                        )
                        .child(
                            div()
                                .min_w_0()
                                .text_color(theme.link)
                                .font_weight(FontWeight::MEDIUM)
                                .child(version.clone()),
                        ),
                );
            } else if !self.details.is_empty() {
                body = body.child(
                    div()
                        .id("confirm-intro")
                        .test_support()
                        .child(self.details.clone().test_text(self.details.clone())),
                );
            }
            if let Some(text) = &self.panel {
                let mut panel = block().flex().items_start().gap_2();
                if self.production {
                    panel = panel.child(
                        div()
                            .flex_shrink_0()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.danger)
                            .child(tr("生产环境")),
                    );
                }
                body = body.child(
                    panel.child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(text.clone().test_text(text.clone())),
                    ),
                );
            }
            if !self.counts.is_empty() {
                body = body.child(block().flex().flex_col().gap_1().children(
                    self.counts.iter().map(|(label, value)| {
                        div()
                            .flex()
                            .justify_between()
                            .gap_3()
                            .child(div().flex_1().min_w_0().child(*label))
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(value.to_string()),
                            )
                    }),
                ));
            }
            if let Some(code) = &self.code {
                body = body.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(div().text_xs().child(tr("命令预览")))
                        .child(
                            block()
                                .id("confirm-code")
                                .test_support()
                                .font_family(theme.mono_font_family.clone())
                                .whitespace_normal()
                                .child(code.clone().test_text(code.clone())),
                        ),
                );
            }
            if let Some(text) = &self.warning {
                body = body.child(
                    div()
                        .flex()
                        .items_start()
                        .gap_2()
                        .text_color(theme.foreground)
                        .child(
                            div().flex_shrink_0().pt(px(4.)).child(
                                Icon::new(IconName::TriangleAlert)
                                    .size(px(14.))
                                    .text_color(theme.danger),
                            ),
                        )
                        .child(
                            div()
                                .min_w_0()
                                .flex_1()
                                .child(text.clone().test_text(text.clone())),
                        ),
                );
            }
            let cancel = cancel.clone();
            let accept = accept.clone();
            let ok = sender.clone();
            let close = sender.clone();
            let button = |id: &'static str, label: SharedString| {
                Button::new(id)
                    .label(label)
                    .min_w(px(if narrow { 64. } else { 80. }))
                    .h(px(34.))
            };
            alert
                .centered()
                .entrance(DialogEntrance::FadeSlide)
                .width(px(width))
                .p(px(if narrow { 14. } else { 20. }))
                .gap(px(16.))
                .rounded(px(12.))
                .icon(
                    div().flex_shrink_0().pt(px(2.)).child(
                        Icon::new(self.icon.clone())
                            .size(px(16.))
                            .text_color(accent),
                    ),
                )
                .title(self.title.clone())
                .child(body)
                .footer(
                    DialogFooter::new()
                        .flex_wrap()
                        .border_t_1()
                        .border_color(theme.border)
                        .pt(px(14.))
                        .child(
                            button("cancel", self.cancel.clone())
                                .track_focus(&cancel)
                                .on_click(move |_, w, cx| {
                                    cancel.dispatch_action(&dialog::Cancel, w, cx)
                                }),
                        )
                        .child(
                            button("ok", self.ok.clone())
                                .with_variant(if self.danger {
                                    ButtonVariant::Danger
                                } else {
                                    ButtonVariant::Primary
                                })
                                .track_focus(&accept)
                                .on_click(move |_, w, cx| {
                                    accept.dispatch_action(
                                        &dialog::Confirm { secondary: false },
                                        w,
                                        cx,
                                    )
                                }),
                        ),
                )
                .on_ok(move |_, _, _| {
                    let _ = ok.try_send(true);
                    true
                })
                .on_close(move |_, _, _| {
                    let _ = close.try_send(false);
                })
        });
        async move { receiver.recv().await }
    }
}

/// Test helpers: drive the in-app confirmation dialog the way a user does.
#[cfg(test)]
pub(crate) trait ConfirmTestExt {
    /// Whether a confirm dialog is open in any window of this app.
    fn has_confirm_dialog(&mut self) -> bool;
    /// Title and description of the open confirm dialog.
    fn pending_confirm(&mut self) -> Option<(String, String)>;
    /// Click OK (`true`) or Cancel (`false`) on the open confirm dialog.
    fn answer_confirm(&mut self, accept: bool);
}

#[cfg(test)]
impl ConfirmTestExt for gpui_kit::TestAppContext {
    fn has_confirm_dialog(&mut self) -> bool {
        self.windows().iter().any(|handle| {
            self.update_window(*handle, |_, window, cx| {
                window.render_frame(cx);
                window.try_find("confirm-description").is_some()
            })
            .unwrap_or(false)
        })
    }

    fn pending_confirm(&mut self) -> Option<(String, String)> {
        use gpui_kit::base::test_support::{snapshots, texts};
        self.windows().into_iter().find_map(|handle| {
            self.update_window(handle, |_, window, cx| {
                window.render_frame(cx);
                let body = window.try_find("confirm-description")?;
                let title = snapshots(window)
                    .into_iter()
                    .find(|node| node.role() == Some(gpui_kit::Role::AlertDialog))?;
                let detail = texts(window)
                    .into_iter()
                    .filter(|text| text.path().starts_with(body.path()))
                    .map(|text| text.text().to_owned())
                    .collect::<Vec<_>>()
                    .join("\n");
                Some((title.label()?.to_owned(), detail))
            })
            .ok()
            .flatten()
        })
    }

    fn answer_confirm(&mut self, accept: bool) {
        let target = if accept { "ok" } else { "cancel" };
        let mut answered = false;
        for handle in self.windows() {
            answered = self
                .update_window(handle, |_, window, cx| {
                    window.render_frame(cx);
                    if window.try_find("confirm-description").is_none() {
                        return false;
                    }
                    window.click(target, cx);
                    true
                })
                .unwrap_or(false);
            if answered {
                break;
            }
        }
        assert!(answered, "no confirm dialog is open");
    }
}

/// An empty Root-wrapped window for tests that only need a window to open
/// confirmation dialogs in.
#[cfg(test)]
pub(crate) fn test_window(cx: &mut gpui_kit::TestAppContext) -> &mut gpui_kit::VisualTestContext {
    struct Host;
    impl gpui_kit::Render for Host {
        fn render(
            &mut self,
            _: &mut Window,
            _: &mut gpui_kit::Context<Self>,
        ) -> impl gpui_kit::IntoElement {
            div()
        }
    }
    let (_, vcx) =
        cx.add_window_view(|window, cx| gpui_kit::base::Root::new(cx.new(|_| Host), window, cx));
    vcx.simulate_resize(gpui_kit::size(px(800.), px(600.)));
    vcx
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::TestAppContext;
    use gpui_kit::test::TestWindowExt;

    fn open(
        cx: &mut TestAppContext,
    ) -> (
        &mut gpui_kit::VisualTestContext,
        impl Future<Output = Result<bool, async_channel::RecvError>> + use<>,
    ) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            cx.set_reduce_motion(true);
        });
        let vcx = test_window(cx);
        let confirmation = vcx.update(|window, cx| {
            Confirm::new(
                IconName::Trash,
                "Delete?",
                "This cannot be undone.",
                "Delete",
            )
            .danger()
            .open(window, cx)
        });
        vcx.update(|window, cx| window.render_frame(cx));
        (vcx, confirmation)
    }

    #[gpui_kit::test]
    fn long_preview_scrolls_without_moving_actions(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            cx.set_reduce_motion(true);
        });
        let vcx = test_window(cx);
        vcx.simulate_resize(gpui_kit::size(px(345.), px(390.)));
        let confirmation = vcx.update(|window, cx| {
            Confirm::new(
                IconName::Terminal,
                "Run this command?",
                "Target terminal",
                "Run",
            )
            .panel("production-web-01")
            .production(true)
            .code("echo sample\n".repeat(60))
            .open(window, cx)
        });
        vcx.run_until_parked();
        vcx.update(|window, cx| {
            window.render_frame(cx);
            let ok = window.find("ok").bounds();
            let cancel = window.find("cancel").bounds();
            assert!(cancel.left() >= px(0.) && cancel.right() <= ok.left());
            assert!(
                ok.right() <= window.viewport_size().width
                    && ok.bottom() <= window.viewport_size().height
            );
            assert!(window.find("confirm-code").bounds().bottom() > ok.top());
            window.scroll(
                "confirm-intro",
                gpui_kit::ScrollDelta::Lines(gpui_kit::point(0., -200.)),
                cx,
            );
            window.render_frame(cx);
            assert!(window.find("confirm-code").bounds().bottom() <= ok.top());
            assert_eq!(window.find("ok").bounds(), ok);
            window.click("cancel", cx);
        });
        vcx.run_until_parked();
        assert!(!cx.foreground_executor().block_on(confirmation).unwrap());
    }

    #[gpui_kit::test]
    fn clicking_ok_resolves_true(cx: &mut TestAppContext) {
        let (vcx, confirmation) = open(cx);
        assert_eq!(
            vcx.pending_confirm(),
            Some(("Delete?".into(), "This cannot be undone.".into()))
        );
        vcx.update(|window, cx| {
            assert!(window.try_find("confirm-description").is_some());
            window.click("ok", cx)
        });
        vcx.run_until_parked();
        let answer = cx.foreground_executor().block_on(confirmation).unwrap();
        assert!(answer);
    }

    #[gpui_kit::test]
    fn clicking_cancel_resolves_false(cx: &mut TestAppContext) {
        let (vcx, confirmation) = open(cx);
        vcx.update(|window, cx| window.click("cancel", cx));
        vcx.run_until_parked();
        assert!(!vcx.has_confirm_dialog());
        let answer = cx.foreground_executor().block_on(confirmation).unwrap();
        assert!(!answer);
    }

    #[gpui_kit::test]
    fn escape_resolves_false(cx: &mut TestAppContext) {
        let (vcx, confirmation) = open(cx);
        vcx.update(|window, cx| window.press("escape", cx));
        vcx.run_until_parked();
        let answer = cx.foreground_executor().block_on(confirmation).unwrap();
        assert!(!answer);
    }

    // Habitual Enter (e.g. right after a paste) must not confirm: initial
    // focus lands on Cancel, the first button in the footer.
    #[gpui_kit::test]
    fn enter_on_initial_focus_cancels(cx: &mut TestAppContext) {
        let (vcx, confirmation) = open(cx);
        vcx.run_until_parked();
        vcx.update(|window, cx| window.press("enter", cx));
        vcx.run_until_parked();
        let answer = cx.foreground_executor().block_on(confirmation).unwrap();
        assert!(!answer);
    }
}
