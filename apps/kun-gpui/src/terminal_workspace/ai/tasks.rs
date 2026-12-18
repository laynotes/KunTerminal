use super::ai_error;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::ButtonVariants;
use gpui_kit::{
    AnyElement, Context, FontWeight, PromptLevel, SharedString, Window, div, prelude::*, px,
};
use kun_core::ai::{SuggestedCommand, redact};
use kun_core::config::{AiCollection, ConfigStore};
use serde_json::json;
use uuid::Uuid;

use super::TerminalWorkspace;
use crate::i18n::tr;
use crate::terminal_view::CapturedCommand;
use crate::theme::KunTheme;
use crate::views::controls::{compact_button, icon_button, icon_tile, micro_button};

const TASK_ACTIONS: &str = "ai-task-actions";

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Phase {
    Waiting,
    Running,
    Paused,
    Cancelled,
    Completed,
}

impl Phase {
    fn id(self) -> &'static str {
        match self {
            Self::Waiting => "waiting_confirm",
            Self::Running => "running",
            Self::Paused => "paused",
            Self::Cancelled => "cancelled",
            Self::Completed => "completed",
        }
    }
    fn label(self) -> &'static str {
        match self {
            Self::Waiting => tr("等待确认"),
            Self::Running => tr("执行中"),
            Self::Paused => tr("已暂停"),
            Self::Cancelled => tr("已取消"),
            Self::Completed => tr("已完成"),
        }
    }
}

pub(super) struct Task {
    id: Uuid,
    goal: String,
    pane: Option<String>,
    session: Option<String>,
    steps: Vec<Step>,
    index: usize,
    phase: Phase,
    pause_after_command: bool,
    expanded_result: Option<usize>,
}

struct Step {
    proposal: SuggestedCommand,
    result: Option<String>,
}

// The stored result keeps its original exit code and shell output.
fn display_result(result: &str) -> String {
    if let Some(rest) = result.strip_prefix("Exit ") {
        format!("{} {rest}", tr("退出码"))
    } else {
        crate::i18n::error(result)
    }
}

impl Task {
    pub(super) fn new(
        goal: String,
        pane: Option<String>,
        session: Option<String>,
        commands: Vec<SuggestedCommand>,
    ) -> Self {
        Self {
            id: Uuid::new_v4(),
            goal,
            pane,
            session,
            steps: commands
                .into_iter()
                .map(|proposal| Step {
                    proposal,
                    result: None,
                })
                .collect(),
            index: 0,
            phase: Phase::Waiting,
            pause_after_command: false,
            expanded_result: None,
        }
    }

    pub(super) fn pending(&self) -> bool {
        matches!(self.phase, Phase::Waiting | Phase::Running | Phase::Paused)
    }

    fn advance(&mut self) {
        self.index += 1;
        self.phase = if self.index >= self.steps.len() {
            Phase::Completed
        } else if self.pause_after_command {
            Phase::Paused
        } else {
            Phase::Waiting
        };
        self.pause_after_command = false;
    }

    fn report(&self) -> String {
        let mut report = format!(
            "# {}\n\n{}\n\n{}\n",
            tr("AI 任务"),
            redact(&self.goal),
            self.phase.label()
        );
        for (index, step) in self.steps.iter().enumerate() {
            report.push_str(&format!(
                "\n## {}. {}\n\n",
                index + 1,
                redact(&step.proposal.description)
            ));
            for line in redact(&step.proposal.command).lines() {
                report.push_str("    ");
                report.push_str(line);
                report.push('\n');
            }
            report.push('\n');
            if let Some(output) = &step.result {
                for line in redact(&display_result(output)).lines() {
                    report.push_str("    ");
                    report.push_str(line);
                    report.push('\n');
                }
            } else {
                report.push_str(tr("未执行"));
                report.push('\n');
            }
        }
        report
    }
}

impl TerminalWorkspace {
    pub(super) fn save_ai_task(&mut self, cx: &mut Context<Self>) {
        let Some(task) = &self.copilot.task else {
            return;
        };
        let id = task.id.to_string();
        let steps = task.steps.iter().map(|step| json!({
            "command": redact(&step.proposal.command), "title": redact(&step.proposal.description), "output": step.result.as_deref().map(redact),
        })).collect::<Vec<_>>();
        let record = json!({"id": id, "goal": redact(&task.goal), "status": task.phase.id(), "steps": steps, "sessionId": task.session, "updatedAt": jiff::Timestamp::now().to_string(), "summary":task.report()});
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

    fn confirm_ai_command(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(task) = &self.copilot.task else {
            return;
        };
        if task.phase != Phase::Waiting {
            return;
        }
        let Some(step) = task.steps.get(task.index) else {
            return;
        };
        let (id, index) = (task.id, task.index);
        let response = window.prompt(
            PromptLevel::Warning,
            tr("执行此命令？"),
            Some(&step.proposal.command),
            &[tr("取消"), tr("执行")],
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            if response.await.ok() == Some(1) {
                let _ = this.update_in(cx, |workspace, _, cx| {
                    workspace.run_ai_command(id, index, cx)
                });
            }
        })
        .detach();
    }

    fn run_ai_command(&mut self, id: Uuid, index: usize, cx: &mut Context<Self>) {
        let Some(task) =
            self.copilot.task.as_mut().filter(|task| {
                task.id == id && task.index == index && task.phase == Phase::Waiting
            })
        else {
            return;
        };
        let terminal = task.pane.as_ref().and_then(|id| self.panes.get(id));
        let Some(terminal) =
            terminal.filter(|pane| task.session.as_deref() == Some(&pane.read(cx).session_id))
        else {
            self.copilot.error = Some(ai_error("原终端会话已关闭或更换。", cx));
            self.copilot.scroll.request(TASK_ACTIONS.into());
            cx.notify();
            return;
        };
        let command = task.steps[index].proposal.command.clone();
        match terminal.update(cx, |view, cx| view.run_confirmed_command(&command, cx)) {
            Ok(output) => {
                task.phase = Phase::Running;
                self.copilot.error = None;
                self.save_ai_task(cx);
                cx.spawn(async move |this, cx| {
                    let result = output
                        .recv()
                        .await
                        .unwrap_or_else(|_| Err("终端连接已关闭。".into()));
                    let _ = this.update(cx, |workspace, cx| {
                        workspace.finish_ai_command(id, index, result, cx)
                    });
                })
                .detach();
            }
            Err(err) => self.copilot.error = Some(ai_error(err, cx)),
        }
        self.copilot.scroll.request(TASK_ACTIONS.into());
        cx.notify();
    }

    fn finish_ai_command(
        &mut self,
        id: Uuid,
        index: usize,
        result: Result<CapturedCommand, String>,
        cx: &mut Context<Self>,
    ) {
        let Some(task) =
            self.copilot.task.as_mut().filter(|task| {
                task.id == id && task.index == index && task.phase == Phase::Running
            })
        else {
            return;
        };
        let step = &mut task.steps[index];
        let output = match result {
            Ok(capture) => format!("Exit {}\n{}", capture.exit_code, redact(&capture.output)),
            Err(err) => redact(&err),
        };
        step.result = Some(output.clone());
        let record = json!({
            "id": Uuid::new_v4().to_string(), "sessionId": task.session, "action": "command",
            "command": redact(&step.proposal.command), "output": output, "createdAt": jiff::Timestamp::now().to_string(),
        });
        if let Err(err) = ConfigStore::default_store()
            .update_ai_records(AiCollection::Audit, |records| records.push(record))
        {
            self.copilot.error = Some(ai_error(err.to_string(), cx));
        }
        task.advance();
        // A result can add several rows while the user is reading older
        // messages. Follow only if the action row was still at the bottom.
        let scroll = &self.copilot.scroll.handle;
        if task.pending() && scroll.max_offset().y + scroll.offset().y <= px(24.0) {
            self.copilot.scroll.request(TASK_ACTIONS.into());
        }
        self.save_ai_task(cx);
        cx.notify();
    }

    fn skip_ai_command(&mut self, cx: &mut Context<Self>) {
        if let Some(task) = self
            .copilot
            .task
            .as_mut()
            .filter(|task| task.phase == Phase::Waiting)
        {
            task.steps[task.index].result = Some("已跳过。".into());
            task.advance();
            if task.pending() {
                self.copilot.scroll.request(TASK_ACTIONS.into());
            }
            self.save_ai_task(cx);
            cx.notify();
        }
    }

    fn pause_ai_task(&mut self, cx: &mut Context<Self>) {
        if let Some(task) = self.copilot.task.as_mut() {
            match task.phase {
                Phase::Waiting => task.phase = Phase::Paused,
                Phase::Running => task.pause_after_command = !task.pause_after_command,
                Phase::Paused => task.phase = Phase::Waiting,
                _ => return,
            }
            self.copilot.scroll.request(TASK_ACTIONS.into());
            self.save_ai_task(cx);
            cx.notify();
        }
    }

    fn cancel_ai_task(&mut self, cx: &mut Context<Self>) {
        if let Some(task) = self.copilot.task.as_mut().filter(|task| task.pending()) {
            if task.phase == Phase::Running
                && let Some(pane) = task.pane.as_ref().and_then(|id| self.panes.get(id))
            {
                pane.update(cx, |view, cx| view.cancel_confirmed_command(cx));
            }
            task.phase = Phase::Cancelled;
            self.save_ai_task(cx);
            cx.notify();
        }
    }

    fn export_ai_report(&mut self, cx: &mut Context<Self>) {
        let Some(task) = self.copilot.task.as_ref() else {
            return;
        };
        let report = task.report();
        let name = format!("kunterminal-task-{}.md", task.id.simple());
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
                    workspace.copilot.transcript.push(kun_core::ai::Message {
                        role: "assistant".into(),
                        content: tr("任务报告已导出。").into(),
                    });
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn render_ai_task(
        &self,
        theme: &KunTheme,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let task = self.copilot.task.as_ref()?;
        let waiting = task.phase == Phase::Waiting;
        let resume = task.phase == Phase::Paused || task.pause_after_command;
        let (status_text, status_bg) = match task.phase {
            Phase::Waiting | Phase::Paused => (theme.warning_text(), theme.warning_soft),
            Phase::Running => (theme.accent_text(), theme.primary_soft),
            Phase::Cancelled => (theme.error_text(), theme.danger_soft),
            Phase::Completed => (theme.success_text(), theme.success_soft),
        };
        let step_count = task.steps.len();
        let current = (task.index + 1).min(step_count);
        let shown = task.index.saturating_sub(2)..(task.index + 4).min(step_count);
        let step_list = div()
            .flex()
            .flex_col()
            .gap(px(4.0))
            .children(shown.map(|index| {
                let step = &task.steps[index];
                let selected = index == task.index && task.pending();
                let step_title = if step.proposal.description.trim().is_empty() {
                    step.proposal.command.as_str()
                } else {
                    step.proposal.description.as_str()
                };
                let badge = if let Some(result) = &step.result {
                    let ok = result.lines().next() == Some("Exit 0");
                    div()
                        .text_size(px(10.0))
                        .text_color(if ok {
                            theme.success_text()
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
                            task.phase.label()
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
                                    .border_color(theme.line)
                                    .flex_shrink_0()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_size(px(9.0))
                                    .text_color(theme.secondary_text())
                                    .child((index + 1).to_string()),
                            )
                            .child(
                                div()
                                    .min_w_0()
                                    .flex_1()
                                    .text_xs()
                                    .truncate()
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
                        let expanded = task.expanded_result == Some(index);
                        let toggle = micro_button(
                            SharedString::from(format!("ai-output-{index}")),
                            if expanded {
                                tr("收起输出")
                            } else {
                                tr("查看输出")
                            },
                        )
                        .on_click(cx.listener(
                            move |workspace, _, _, cx| {
                                if let Some(task) = &mut workspace.copilot.task {
                                    task.expanded_result = if expanded {
                                        workspace.copilot.scroll.restore();
                                        None
                                    } else {
                                        workspace
                                            .copilot
                                            .scroll
                                            .request(format!("ai-output-{index}"));
                                        Some(index)
                                    };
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
                                        .child(display_result(output)),
                                )
                            });
                        el.child(
                            self.copilot
                                .scroll
                                .reveal_start(&format!("ai-output-{index}"), detail),
                        )
                    })
            }));
        Some(
            div()
                .flex_shrink_0()
                .flex()
                .flex_col()
                .gap(px(8.0))
                .p(px(9.0))
                .rounded(px(7.0))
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
                                        .child(task.goal.clone()),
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
                                .child(task.phase.label()),
                        )
                        .child(
                            icon_button(
                                "ai-task-export",
                                IconName::Download,
                                tr("导出 Markdown 报告"),
                            )
                            .on_click(
                                cx.listener(|workspace, _, _, cx| workspace.export_ai_report(cx)),
                            ),
                        ),
                )
                .child(step_list)
                .when(task.pause_after_command, |el| {
                    el.child(
                        div()
                            .text_xs()
                            .text_color(theme.warning_text())
                            .child(tr("当前命令结束后暂停")),
                    )
                })
                .when(task.pending(), |el| {
                    el.child(
                        div()
                            .flex()
                            .justify_end()
                            .items_center()
                            .gap(px(5.0))
                            .flex_wrap()
                            .child(
                                compact_button("ai-task-cancel", tr("取消"))
                                    .ghost()
                                    .tint(theme.danger_soft, theme.error_text())
                                    .text_color(theme.error_text())
                                    .on_click(cx.listener(|workspace, _, _, cx| {
                                        workspace.cancel_ai_task(cx)
                                    })),
                            )
                            .child(
                                compact_button(
                                    "ai-task-pause",
                                    if resume { tr("继续") } else { tr("暂停") },
                                )
                                .on_click(
                                    cx.listener(|workspace, _, _, cx| workspace.pause_ai_task(cx)),
                                ),
                            )
                            .when(waiting, |el| {
                                el.child(
                                    compact_button("ai-step-skip", tr("跳过")).ghost().on_click(
                                        cx.listener(|workspace, _, _, cx| {
                                            workspace.skip_ai_command(cx)
                                        }),
                                    ),
                                )
                                .child(
                                    compact_button("ai-step-run", tr("确认执行"))
                                        .primary()
                                        .on_click(cx.listener(|workspace, _, window, cx| {
                                            workspace.confirm_ai_command(window, cx)
                                        })),
                                )
                            })
                            .map(|actions| self.copilot.scroll.reveal(TASK_ACTIONS, actions)),
                    )
                })
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::ai_settings::AiProviders;
    use gpui_kit::{
        AppContext, Entity, TestAppContext, VisualTestContext, WeakEntity, base::Root,
        test::TestWindowExt,
    };

    fn task_panel(
        cx: &mut TestAppContext,
        completed: bool,
    ) -> (Entity<TerminalWorkspace>, &mut VisualTestContext) {
        cx.update(|app| {
            gpui_kit::init(app);
            app.set_global(AiProviders::default());
            app.set_reduce_motion(true);
        });
        let mut workspace = None;
        let (_, cx) = cx.add_window_view(|window, cx| {
            let view = cx.new(|cx| {
                let mut ws = TerminalWorkspace::new(
                    std::sync::Arc::new(kun_core::InProcessBackend::new()),
                    crate::theme::ThemeMode::Light,
                    14.,
                    Default::default(),
                    WeakEntity::new_invalid(),
                    window,
                    cx,
                );
                ws.drawer = Some(crate::terminal_workspace::Drawer::Ai);
                for _ in 0..25 {
                    ws.copilot.transcript.push(kun_core::ai::Message {
                        role: "user".into(),
                        content: "Earlier message".into(),
                    });
                }
                let mut task = Task::new(
                    "Demo".into(),
                    None,
                    None,
                    vec![SuggestedCommand {
                        description: "Check status".into(),
                        command: "whoami".into(),
                    }],
                );
                if completed {
                    task.steps[0].result = Some("Exit 0\n".to_owned() + &"line\n".repeat(25));
                    task.advance();
                }
                ws.copilot.task = Some(task);
                ws
            });
            workspace = Some(view.clone());
            Root::new(view, window, cx)
        });
        let workspace = workspace.unwrap();
        cx.run_until_parked();
        cx.update(|window, app| {
            workspace.read(app).copilot.scroll.handle.scroll_to_bottom();
            window.render_frame(app);
        });
        (workspace, cx)
    }

    #[gpui_kit::test]
    fn task_controls_remain_visible_when_an_error_shrinks_the_transcript(cx: &mut TestAppContext) {
        let (workspace, cx) = task_panel(cx, false);
        cx.update(|window, app| {
            let scroll = workspace.read(app).copilot.scroll.handle.clone();
            let old_bottom = scroll.bounds().bottom();
            // No terminal is attached. The failed attempt adds an error below
            // the transcript without sending a command or saving a task.
            workspace.update(app, |ws, cx| {
                let task = ws.copilot.task.as_ref().unwrap();
                ws.run_ai_command(task.id, 0, cx);
            });
            window.render_frame(app);
            window.render_frame(app);
            assert!(scroll.bounds().bottom() < old_bottom);
            assert!(window.find("ai-step-run").bounds().bottom() <= scroll.bounds().bottom());
        });
    }

    #[gpui_kit::test]
    fn bottom_output_reveals_itself_and_collapse_restores_position(cx: &mut TestAppContext) {
        let (workspace, cx) = task_panel(cx, true);
        cx.update(|window, app| {
            let scroll = workspace.read(app).copilot.scroll.handle.clone();
            let before = scroll.offset();
            let old_extent = scroll.max_offset().y;
            assert!(before.y < px(0.));
            window.click("ai-output-0", app);
            window.render_frame(app);
            let viewport = scroll.bounds();
            let toggle = window.find("ai-output-0").bounds();
            // Only the inline output and the gap beneath the toggle were added.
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

    #[test]
    fn task_report_translates_the_interface_but_preserves_shell_output_and_ids() {
        let mut task = Task::new(
            "查看日志".into(),
            None,
            None,
            vec![SuggestedCommand {
                description: "查看日志".into(),
                command: "printf '已完成'".into(),
            }],
        );
        assert!(task.report().contains(tr("未执行")));
        task.steps[0].result = Some("Exit 0\n已完成".into());
        task.advance();
        let report = task.report();
        assert_eq!(task.phase.id(), "completed");
        assert!(report.contains(&format!("# {}\n", tr("AI 任务"))));
        assert!(report.contains("printf '已完成'"));
        assert!(report.contains(&format!("{} 0\n    已完成", tr("退出码"))));
        assert_eq!(task.steps[0].result.as_deref(), Some("Exit 0\n已完成"));
    }
}
