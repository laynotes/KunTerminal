use super::*;
use crate::theme::KunTheme;
use crate::views::controls::{micro_button, small_icon_button};
use gpui_kit::{
    AnyElement, FontWeight,
    assets::IconName,
    base::TestSupportExt,
    component::{Sizable, button::ButtonVariants, input::Input},
    div,
    prelude::*,
    px,
};

impl AiPanel {
    pub(super) fn history_items(&self, cx: &App) -> Vec<ChatSummary> {
        let state = &self.copilot;
        let history = &state.history;
        let query = history.search.read(cx).value().trim().to_lowercase();
        let mut items = HashMap::new();
        if let Some(data) = history.scopes.get(&state.active_scope) {
            for item in data.saved.iter().chain(data.current.iter()) {
                items.insert(item.id, item.clone());
            }
        }
        if let Some(list) = state.archives.get(&state.active_scope) {
            for entry in list {
                items.entry(entry.id).or_insert_with(|| ChatSummary {
                    id: entry.id,
                    title: entry.title.clone(),
                    preview: entry.meta.clone(),
                    updated_ms: entry.updated_ms,
                });
            }
        }
        let mut items: Vec<_> = items.into_values().collect();
        items.sort_by_key(|item| std::cmp::Reverse(item.updated_ms));
        items.truncate(history.limit);
        if !query.is_empty() {
            items.retain(|item| {
                history.matches.contains(&query, item.id)
                    || item.title.to_lowercase().contains(&query)
                    || item.preview.to_lowercase().contains(&query)
            });
        }
        items
    }

    pub(in crate::terminal_workspace::ai) fn render_history(
        &self,
        theme: &KunTheme,
        cx: &Context<Self>,
    ) -> AnyElement {
        let history = &self.copilot.history;
        let items = self.history_items(cx);
        let scope = history.scopes.get(&self.copilot.active_scope);
        let current = scope.and_then(|s| s.current.as_ref()).map(|c| c.id);
        let loading = scope.is_some_and(|s| s.loading) || history.matches.pending();
        let heading = format!("{} · {}", tr("历史会话"), self.host.title);
        let mut list = div()
            .id("ai-history-list")
            .max_h(px(226.))
            .min_h_0()
            .overflow_y_scroll()
            .test_support();
        if items.is_empty() {
            let label = if loading {
                tr("正在读取会话…")
            } else if !history.search.read(cx).value().trim().is_empty() {
                tr("没有匹配的会话")
            } else {
                tr("当前主机暂无已归档的历史对话")
            };
            list = list.child(
                div()
                    .p(px(8.))
                    .text_xs()
                    .text_color(theme.secondary_text())
                    .child(label),
            );
        }
        for (index, item) in items.into_iter().enumerate() {
            let id = item.id;
            let active = current == Some(id);
            let mut row = div()
                .id(("ai-chat-row", index))
                .flex()
                .items_center()
                .gap(px(3.))
                .min_w_0()
                .mt(px(4.))
                .p(px(5.))
                .rounded(px(6.))
                .bg(if active {
                    theme.primary_soft
                } else {
                    theme.surface
                });
            if history.renaming == Some(id) {
                row = row
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(Input::new(&history.name).small().aria_label(tr("会话名称"))),
                    )
                    .child(
                        small_icon_button("ai-chat-save", IconName::Check, tr("保存"))
                            .on_click(cx.listener(|panel, _, _, cx| panel.rename_chat(cx))),
                    )
                    .child(
                        small_icon_button("ai-chat-cancel-rename", IconName::X, tr("取消"))
                            .on_click(cx.listener(|panel, _, _, cx| {
                                panel.copilot.history.renaming = None;
                                cx.notify();
                            })),
                    );
            } else if history.deleting == Some(id) {
                row = row
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_xs()
                            .text_color(theme.error_text())
                            .child(format!(
                                "{} {}{}",
                                tr("删除会话"),
                                item.title,
                                if crate::i18n::english() { "?" } else { "？" }
                            )),
                    )
                    .child(
                        micro_button("ai-chat-cancel-delete", tr("取消"))
                            .ghost()
                            .on_click(cx.listener(|panel, _, _, cx| {
                                panel.copilot.history.deleting = None;
                                cx.notify();
                            })),
                    )
                    .child(
                        micro_button("ai-chat-confirm-delete", tr("删除"))
                            .text_color(theme.error_text())
                            .on_click(
                                cx.listener(move |panel, _, _, cx| panel.delete_chat(id, cx)),
                            ),
                    );
            } else {
                let title = item.title.clone();
                let time = jiff::Timestamp::from_millisecond(item.updated_ms)
                    .ok()
                    .map(|ts| {
                        ts.to_zoned_datetime(jiff::tz::TimeZone::system())
                            .strftime("%m-%d %H:%M")
                            .to_string()
                    })
                    .unwrap_or_default();
                let detail = format!("{time}  {}", item.preview);
                let label = if active {
                    format!("{} · {}", tr("当前"), title)
                } else {
                    title.clone()
                };
                row = row
                    .child(
                        div()
                            .id(("ai-hist", index))
                            .flex_1()
                            .min_w_0()
                            .cursor_pointer()
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .on_click(
                                cx.listener(move |panel, _, _, cx| {
                                    panel.open_chat(item.clone(), cx)
                                }),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .truncate()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(if active {
                                        theme.accent_text()
                                    } else {
                                        theme.text
                                    })
                                    .child(label),
                            )
                            .child(
                                div()
                                    .text_size(px(10.5))
                                    .truncate()
                                    .text_color(theme.secondary_text())
                                    .child(detail),
                            )
                            .test_support(),
                    )
                    .child(
                        small_icon_button(
                            ("ai-chat-rename", index),
                            IconName::Pencil,
                            tr("重命名"),
                        )
                        .on_click(cx.listener(
                            move |panel, _, window, cx| {
                                let history = &mut panel.copilot.history;
                                history.deleting = None;
                                history.renaming = Some(id);
                                history.name.update(cx, |input, cx| {
                                    input.set_value(title.clone(), window, cx)
                                });
                                cx.focus_view(&history.name, window);
                                cx.notify();
                            },
                        )),
                    )
                    .child(
                        small_icon_button(
                            ("ai-chat-delete", index),
                            IconName::Trash,
                            tr("删除会话"),
                        )
                        .on_click(cx.listener(move |panel, _, _, cx| {
                            panel.copilot.history.renaming = None;
                            panel.copilot.history.deleting = Some(id);
                            cx.notify();
                        })),
                    );
            }
            list = list.child(row);
        }
        div()
            .mx(px(10.))
            .mt(px(8.))
            .p(px(9.))
            .min_h_0()
            .rounded(px(8.))
            .bg(theme.canvas)
            .border_1()
            .border_color(theme.line_soft)
            .flex()
            .flex_col()
            .gap(px(5.))
            .child(
                div()
                    .text_xs()
                    .font_weight(FontWeight::SEMIBOLD)
                    .truncate()
                    .child(heading),
            )
            .child(
                Input::new(&history.search)
                    .small()
                    .aria_label(tr("搜索标题或对话内容")),
            )
            .child(list)
            .into_any_element()
    }
}
