use gpui_kit::assets::IconName;
use gpui_kit::component::Icon;
use gpui_kit::{
    AnyElement, FontWeight, Hsla, SharedString, WeakEntity, div, prelude::*, px, relative,
};

use crate::app::KunTerminalApp;
use crate::app::sftp::{SftpAction, SftpUi, Side, TransferFile, TransferStatus};
use crate::theme::KunTheme;

use super::{MONO_FONT, button, format_bytes};

pub(super) fn render(
    state: &SftpUi,
    theme: &KunTheme,
    app: &WeakEntity<KunTerminalApp>,
) -> Option<AnyElement> {
    if state.finished.is_empty()
        && state.transfers.is_empty()
        && state.queued.is_empty()
        && state.conflict().is_none()
    {
        return None;
    }

    let finished = state
        .finished
        .iter()
        .enumerate()
        .rev()
        .map(|(index, item)| {
            let file = &item.job.file;
            let (name, label, color, progress, control) = match &item.status {
                TransferStatus::Done { name } => (
                    name.as_str(),
                    crate::i18n::tr("已完成"),
                    theme.accent_text(),
                    Some(1.0),
                    None,
                ),
                TransferStatus::Failed(_) => {
                    let retry = button(
                        SharedString::from(format!("retry-transfer-{index}")),
                        SftpAction::RetryTransfer(item.job.id),
                        app,
                    )
                    .px(px(6.0))
                    .py(px(2.0))
                    .rounded(px(2.0))
                    .bg(theme.danger_soft)
                    .font_weight(FontWeight::BOLD)
                    .text_size(px(10.0))
                    .text_color(theme.error_text())
                    .child(crate::i18n::tr("重试"))
                    .into_any_element();
                    (
                        file.name.as_str(),
                        crate::i18n::tr("失败"),
                        theme.error_text(),
                        fraction(item.bytes, item.total),
                        item.job.can_retry().then_some(retry),
                    )
                }
                TransferStatus::Cancelled => (
                    file.name.as_str(),
                    crate::i18n::tr("已取消"),
                    theme.secondary_text(),
                    fraction(item.bytes, item.total),
                    None,
                ),
                TransferStatus::Skipped => (
                    file.name.as_str(),
                    crate::i18n::tr("已跳过"),
                    theme.secondary_text(),
                    Some(0.0),
                    None,
                ),
            };
            Row {
                file,
                name,
                total: item.total,
                progress,
                label,
                color,
                speed: "—".into(),
                control,
            }
            .render(SharedString::from(format!("finished-{index}")), theme)
        });
    let active = state.transfers.iter().map(|transfer| {
        let file = &transfer.job.file;
        let bytes = transfer.progress.bytes();
        let total = transfer.progress.total_bytes().or(file.bytes);
        let elapsed = transfer.started_at.elapsed().as_secs_f64();
        let speed = if elapsed >= 0.1 && bytes != 0 {
            format!("{}/s", format_bytes((bytes as f64 / elapsed) as u64))
        } else {
            "—".into()
        };
        let cancelling = transfer.progress.is_cancelled();
        let control = (!cancelling)
            .then(|| cancel(SharedString::from(format!("cancel-{}", transfer.job.id)), SftpAction::CancelTransfer(transfer.job.id), theme, app));
        Row {
            file,
            name: &file.name,
            total,
            progress: fraction(bytes, total),
            speed,
            label: if cancelling {
                crate::i18n::tr("正在取消")
            } else {
                crate::i18n::tr("传输中")
            },
            color: theme.accent_text(),
            control,
        }
        .render(SharedString::from(format!("active-{}", transfer.job.id)), theme)
    });
    let conflict = state.conflicts.iter().map(|pending| {
        let file = &pending.job.file;
        Row {
            file,
            name: &file.name,
            total: file.bytes,
            progress: Some(0.0),
            speed: "—".into(),
            label: crate::i18n::tr("待处理重名"),
            color: theme.warning_text(),
            control: None,
        }
        .render(SharedString::from(format!("conflict-{}", pending.job.id)), theme)
    });
    let queued = state.queued.iter().enumerate().map(|(index, job)| {
        let file = &job.file;
        let control = cancel(
            SharedString::from(format!("cancel-queued-{index}")),
            SftpAction::CancelQueued(job.id),
            theme,
            app,
        );
        Row {
            file,
            name: &file.name,
            total: file.bytes,
            progress: Some(0.0),
            speed: "—".into(),
            label: crate::i18n::tr("等待传输"),
            color: theme.secondary_text(),
            control: Some(control),
        }
        .render(SharedString::from(format!("queued-{index}")), theme)
    });
    let error = state
        .finished
        .iter()
        .rev()
        .find_map(|item| match &item.status {
            TransferStatus::Failed(err) => Some(item.job.failure_message(err).text()),
            _ => None,
        });

    Some(
        div()
            .p(px(12.0))
            .flex_shrink_0()
            .bg(theme.surface)
            .border_t_1()
            .border_color(theme.line)
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .mb(px(12.0))
                    .pb(px(8.0))
                    .border_b_1()
                    .border_color(theme.line_soft)
                    .child(
                        div()
                            .text_size(px(12.0))
                            .font_weight(FontWeight::BOLD)
                            .text_color(theme.secondary_text())
                            .child(crate::i18n::tr("传输队列")),
                    )
                    .child(
                        button("clear-finished", SftpAction::ClearTransfers, app)
                            .disabled(state.finished.is_empty())
                            .text_size(px(11.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.secondary_text())
                            .hover(|el| el.text_color(theme.error_text()))
                            .child(crate::i18n::tr("清空已完成")),
                    ),
            )
            .child(
                div()
                    .id("sftp-transfers")
                    .max_h(px(110.0))
                    .pr(px(4.0))
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .children(
                        active
                            .into_iter()
                            .chain(conflict)
                            .chain(queued)
                            .chain(finished),
                    ),
            )
            .when_some(error, |el, error| {
                el.child(
                    div()
                        .mt(px(8.0))
                        .text_size(px(11.0))
                        .text_color(theme.error_text())
                        .child(error),
                )
            })
            .into_any_element(),
    )
}

fn fraction(bytes: u64, total: Option<u64>) -> Option<f32> {
    total
        .filter(|total| *total > 0)
        .map(|total| (bytes as f64 / total as f64).min(1.0) as f32)
}

fn cancel(
    id: impl Into<gpui_kit::ElementId>,
    action: SftpAction,
    theme: &KunTheme,
    app: &WeakEntity<KunTerminalApp>,
) -> AnyElement {
    button(id, action, app)
        .size(px(16.0))
        .rounded(px(2.0))
        .text_color(theme.secondary_text())
        .hover(|el| el.bg(theme.danger_soft).text_color(theme.error_text()))
        .accessibility_label(crate::i18n::tr("取消传输"))
        .child(Icon::new(IconName::X).size(px(12.0)))
        .into_any_element()
}

struct Row<'a> {
    file: &'a TransferFile,
    name: &'a str,
    total: Option<u64>,
    progress: Option<f32>,
    speed: String,
    label: &'static str,
    color: Hsla,
    control: Option<AnyElement>,
}

impl Row<'_> {
    fn render(self, id: impl Into<gpui_kit::ElementId>, theme: &KunTheme) -> AnyElement {
        div()
            .id(id)
            .min_w_0()
            .flex()
            .items_center()
            .py(px(6.0))
            .border_b_1()
            .border_color(theme.line_soft)
            .text_size(px(12.0))
            .font_family(MONO_FONT)
            .child(div().w(px(20.0)).flex_shrink_0().child(
                if self.file.source.side() == Side::Left {
                    "⇢"
                } else {
                    "⇠"
                },
            ))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .pr(px(16.0))
                    .truncate()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(self.name.to_owned()),
            )
            .child(
                div()
                    .w(px(64.0))
                    .flex_shrink_0()
                    .text_color(theme.secondary_text())
                    .child(self.total.map(format_bytes).unwrap_or_else(|| "—".into())),
            )
            .child(
                div()
                    .w(px(128.0))
                    .h(px(6.0))
                    .mr(px(16.0))
                    .flex_shrink(1.0)
                    .min_w(px(36.0))
                    .rounded_full()
                    .overflow_hidden()
                    .bg(theme.line_soft)
                    .child(div().h_full().w(relative(self.progress.unwrap_or(0.0))).bg(
                        if self.color == theme.error_text() {
                            theme.danger
                        } else {
                            theme.primary
                        },
                    )),
            )
            .child(
                div()
                    .w(px(48.0))
                    .mr(px(16.0))
                    .flex_shrink_0()
                    .text_right()
                    .font_weight(FontWeight::BOLD)
                    .text_color(self.color)
                    .child(
                        self.progress
                            .map(|value| format!("{:.0}%", value * 100.0))
                            .unwrap_or_else(|| "—".into()),
                    ),
            )
            .child(
                div()
                    .w(px(80.0))
                    .flex_shrink_0()
                    .text_color(theme.secondary_text())
                    .text_right()
                    .truncate()
                    .child(self.speed),
            )
            .child(
                div()
                    .w(px(if crate::i18n::english() { 124.0 } else { 96.0 }))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap(px(6.0))
                    .child(
                        div()
                            .font_weight(FontWeight::BOLD)
                            .text_color(self.color)
                            .child(self.label),
                    )
                    .children(self.control),
            )
            .into_any_element()
    }
}
