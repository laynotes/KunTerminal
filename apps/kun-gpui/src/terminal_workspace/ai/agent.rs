//! Agent execution traces, inline approval/privilege-escalation/diff cards,
//! per-host session state, and ReAct execution helpers for DevOps AI Copilot.
use gpui_kit::assets::IconName;
use gpui_kit::component::button::ButtonVariants;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::menu::{DropdownMenu, PopupMenuItem};
use gpui_kit::component::Icon;
use gpui_kit::{Anchor, AnyElement, Context, Entity, FontWeight, Window, div, prelude::*, px};
use kun_core::ai::{
    AiExecutionChannel, AiToolCall, AiToolResult, Message, SwitchActionInfo, ToolApprovalDecision,
    compute_unified_diff, redact, start_execute_tool, start_read_file_preview,
};
use kun_core::config::{AiCollection, ConfigStore};
use serde_json::json;
use uuid::Uuid;

use super::{TerminalWorkspace, ai_error};
use crate::i18n::tr;
use crate::theme::KunTheme;
use crate::views::controls::{compact_button, micro_button};

#[derive(Clone)]
pub(super) struct AgentTrace {
    pub id: Uuid,
    pub summary: String,
    pub channel_label: &'static str,
    pub switched_user: Option<String>,
    pub success: Option<bool>,
    pub exit_code: Option<i32>,
    pub duration_ms: Option<u64>,
    pub output: String,
    pub backup_path: Option<String>,
    pub expanded: bool,
}

pub(super) struct PendingToolAction {
    pub id: Uuid,
    pub call: AiToolCall,
    pub command_input: Option<Entity<InputState>>,
    pub selected_switch_id: Option<String>,
    pub available_switches: Vec<SwitchActionInfo>,
    pub diff_preview: Option<String>,
    pub loading_diff: bool,
    pub risky: bool,
    pub elevated: bool,
    pub production: bool,
    pub can_session_allow_ro_priv: bool,
    pub connection_id: Option<String>,
    pub host_name: String,
}

#[derive(Clone)]
pub(super) struct ArchivedChat {
    pub id: Uuid,
    pub title: String,
    pub meta: String,
    pub transcript: Vec<Message>,
    pub traces: Vec<AgentTrace>,
}

#[derive(Default)]
pub(super) struct SavedScopeState {
    pub transcript: Vec<Message>,
    pub traces: Vec<AgentTrace>,
    pub hit_knowledge: Vec<String>,
    pub memory_proposal: Option<String>,
    pub session_allow_ro_priv: bool,
}

impl TerminalWorkspace {
    pub(super) fn begin_tool_call(
        &mut self,
        call: AiToolCall,
        connection_id: Option<String>,
        host_name: String,
        production: bool,
        available_switches: Vec<SwitchActionInfo>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let AiToolCall::ProposeMemory { note } = call {
            self.copilot.memory_proposal = Some(redact(&note));
            self.copilot.scroll.handle.scroll_to_bottom();
            cx.notify();
            return;
        }
        // If AI requested privilege escalation but escalation is disabled, strip switch_action_id.
        let mut call = call;
        if !self.copilot.allow_privilege_escalation
            && let AiToolCall::ExecCommand {
                switch_action_id, ..
            } = &mut call
        {
            *switch_action_id = None;
        }
        let decision = kun_core::ai::evaluate_tool_policy(
            &call,
            self.copilot.policy_mode,
            production && self.copilot.production_guard,
            self.copilot.session_allow_ro_priv,
        );
        match decision {
            ToolApprovalDecision::AutoApprove => {
                self.execute_agent_tool(call, connection_id, host_name, window, cx);
            }
            ToolApprovalDecision::NeedsConfirmation {
                risky,
                elevated,
                production,
                can_session_allow_ro_priv,
            } => {
                let id = Uuid::new_v4();
                let command_input = match &call {
                    AiToolCall::ExecCommand { command, .. } => {
                        let initial = command.clone();
                        Some(cx.new(|cx| InputState::new(window, cx).default_value(initial)))
                    }
                    _ => None,
                };
                let selected_switch_id = call.switch_action_id().map(str::to_owned).or_else(|| {
                    if elevated {
                        available_switches.first().map(|s| s.id.clone())
                    } else {
                        None
                    }
                });
                let loading_diff =
                    matches!(&call, AiToolCall::WriteFile { .. }) && connection_id.is_some();
                let write_preview_args = match (&call, &connection_id) {
                    (
                        AiToolCall::WriteFile {
                            remote_path,
                            content,
                            ..
                        },
                        Some(conn_id),
                    ) => Some((conn_id.clone(), remote_path.clone(), content.clone())),
                    _ => None,
                };
                self.copilot.pending_action = Some(PendingToolAction {
                    id,
                    call,
                    command_input,
                    selected_switch_id,
                    available_switches,
                    diff_preview: None,
                    loading_diff,
                    risky,
                    elevated,
                    production,
                    can_session_allow_ro_priv,
                    connection_id,
                    host_name,
                });
                if let Some((conn_id, remote_path, new_content)) = write_preview_args
                    && let Ok(job) = start_read_file_preview(conn_id, remote_path)
                {
                    cx.spawn(async move |this, cx| {
                        let old = job
                            .await
                            .ok()
                            .and_then(Result::ok)
                            .unwrap_or_default();
                        let diff = compute_unified_diff(&old, &new_content);
                        let _ = this.update(cx, |ws, cx| {
                            if let Some(pending) = ws
                                .copilot
                                .pending_action
                                .as_mut()
                                .filter(|p| p.id == id)
                            {
                                pending.diff_preview = Some(diff);
                                pending.loading_diff = false;
                                cx.notify();
                            }
                        });
                    })
                    .detach();
                }
                self.copilot.scroll.handle.scroll_to_bottom();
                cx.notify();
            }
        }
    }

    pub(super) fn approve_pending_tool(
        &mut self,
        allow_ro_priv_session: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(mut pending) = self.copilot.pending_action.take() else {
            return;
        };
        if allow_ro_priv_session {
            self.copilot.session_allow_ro_priv = true;
        }
        if let (
            AiToolCall::ExecCommand {
                command,
                switch_action_id,
                ..
            },
            Some(input),
        ) = (&mut pending.call, &pending.command_input)
        {
            let edited = input.read(cx).value().trim().to_owned();
            if !edited.is_empty() {
                *command = edited;
            }
            *switch_action_id = pending.selected_switch_id.clone();
        }
        self.execute_agent_tool(
            pending.call,
            pending.connection_id,
            pending.host_name,
            window,
            cx,
        );
    }

    pub(super) fn reject_pending_tool(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(pending) = self.copilot.pending_action.take() else {
            return;
        };
        let summary = pending.call.summary();
        self.copilot.traces.push(AgentTrace {
            id: Uuid::new_v4(),
            summary: summary.clone(),
            channel_label: tr("已拒绝"),
            switched_user: None,
            success: Some(false),
            exit_code: None,
            duration_ms: None,
            output: tr("用户拒绝了此次执行请求。").to_owned(),
            backup_path: None,
            expanded: false,
        });
        let feedback = format!(
            "Tool `{}` ({}) was rejected by the user. Do not retry the same rejected action without proposing a safer alternative.",
            pending.call.name(),
            redact(&summary)
        );
        self.continue_react_with_observation(feedback, window, cx);
    }

    fn execute_agent_tool(
        &mut self,
        call: AiToolCall,
        connection_id: Option<String>,
        host_name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let use_background = self.copilot.channel == AiExecutionChannel::BackgroundSsh
            && connection_id.is_some();
        let trace_id = Uuid::new_v4();
        let summary = redact(&call.summary());
        let channel_label = if use_background {
            tr("后台 SSH")
        } else {
            tr("当前终端")
        };

        self.copilot.traces.push(AgentTrace {
            id: trace_id,
            summary: summary.clone(),
            channel_label,
            switched_user: None,
            success: None,
            exit_code: None,
            duration_ms: None,
            output: String::new(),
            backup_path: None,
            expanded: false,
        });
        self.copilot.scroll.handle.scroll_to_bottom();
        cx.notify();

        if use_background {
            let conn_id = connection_id.unwrap();
            match start_execute_tool(conn_id, call) {
                Ok(job) => {
                    cx.spawn_in(window, async move |this, cx| {
                        let outcome = match job.await {
                            Ok(Ok(res)) => Ok(res),
                            Ok(Err(err)) => Err(err),
                            Err(err) => Err(err.to_string()),
                        };
                        let _ = this.update_in(cx, |ws, window, cx| {
                            ws.complete_agent_tool(trace_id, host_name, outcome, window, cx);
                        });
                    })
                    .detach();
                }
                Err(err) => {
                    self.complete_agent_tool(
                        trace_id,
                        host_name,
                        Err(err.to_string()),
                        window,
                        cx,
                    );
                }
            }
        } else if let AiToolCall::ExecCommand { command, .. } = call {
            // Foreground PTY channel
            let Some(pane) = self.focused_pane_entity() else {
                self.complete_agent_tool(
                    trace_id,
                    host_name,
                    Err(tr("当前没有活跃终端会话。").to_owned()),
                    window,
                    cx,
                );
                return;
            };
            let started = std::time::Instant::now();
            match pane.update(cx, |view, cx| view.run_confirmed_command(&command, cx)) {
                Ok(rx) => {
                    cx.spawn_in(window, async move |this, cx| {
                        let outcome = match rx.recv().await {
                            Ok(Ok(cap)) => Ok(AiToolResult {
                                tool: "exec_command".into(),
                                success: cap.exit_code == 0,
                                exit_code: Some(cap.exit_code),
                                output: redact(&cap.output),
                                switched_user: None,
                                backup_path: None,
                                duration_ms: started.elapsed().as_millis() as u64,
                            }),
                            Ok(Err(err)) => Err(err),
                            Err(_) => Err("终端连接已关闭。".into()),
                        };
                        let _ = this.update_in(cx, |ws, window, cx| {
                            ws.complete_agent_tool(trace_id, host_name, outcome, window, cx);
                        });
                    })
                    .detach();
                }
                Err(err) => {
                    self.complete_agent_tool(trace_id, host_name, Err(err), window, cx);
                }
            }
        } else {
            self.complete_agent_tool(
                trace_id,
                host_name,
                Err(tr("此工具需要已保存的 SSH 连接（请切换到后台 SSH 通道）。").to_owned()),
                window,
                cx,
            );
        }
    }

    fn complete_agent_tool(
        &mut self,
        trace_id: Uuid,
        host_name: String,
        outcome: Result<AiToolResult, String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (observation, audit_cmd, audit_out, audit_ok, audit_priv, audit_ms) = match outcome {
            Ok(res) => {
                if let Some(trace) = self.copilot.traces.iter_mut().find(|t| t.id == trace_id) {
                    trace.success = Some(res.success);
                    trace.exit_code = res.exit_code;
                    trace.duration_ms = Some(res.duration_ms);
                    trace.switched_user = res.switched_user.clone();
                    trace.backup_path = res.backup_path.clone();
                    trace.output = redact(&res.output);
                    trace.expanded = !res.success;
                }
                let cmd_summary = self
                    .copilot
                    .traces
                    .iter()
                    .find(|t| t.id == trace_id)
                    .map(|t| t.summary.clone())
                    .unwrap_or_default();
                let obs = format!(
                    "Tool `{}` finished (success={}, exit_code={:?}, switched_user={:?}):\n{}",
                    res.tool,
                    res.success,
                    res.exit_code,
                    res.switched_user,
                    redact(&res.output)
                        .chars()
                        .take(6000)
                        .collect::<String>()
                );
                (
                    obs,
                    cmd_summary,
                    redact(&res.output),
                    res.success,
                    res.switched_user,
                    res.duration_ms,
                )
            }
            Err(err) => {
                if let Some(trace) = self.copilot.traces.iter_mut().find(|t| t.id == trace_id) {
                    trace.success = Some(false);
                    trace.output = redact(&err);
                    trace.expanded = true;
                }
                let cmd_summary = self
                    .copilot
                    .traces
                    .iter()
                    .find(|t| t.id == trace_id)
                    .map(|t| t.summary.clone())
                    .unwrap_or_default();
                let obs = format!("Tool execution failed: {}", redact(&err));
                (obs, cmd_summary, redact(&err), false, None, 0)
            }
        };

        // Write unified audit record.
        let record = json!({
            "id": Uuid::new_v4().to_string(),
            "source": "AI Copilot",
            "host": host_name,
            "action": "tool",
            "command": redact(&audit_cmd),
            "output": audit_out.chars().take(1200).collect::<String>(),
            "success": audit_ok,
            "switchedUser": audit_priv,
            "durationMs": audit_ms,
            "createdAt": jiff::Timestamp::now().to_string(),
        });
        let _ = ConfigStore::default_store().update_ai_records(AiCollection::Audit, |records| {
            records.push(record);
            if records.len() > 200 {
                let drain = records.len() - 200;
                records.drain(..drain);
            }
        });

        self.continue_react_with_observation(observation, window, cx);
    }

    pub(super) fn accept_memory_proposal(&mut self, cx: &mut Context<Self>) {
        let Some(note) = self.copilot.memory_proposal.take() else {
            return;
        };
        let Some(pane) = self.focused_pane_entity() else {
            return;
        };
        let (conn_id, host_title) = {
            let view = pane.read(cx);
            (view.connection_id.clone(), view.display_title())
        };
        let key = conn_id.unwrap_or_else(|| host_title.clone());
        let stamp = jiff::Timestamp::now().to_string();
        if let Err(err) =
            ConfigStore::default_store().update_ai_records(AiCollection::ServerMemory, |records| {
                if let Some(existing) = records
                    .iter_mut()
                    .find(|v| v["connectionId"].as_str() == Some(key.as_str()))
                {
                    let mut notes = existing["facts"]["notes"]
                        .as_str()
                        .unwrap_or_default()
                        .to_owned();
                    if !notes.is_empty() {
                        notes.push('\n');
                    }
                    notes.push_str(&note);
                    existing["facts"]["notes"] = json!(notes);
                    existing["updatedAt"] = json!(stamp);
                } else {
                    records.push(json!({
                        "connectionId": key,
                        "host": host_title,
                        "facts": { "notes": note },
                        "updatedAt": stamp,
                    }));
                }
            })
        {
            self.copilot.error = Some(ai_error(err.to_string(), cx));
        }
        cx.notify();
    }

    pub(super) fn render_agent_traces(
        &self,
        theme: &KunTheme,
        cx: &Context<Self>,
    ) -> Vec<AnyElement> {
        self.copilot
            .traces
            .iter()
            .enumerate()
            .map(|(idx, trace)| {
                let trace_id = trace.id;
                let expanded = trace.expanded;
                let running = trace.success.is_none();
                let ok = trace.success == Some(true);
                let status_color = if running {
                    theme.accent_text()
                } else if ok {
                    theme.accent_text()
                } else {
                    theme.error_text()
                };
                let status_icon = if running {
                    IconName::RefreshCw
                } else if ok {
                    IconName::CircleCheck
                } else {
                    IconName::CircleAlert
                };
                let badge = if running {
                    tr("执行中").to_owned()
                } else if let Some(ms) = trace.duration_ms {
                    format!("{ms} ms")
                } else if ok {
                    tr("完成").to_owned()
                } else {
                    tr("已停止").to_owned()
                };
                div()
                    .id(("ai-trace", idx))
                    .flex_shrink_0()
                    .flex()
                    .flex_col()
                    .rounded(px(8.0))
                    .border_1()
                    .border_color(if running {
                        theme.primary
                    } else {
                        theme.line
                    })
                    .bg(theme.canvas)
                    .overflow_hidden()
                    .child(
                        div()
                            .id(("ai-trace-head", idx))
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .px(px(9.0))
                            .py(px(6.0))
                            .cursor_pointer()
                            .on_click(cx.listener(move |ws, _, _, cx| {
                                if let Some(t) =
                                    ws.copilot.traces.iter_mut().find(|t| t.id == trace_id)
                                {
                                    t.expanded = !t.expanded;
                                    cx.notify();
                                }
                            }))
                            .child(
                                Icon::new(status_icon)
                                    .size(px(13.0))
                                    .flex_shrink_0()
                                    .text_color(status_color),
                            )
                            .child(
                                div()
                                    .min_w_0()
                                    .flex_1()
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .truncate()
                                    .child(trace.summary.clone()),
                            )
                            .when_some(trace.switched_user.as_ref(), |el, user| {
                                el.child(
                                    div()
                                        .px(px(5.0))
                                        .py(px(1.0))
                                        .rounded(px(4.0))
                                        .bg(theme.warning_soft)
                                        .text_color(theme.warning_text())
                                        .text_size(px(10.0))
                                        .child(format!("→ {user}")),
                                )
                            })
                            .child(
                                div()
                                    .px(px(5.0))
                                    .py(px(1.0))
                                    .rounded(px(4.0))
                                    .bg(theme.surface)
                                    .text_color(theme.secondary_text())
                                    .text_size(px(10.0))
                                    .child(trace.channel_label),
                            )
                            .child(
                                div()
                                    .text_size(px(10.0))
                                    .text_color(theme.secondary_text())
                                    .child(badge),
                            ),
                    )
                    .when(expanded && !trace.output.is_empty(), |el| {
                        el.child(
                            div()
                                .id(("ai-trace-out", idx))
                                .border_t_1()
                                .border_color(theme.line_soft)
                                .p(px(8.0))
                                .max_h(px(130.0))
                                .overflow_y_scroll()
                                .bg(theme.surface)
                                .font_family("monospace")
                                .text_size(px(11.0))
                                .text_color(theme.text)
                                .child(trace.output.clone()),
                        )
                    })
                    .into_any_element()
            })
            .collect()
    }

    pub(super) fn render_pending_tool_card(
        &self,
        theme: &KunTheme,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let pending = self.copilot.pending_action.as_ref()?;
        let is_write = matches!(pending.call, AiToolCall::WriteFile { .. });
        let header_bg = if pending.risky || pending.production {
            theme.danger_soft
        } else if pending.elevated {
            theme.warning_soft
        } else {
            theme.primary_soft
        };
        let header_fg = if pending.risky || pending.production {
            theme.error_text()
        } else if pending.elevated {
            theme.warning_text()
        } else {
            theme.accent_text()
        };
        let title = if is_write {
            tr("请求写入配置（Diff 确认）")
        } else if pending.elevated {
            tr("请求自主提权执行")
        } else if pending.risky {
            tr("高风险命令确认")
        } else {
            tr("等待确认执行")
        };

        let mut body = div()
            .flex()
            .flex_col()
            .gap(px(7.0))
            .p(px(9.0));

        if !pending.call.reason().is_empty() {
            body = body.child(
                div()
                    .text_xs()
                    .text_color(theme.secondary_text())
                    .child(pending.call.reason().to_owned()),
            );
        }

        // Switch-user selector row when ExecCommand on SSH host has saved switch actions
        if matches!(pending.call, AiToolCall::ExecCommand { .. })
            && !pending.available_switches.is_empty()
        {
            let current_switch_label = pending
                .selected_switch_id
                .as_deref()
                .and_then(|id| pending.available_switches.iter().find(|s| s.id == id))
                .map(|s| format!("{} ({})", s.name, s.strategy_display))
                .unwrap_or_else(|| tr("普通权限（不提权）").to_owned());
            let switches = pending.available_switches.clone();
            let selected_id = pending.selected_switch_id.clone();
            let pending_id = pending.id;
            let switch_menu = compact_button("ai-switch-picker", current_switch_label)
                .icon(IconName::KeyRound)
                .dropdown_caret(true)
                .dropdown_menu_with_anchor(Anchor::BottomRight, {
                    let ws = cx.weak_entity();
                    move |menu, _, _| {
                        let ws0 = ws.clone();
                        let menu = menu.item(
                            PopupMenuItem::new(tr("普通权限（不提权）"))
                                .checked(selected_id.is_none())
                                .on_click(move |_, _, cx| {
                                    let _ = ws0.update(cx, |view, cx| {
                                        if let Some(p) = view
                                            .copilot
                                            .pending_action
                                            .as_mut()
                                            .filter(|p| p.id == pending_id)
                                        {
                                            p.selected_switch_id = None;
                                            cx.notify();
                                        }
                                    });
                                }),
                        );
                        switches.iter().fold(menu, |menu, item| {
                            let ws1 = ws.clone();
                            let id = item.id.clone();
                            let checked = selected_id.as_deref() == Some(id.as_str());
                            menu.item(
                                PopupMenuItem::new(format!(
                                    "{} · {}",
                                    item.name, item.strategy_display
                                ))
                                .checked(checked)
                                .on_click(move |_, _, cx| {
                                    let _ = ws1.update(cx, |view, cx| {
                                        if let Some(p) = view
                                            .copilot
                                            .pending_action
                                            .as_mut()
                                            .filter(|p| p.id == pending_id)
                                        {
                                            p.selected_switch_id = Some(id.clone());
                                            cx.notify();
                                        }
                                    });
                                }),
                            )
                        })
                    }
                });
            body = body.child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(6.0))
                    .p(px(6.0))
                    .rounded(px(6.0))
                    .bg(theme.canvas)
                    .border_1()
                    .border_color(theme.line_soft)
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .text_size(px(11.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(tr("提权动作（凭据隔离）")),
                            )
                            .child(
                                div()
                                    .text_size(px(10.0))
                                    .text_color(theme.secondary_text())
                                    .child(tr("密码由桌面端安全注入，模型不可见")),
                            ),
                    )
                    .child(switch_menu),
            );
        }

        // Editable command input OR Unified Diff preview
        if let Some(cmd_input) = &pending.command_input {
            body = body.child(
                Input::new(cmd_input)
                    .font_family("monospace")
                    .aria_label(tr("待执行命令")),
            );
        } else if let AiToolCall::WriteFile {
            remote_path,
            backup,
            ..
        } = &pending.call
        {
            let diff_content = if pending.loading_diff {
                tr("正在读取远端原文件生成 Diff…").to_owned()
            } else {
                pending
                    .diff_preview
                    .clone()
                    .unwrap_or_else(|| tr("（新建文件）").to_owned())
            };
            body = body.child(
                div()
                    .flex()
                    .flex_col()
                    .rounded(px(6.0))
                    .border_1()
                    .border_color(theme.line)
                    .overflow_hidden()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .px(px(8.0))
                            .py(px(4.0))
                            .bg(theme.canvas)
                            .border_b_1()
                            .border_color(theme.line_soft)
                            .child(
                                div()
                                    .text_size(px(11.0))
                                    .font_family("monospace")
                                    .truncate()
                                    .child(remote_path.clone()),
                            )
                            .when(*backup, |el| {
                                el.child(
                                    div()
                                        .text_size(px(10.0))
                                        .text_color(theme.accent_text())
                                        .child(tr("自动备份 .bak")),
                                )
                            }),
                    )
                    .child(
                        div()
                            .id("ai-diff-preview")
                            .max_h(px(140.0))
                            .overflow_y_scroll()
                            .p(px(7.0))
                            .bg(theme.surface)
                            .font_family("monospace")
                            .text_size(px(11.0))
                            .child(diff_content),
                    ),
            );
        } else {
            body = body.child(
                div()
                    .p(px(6.0))
                    .rounded(px(5.0))
                    .bg(theme.canvas)
                    .font_family("monospace")
                    .text_size(px(11.0))
                    .child(pending.call.summary()),
            );
        }

        let mut actions = div()
            .flex()
            .items_center()
            .justify_end()
            .flex_wrap()
            .gap(px(5.0))
            .child(
                compact_button("ai-tool-reject", tr("拒绝"))
                    .ghost()
                    .tint(theme.danger_soft, theme.error_text())
                    .text_color(theme.error_text())
                    .on_click(cx.listener(|ws, _, window, cx| ws.reject_pending_tool(window, cx))),
            );
        if pending.can_session_allow_ro_priv {
            actions = actions.child(
                compact_button("ai-tool-allow-session", tr("本轮允许只读提权")).on_click(
                    cx.listener(|ws, _, window, cx| ws.approve_pending_tool(true, window, cx)),
                ),
            );
        }
        actions = actions.child(
            compact_button(
                "ai-tool-approve",
                if is_write {
                    tr("批准备份并应用")
                } else {
                    tr("批准执行")
                },
            )
            .primary()
            .on_click(cx.listener(|ws, _, window, cx| ws.approve_pending_tool(false, window, cx))),
        );
        body = body.child(actions);

        Some(
            div()
                .flex_shrink_0()
                .flex()
                .flex_col()
                .rounded(px(9.0))
                .border_1()
                .border_color(if pending.risky || pending.production {
                    theme.error_text().opacity(0.45)
                } else {
                    theme.primary
                })
                .bg(theme.surface)
                .overflow_hidden()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(6.0))
                        .px(px(9.0))
                        .py(px(6.0))
                        .bg(header_bg)
                        .border_b_1()
                        .border_color(theme.line_soft)
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(5.0))
                                .text_xs()
                                .font_weight(FontWeight::BOLD)
                                .text_color(header_fg)
                                .child(
                                    Icon::new(if pending.elevated {
                                        IconName::KeyRound
                                    } else {
                                        IconName::ShieldAlert
                                    })
                                    .size(px(13.0)),
                                )
                                .child(title),
                        )
                        .when(pending.production, |el| {
                            el.child(
                                div()
                                    .px(px(5.0))
                                    .py(px(1.0))
                                    .rounded(px(4.0))
                                    .bg(theme.danger_soft)
                                    .text_color(theme.error_text())
                                    .text_size(px(10.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(tr("生产主机")),
                            )
                        }),
                )
                .child(body)
                .into_any_element(),
        )
    }

    pub(super) fn render_memory_proposal(
        &self,
        theme: &KunTheme,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let note = self.copilot.memory_proposal.as_ref()?;
        Some(
            div()
                .flex_shrink_0()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .p(px(8.0))
                .rounded(px(8.0))
                .bg(theme.primary_soft)
                .border_1()
                .border_color(theme.primary)
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .text_xs()
                        .text_color(theme.text)
                        .child(format!("{}：{note}", tr("建议沉淀到主机记忆"))),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(4.0))
                        .child(
                            micro_button("ai-mem-ignore", tr("忽略")).on_click(cx.listener(
                                |ws, _, _, cx| {
                                    ws.copilot.memory_proposal = None;
                                    cx.notify();
                                },
                            )),
                        )
                        .child(
                            compact_button("ai-mem-save", tr("记住"))
                                .primary()
                                .on_click(cx.listener(|ws, _, _, cx| {
                                    ws.accept_memory_proposal(cx);
                                })),
                        ),
                )
                .into_any_element(),
        )
    }
}
