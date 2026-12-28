//! Refactored Turn-attached InlinePlan card replacing the legacy floating Task card.
//! Supports expanding all steps, inline confirmation (no OS modal), report export,
//! audit logging, and sending collected outputs back to AI for summarization.
use gpui_kit::assets::IconName;
use gpui_kit::component::Disableable;
use gpui_kit::component::button::ButtonVariants;
use gpui_kit::{AnyElement, Context, FontWeight, SharedString, div, prelude::*, px};
use kun_core::ai::redact;
use kun_core::config::{AiCollection, ConfigStore};
use serde_json::json;
use uuid::Uuid;

use super::model::{PlanPhase, Turn, display_plan_result};
use super::{AiPanel, ai_error, ai_notice};
use crate::i18n::tr;
use crate::terminal_view::CapturedCommand;
use crate::theme::KunTheme;
use crate::views::controls::{icon_button, icon_tile, small_icon_button};

const TASK_ACTIONS: &str = "ai-task-actions";

impl AiPanel {
    pub(super) fn save_inline_plan(&mut self, turn_id: Uuid, cx: &mut Context<Self>) {
        let Some(plan) = self
            .copilot
            .turns
            .iter()
            .find(|t| t.id == turn_id)
            .and_then(|t| t.inline_plan.as_ref())
        else {
            return;
        };
        let id = plan.id.to_string();
        let steps = plan
            .steps
            .iter()
            .map(|step| {
                json!({
                    "command": redact(&step.proposal.command),
                    "title": redact(&step.proposal.description),
                    "output": step.result.as_deref().map(redact),
                })
            })
            .collect::<Vec<_>>();
        let record = json!({
            "id": id,
            "goal": redact(&plan.title),
            "status": plan.phase.id(),
            "steps": steps,
            "sessionId": plan.session,
            "updatedAt": jiff::Timestamp::now().to_string(),
            "summary": plan.report(),
        });
        self.checkpoint_chat(&self.copilot.active_scope.clone(), cx);
        if let Err(err) =
            ConfigStore::default_store().update_ai_records(AiCollection::Tasks, |records| {
                if let Some(old) = records
                    .iter_mut()
                    .find(|value| value["id"].as_str() == Some(id.as_str()))
                {
                    *old = record;
                } else {
                    records.push(record);
                }
            })
        {
            self.copilot.error = Some(ai_error(err.to_string(), cx));
            cx.notify();
        }
    }

    fn request_plan_confirm(&mut self, turn_id: Uuid, cx: &mut Context<Self>) {
        if let Some(plan) = self
            .copilot
            .turns
            .iter_mut()
            .find(|t| t.id == turn_id)
            .and_then(|t| t.inline_plan.as_mut())
            && plan.phase == PlanPhase::Waiting
        {
            plan.confirming = true;
            self.copilot.scroll.request(TASK_ACTIONS.into());
            cx.notify();
        }
    }

    fn cancel_plan_confirm(&mut self, turn_id: Uuid, cx: &mut Context<Self>) {
        if let Some(plan) = self
            .copilot
            .turns
            .iter_mut()
            .find(|t| t.id == turn_id)
            .and_then(|t| t.inline_plan.as_mut())
        {
            plan.confirming = false;
            cx.notify();
        }
    }

    fn run_plan_command(
        &mut self,
        turn_id: Uuid,
        plan_id: Uuid,
        index: usize,
        window: &mut gpui_kit::Window,
        cx: &mut Context<Self>,
    ) {
        let Some((pane_id, session, command)) = self
            .copilot
            .turns
            .iter_mut()
            .find(|t| t.id == turn_id)
            .and_then(|t| t.inline_plan.as_mut())
            .filter(|plan| {
                plan.id == plan_id && plan.index == index && plan.phase == PlanPhase::Waiting
            })
            .map(|plan| {
                plan.confirming = false;
                (
                    plan.pane.clone(),
                    plan.session.clone(),
                    plan.steps[index].proposal.command.clone(),
                )
            })
        else {
            return;
        };
        let Some(terminal) = self.focused_pane_entity().filter(|pane| {
            let view = pane.read(cx);
            pane_id.as_ref() == Some(&view.pane_id) && session.as_ref() == Some(&view.session_id)
        }) else {
            self.copilot.error = Some(ai_error("原终端会话已关闭或更换。", cx));
            self.copilot.scroll.request(TASK_ACTIONS.into());
            cx.notify();
            return;
        };
        if self.host.ide && !terminal.read(cx).ready_for_ide_command() {
            self.copilot.error = Some(ai_error(tr("请先回到空闲的命令提示符"), cx));
            cx.notify();
            return;
        }
        let scope = self.copilot.active_scope.clone();
        match terminal.update(cx, |view, cx| view.run_confirmed_command(&command, cx)) {
            Ok(output) => {
                if self.host.ide {
                    cx.emit(super::PanelEvent::RevealIdeTerminal(
                        terminal.read(cx).session_id.clone(),
                    ));
                }
                if let Some(plan) = self
                    .copilot
                    .turns
                    .iter_mut()
                    .find(|t| t.id == turn_id)
                    .and_then(|t| t.inline_plan.as_mut())
                {
                    plan.phase = PlanPhase::Running;
                    plan.running_terminal = super::host::TerminalTarget::capture(&terminal, cx);
                }
                self.copilot.error = None;
                self.save_inline_plan(turn_id, cx);
                cx.spawn_in(window, async move |this, cx| {
                    let result = output
                        .recv()
                        .await
                        .unwrap_or_else(|_| Err("终端连接已关闭。".into()));
                    let _ = this.update_in(cx, |workspace, window, cx| {
                        workspace.finish_plan_command(&scope, turn_id, plan_id, index, result, cx);
                        workspace.dispatch_steering(scope, turn_id, window, cx);
                    });
                })
                .detach();
            }
            Err(err) => self.copilot.error = Some(ai_error(err, cx)),
        }
        self.copilot.scroll.request(TASK_ACTIONS.into());
        cx.notify();
    }

    fn finish_plan_command(
        &mut self,
        scope: &str,
        turn_id: Uuid,
        plan_id: Uuid,
        index: usize,
        result: Result<CapturedCommand, String>,
        cx: &mut Context<Self>,
    ) {
        let steering = self
            .copilot
            .execution(scope, turn_id)
            .is_some_and(|exec| exec.steering_pending);
        let Some(turn) = self.find_turn_mut(scope, turn_id) else {
            return;
        };
        let Some(plan) = turn.inline_plan.as_mut().filter(|plan| {
            plan.id == plan_id && plan.index == index && plan.phase == PlanPhase::Running
        }) else {
            return;
        };
        let ok = result.is_ok();
        let output = match result {
            Ok(capture) => format!(
                "Exit {}\n{}",
                capture.exit_code,
                kun_core::ai::AiCommandProgress::sanitize_terminal(&capture.output)
            ),
            Err(err) => redact(&err),
        };
        let cmd = plan.steps[index].proposal.command.clone();
        plan.steps[index].result = Some(output.clone());
        plan.advance();
        if steering && plan.pending() {
            plan.phase = PlanPhase::Cancelled;
        }
        let still_pending = plan.pending();

        let store = Self::audit_store(cx);
        let (client, model) = Self::audit_caller(cx);
        let host_name = self.host.title.clone();
        Self::record_tool_audit(
            &store,
            turn_id,
            &host_name,
            &cmd,
            &output,
            ok,
            false,
            None,
            0,
            client,
            model,
        );
        if self.copilot.active_scope == scope {
            let scroll = &self.copilot.scroll.handle;
            if still_pending && scroll.max_offset().y + scroll.offset().y <= px(24.0) {
                self.copilot.scroll.request(TASK_ACTIONS.into());
            }
            self.save_inline_plan(turn_id, cx);
        } else {
            self.checkpoint_chat(scope, cx);
        }
        cx.notify();
    }

    fn skip_plan_command(&mut self, turn_id: Uuid, cx: &mut Context<Self>) {
        if let Some(plan) = self
            .copilot
            .turns
            .iter_mut()
            .find(|t| t.id == turn_id)
            .and_then(|t| t.inline_plan.as_mut())
            .filter(|plan| plan.phase == PlanPhase::Waiting)
        {
            plan.steps[plan.index].result = Some("已跳过。".into());
            plan.advance();
            if plan.pending() {
                self.copilot.scroll.request(TASK_ACTIONS.into());
            }
            self.save_inline_plan(turn_id, cx);
            cx.notify();
        }
    }

    fn pause_inline_plan(&mut self, turn_id: Uuid, cx: &mut Context<Self>) {
        if let Some(plan) = self
            .copilot
            .turns
            .iter_mut()
            .find(|t| t.id == turn_id)
            .and_then(|t| t.inline_plan.as_mut())
        {
            match plan.phase {
                PlanPhase::Waiting => {
                    plan.confirming = false;
                    plan.phase = PlanPhase::Paused;
                }
                PlanPhase::Running => plan.pause_after_command = !plan.pause_after_command,
                PlanPhase::Paused => plan.phase = PlanPhase::Waiting,
                _ => return,
            }
            self.copilot.scroll.request(TASK_ACTIONS.into());
            self.save_inline_plan(turn_id, cx);
            cx.notify();
        }
    }

    fn cancel_inline_plan(&mut self, turn_id: Uuid, cx: &mut Context<Self>) {
        let cancel_pane = self
            .copilot
            .turns
            .iter_mut()
            .find(|t| t.id == turn_id)
            .and_then(|t| t.inline_plan.as_mut())
            .filter(|plan| plan.pending())
            .map(|plan| {
                let pane = plan.running_terminal.take();
                plan.confirming = false;
                plan.phase = PlanPhase::Cancelled;
                pane
            });
        if let Some(pane_opt) = cancel_pane {
            if let Some(pane) = pane_opt.and_then(|t| t.resolve(cx)) {
                pane.update(cx, |view, cx| view.cancel_confirmed_command(cx));
            }
            self.save_inline_plan(turn_id, cx);
            cx.notify();
        }
    }

    fn export_inline_plan(&mut self, turn_id: Uuid, cx: &mut Context<Self>) {
        let Some(plan) = self
            .copilot
            .turns
            .iter()
            .find(|t| t.id == turn_id)
            .and_then(|t| t.inline_plan.as_ref())
        else {
            return;
        };
        let report = plan.report();
        let name = format!("kunterminal-task-{}.md", plan.id.simple());
        let selection = cx.prompt_for_new_path(&kun_core::sftp::local_home(), Some(&name));
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(path))) = selection.await else {
                return;
            };
            let result = cx
                .background_executor()
                .spawn(async move { std::fs::write(path, report) })
                .await;
            let _ = this.update(cx, |workspace, cx| {
                if let Err(err) = result {
                    workspace.copilot.error = Some(ai_error(err.to_string(), cx));
                } else {
                    workspace.copilot.notice = Some(ai_notice(tr("任务报告已导出。"), cx));
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn render_inline_plan(
        &self,
        _turn_idx: usize,
        turn_id: Uuid,
        turn: &Turn,
        theme: &KunTheme,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let plan = turn.inline_plan.as_ref()?;
        let waiting = plan.phase == PlanPhase::Waiting;
        let resume = plan.phase == PlanPhase::Paused || plan.pause_after_command;
        let (status_text, status_bg) = match plan.phase {
            PlanPhase::Waiting | PlanPhase::Paused => (theme.warning_text(), theme.warning_soft),
            PlanPhase::Running => (theme.accent_text(), theme.primary_soft),
            PlanPhase::Cancelled => (theme.error_text(), theme.danger_soft),
            PlanPhase::Completed => (theme.accent_text(), theme.primary_soft),
        };
        let step_count = plan.steps.len();
        let current = (plan.index + 1).min(step_count);
        let range = if plan.show_all {
            0..step_count
        } else if plan.pending() {
            plan.index.saturating_sub(1)..(plan.index + 3).min(step_count)
        } else {
            step_count.saturating_sub(2)..step_count
        };
        let hidden_count = step_count.saturating_sub(range.len());
        let plan_id = plan.id;

        let step_list = div()
            .flex()
            .flex_col()
            .gap(px(4.0))
            .children(range.map(|index| {
                let step = &plan.steps[index];
                let selected = index == plan.index && plan.pending();
                let step_title = if step.proposal.description.trim().is_empty() {
                    step.proposal.command.as_str()
                } else {
                    step.proposal.description.as_str()
                };
                let ok_done = step
                    .result
                    .as_deref()
                    .is_some_and(|r| r.lines().next() == Some("Exit 0"));
                let badge = if let Some(result) = &step.result {
                    let ok = result.lines().next() == Some("Exit 0");
                    div()
                        .text_size(px(10.0))
                        .text_color(if ok {
                            theme.accent_text()
                        } else {
                            theme.secondary_text()
                        })
                        .child(if ok {
                            tr("完成")
                        } else if result == "已跳过。" {
                            tr("已跳过")
                        } else {
                            tr("已返回")
                        })
                } else {
                    div()
                        .text_size(px(10.0))
                        .text_color(if selected {
                            status_text
                        } else {
                            theme.secondary_text()
                        })
                        .child(if selected {
                            plan.phase.label()
                        } else {
                            tr("待执行")
                        })
                };
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .p(px(6.0))
                    .rounded(px(5.0))
                    .bg(if selected && waiting {
                        theme.warning_soft
                    } else {
                        theme.surface
                    })
                    .child(
                        div()
                            .flex()
                            .items_start()
                            .gap(px(6.0))
                            .child(
                                div()
                                    .size(px(17.0))
                                    .rounded_full()
                                    .border_1()
                                    .border_color(if ok_done { theme.primary } else { theme.line })
                                    .bg(if ok_done {
                                        theme.primary_soft
                                    } else {
                                        theme.canvas
                                    })
                                    .flex_shrink_0()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_size(px(9.0))
                                    .text_color(if ok_done {
                                        theme.accent_text()
                                    } else {
                                        theme.secondary_text()
                                    })
                                    .child((index + 1).to_string()),
                            )
                            .child(
                                div()
                                    .min_w_0()
                                    .flex_1()
                                    .text_xs()
                                    .child(step_title.to_owned()),
                            )
                            .child(badge),
                    )
                    .when(selected || step.result.is_some(), |el| {
                        el.child(
                            div()
                                .ml(px(23.0))
                                .text_size(px(11.0))
                                .font_family("monospace")
                                .text_color(theme.muted_strong)
                                .child(step.proposal.command.clone()),
                        )
                    })
                    .when_some(step.result.as_ref(), |el, output| {
                        let expanded = step.expanded;
                        let toggle = small_icon_button(
                            SharedString::from(format!("ai-output-{index}")),
                            if expanded {
                                IconName::ChevronUp
                            } else {
                                IconName::ChevronDown
                            },
                            if expanded {
                                tr("收起输出")
                            } else {
                                tr("查看输出")
                            },
                        )
                        .on_click(cx.listener(
                            move |workspace, _, _, cx| {
                                if let Some(plan) = workspace
                                    .copilot
                                    .turns
                                    .iter_mut()
                                    .find(|t| t.id == turn_id)
                                    .and_then(|t| t.inline_plan.as_mut())
                                {
                                    if expanded {
                                        workspace.copilot.scroll.restore();
                                        plan.steps[index].expanded = false;
                                    } else {
                                        workspace
                                            .copilot
                                            .scroll
                                            .request(format!("ai-output-{index}"));
                                        plan.steps[index].expanded = true;
                                    }
                                    cx.notify();
                                }
                            },
                        ));
                        let detail = div()
                            .ml(px(23.0))
                            .flex()
                            .flex_col()
                            .gap(px(4.0))
                            .child(div().flex().child(toggle))
                            .when(expanded, |el| {
                                el.child(
                                    div()
                                        .id(SharedString::from(format!(
                                            "ai-output-content-{index}"
                                        )))
                                        .max_h(px(140.0))
                                        .overflow_y_scroll()
                                        .rounded(px(4.0))
                                        .p(px(6.0))
                                        .bg(theme.canvas)
                                        .font_family("monospace")
                                        .text_size(px(11.0))
                                        .child(display_plan_result(output)),
                                )
                            });
                        el.child(
                            self.copilot
                                .scroll
                                .reveal_start(&format!("ai-output-{index}"), detail),
                        )
                    })
            }));

        let has_any_result = plan.steps.iter().any(|s| s.result.is_some());
        Some(
            div()
                .flex_shrink_0()
                .flex()
                .flex_col()
                .gap(px(8.0))
                .p(px(9.0))
                .rounded(px(9.0))
                .border_1()
                .border_color(theme.line)
                .bg(theme.canvas)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(7.0))
                        .child(icon_tile(theme, IconName::ListChecks))
                        .child(
                            div()
                                .min_w_0()
                                .flex_1()
                                .flex()
                                .flex_col()
                                .child(
                                    div()
                                        .text_xs()
                                        .font_weight(FontWeight::BOLD)
                                        .truncate()
                                        .child(plan.title.clone()),
                                )
                                .child(
                                    div()
                                        .text_size(px(10.0))
                                        .text_color(theme.secondary_text())
                                        .child(format!("{} {current} / {step_count}", tr("步骤"))),
                                ),
                        )
                        .child(
                            div()
                                .px(px(5.0))
                                .py(px(2.0))
                                .rounded(px(4.0))
                                .bg(status_bg)
                                .text_color(status_text)
                                .text_size(px(10.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(plan.phase.label()),
                        )
                        .child(
                            icon_button(
                                "ai-task-export",
                                IconName::Download,
                                tr("导出 Markdown 报告"),
                            )
                            .on_click(cx.listener(
                                move |workspace, _, _, cx| {
                                    workspace.export_inline_plan(turn_id, cx);
                                },
                            )),
                        ),
                )
                .child(step_list)
                .when(plan.pause_after_command, |el| {
                    el.child(
                        div()
                            .text_xs()
                            .text_color(theme.warning_text())
                            .child(tr("当前命令结束后暂停")),
                    )
                })
                .when(plan.confirming && waiting, |el| {
                    let cmd = plan
                        .steps
                        .get(plan.index)
                        .map(|s| s.proposal.command.clone())
                        .unwrap_or_default();
                    let run_idx = plan.index;
                    el.child(
                        div()
                            .p(px(7.0))
                            .rounded(px(6.0))
                            .bg(theme.warning_soft)
                            .border_1()
                            .border_color(theme.warning.opacity(0.4))
                            .flex()
                            .flex_col()
                            .gap(px(5.0))
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.warning_text())
                                    .child(tr("确认在当前终端执行此命令？")),
                            )
                            .child(
                                div()
                                    .font_family("monospace")
                                    .text_size(px(11.0))
                                    .text_color(theme.text)
                                    .child(cmd),
                            )
                            .child(
                                div()
                                    .flex()
                                    .justify_end()
                                    .gap(px(5.0))
                                    .child(
                                        small_icon_button(
                                            "ai-step-confirm-cancel",
                                            IconName::X,
                                            tr("取消"),
                                        )
                                        .ghost()
                                        .on_click(
                                            cx.listener(move |ws, _, _, cx| {
                                                ws.cancel_plan_confirm(turn_id, cx);
                                            }),
                                        ),
                                    )
                                    .child(
                                        small_icon_button(
                                            "ai-step-confirm-run",
                                            IconName::Play,
                                            tr("执行"),
                                        )
                                        .primary()
                                        .on_click(
                                            cx.listener(move |ws, _, window, cx| {
                                                ws.run_plan_command(
                                                    turn_id, plan_id, run_idx, window, cx,
                                                );
                                            }),
                                        ),
                                    ),
                            ),
                    )
                })
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(6.0))
                        .flex_wrap()
                        .when(hidden_count > 0 || plan.show_all, |row| {
                            row.child(
                                small_icon_button(
                                    "ai-plan-toggle-all",
                                    if plan.show_all {
                                        IconName::ChevronsUp
                                    } else {
                                        IconName::ChevronsDown
                                    },
                                    if plan.show_all {
                                        tr("收起已完成步骤").to_owned()
                                    } else if crate::i18n::english() {
                                        format!("Show all {step_count} steps")
                                    } else {
                                        format!(
                                            "展开全部 {step_count} 步（含前 {hidden_count} 步）"
                                        )
                                    },
                                )
                                .on_click(cx.listener(
                                    move |ws, _, _, cx| {
                                        if let Some(p) = ws
                                            .copilot
                                            .turns
                                            .iter_mut()
                                            .find(|t| t.id == turn_id)
                                            .and_then(|t| t.inline_plan.as_mut())
                                        {
                                            p.show_all = !p.show_all;
                                            cx.notify();
                                        }
                                    },
                                )),
                            )
                        })
                        .child(div().flex_1().min_w(px(2.0)))
                        .when(plan.pending() && !plan.confirming, |row| {
                            row.child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(5.0))
                                    .flex_wrap()
                                    .child(
                                        small_icon_button(
                                            "ai-task-cancel",
                                            IconName::Square,
                                            tr("取消"),
                                        )
                                        .ghost()
                                        .tint(theme.danger_soft, theme.error_text())
                                        .text_color(theme.error_text())
                                        .on_click(
                                            cx.listener(move |ws, _, _, cx| {
                                                ws.cancel_inline_plan(turn_id, cx);
                                            }),
                                        ),
                                    )
                                    .child(
                                        small_icon_button(
                                            "ai-task-pause",
                                            if resume {
                                                IconName::Play
                                            } else {
                                                IconName::Pause
                                            },
                                            if resume { tr("继续") } else { tr("暂停") },
                                        )
                                        .on_click(
                                            cx.listener(move |ws, _, _, cx| {
                                                ws.pause_inline_plan(turn_id, cx);
                                            }),
                                        ),
                                    )
                                    .when(waiting, |el| {
                                        el.child(
                                            small_icon_button(
                                                "ai-step-skip",
                                                IconName::SkipForward,
                                                tr("跳过"),
                                            )
                                            .ghost()
                                            .on_click(
                                                cx.listener(move |ws, _, _, cx| {
                                                    ws.skip_plan_command(turn_id, cx);
                                                }),
                                            ),
                                        )
                                        .child(
                                            small_icon_button(
                                                "ai-step-run",
                                                IconName::Check,
                                                tr("确认执行"),
                                            )
                                            .primary()
                                            .on_click(
                                                cx.listener(move |ws, _, _, cx| {
                                                    ws.request_plan_confirm(turn_id, cx);
                                                }),
                                            ),
                                        )
                                    })
                                    .map(|actions| {
                                        self.copilot.scroll.reveal(TASK_ACTIONS, actions)
                                    }),
                            )
                        })
                        .when(!plan.pending() && has_any_result, |row| {
                            row.child(
                                small_icon_button(
                                    "ai-plan-summarize",
                                    IconName::Sparkles,
                                    if plan.ai_summarized {
                                        tr("已生成 AI 总结")
                                    } else {
                                        tr("将执行结果交 AI 总结")
                                    },
                                )
                                .primary()
                                .disabled(
                                    plan.ai_summarized || self.copilot.is_active_turn_running(),
                                )
                                .on_click(cx.listener(
                                    move |ws, _, window, cx| {
                                        ws.summarize_inline_plan(turn_id, window, cx);
                                    },
                                )),
                            )
                        }),
                )
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::super::model::{InlinePlan, Turn, TurnStatus};
    use super::*;
    use crate::app::ai_settings::AiProviders;
    use gpui_kit::{
        AppContext, Entity, TestAppContext, VisualTestContext, WeakEntity, base::Root,
        test::TestWindowExt,
    };
    use kun_core::ai::{AiExecutionChannel, SuggestedCommand};

    fn plan_panel(
        cx: &mut TestAppContext,
        completed: bool,
    ) -> (Entity<AiPanel>, Uuid, Uuid, &mut VisualTestContext) {
        cx.update(|app| {
            gpui_kit::init(app);
            app.set_global(AiProviders::default());
            app.set_reduce_motion(true);
        });
        let mut workspace = None;
        let mut ids = None;
        let (_, cx) = cx.add_window_view(|window, cx| {
            let view = cx.new(|cx| {
                let mut ws = AiPanel::new(WeakEntity::new_invalid(), window, cx);
                for i in 0..12 {
                    let mut prior = Turn::new_user_turn(
                        format!("Earlier message {i}"),
                        None,
                        vec![],
                        None,
                        None,
                        vec![],
                        AiExecutionChannel::BackgroundSsh,
                    );
                    prior.status = TurnStatus::Completed;
                    ws.copilot.turns.push(prior);
                }
                let mut plan = InlinePlan::new(
                    "Demo plan".into(),
                    None,
                    None,
                    vec![SuggestedCommand {
                        description: "Check status".into(),
                        command: "whoami".into(),
                    }],
                );
                if completed {
                    plan.steps[0].result = Some("Exit 0\n".to_owned() + &"line\n".repeat(25));
                    plan.advance();
                }
                let plan_id = plan.id;
                let mut turn = Turn::new_user_turn(
                    "Run demo".into(),
                    None,
                    vec![],
                    None,
                    None,
                    vec![],
                    AiExecutionChannel::BackgroundSsh,
                );
                turn.status = TurnStatus::Completed;
                let turn_id = turn.id;
                turn.inline_plan = Some(plan);
                ws.copilot.turns.push(turn);
                ids = Some((turn_id, plan_id));
                ws
            });
            workspace = Some(view.clone());
            Root::new(view, window, cx)
        });
        let workspace = workspace.unwrap();
        let (turn_id, plan_id) = ids.unwrap();
        cx.run_until_parked();
        cx.update(|window, app| {
            workspace.update(app, |panel, cx| panel.open_ai_panel(window, cx));
            window.render_frame(app);
            let scroll = &workspace.read(app).copilot.scroll.handle;
            assert_eq!(scroll.offset().y, -scroll.max_offset().y);
        });
        (workspace, turn_id, plan_id, cx)
    }

    #[gpui_kit::test]
    fn task_controls_remain_visible_when_an_error_shrinks_the_transcript(cx: &mut TestAppContext) {
        let (workspace, turn_id, plan_id, cx) = plan_panel(cx, false);
        cx.update(|window, app| {
            let scroll = workspace.read(app).copilot.scroll.handle.clone();
            let old_bottom = scroll.bounds().bottom();
            workspace.update(app, |ws, cx| {
                ws.run_plan_command(turn_id, plan_id, 0, window, cx);
            });
            window.render_frame(app);
            window.render_frame(app);
            assert!(scroll.bounds().bottom() < old_bottom);
            assert!(window.find("ai-step-run").bounds().bottom() <= scroll.bounds().bottom());
        });
    }

    #[gpui_kit::test]
    fn bottom_output_reveals_itself_and_collapse_restores_position(cx: &mut TestAppContext) {
        let (workspace, _, _, cx) = plan_panel(cx, true);
        cx.update(|window, app| {
            let scroll = workspace.read(app).copilot.scroll.handle.clone();
            let before = scroll.offset();
            let old_extent = scroll.max_offset().y;
            assert!(before.y < px(0.));
            window.click("ai-output-0", app);
            window.render_frame(app);
            let viewport = scroll.bounds();
            let toggle = window.find("ai-output-0").bounds();
            let expanded_height = scroll.max_offset().y - old_extent;
            assert!(expanded_height > px(100.));
            assert!(scroll.offset().y < before.y);
            assert!(toggle.top() >= viewport.top());
            assert!(toggle.bottom() + expanded_height <= viewport.bottom());
            window.click("ai-output-0", app);
            window.render_frame(app);
            assert_eq!(scroll.offset(), before);
        });
    }

    #[gpui_kit::test]
    fn completed_four_step_plan_can_expand_to_reveal_earlier_steps(cx: &mut TestAppContext) {
        cx.update(|app| {
            gpui_kit::init(app);
            app.set_global(AiProviders::default());
            app.set_reduce_motion(true);
        });
        let (_, cx) = cx.add_window_view(|window, cx| {
            let view = cx.new(|cx| {
                let mut ws = AiPanel::new(WeakEntity::new_invalid(), window, cx);
                let mut plan = InlinePlan::new(
                    "四步检查".into(),
                    None,
                    None,
                    (1..=4)
                        .map(|n| SuggestedCommand {
                            description: format!("Step desc {n}"),
                            command: format!("cmd_{n}"),
                        })
                        .collect(),
                );
                for _ in 0..4 {
                    let idx = plan.index;
                    plan.steps[idx].result = Some("Exit 0\nok".into());
                    plan.advance();
                }
                let mut turn = Turn::new_user_turn(
                    "总结".into(),
                    None,
                    vec![],
                    None,
                    None,
                    vec![],
                    AiExecutionChannel::BackgroundSsh,
                );
                turn.status = TurnStatus::Completed;
                turn.inline_plan = Some(plan);
                ws.copilot.turns.push(turn);
                ws
            });
            Root::new(view, window, cx)
        });
        cx.run_until_parked();
        cx.update(|window, app| {
            window.render_frame(app);
            assert!(window.find_all("ai-output-0").is_empty());
            window.click("ai-plan-toggle-all", app);
            window.render_frame(app);
            assert_eq!(window.find_all("ai-output-0").len(), 1);
            assert_eq!(window.find_all("ai-output-1").len(), 1);
        });
    }

    #[test]
    fn task_report_translates_the_interface_but_preserves_shell_output_and_ids() {
        let mut plan = InlinePlan::new(
            "查看日志".into(),
            None,
            None,
            vec![SuggestedCommand {
                description: "查看日志".into(),
                command: "printf '已完成'".into(),
            }],
        );
        assert!(plan.report().contains(tr("未执行")));
        plan.steps[0].result = Some("Exit 0\n已完成".into());
        plan.advance();
        let report = plan.report();
        assert_eq!(plan.phase.id(), "completed");
        assert!(report.contains(&format!("# {}\n", tr("AI 任务"))));
        assert!(report.contains("printf '已完成'"));
        assert!(report.contains(&format!("{} 0\n    已完成", tr("退出码"))));
        assert_eq!(plan.steps[0].result.as_deref(), Some("Exit 0\n已完成"));
    }
}
