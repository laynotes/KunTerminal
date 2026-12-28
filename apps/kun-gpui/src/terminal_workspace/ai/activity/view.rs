use super::super::model::{ToolRun, Turn};
use super::*;
use crate::{theme::KunTheme, views::controls::small_icon_button};
use gpui_kit::{
    AnyElement, FontWeight,
    assets::IconName,
    base::TestSupportExt,
    component::{Icon, button::ButtonVariants},
    div,
    prelude::*,
    px, relative,
};

impl AiPanel {
    /// The bar measures observed tasks against *known* future tasks. It is
    /// deliberately independent of the model's safety/step budget.
    pub(in crate::terminal_workspace::ai) fn render_workflow(
        &self,
        idx: usize,
        turn: &Turn,
        theme: &KunTheme,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let id = turn.id;
        let exec = self.copilot.execution(&self.copilot.active_scope, id)?;
        let pending = self
            .copilot
            .pending_action
            .as_ref()
            .filter(|_| self.copilot.pending_turn_id == Some(id));
        let hold = turn.workflow.hold;
        let known: Vec<String> = exec
            .tool_queue
            .iter()
            .filter(|q| !matches!(q.call, AiToolCall::ProposeMemory { .. }))
            .map(|q| redact(&q.call.display_title()))
            .chain(turn.workflow.planned.iter().cloned())
            .collect();
        let can_pause =
            turn.has_running_tool() || turn.status == TurnStatus::Thinking && !known.is_empty();
        let done = turn
            .steps
            .iter()
            .filter(|s| matches!(s,TurnStep::Tool(t) if t.state==ToolRunState::Succeeded))
            .count();
        let total = turn.tool_count() + known.len() + usize::from(pending.is_some());
        if hold.is_none() && known.is_empty() && !can_pause {
            return None;
        }
        let expanded = turn.workflow.show_all;
        let fraction = done as f32 / total.max(1) as f32;
        let mut card = div()
            .id(("ai-workflow", idx))
            .test_support()
            .flex()
            .flex_col()
            .w_full()
            .min_w_0()
            .gap(px(6.))
            .px(px(10.))
            .py(px(8.))
            .rounded(px(9.))
            .border_1()
            .border_color(theme.line)
            .bg(theme.surface)
            .text_xs()
            .text_color(theme.text)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(
                        Icon::new(IconName::ListChecks)
                            .size(px(14.))
                            .text_color(theme.accent_text()),
                    )
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .min_w_0()
                            .flex_1()
                            .truncate()
                            .child(if hold.is_some() {
                                tr("任务已暂停")
                            } else if known.is_empty() {
                                tr("正在执行")
                            } else {
                                tr("后续计划")
                            }),
                    )
                    .when(can_pause && hold.is_none(), |row| {
                        row.child(
                            small_icon_button(
                                ("ai-pause-after", idx),
                                if turn.workflow.pause_requested {
                                    IconName::Play
                                } else {
                                    IconName::Pause
                                },
                                if turn.workflow.pause_requested {
                                    tr("取消暂停")
                                } else {
                                    tr("完成本步后暂停")
                                },
                            )
                            .ghost()
                            .on_click(cx.listener(
                                move |panel, _, _, cx| {
                                    if let Some(t) =
                                        panel.copilot.turns.iter_mut().find(|t| t.id == id)
                                    {
                                        t.workflow.pause_requested = !t.workflow.pause_requested;
                                        cx.notify();
                                    }
                                },
                            )),
                        )
                    }),
            )
            .when(!known.is_empty(), |el| {
                el.child(
                    div().h(px(3.)).rounded_full().bg(theme.line_soft).child(
                        div()
                            .h_full()
                            .rounded_full()
                            .w(relative(fraction))
                            .bg(theme.primary),
                    ),
                )
            });
        if let Some(reason) = hold {
            let manual = reason == Hold::Paused;
            card = card
                .child(div().text_color(theme.warning_text()).child(reason.hint()))
                .when(!manual, |el| {
                    el.child(
                        div()
                            .text_color(theme.secondary_text())
                            .child(tr("重新规划会先核实状态，再按当前权限策略继续。")),
                    )
                })
                .child(
                    div()
                        .flex()
                        .items_center()
                        .flex_wrap()
                        .gap(px(4.))
                        .child(
                            small_icon_button(
                                ("ai-task-resume", idx),
                                if manual {
                                    IconName::Play
                                } else {
                                    IconName::RefreshCw
                                },
                                if manual {
                                    tr("继续执行")
                                } else {
                                    tr("重新规划")
                                },
                            )
                            .primary()
                            .on_click(cx.listener(
                                move |panel, _, window, cx| {
                                    panel.resume_workflow(id, false, window, cx)
                                },
                            )),
                        )
                        .when(manual && !exec.tool_queue.is_empty(), |row| {
                            row.child(
                                small_icon_button(
                                    ("ai-task-skip", idx),
                                    IconName::SkipForward,
                                    tr("跳过下一步"),
                                )
                                .on_click(cx.listener(
                                    move |panel, _, window, cx| {
                                        panel.skip_next_tool(id, window, cx)
                                    },
                                )),
                            )
                        })
                        .child(
                            small_icon_button(
                                ("ai-task-summary", idx),
                                IconName::FileText,
                                tr("只总结"),
                            )
                            .on_click(cx.listener(
                                move |panel, _, window, cx| {
                                    panel.resume_workflow(id, true, window, cx)
                                },
                            )),
                        ),
                );
        }
        if !known.is_empty() {
            let visible = if expanded { known.len() } else { 3 };
            card = card
                .child(
                    div()
                        .id(("ai-task-list", idx))
                        .max_h(px(139.))
                        .overflow_y_scroll()
                        .children(known.iter().take(visible).map(|title| {
                            div()
                                .flex()
                                .items_center()
                                .gap(px(7.))
                                .py(px(3.))
                                .child(
                                    Icon::new(IconName::Circle)
                                        .size(px(10.))
                                        .text_color(theme.muted),
                                )
                                .child(
                                    div()
                                        .min_w_0()
                                        .flex_1()
                                        .truncate()
                                        .text_color(theme.secondary_text())
                                        .child(title.clone()),
                                )
                        })),
                )
                .when(known.len() > 3, |el| {
                    el.child(
                        small_icon_button(
                            ("ai-task-expand", idx),
                            if expanded {
                                IconName::ChevronUp
                            } else {
                                IconName::ChevronDown
                            },
                            if expanded {
                                tr("收起计划")
                            } else {
                                tr("查看全部计划")
                            },
                        )
                        .ghost()
                        .on_click(cx.listener(move |panel, _, _, cx| {
                            if let Some(t) = panel.copilot.turns.iter_mut().find(|t| t.id == id) {
                                t.workflow.show_all = !t.workflow.show_all;
                                cx.notify();
                            }
                        })),
                    )
                });
        }
        Some(card.into_any_element())
    }
}

pub(in crate::terminal_workspace::ai) fn run_detail(
    run: &ToolRun,
    theme: &KunTheme,
    turn_idx: usize,
) -> Option<AnyElement> {
    if run.state == ToolRunState::Rejected {
        return None;
    }
    let running = run.state == ToolRunState::Running;
    let mut detail = div()
        .ml(px(22.))
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(4.))
        .text_size(px(10.5))
        .text_color(theme.secondary_text())
        .child(
            div()
                .flex()
                .items_center()
                .flex_wrap()
                .gap(px(4.))
                .child(run.info.caption())
                .child(
                    div()
                        .text_color(if run.info.approved {
                            theme.accent_text()
                        } else {
                            theme.secondary_text()
                        })
                        .child(if run.info.task_authorized {
                            tr("本任务授权")
                        } else if run.info.approved {
                            tr("已批准")
                        } else {
                            tr("自动执行")
                        }),
                ),
        );
    if let Some(hint) = run.info.hint {
        detail = detail.child(div().text_color(theme.warning_text()).child(tr(hint)));
    }
    if running && (run.tool_name == "exec_command" || run.tool_name == "check_server") {
        let live = if !run.info.live.is_empty() {
            run.info.live.clone()
        } else {
            match run.info.stage {
                Some(kun_core::ai::AiCommandStage::ConnectingSsh) => {
                    tr("正在建立 SSH 连接…").to_owned()
                }
                Some(kun_core::ai::AiCommandStage::ReusingSsh) => {
                    tr("正在复用后台 SSH 连接…").to_owned()
                }
                Some(kun_core::ai::AiCommandStage::SwitchingUser) => {
                    tr("正在切换执行身份…").to_owned()
                }
                Some(kun_core::ai::AiCommandStage::WaitingOutput) => {
                    tr("命令已下发，等待远端输出…").to_owned()
                }
                None => tr("等待命令输出…").to_owned(),
            }
        };
        let mut live_box = div()
            .rounded(px(5.))
            .bg(theme.surface)
            .px(px(7.))
            .py(px(6.))
            .min_w_0()
            .font_family("monospace")
            .text_color(theme.text);
        if run.tool_name == "exec_command" {
            live_box = live_box.child(
                div()
                    .truncate()
                    .text_color(theme.accent_text())
                    .child(format!("$ {}", run.command_or_target)),
            );
        }
        detail = detail.child(
            live_box.child(
                div()
                    .id(("ai-live", turn_idx))
                    .aria_label(live.clone())
                    .max_h(px(92.))
                    .overflow_hidden()
                    .child(live)
                    .test_support(),
            ),
        );
    }
    Some(detail.into_any_element())
}
