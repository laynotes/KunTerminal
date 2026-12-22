use gpui_kit::assets::IconName;
use gpui_kit::base::FocusTrapElement;
use gpui_kit::component::button::ButtonVariants;
use gpui_kit::component::input::Input;
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{Disableable, Icon, Sizable};
use gpui_kit::{AnyElement, Context, FontWeight, KeyDownEvent, Role, div, prelude::*, px};
use kun_core::sftp::EntryKind;

use crate::app::KunTerminalApp;
use crate::app::sftp::{FileOperation, SftpAction, SftpUi};
use crate::i18n::tr;
use crate::theme::KunTheme;

use super::{format_bytes, toolbar_action};
use crate::views::controls::{action_button, enter_backdrop, icon_button};

pub(crate) fn render_file_operation(
    state: &SftpUi,
    theme: &KunTheme,
    cx: &Context<KunTerminalApp>,
) -> Option<AnyElement> {
    let dialog = state.file_operation.as_ref()?;
    let app = cx.weak_entity();
    let title = dialog.operation.title();
    let deleting = matches!(dialog.operation, FileOperation::Delete(_));
    let ready = !dialog.busy
        && if deleting {
            dialog.preview().is_some()
        } else {
            dialog
                .input
                .as_ref()
                .is_some_and(|input| !input.read(cx).value().trim().is_empty())
        };
    let icon = match &dialog.operation {
        FileOperation::Create(_) => IconName::FolderPlus,
        FileOperation::Rename(_) => IconName::Pencil,
        FileOperation::Delete(_) => IconName::Trash,
    };
    let summary = match &dialog.operation {
        FileOperation::Delete(files) => div()
            .min_h_0()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .p(px(8.0))
                    .rounded(px(5.0))
                    .text_xs()
                    .bg(theme.danger_soft)
                    .text_color(theme.error_text())
                    .children(
                        dialog
                            .preview_loading
                            .then(|| Spinner::new().with_size(px(13.0))),
                    )
                    .child(match dialog.preview() {
                        Some((count, bytes)) => {
                            if crate::i18n::english() {
                                let unit = if count == 1 { "item" } else { "items" };
                                format!(
                                    "Permanently delete {count} {unit} · {}",
                                    format_bytes(bytes)
                                )
                            } else {
                                format!("将永久删除 {count} 项 · {}", format_bytes(bytes))
                            }
                        }
                        None if dialog.preview_loading => tr("正在统计选中的文件和目录…").into(),
                        None => tr("删除预览未完成。").into(),
                    }),
            )
            .child(
                div()
                    .id("sftp-delete-preview-list")
                    .max_h(px(148.0))
                    .overflow_y_scrollbar()
                    .rounded(px(5.0))
                    .bg(theme.canvas)
                    .p(px(5.0))
                    .children(files.iter().map(|file| {
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .p(px(5.0))
                            .child(
                                Icon::new(match file.kind {
                                    EntryKind::Directory => IconName::Folder,
                                    EntryKind::Symlink => IconName::Link,
                                    EntryKind::File | EntryKind::Other => IconName::File,
                                })
                                .size(px(13.0))
                                .flex_shrink_0()
                                .text_color(theme.secondary_text()),
                            )
                            .child(
                                div()
                                    .min_w_0()
                                    .flex_1()
                                    .text_xs()
                                    .truncate()
                                    .child(file.name.clone()),
                            )
                            .when_some(file.bytes, |el, bytes| {
                                el.child(
                                    div()
                                        .text_size(px(10.0))
                                        .text_color(theme.secondary_text())
                                        .child(format_bytes(bytes)),
                                )
                            })
                    })),
            )
            .into_any_element(),
        _ => {
            let input = dialog.input.as_ref()?;
            let location = match &dialog.operation {
                FileOperation::Create(parent) => parent.path.label(),
                FileOperation::Rename(file) => file.source.path.label(),
                FileOperation::Delete(_) => unreachable!(),
            };
            div()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(6.0))
                .child(
                    div()
                        .text_size(px(11.0))
                        .truncate()
                        .font_family("monospace")
                        .text_color(theme.secondary_text())
                        .child(location),
                )
                .child(
                    Input::new(input)
                        .aria_label(tr("文件或目录名"))
                        .disabled(dialog.busy),
                )
                .into_any_element()
        }
    };

    Some(
        div()
            .id("file-operation-overlay")
            .absolute()
            .inset_0()
            .occlude()
            .bg(theme.overlay)
            .flex()
            .items_center()
            .justify_center()
            .p(px(24.0))
            .child(
                div()
                    .id("file-operation-dialog")
                    .role(Role::Dialog)
                    .aria_label(title)
                    .focus_trap("sftp-operation-focus", &dialog.focus)
                    .w(px(440.0))
                    .max_w_full()
                    .max_h_full()
                    .flex()
                    .flex_col()
                    .border_1()
                    .border_color(theme.line)
                    .rounded(px(10.0))
                    .bg(theme.surface)
                    .overflow_hidden()
                    .capture_key_down(cx.listener(|app, event: &KeyDownEvent, window, cx| {
                        if event.keystroke.key == "escape" {
                            cx.stop_propagation();
                            app.handle_sftp_action(SftpAction::CancelFileOperation, window, cx);
                        }
                    }))
                    .child(
                        div()
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .px(px(18.0))
                            .py(px(12.0))
                            .bg(theme.surface_strong)
                            .border_b_1()
                            .border_color(theme.line_soft)
                            .child(Icon::new(icon).size(px(16.0)).text_color(if deleting {
                                theme.error_text()
                            } else {
                                theme.accent_text()
                            }))
                            .child(
                                div()
                                    .flex_1()
                                    .text_sm()
                                    .font_weight(FontWeight::BOLD)
                                    .child(title),
                            )
                            .child(
                                toolbar_action(
                                    icon_button("file-operation-close", IconName::X, tr("关闭")),
                                    SftpAction::CancelFileOperation,
                                    &app,
                                )
                                .disabled(!dialog.can_cancel()),
                            ),
                    )
                    .child(
                        div()
                            .min_h_0()
                            .flex()
                            .flex_col()
                            .gap(px(10.0))
                            .p(px(18.0))
                            .child(summary)
                            .when_some(dialog.error.as_deref(), |el, error| {
                                el.child(
                                    div()
                                        .rounded(px(4.0))
                                        .p(px(7.0))
                                        .bg(theme.danger_soft)
                                        .text_xs()
                                        .text_color(theme.error_text())
                                        .child(crate::i18n::error(&error)),
                                )
                            }),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .flex()
                            .justify_end()
                            .gap(px(8.0))
                            .px(px(18.0))
                            .py(px(12.0))
                            .border_t_1()
                            .border_color(theme.line_soft)
                            .child(
                                toolbar_action(
                                    action_button("file-operation-cancel", tr("取消")),
                                    SftpAction::CancelFileOperation,
                                    &app,
                                )
                                .disabled(!dialog.can_cancel()),
                            )
                            .child(
                                toolbar_action(
                                    action_button(
                                        "file-operation-confirm",
                                        if dialog.busy && !dialog.preview_loading {
                                            tr("处理中…")
                                        } else if deleting {
                                            tr("删除")
                                        } else {
                                            tr("确定")
                                        },
                                    )
                                    .when(deleting, |el| el.danger())
                                    .when(!deleting, |el| el.primary()),
                                    SftpAction::ConfirmFileOperation,
                                    &app,
                                )
                                .disabled(!ready),
                            ),
                    )
                    .map(|el| crate::views::controls::enter_dialog(el, cx)),
            )
            .map(|el| enter_backdrop(el, "file-operation-overlay-enter", cx)),
    )
}
