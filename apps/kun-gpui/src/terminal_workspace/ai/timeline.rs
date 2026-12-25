//! Chronological Turn timeline renderer with collapsible process groups,
//! full-width borderless assistant replies, message action bars, and smart scrolling.
use gpui_kit::assets::IconName;
use gpui_kit::base::{ElementExt as _, SelectableText, TestSupportExt, TextSelection};
use gpui_kit::component::Icon;
use gpui_kit::component::menu::{ContextMenuExt, PopupMenuItem};
use gpui_kit::{AnyElement, ClipboardItem, Context, FontWeight, SharedString, div, prelude::*, px};
use kun_core::ai::{AiExecutionChannel, Message};
use uuid::Uuid;

use super::model::{
    KnowledgeRefKind, ToolRun, ToolRunState, Turn, TurnStatus, TurnStep, format_duration_ms,
};
use super::{AiPanel, ai_notice, render_message, waiting};
use crate::i18n::tr;
use crate::theme::KunTheme;
use crate::views::controls::{icon_tile, small_icon_button};

impl Turn {
    fn continue_label(&self) -> String {
        if self.investigation.max_steps.is_none() {
            return tr("继续排查").to_owned();
        }
        let steps = self.investigation.continuation_steps;
        if crate::i18n::english() {
            format!("Continue (+{steps} steps)")
        } else {
            format!("继续排查 +{steps} 步")
        }
    }
}

impl AiPanel {
    pub(super) fn render_ai_timeline(
        &self,
        session_active: bool,
        has_selection: bool,
        has_default_switch: Option<String>,
        theme: &KunTheme,
        cx: &Context<Self>,
    ) -> AnyElement {
        let state = &self.copilot;
        let empty = state.turns.is_empty();
        let scrolled_up = {
            let scroll = &state.scroll.handle;
            scroll.max_offset().y + scroll.offset().y > px(80.0)
        };
        let running = state.is_active_turn_running();
        let busy = self.queue_busy();

        let body = div()
            .w_full()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(14.0))
            .p(px(12.0))
            .when(empty, |el| {
                el.child(self.render_empty_state(
                    session_active,
                    has_selection,
                    has_default_switch,
                    theme,
                    cx,
                ))
            })
            .children(
                state
                    .turns
                    .iter()
                    .enumerate()
                    .map(|(idx, turn)| self.render_turn(idx, turn, busy, theme, cx)),
            )
            .contain_text_selection("ai-messages");

        div()
            .relative()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(state.scroll.viewport("ai-transcript", body))
            .when(scrolled_up, |el| {
                let unread = state.unread_below && running;
                el.child(
                    div()
                        .absolute()
                        .right(px(14.))
                        .bottom(px(10.))
                        .rounded_full()
                        .border_1()
                        .border_color(theme.line)
                        .bg(theme.surface)
                        .shadow_md()
                        .child(
                            small_icon_button(
                                "ai-scroll-bottom",
                                IconName::ArrowDown,
                                if unread {
                                    tr("有新输出 ↓")
                                } else {
                                    tr("↓ 回到底部")
                                },
                            )
                            .rounded_full()
                            .text_color(if unread {
                                theme.accent_text()
                            } else {
                                theme.text
                            })
                            .on_click(cx.listener(|ws, _, _, cx| {
                                ws.copilot.auto_follow_bottom = true;
                                ws.copilot.unread_below = false;
                                ws.copilot.scroll.handle.scroll_to_bottom();
                                cx.notify();
                            })),
                        )
                        .when(unread, |el| {
                            el.child(
                                div()
                                    .absolute()
                                    .right_0()
                                    .top_0()
                                    .size(px(6.))
                                    .rounded_full()
                                    .bg(theme.primary),
                            )
                        }),
                )
            })
            .into_any_element()
    }

    fn render_empty_state(
        &self,
        session_active: bool,
        has_selection: bool,
        default_switch: Option<String>,
        theme: &KunTheme,
        cx: &Context<Self>,
    ) -> AnyElement {
        div()
            .pt(px(28.0))
            .pb(px(12.0))
            .flex()
            .flex_col()
            .justify_center()
            .items_center()
            .gap(px(8.0))
            .child(icon_tile(theme, IconName::Sparkles))
            .child(
                div()
                    .text_sm()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(tr("问问 AI 助手")),
            )
            .child(div().text_xs().text_color(theme.secondary_text()).child(
                if !session_active && self.host.connection_id.is_some() {
                    tr("已关联主机，可通过后台 SSH 排查。").to_owned()
                } else if let Some(sw) = default_switch {
                    format!("{} · {sw}", tr("已关联终端输出与后台通道"))
                } else {
                    tr("可引用当前终端输出、后台排查或添加图片").to_owned()
                },
            ))
            .child(
                div()
                    .w_full()
                    .mt(px(6.0))
                    .flex()
                    .justify_center()
                    .gap(px(6.0))
                    .when(has_selection, |s| {
                        s.child(starter_chip(
                            "ai-starter-selection",
                            IconName::TextSearch,
                            tr("诊断终端选中的报错内容"),
                            theme,
                            cx.listener(|ws, _, window, cx| {
                                ws.attach_terminal_selection(cx);
                                ws.send_quick_prompt(
                                    "帮我分析选中的终端报错并给出排查建议",
                                    window,
                                    cx,
                                );
                            }),
                        ))
                    })
                    .when(self.host.connection_id.is_some(), |s| {
                        s.child(starter_chip(
                            "ai-starter-health",
                            IconName::Activity,
                            tr("一键后台只读体检（CPU / 内存 / 磁盘）"),
                            theme,
                            cx.listener(|ws, _, window, cx| {
                                ws.send_quick_prompt(
                                    "/health 对当前主机做一次只读健康体检",
                                    window,
                                    cx,
                                );
                            }),
                        ))
                        .child(starter_chip(
                            "ai-starter-nginx",
                            IconName::Globe,
                            tr("使用 /nginx502 排查网关与上游故障"),
                            theme,
                            cx.listener(|ws, _, window, cx| {
                                ws.send_quick_prompt(
                                    "/nginx502 排查 Nginx 502 及上游监听异常",
                                    window,
                                    cx,
                                );
                            }),
                        ))
                    })
                    .when(session_active, |s| {
                        s.child(starter_chip(
                            "ai-starter-logs",
                            IconName::ScrollText,
                            tr("分析当前终端最近报错与日志"),
                            theme,
                            cx.listener(|ws, _, window, cx| {
                                ws.send_quick_prompt(
                                    "/logs 分析当前终端最近的错误输出并排查根因",
                                    window,
                                    cx,
                                );
                            }),
                        ))
                    }),
            )
            .into_any_element()
    }

    fn render_turn(
        &self,
        turn_idx: usize,
        turn: &Turn,
        busy: bool,
        theme: &KunTheme,
        cx: &Context<Self>,
    ) -> AnyElement {
        let turn_id = turn.id;
        let mut col = div()
            .id(("ai-turn", turn_idx))
            .test_support()
            .w_full()
            .min_w_0()
            .flex_shrink_0()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .when(turn_idx > 0, |el| {
                el.pt(px(12.0))
                    .border_t_1()
                    .border_color(theme.line_soft)
            });

        // 1. Keep the controls close to the question, outside selectable text.
        col = col.child(
            div()
                .w_full()
                .flex()
                .flex_col()
                .items_end()
                .gap(px(3.0))
                .child(
                    div()
                        .id(("ai-user-bubble", turn_idx))
                        .test_support()
                        .max_w_full()
                        .px(px(10.0))
                        .py(px(7.0))
                        .rounded(px(10.0))
                        .border_1()
                        .border_color(theme.primary.opacity(0.28))
                        .bg(theme.primary_soft)
                        .flex()
                        .flex_col()
                        .gap(px(4.0))
                        .children(self.quote_strips(&turn.quotes, false, theme, cx))
                        .child(
                            div()
                                .flex()
                                .flex_wrap()
                                .items_center()
                                .gap(px(5.0))
                                .when_some(turn.skill_badge.clone(), |el, badge| {
                                    el.child(
                                        div()
                                            .px(px(5.0))
                                            .py(px(1.0))
                                            .rounded(px(4.0))
                                            .bg(theme.surface)
                                            .text_color(theme.accent_text())
                                            .font_family("monospace")
                                            .text_size(px(10.5))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .child(badge),
                                    )
                                })
                                .child(
                                    div()
                                        .min_w_0()
                                        .text_size(px(12.5))
                                        .text_color(theme.text)
                                        .child(SelectableText::new("user-prompt", turn.user_prompt.clone())),
                                ),
                        )
                        .when(
                            !turn.context_chips.is_empty()
                                || turn.attached_snippet.is_some()
                                || !turn.attached_images.is_empty(),
                            |el| {
                                el.child(
                                    div()
                                        .flex()
                                        .flex_wrap()
                                        .gap(px(4.0))
                                        .children(turn.context_chips.iter().map(|chip| {
                                            user_meta_chip(chip.clone(), theme)
                                        }))
                                        .when(turn.attached_snippet.is_some(), |row| {
                                            row.child(user_meta_chip(
                                                tr("终端选中片段").to_owned(),
                                                theme,
                                            ))
                                        })
                                        .children(turn.attached_images.iter().enumerate().map(
                                            |(index, name)| {
                                                if let Some(thumb) = turn.thumbnails.get(index) {
                                                    self.sent_thumbnail(
                                                        turn_idx, turn_id, index, thumb, theme, cx,
                                                    )
                                                } else {
                                                    user_meta_chip(name.clone(), theme)
                                                        .into_any_element()
                                                }
                                            },
                                        )),
                                )
                            },
                        ),
                )
                .child(self.user_message_actions(turn_idx, turn, busy, theme, cx)),
        );

        // 2. The reference toggle has its own hit target below the actions.
        let active_refs: Vec<_> = turn.knowledge_refs.iter().filter(|r| !r.ignored).collect();
        if !active_refs.is_empty() {
            let mem_count = active_refs
                .iter()
                .filter(|r| r.kind == KnowledgeRefKind::Memory)
                .count();
            let doc_count = active_refs
                .iter()
                .filter(|r| r.kind == KnowledgeRefKind::Document)
                .count();
            let mut summary_parts = Vec::new();
            if mem_count > 0 {
                summary_parts.push(tr("主机记忆").to_owned());
            }
            if doc_count > 0 {
                summary_parts.push(format!("{doc_count} {}", tr("篇知识")));
            }
            let summary = format!("{}：{}", tr("已参考"), summary_parts.join(" · "));
            let refs = div()
                .id(("ai-refs-toggle", turn_idx))
                .test_support()
                .min_w_0()
                .flex()
                .items_center()
                .gap(px(4.0))
                .cursor_pointer()
                .text_size(px(11.0))
                .text_color(theme.secondary_text())
                .hover(|s| s.text_color(theme.text))
                .on_click(cx.listener(move |ws, _, _, cx| {
                    if let Some(t) = ws.copilot.turns.iter_mut().find(|t| t.id == turn_id) {
                        t.refs_expanded = !t.refs_expanded;
                        cx.notify();
                    }
                }))
                .child(Icon::new(IconName::FileText).size(px(11.5)).flex_shrink_0())
                .child(div().min_w_0().truncate().child(summary))
                .child(
                    Icon::new(if turn.refs_expanded {
                        IconName::ChevronDown
                    } else {
                        IconName::ChevronRight
                    })
                    .size(px(11.5))
                    .flex_shrink_0(),
                );
            col = col.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .child(refs)
                    .when(turn.refs_expanded, |el| {
                        el.child(
                            div()
                                .p(px(6.0))
                                .rounded(px(7.0))
                                .border_1()
                                .border_color(theme.line_soft)
                                .bg(theme.canvas)
                                .flex()
                                .flex_col()
                                .gap(px(4.0))
                                .children(active_refs.into_iter().enumerate().map(|(ri, r)| {
                                    let ref_id = r.id.clone();
                                    div()
                                        .p(px(6.0))
                                        .rounded(px(5.0))
                                        .bg(theme.surface)
                                        .border_1()
                                        .border_color(theme.line_soft)
                                        .flex()
                                        .items_start()
                                        .justify_between()
                                        .gap(px(6.0))
                                        .child(
                                            div()
                                                .min_w_0()
                                                .flex_1()
                                                .flex()
                                                .flex_col()
                                                .gap(px(1.0))
                                                .child(
                                                    div()
                                                        .text_size(px(11.0))
                                                        .font_weight(FontWeight::SEMIBOLD)
                                                        .truncate()
                                                        .child(r.title.clone()),
                                                )
                                                .child(
                                                    div()
                                                        .text_size(px(10.5))
                                                        .text_color(theme.secondary_text())
                                                        .child(r.preview.clone()),
                                                ),
                                        )
                                        .child(
                                            small_icon_button(
                                                SharedString::from(format!(
                                                    "ai-ignore-ref-{turn_idx}-{ri}"
                                                )),
                                                IconName::X,
                                                tr("忽略此篇"),
                                            )
                                            .on_click(cx.listener(move |ws, _, _, cx| {
                                                if let Some(t) = ws
                                                    .copilot
                                                    .turns
                                                    .iter_mut()
                                                    .find(|t| t.id == turn_id)
                                                    && let Some(item) = t
                                                        .knowledge_refs
                                                        .iter_mut()
                                                        .find(|x| x.id == ref_id)
                                                {
                                                    item.ignored = true;
                                                    cx.notify();
                                                }
                                            })),
                                        )
                                })),
                        )
                    }),
            );
        }

        // 3. Collapsible Process Group (排查过程)
        if !turn.steps.is_empty() {
            col = col.child(self.render_process_group(turn_idx, turn, theme, cx));
        }

        for (index, note) in turn.supplements.iter().enumerate() {
            col = col.child(
                div().flex().w_full().justify_end().child(
                    div()
                        .id(("ai-supplement", index))
                        .test_support()
                        .min_w_0()
                        .max_w_full()
                        .px(px(10.))
                        .py(px(7.))
                        .rounded(px(10.))
                        .bg(theme.primary_soft)
                        .flex()
                        .flex_col()
                        .gap(px(4.))
                        .text_size(px(12.5))
                        .text_color(theme.text)
                        .children(self.quote_strips(&note.quotes, false, theme, cx))
                        .child(SelectableText::new("prompt", note.text.clone())),
                ),
            );
        }
        col = col.children(self.render_workflow(turn_idx, turn, theme, cx));
        col = col.children(self.render_rollbacks(turn, theme, cx));

        // 4. Contextual waiting indicator
        if turn.status == TurnStatus::Thinking && turn.streaming_text.is_empty() {
            col = col.child(waiting::indicator_with_label(
                theme,
                tr("正在分析并规划下一步…"),
            ));
        } else if turn.status == TurnStatus::Summarizing && turn.streaming_text.is_empty() {
            col = col.child(waiting::indicator_with_label(
                theme,
                tr("正在汇总阶段性结论…"),
            ));
        }

        // 5. Inline approval card, memory proposal card, and refactored InlinePlan card
        if let Some(approval) = self.render_pending_tool_card(turn_id, theme, cx) {
            col = col.child(approval);
        }
        if let Some(note) = &turn.memory_proposal {
            col = col.child(self.render_memory_proposal(turn_id, note, theme, cx));
        }
        if let Some(plan) = self.render_inline_plan(turn_idx, turn_id, turn, theme, cx) {
            col = col.child(plan);
        }

        // 6. Full-width borderless final conclusion (or live streaming buffer)
        if !turn.streaming_text.is_empty() && turn.error.is_some() {
            // Render partial text as read-only Markdown (default extensions omit executable code actions).
            col = col.child(
                div()
                    .flex()
                    .flex_col()
                    .min_w_0()
                    .gap(px(5.))
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.warning_text())
                            .child(tr("以下是已收到的部分回复，内容不完整。")),
                    )
                    .child(
                        div()
                            .id(("ai-partial-response", turn_idx))
                            .min_w_0()
                            .w_full()
                            .max_h(px(240.))
                            .overflow_y_scroll()
                            .child(render_message(
                                turn_idx * 100 + 98,
                                &Message {
                                    native_call: None,
                                    role: "assistant".into(),
                                    content: turn.streaming_text.clone(),
                                },
                                theme,
                                &Default::default(),
                            ))
                            .test_support(),
                    ),
            );
        } else if !turn.streaming_text.is_empty() {
            col = col.child(render_message(
                turn_idx * 100 + 99,
                &Message {
                    native_call: None,
                    role: "assistant".into(),
                    content: turn.streaming_text.clone(),
                },
                theme,
                &Default::default(),
            ));
        } else if let Some(answer) = &turn.final_answer {
            col = col.child(render_message(
                turn_idx * 100,
                &Message {
                    native_call: None,
                    role: "assistant".into(),
                    content: answer.clone(),
                },
                theme,
                &self.copilot.extensions,
            ));
        }

        // 7. Cancelled / Error banner with retry
        if matches!(turn.status, TurnStatus::Cancelled | TurnStatus::Interrupted) {
            col = col.child(
                div()
                    .px(px(9.0))
                    .py(px(6.0))
                    .rounded(px(7.0))
                    .border_1()
                    .border_color(theme.line)
                    .bg(theme.canvas)
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .text_xs()
                            .text_color(theme.secondary_text())
                            .child(if turn.status == TurnStatus::Interrupted {
                                tr("上次任务未完成，恢复会话时未自动执行。")
                            } else {
                                tr("已中止本轮排查与后台命令。")
                            }),
                    )
                    .child(
                        small_icon_button(
                            SharedString::from(format!("ai-retry-{turn_idx}")),
                            IconName::RotateCw,
                            if turn.retry_answer_only() {
                                tr("重试回答")
                            } else {
                                tr("重试本轮")
                            },
                        )
                        .on_click(cx.listener(move |ws, _, window, cx| {
                            ws.retry_turn(turn_id, window, cx);
                        })),
                    ),
            );
        } else if turn.status == TurnStatus::Failed {
            let msg = turn
                .error
                .as_deref()
                .map(crate::i18n::error)
                .unwrap_or_else(|| tr("执行失败，请重试。").to_owned());
            col = col.child(
                div()
                    .px(px(9.0))
                    .py(px(6.0))
                    .rounded(px(7.0))
                    .border_1()
                    .border_color(theme.error_text().opacity(0.35))
                    .bg(theme.danger_soft)
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .text_xs()
                            .text_color(theme.error_text())
                            .child(msg),
                    )
                    .child(
                        small_icon_button(
                            SharedString::from(format!("ai-retry-err-{turn_idx}")),
                            IconName::RotateCw,
                            if turn.retry_answer_only() {
                                tr("重试回答")
                            } else {
                                tr("重试")
                            },
                        )
                        .when(turn.retry_answer_only(), |button| {
                            button.tooltip(tr("仅使用已有结果生成回答，不再执行工具。"))
                        })
                        .on_click(cx.listener(move |ws, _, window, cx| {
                            ws.retry_turn(turn_id, window, cx);
                        })),
                    ),
            );
        }

        // A summary can be empty or unavailable. The pause reason and explicit
        // continuation must remain available without a generated answer.
        if matches!(turn.status, TurnStatus::Paused | TurnStatus::Summarizing)
            && let Some(reason) = turn.pause_reason
        {
            col = col.child(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_xs()
                            .text_color(theme.secondary_text())
                            .child(reason.label())
                            .when_some(turn.error.as_deref(), |el, error| {
                                el.child(
                                    div()
                                        .text_color(theme.error_text())
                                        .child(crate::i18n::error(error)),
                                )
                            }),
                    )
                    .when(turn.status == TurnStatus::Paused, |bar| {
                        bar.child(
                            small_icon_button(
                                SharedString::from(format!("ai-continue-{turn_idx}")),
                                IconName::Play,
                                turn.continue_label(),
                            )
                            .bg(theme.primary_soft)
                            .text_color(theme.accent_text())
                            .on_click(cx.listener(
                                move |ws, _, window, cx| {
                                    ws.continue_turn_budget(turn_id, window, cx);
                                },
                            )),
                        )
                    }),
            );
        }

        // 8. Message action bar below completed and paused answers
        if let Some(answer) = &turn.final_answer
            && matches!(turn.status, TurnStatus::Completed | TurnStatus::Paused)
        {
            let copy_payload = answer.clone();
            let action = |id: &str, icon: IconName, label: &'static str| {
                small_icon_button(SharedString::from(format!("{id}-{turn_idx}")), icon, label)
                    .text_color(theme.secondary_text())
                    .tint(theme.surface_hover, theme.accent_text())
            };
            col = col.child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(4.0))
                    .pt(px(2.0))
                    .child(
                        action("ai-copy-answer", IconName::Copy, tr("复制全文")).on_click(
                            cx.listener(move |ws, _, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(
                                    copy_payload.clone(),
                                ));
                                ws.copilot.notice = Some(ai_notice(tr("已复制完整结论"), cx));
                                cx.notify();
                            }),
                        ),
                    )
                    .child(
                        action("ai-regen", IconName::RotateCw, tr("重新生成")).on_click(
                            cx.listener(move |ws, _, window, cx| {
                                ws.regenerate_turn(turn_id, window, cx);
                            }),
                        ),
                    )
                    .child(
                        action("ai-save-mem", IconName::Bookmark, tr("存入主机记忆")).on_click(
                            cx.listener(move |ws, _, _, cx| {
                                ws.save_turn_to_memory(turn_id, cx);
                            }),
                        ),
                    ),
            );
        }

        let panel = cx.weak_entity();
        col.context_menu(move |menu, window, cx| {
            if !TextSelection::is_selectable_at(window.mouse_position(), window, cx) {
                return menu;
            }
            // Clicking a menu item can clear the selection. Snapshot the rendered
            // text now, before focus moves, without reading the clipboard.
            let text = TextSelection::selected_text(window, cx);
            // Markdown adds a block separator even for a partial paragraph.
            let selected = text.trim_end_matches('\n');
            if selected.is_empty() {
                return menu;
            }
            let selected = SharedString::from(selected.to_owned());
            let copy = selected.clone();
            let owner = panel.clone();
            let composer = panel.clone();
            menu.item(
                PopupMenuItem::new(tr("复制"))
                    .icon(Icon::new(IconName::Copy))
                    .on_click(move |_, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(copy.to_string()));
                        let _ = owner.update(cx, |ws, cx| {
                            ws.copilot.notice = Some(ai_notice(tr("已复制选中内容"), cx));
                            cx.notify();
                        });
                    }),
            )
            .item(
                PopupMenuItem::new(tr("添加到聊天"))
                    .icon(Icon::new(IconName::Reply))
                    .on_click(move |_, window, cx| {
                        let _ = composer.update(cx, |ws, cx| {
                            if ws.copilot.turns.iter().any(|t| t.id == turn_id) {
                                ws.quote_text(&selected, window, cx);
                            }
                        });
                    }),
            )
        })
        .into_any_element()
    }

    fn user_message_actions(
        &self,
        turn_idx: usize,
        turn: &Turn,
        busy: bool,
        theme: &KunTheme,
        cx: &Context<Self>,
    ) -> AnyElement {
        let turn_id = turn.id;
        let action = |id: &'static str, icon: IconName, label: &'static str| {
            small_icon_button((id, turn_idx), icon, label)
                .text_color(theme.secondary_text().opacity(0.78))
                .tint(theme.surface_hover, theme.accent_text())
        };
        div()
            .flex()
            .flex_shrink_0()
            .items_center()
            .gap(px(4.0))
            .child(
                action("ai-copy-user", IconName::Copy, tr("复制消息")).on_click(cx.listener(
                    move |ws, _, _, cx| {
                        let Some(turn) = ws.copilot.turns.iter().find(|t| t.id == turn_id) else {
                            return;
                        };
                        // Only the visible question, never snippets or hidden knowledge.
                        cx.write_to_clipboard(ClipboardItem::new_string(turn.user_prompt.clone()));
                        ws.copilot.notice = Some(ai_notice(tr("已复制消息"), cx));
                        cx.notify();
                    },
                )),
            )
            .child(
                action("ai-quote-user", IconName::Reply, tr("引用回复")).on_click(cx.listener(
                    move |ws, _, window, cx| {
                        ws.quote_user_turn(turn_id, window, cx);
                    },
                )),
            )
            .child(
                action("ai-resend-user", IconName::ArrowUp, tr("重发"))
                    .when(busy || !self.copilot.outbox.is_empty(), |button| {
                        button.tooltip(tr("加入队列，待当前任务结束后发送"))
                    })
                    .on_click(cx.listener(move |ws, _, window, cx| {
                        ws.resend_user_turn(turn_id, window, cx);
                    })),
            )
            .child(
                div()
                    .id(("ai-user-time", turn_idx))
                    .text_size(px(11.5))
                    .text_color(theme.secondary_text())
                    .child(turn.sent_at.clone())
                    .test_support(),
            )
            .into_any_element()
    }

    fn render_process_group(
        &self,
        turn_idx: usize,
        turn: &Turn,
        theme: &KunTheme,
        cx: &Context<Self>,
    ) -> AnyElement {
        let turn_id = turn.id;
        let tool_count = turn.tool_count();
        let failed_count = turn.failed_tool_count();
        let total_ms = turn.total_tool_duration_ms();
        let is_running = turn.has_running_tool() || turn.status == TurnStatus::RunningTool;
        let channel_label = match turn.channel {
            AiExecutionChannel::BackgroundSsh if self.host.is_local_terminal() => tr("后台本地"),
            AiExecutionChannel::BackgroundSsh => tr("后台 SSH"),
            AiExecutionChannel::ForegroundPty => tr("当前终端"),
        };

        let header_title = if let Some(TurnStep::Tool(run)) = turn
            .steps
            .iter()
            .find(|s| matches!(s, TurnStep::Tool(r) if r.state == ToolRunState::Running))
        {
            format!("{} · {}", tr("排查中"), run.title)
        } else if turn.status == TurnStatus::Interrupted {
            format!("{} · {}", tr("排查过程"), tr("未完成"))
        } else if turn.status == TurnStatus::Cancelled {
            format!("{} · {}", tr("排查过程"), tr("已中止"))
        } else if tool_count == 0 {
            tr("思考过程").to_owned()
        } else {
            tr("排查过程").to_owned()
        };

        div()
            .flex_shrink_0()
            .w_full()
            .min_w_0()
            .rounded(px(9.0))
            .border_1()
            .border_color(if is_running {
                theme.primary.opacity(0.55)
            } else {
                theme.line_soft
            })
            .bg(theme.canvas)
            .overflow_hidden()
            .child(
                div()
                    .id(("ai-proc-head", turn_idx))
                    .test_support()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .px(px(9.0))
                    .py(px(7.0))
                    .cursor_pointer()
                    .hover(|s| s.bg(theme.surface_hover))
                    .on_click(cx.listener(move |ws, _, _, cx| {
                        if let Some(t) = ws.copilot.turns.iter_mut().find(|t| t.id == turn_id) {
                            t.process_expanded = !t.process_expanded;
                            cx.notify();
                        }
                    }))
                    .child(
                        Icon::new(if turn.process_expanded {
                            IconName::ChevronDown
                        } else {
                            IconName::ChevronRight
                        })
                        .size(px(12.0))
                        .flex_shrink_0()
                        .text_color(theme.secondary_text()),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .text_size(px(11.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.text)
                            .truncate()
                            .id(("ai-proc-title",turn_idx)).aria_label(header_title.clone())
                            .child(header_title).test_support(),
                    )
                    .when(failed_count > 0, |el| {
                        el.child(
                            div()
                                .flex_shrink_0()
                                .px(px(5.0))
                                .py(px(1.0))
                                .rounded_full()
                                .bg(theme.danger_soft)
                                .text_color(theme.error_text())
                                .text_size(px(10.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(if crate::i18n::english() {
                                    format!("{failed_count} failed")
                                } else {
                                    format!("{failed_count} 项异常")
                                }),
                        )
                    })
                    .when(tool_count > 0, |el| {
                        el.child(
                            div()
                                .flex_shrink_0()
                                .px(px(5.0))
                                .py(px(1.0))
                                .rounded(px(4.0))
                                .bg(theme.surface)
                                .border_1()
                                .border_color(theme.line_soft)
                                .text_size(px(10.0))
                                .text_color(theme.secondary_text())
                                .child(channel_label),
                        )
                    })
                    .when(total_ms > 0, |el| {
                        el.child(
                            div()
                                .flex_shrink_0()
                                .font_family("monospace")
                                .text_size(px(10.5))
                                .text_color(theme.secondary_text())
                                .child(format_duration_ms(total_ms)),
                        )
                    }),
            )
            .when(turn.process_expanded, |el| {
                el.child(
                    div()
                        .border_t_1()
                        .border_color(theme.line_soft)
                        .px(px(10.0))
                        .py(px(8.0))
                        .flex()
                        .flex_col()
                        .gap(px(6.0))
                        .children(turn.steps.iter().enumerate().map(|(si, step)| match step {
                            TurnStep::Thought { text, .. } => div()
                                .flex()
                                .items_start()
                                .gap(px(8.0))
                                .child(
                                    div()
                                        .mt(px(5.0))
                                        .size(px(6.0))
                                        .flex_shrink_0()
                                        .rounded_full()
                                        .bg(theme.line),
                                )
                                .child(
                                    div()
                                        .min_w_0()
                                        .flex_1()
                                        .text_size(px(11.5))
                                        .text_color(theme.secondary_text())
                                        .child(text.clone()),
                                )
                                .into_any_element(),
                            TurnStep::Tool(run) => {
                                self.render_tool_run(turn_idx, si, turn_id, run, theme, cx)
                            }
                        })),
                )
            })
            .into_any_element()
    }

    fn render_tool_run(
        &self,
        turn_idx: usize,
        step_idx: usize,
        turn_id: Uuid,
        run: &ToolRun,
        theme: &KunTheme,
        cx: &Context<Self>,
    ) -> AnyElement {
        let run_id = run.id;
        let (icon, color) = match run.state {
            ToolRunState::Running => (IconName::RefreshCw, theme.accent_text()),
            ToolRunState::Succeeded => (IconName::CircleCheck, theme.accent_text()),
            ToolRunState::Failed => (IconName::CircleAlert, theme.error_text()),
            ToolRunState::Rejected | ToolRunState::Cancelled => {
                (IconName::X, theme.secondary_text())
            }
        };
        let dur_text = if run.state == ToolRunState::Running {
            tr("执行中").to_owned()
        } else {
            run.duration_ms.map(format_duration_ms).unwrap_or_default()
        };
        let cmd_copy = run.command_or_target.clone();
        let out_copy = run.output.clone();
        let cmd_rerun = run.command_or_target.clone();
        let is_exec_cmd = run.tool_name == "exec_command";

        div()
            .w_full()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(4.0))
            .child(
                div()
                    .id(SharedString::from(format!("ai-tool-{turn_idx}-{step_idx}")))
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .px(px(4.0))
                    .py(px(2.0))
                    .rounded(px(5.0))
                    .cursor_pointer()
                    .hover(|s| s.bg(theme.surface))
                    .on_click(cx.listener(move |ws, _, _, cx| {
                        if let Some(turn) = ws.copilot.turns.iter_mut().find(|t| t.id == turn_id)
                            && let Some(TurnStep::Tool(r)) = turn
                                .steps
                                .iter_mut()
                                .find(|s| matches!(s, TurnStep::Tool(x) if x.id == run_id))
                        {
                            r.expanded = !r.expanded;
                            cx.notify();
                        }
                    }))
                    .child(Icon::new(icon).size(px(12.5)).flex_shrink_0().text_color(color))
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .text_size(px(11.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(if run.state == ToolRunState::Failed {
                                theme.error_text()
                            } else if matches!(
                                run.state,
                                ToolRunState::Cancelled | ToolRunState::Rejected
                            ) {
                                theme.secondary_text()
                            } else {
                                theme.text
                            })
                            .truncate()
                            .child(run.title.clone()),
                    )
                    .when_some(run.switched_user.as_ref(), |el, user| {
                        el.child(
                            div()
                                .flex_shrink_0()
                                .px(px(4.0))
                                .py(px(1.0))
                                .rounded(px(4.0))
                                .bg(theme.warning_soft)
                                .text_color(theme.warning_text())
                                .text_size(px(9.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(format!("→ {user}")),
                        )
                    })
                    .when_some(
                        run.exit_code
                            .filter(|&code| code != 0 && run.state == ToolRunState::Failed),
                        |el, code| {
                            el.child(
                                div()
                                    .flex_shrink_0()
                                    .px(px(4.0))
                                    .py(px(1.0))
                                    .rounded(px(4.0))
                                    .bg(theme.danger_soft)
                                    .text_color(theme.error_text())
                                    .font_family("monospace")
                                    .text_size(px(9.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(format!("exit {code}")),
                            )
                        },
                    )
                    .when(!dur_text.is_empty(), |el| {
                        el.child(
                            div()
                                .flex_shrink_0()
                                .font_family("monospace")
                                .text_size(px(10.0))
                                .text_color(theme.secondary_text())
                                .child(dur_text),
                        )
                    }),
            )
            .children(super::activity::view::run_detail(run,theme,turn_idx))
            .when(run.expanded && run.state != ToolRunState::Running, |el| {
                el.child(
                    div()
                        .ml(px(18.0))
                        .rounded(px(6.0))
                        .border_1()
                        .border_color(theme.line)
                        .bg(theme.surface)
                        .overflow_hidden()
                        .child(
                            div()
                                .px(px(7.0))
                                .py(px(5.0))
                                .bg(theme.canvas)
                                .border_b_1()
                                .border_color(theme.line_soft)
                                .font_family("monospace")
                                .text_size(px(10.5))
                                .text_color(theme.text)
                                .child(format!("$ {}", run.command_or_target)),
                        )
                        .child(
                            div()
                                .px(px(7.0))
                                .py(px(4.0))
                                .border_b_1()
                                .border_color(theme.line_soft)
                                .flex()
                                .flex_wrap()
                                .gap(px(4.0))
                                .child(
                                    small_icon_button(
                                        SharedString::from(format!(
                                            "ai-copy-cmd-{turn_idx}-{step_idx}"
                                        )),
                                        IconName::Copy,
                                        tr("复制命令"),
                                    )
                                    .on_click(cx.listener(move |ws, _, _, cx| {
                                        cx.write_to_clipboard(ClipboardItem::new_string(
                                            cmd_copy.clone(),
                                        ));
                                        ws.copilot.notice =
                                            Some(ai_notice(tr("已复制命令"), cx));
                                        cx.notify();
                                    })),
                                )
                                .when(!run.output.is_empty(), |row| {
                                    row.child(
                                        small_icon_button(
                                            SharedString::from(format!(
                                                "ai-copy-out-{turn_idx}-{step_idx}"
                                            )),
                                            IconName::FileText,
                                            tr("复制输出"),
                                        )
                                        .on_click(cx.listener(move |ws, _, _, cx| {
                                            cx.write_to_clipboard(ClipboardItem::new_string(
                                                out_copy.clone(),
                                            ));
                                            ws.copilot.notice =
                                                Some(ai_notice(tr("已复制输出"), cx));
                                            cx.notify();
                                        })),
                                    )
                                })
                                .when(is_exec_cmd, |row| {
                                    row.child(
                                        small_icon_button(
                                            SharedString::from(format!(
                                                "ai-rerun-{turn_idx}-{step_idx}"
                                            )),
                                            IconName::SquareTerminal,
                                            tr("在终端重跑"),
                                        )
                                        .on_click(cx.listener(move |ws, _, window, cx| {
                                            if let Some(pane) = ws.focused_pane_entity() {
                                                let session = pane.read(cx).session_id.clone();
                                                ws.confirm_chat_command(
                                                    &session,
                                                    SharedString::from(cmd_rerun.clone()),
                                                    window,
                                                    cx,
                                                );
                                            }
                                        })),
                                    )
                                }),
                        )
                        .child(
                            div()
                                .id(SharedString::from(format!(
                                    "ai-tool-out-{turn_idx}-{step_idx}"
                                )))
                                .max_h(px(150.0))
                                .overflow_y_scroll()
                                .p(px(7.0))
                                .font_family("monospace")
                                .text_size(px(10.5))
                                .text_color(theme.text)
                                .child(if run.output.is_empty() {
                                    tr("（等待输出…）").to_owned()
                                } else {
                                    run.output.clone()
                                }),
                        ),
                )
            })
            .into_any_element()
    }
}

fn starter_chip(
    id: &'static str,
    icon: IconName,
    label: &'static str,
    theme: &KunTheme,
    on_click: impl Fn(&gpui_kit::ClickEvent, &mut gpui_kit::Window, &mut gpui_kit::App) + 'static,
) -> impl IntoElement {
    small_icon_button(id, icon, label)
        .text_color(theme.secondary_text())
        .tint(theme.surface_hover, theme.accent_text())
        .on_click(on_click)
}

fn user_meta_chip(label: String, theme: &KunTheme) -> impl IntoElement {
    div()
        .px(px(5.0))
        .py(px(1.0))
        .rounded(px(4.0))
        .bg(theme.surface)
        .border_1()
        .border_color(theme.line_soft)
        .text_size(px(10.0))
        .text_color(theme.secondary_text())
        .child(label)
}

#[cfg(test)]
mod tests {
    use super::super::model::{ToolRun, ToolRunState, Turn, TurnStatus, TurnStep};
    use super::*;
    use crate::app::ai_settings::AiProviders;
    use gpui_kit::{WeakEntity, base::Root, test::TestWindowExt};

    #[test]
    fn continuation_labels_match_the_actual_budget_after_a_guard_pause() {
        let mut turn = Turn::new_user_turn(
            "inspect".into(),
            None,
            vec![],
            None,
            None,
            vec![],
            AiExecutionChannel::BackgroundSsh,
        );
        turn.react_steps = 2;
        for steps in [5, 10, 20] {
            turn.investigation.max_steps = Some(37);
            turn.investigation.continuation_steps = steps;
            turn.status = TurnStatus::Paused;
            turn.pause_reason = Some(super::super::model::PauseReason::Repetition);
            assert_eq!(turn.investigation.max_steps, Some(37));
            assert!(turn.continue_label().contains(&format!("+{steps}")));
            assert!(turn.resume().is_some());
            assert_eq!(turn.investigation.max_steps, Some(2 + steps));
        }
        turn.investigation.max_steps = None;
        turn.status = TurnStatus::Paused;
        turn.pause_reason = Some(super::super::model::PauseReason::Failures(2));
        assert!(!turn.continue_label().contains('+'));
        assert!(turn.resume().is_some());
        assert_eq!(turn.investigation.max_steps, None);
    }

    fn successful_check() -> TurnStep {
        TurnStep::Tool(ToolRun {
            info: Default::default(),
            native_call: None,
            id: Uuid::new_v4(),
            tool_name: "check_server".into(),
            title: "结构化体检".into(),
            command_or_target: "check_server".into(),
            switched_user: None,
            state: ToolRunState::Succeeded,
            started_at: None,
            exit_code: Some(0),
            duration_ms: Some(1200),
            output: "ok".into(),
            backup_path: None,
            expanded: false,
            compacted: false,
        })
    }

    #[gpui_kit::test]
    fn user_actions_sit_between_the_bubble_and_references(cx: &mut gpui_kit::TestAppContext) {
        use super::super::model::KnowledgeRef;
        const QUESTION: &str = "请参考文档\n检查服务";
        cx.update(|app| {
            gpui_kit::init(app);
            app.set_global(AiProviders::default());
            app.set_reduce_motion(true);
        });
        let mut holder = None;
        let (_, cx) = cx.add_window_view(|window, cx| {
            let panel = cx.new(|cx| {
                let mut panel = AiPanel::new(WeakEntity::new_invalid(), window, cx);
                panel.mount(
                    super::super::AiHost::ide(None, None, cx),
                    330.,
                    &KunTheme::light(),
                    false,
                    window,
                    cx,
                );
                let mut turn = Turn::new_user_turn(
                    QUESTION.into(),
                    Some("hidden output".into()),
                    vec!["screen.png".into()],
                    None,
                    None,
                    vec![],
                    AiExecutionChannel::BackgroundSsh,
                );
                turn.knowledge_refs.push(KnowledgeRef {
                    id: "doc".into(),
                    kind: KnowledgeRefKind::Document,
                    title: "guide".into(),
                    preview: "preview".into(),
                    content: "hidden document".into(),
                    ignored: false,
                });
                panel.copilot.turns.push(turn);
                panel
            });
            holder = Some(panel.clone());
            Root::new(panel, window, cx)
        });
        let panel = holder.unwrap();
        cx.simulate_resize(gpui_kit::size(px(330.), px(680.)));
        cx.update(|window, _| window.activate_window());
        cx.run_until_parked();
        cx.update(|window, app| {
            window.render_frame(app);
            let refs = window.find(("ai-refs-toggle", 0usize)).bounds();
            let bubble = window.find(("ai-user-bubble", 0usize)).bounds();
            let copy = window.find(("ai-copy-user", 0usize)).bounds();
            let quote = window.find(("ai-quote-user", 0usize)).bounds();
            assert!(window.find_all(("ai-branch-user", 0usize)).is_empty());
            let resend = window.find(("ai-resend-user", 0usize));
            let time = window.find(("ai-user-time", 0usize)).bounds();
            assert!(bubble.bottom() <= copy.top() && copy.top() - bubble.bottom() <= px(5.));
            assert!(copy.bottom() <= refs.top());
            assert!((time.right() - bubble.right()).abs() <= px(1.));
            assert!(time.right() <= window.viewport_size().width);
            for pair in [copy, quote, resend.bounds(), time].windows(2) {
                assert!(pair[0].right() <= pair[1].left());
                assert!((pair[0].center().y - pair[1].center().y).abs() <= px(1.));
            }
            assert_ne!(resend.disabled(), Some(true));
            window.click(("ai-copy-user", 0usize), app);
            assert_eq!(app.read_from_clipboard().unwrap().text().unwrap(), QUESTION);
            assert_eq!(
                panel
                    .read(app)
                    .copilot
                    .notice
                    .as_deref()
                    .map(String::as_str),
                Some(tr("已复制消息"))
            );
            assert!(!panel.read(app).copilot.turns[0].refs_expanded);
            window.render_frame(app);
            window.click(("ai-quote-user", 0usize), app);
            assert!(panel.read(app).copilot.input.read(app).value().is_empty());
            assert_eq!(panel.read(app).copilot.quotes, [QUESTION]);
            window.render_frame(app);
            assert!(window.find(("ai-draft-quote", 0usize)).visible());
            window.click(("ai-remove-quote", 0usize), app);
            assert!(panel.read(app).copilot.quotes.is_empty());
            panel.update(app, |panel, cx| {
                panel.copilot.turns[0].status = TurnStatus::Completed;
                panel.copilot.turns[0].final_answer = Some("**完成**".into());
                cx.notify();
            });
            window.render_frame(app);
            assert!(window.find_all(("ai-branch-user", 0usize)).is_empty());
            for (id, label) in [
                ("ai-copy-answer-0", tr("复制全文")),
                ("ai-regen-0", tr("重新生成")),
                ("ai-save-mem-0", tr("存入主机记忆")),
            ] {
                let button = window.find(id);
                assert_eq!(button.label(), Some(label));
                assert_eq!(button.bounds().size.width, px(24.));
            }
            window.click("ai-copy-answer-0", app);
            assert_eq!(
                app.read_from_clipboard().unwrap().text().unwrap(),
                "**完成**"
            );
        });
    }

    #[gpui_kit::test]
    fn answer_selection_menu_copies_and_quotes_only_the_selection(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        use gpui_kit::{Focusable, MouseButton, point, test::ClickOptions};
        cx.update(|app| {
            gpui_kit::init(app);
            app.set_global(AiProviders::default());
            app.set_reduce_motion(true);
        });
        let mut holder = None;
        let (_, cx) = cx.add_window_view(|window, cx| {
            let panel = cx.new(|cx| {
                let mut panel = AiPanel::new(WeakEntity::new_invalid(), window, cx);
                let mut turn = Turn::new_user_turn(
                    "inspect".into(),
                    None,
                    vec![],
                    None,
                    None,
                    vec![],
                    AiExecutionChannel::BackgroundSsh,
                );
                turn.status = TurnStatus::Completed;
                turn.final_answer = Some("Report **selected** `text` and other details".into());
                panel.copilot.turns.push(turn);
                panel
                    .copilot
                    .input
                    .update(cx, |input, cx| input.set_value("draft", window, cx));
                panel
            });
            holder = Some(panel.clone());
            Root::new(panel, window, cx)
        });
        let panel = holder.unwrap();
        cx.update(|window, _| window.activate_window());
        cx.run_until_parked();
        cx.update(|window, app| window.right_click(("ai-user-bubble", 0usize), app));
        cx.run_until_parked();
        cx.update(|window, app| {
            window.render_frame(app);
            assert!(window.find_all("popup-menu").is_empty());
        });
        for item in 1..=2 {
            let selected = cx.update(|window, app| {
                window.render_frame(app);
                let turn = window.find(("ai-turn", 0usize)).bounds();
                let top = window.find(("ai-copy-user", 0usize)).bounds().bottom();
                let bottom = window.find("ai-copy-answer-0").bounds().top();
                let y = (top + bottom) / 2.;
                window.drag(
                    point(turn.left() + px(32.), y),
                    point(turn.left() + px(145.), y),
                    app,
                );
                let selected = TextSelection::selected_text(window, app);
                assert!(
                    selected.contains("selected") && !selected.contains("details"),
                    "{selected:?}"
                );
                assert!(!selected.contains(['*', '`']));
                window.click_with_options(
                    ("ai-turn", 0usize),
                    ClickOptions::new()
                        .with_button(MouseButton::Right)
                        .with_offset(point(px(70.), y - turn.top())),
                    app,
                );
                selected.trim_end_matches('\n').to_owned()
            });
            cx.run_until_parked();
            cx.update(|window, app| {
                for _ in 0..item {
                    window.press("down", app);
                }
                window.press("enter", app);
            });
            cx.run_until_parked();
            cx.update(|window, app| {
                let state = &panel.read(app).copilot;
                assert_eq!(state.turns.len(), 1);
                let draft = state.input.read(app).value();
                if item == 1 {
                    assert_eq!(app.read_from_clipboard().unwrap().text().unwrap(), selected);
                    assert_eq!(draft.as_ref(), "draft");
                } else {
                    assert_eq!(draft.as_ref(), "draft");
                    assert_eq!(state.quotes, [selected]);
                    assert!(state.input.read(app).focus_handle(app).is_focused(window));
                }
            });
        }
    }

    #[gpui_kit::test]
    fn interrupted_reply_keeps_read_only_text_and_retries_only_the_answer(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        cx.update(|app| {
            gpui_kit::init(app);
            app.set_global(AiProviders::default());
            app.set_reduce_motion(true);
        });
        let (_, cx) = cx.add_window_view(|window, cx| {
            let view = cx.new(|cx| {
                let mut panel = AiPanel::new(WeakEntity::new_invalid(), window, cx);
                let mut turn = Turn::new_user_turn(
                    "inspect".into(),
                    None,
                    vec![],
                    None,
                    None,
                    vec![],
                    AiExecutionChannel::BackgroundSsh,
                );
                turn.streaming_text = "partial password=secret\n```sh\necho hi\n```".into();
                turn.fail_request("interrupted".into());
                assert!(turn.streaming_text.contains("partial"));
                assert!(!turn.streaming_text.contains("secret"));
                assert!(turn.final_answer.is_none());
                assert!(!turn.retry_answer_only());
                turn.steps.push(successful_check());
                assert!(turn.retry_answer_only());
                let history = super::super::model::build_llm_history(
                    &mut [turn.clone()],
                    turn.id,
                    &Default::default(),
                    "unknown",
                    &Default::default(),
                );
                assert!(
                    history
                        .iter()
                        .any(|m| m.role == "tool" && m.content.contains("ok"))
                );
                assert!(history.iter().all(|m| !m.content.contains("partial")));
                panel.copilot.turns.push(turn);
                panel
            });
            Root::new(view, window, cx)
        });
        cx.run_until_parked();
        cx.update(|window, app| {
            window.render_frame(app);
            assert!(window.find(("ai-partial-response", 0usize)).visible());
            assert!(window.find_all("ai-code-send").is_empty());
            assert_eq!(window.find("ai-retry-err-0").label(), Some(tr("重试回答")));
        });
    }

    #[gpui_kit::test]
    fn round_one_process_group_renders_above_round_two_user_message(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        cx.update(|app| {
            gpui_kit::init(app);
            app.set_global(AiProviders::default());
            app.set_reduce_motion(true);
        });
        let (_, cx) = cx.add_window_view(|window, cx| {
            let view = cx.new(|cx| {
                let mut ws = AiPanel::new(WeakEntity::new_invalid(), window, cx);
                let mut turn1 = Turn::new_user_turn(
                    "健康体检".into(),
                    None,
                    vec![],
                    None,
                    None,
                    vec![],
                    AiExecutionChannel::BackgroundSsh,
                );
                turn1.status = TurnStatus::Completed;
                let TurnStep::Tool(mut run) = successful_check() else {
                    unreachable!()
                };
                run.tool_name = "exec_command".into();
                run.command_or_target = "pwd".into();
                run.expanded = true;
                turn1.steps.push(TurnStep::Tool(run));
                turn1.final_answer = Some("结论 1".into());

                let mut turn2 = Turn::new_user_turn(
                    "继续看日志".into(),
                    None,
                    vec![],
                    None,
                    None,
                    vec![],
                    AiExecutionChannel::BackgroundSsh,
                );
                turn2.status = TurnStatus::Completed;
                turn2.final_answer = Some("结论 2".into());

                ws.copilot.turns = vec![turn1, turn2];
                ws
            });
            Root::new(view, window, cx)
        });
        cx.run_until_parked();
        cx.update(|window, app| {
            window.render_frame(app);
            for (id, label) in [
                ("ai-copy-cmd-0-0", tr("复制命令")),
                ("ai-copy-out-0-0", tr("复制输出")),
                ("ai-rerun-0-0", tr("在终端重跑")),
            ] {
                let button = window.find(id);
                assert_eq!(button.label(), Some(label));
                assert_eq!(button.bounds().size.width, px(24.));
            }
            let round1_proc = window.find(("ai-proc-head", 0usize)).bounds();
            let round2_turn = window.find(("ai-turn", 1usize)).bounds();
            assert!(
                round1_proc.bottom() <= round2_turn.top(),
                "expected round 1 process group ({round1_proc:?}) above round 2 ({round2_turn:?})"
            );
        });
    }

    #[gpui_kit::test]
    fn memory_settings_button_switches_to_ai_memory_without_reentrant_borrow(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        let dir = tempfile::tempdir().unwrap();
        let store = kun_core::ConfigStore::at(dir.path().join("config.json"));
        cx.update(|app| {
            app.set_global(crate::persistence::DesktopRuntime::with_config(
                store.clone(),
            ));
            let mut providers = AiProviders::default();
            providers.current = store.load_readonly().state.settings.ai;
            app.set_global(providers);
            gpui_kit::init(app);
            app.set_reduce_motion(true);
        });
        let mut app_holder = None;
        let (_, cx) = cx.add_window_view(|window, cx| {
            let app = cx.new(|cx| {
                let app = crate::app::KunTerminalApp::new(None, None, window, cx);
                app.terminal_workspace_entity().update(cx, |ws, cx| {
                    // A detached SSH placeholder supplies a host without scheduling a real PTY reader.
                    ws.open_batch_ssh(
                        &kun_proto::Connection {
                            id: "memory-test".into(),
                            host: "example.invalid".into(),
                            ..Default::default()
                        },
                        None,
                        window,
                        cx,
                    );
                    ws.open_drawer(crate::terminal_workspace::Drawer::Ai, window, cx);
                });
                app
            });
            app_holder = Some(app.clone());
            Root::new(app, window, cx)
        });
        let app = app_holder.unwrap();
        cx.run_until_parked();
        cx.update(|window, app_cx| {
            window.render_frame(app_cx);
            window.click("ai-peek-memory", app_cx);
            window.render_frame(app_cx);
            window.click("ai-open-mem-settings", app_cx);
        });
        cx.run_until_parked();
        app.read_with(cx, |app, _| {
            assert_eq!(
                app.current_tabs(),
                (
                    crate::app::MainTab::Settings,
                    crate::views::settings::SettingsTab::Ai
                )
            );
        });
    }
}
