use gpui_kit::assets::IconName;
use gpui_kit::base::FocusTrapElement;
use gpui_kit::component::button::ButtonVariants;
use gpui_kit::component::{Disableable, Icon};
use gpui_kit::{AnyElement, Context, FontWeight, KeyDownEvent, Role, div, prelude::*, px};
use kun_core::sftp::ConflictPolicy;

use crate::app::KunTerminalApp;
use crate::app::sftp::{SftpAction, SftpUi};
use crate::theme::KunTheme;
use crate::views::controls::{action_button, icon_button};

use super::{MONO_FONT, toolbar_action};

pub(crate) fn render_transfer_conflict(
    state: &SftpUi,
    theme: &KunTheme,
    cx: &Context<KunTerminalApp>,
) -> Option<AnyElement> {
    let pending = state.conflict()?;
    let app = cx.weak_entity();
    let cancel = SftpAction::ResolveConflict(None);
    let keep_both = SftpAction::ResolveConflict(Some(ConflictPolicy::KeepBoth));
    let overwrite = SftpAction::ResolveConflict(Some(ConflictPolicy::Replace));
    let destination = pending.details.destination.clone();
    let suggestion = format!(
        "{} {}",
        crate::i18n::tr("保留两者时，新内容将保存为"),
        pending.details.suggested_name
    );
    let message = if pending.details.can_replace {
        crate::i18n::tr("目标已存在同名文件，请选择本次传输的处理方式。")
    } else {
        crate::i18n::tr("目标已存在同名条目，可换个名字保留两者。")
    };

    Some(
        div()
            .id("sftp-conflict-overlay")
            .absolute()
            .inset_0()
            .occlude()
            .bg(theme.overlay)
            .p(px(24.0))
            .flex()
            .items_center()
            .justify_center()
            .child(
                div()
                    .id("sftp-conflict-dialog")
                    .role(Role::Dialog)
                    .aria_label(crate::i18n::tr("文件名冲突"))
                    .w(px(460.0))
                    .max_w_full()
                    .max_h_full()
                    .flex()
                    .flex_col()
                    .overflow_hidden()
                    .bg(theme.surface)
                    .border_1()
                    .border_color(theme.line_soft)
                    .rounded(px(10.0))
                    .shadow_lg()
                    .capture_key_down(cx.listener(|app, event: &KeyDownEvent, window, cx| {
                        if event.keystroke.key == "escape" {
                            cx.stop_propagation();
                            app.handle_sftp_action(SftpAction::ResolveConflict(None), window, cx);
                        }
                    }))
                    .child(
                        div()
                            .px(px(20.0))
                            .py(px(16.0))
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .justify_between()
                            .bg(theme.surface_strong)
                            .border_b_1()
                            .border_color(theme.line_soft)
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(10.0))
                                    .child(
                                        div()
                                            .size(px(30.0))
                                            .rounded(px(8.0))
                                            .bg(theme.warning_soft)
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .text_color(theme.warning)
                                            .child(
                                                Icon::new(IconName::TriangleAlert).size(px(16.0)),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(17.0))
                                            .font_weight(FontWeight::BOLD)
                                            .child(crate::i18n::tr("文件名冲突")),
                                    ),
                            )
                            .child(toolbar_action(
                                icon_button(
                                    "sftp-conflict-close",
                                    IconName::X,
                                    crate::i18n::tr("取消"),
                                ),
                                cancel.clone(),
                                &app,
                            )),
                    )
                    .child(
                        div()
                            .id("sftp-conflict-body")
                            .min_h_0()
                            .overflow_y_scroll()
                            .p(px(20.0))
                            .flex()
                            .flex_col()
                            .gap(px(14.0))
                            .child(
                                div()
                                    .rounded(px(6.0))
                                    .border_l_2()
                                    .border_color(theme.warning)
                                    .bg(theme.surface_strong)
                                    .px(px(12.0))
                                    .py(px(10.0))
                                    .text_sm()
                                    .text_color(theme.muted_strong)
                                    .child(message),
                            )
                            .child(
                                div()
                                    .p(px(12.0))
                                    .flex()
                                    .flex_col()
                                    .gap(px(6.0))
                                    .rounded(px(6.0))
                                    .border_1()
                                    .border_color(theme.line_soft)
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(theme.muted_strong)
                                            .child(crate::i18n::tr("冲突文件")),
                                    )
                                    .child(
                                        div().text_xs().font_family(MONO_FONT).child(destination),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(theme.muted_strong)
                                            .child(suggestion),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .px(px(20.0))
                            .py(px(16.0))
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .justify_end()
                            .flex_wrap()
                            .gap(px(8.0))
                            .bg(theme.surface_strong)
                            .border_t_1()
                            .border_color(theme.line_soft)
                            .child(toolbar_action(
                                action_button("sftp-conflict-cancel", crate::i18n::tr("取消"))
                                    .min_w(px(108.0)),
                                cancel,
                                &app,
                            ))
                            .child(toolbar_action(
                                action_button("sftp-conflict-keep", crate::i18n::tr("保留两者"))
                                    .primary()
                                    .min_w(px(108.0)),
                                keep_both,
                                &app,
                            ))
                            .child(toolbar_action(
                                action_button(
                                    "sftp-conflict-overwrite",
                                    crate::i18n::tr("覆盖原文件"),
                                )
                                .danger()
                                .min_w(px(108.0))
                                .disabled(!pending.details.can_replace),
                                overwrite,
                                &app,
                            )),
                    )
                    .focus_trap("sftp-conflict-focus", &state.conflict_focus)
                    .map(|el| crate::views::controls::enter_dialog(el, cx)),
            )
            .into_any_element(),
    )
}
