//! Inline approval, privilege-escalation, unified diff preview, and host memory proposal cards.
use gpui_kit::assets::IconName;
use gpui_kit::component::button::ButtonVariants;
use gpui_kit::component::input::Textarea;
use gpui_kit::component::menu::{DropdownMenu, PopupMenuItem};
use gpui_kit::component::{Disableable, Icon};
use gpui_kit::{Anchor, AnyElement, Context, FontWeight, div, prelude::*, px};
use kun_core::ai::{AiToolCall, dangerous_command, tools::TaskGrant};
use uuid::Uuid;

use super::AiPanel;
use super::file_tools::WritePreview;
use crate::i18n::tr;
use crate::theme::KunTheme;
use crate::views::controls::small_icon_button;

impl AiPanel {
    pub(super) fn render_pending_tool_card(
        &self,
        turn_id: Uuid,
        theme: &KunTheme,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        if self.copilot.pending_turn_id != Some(turn_id) {
            return None;
        }
        let pending = self.copilot.pending_action.as_ref()?;
        let pending_id = pending.id;
        let call = pending.effective_call(cx);
        let grant = self.copilot.execution(&self.copilot.active_scope, turn_id)
            .and_then(|exec| exec.grant_for(&call));
        let empty = matches!(&*call, AiToolCall::ExecCommand { command, .. } if command.is_empty());
        let risky = match &*call {
            AiToolCall::ExecCommand { command, .. } => dangerous_command(command),
            _ => pending.risky,
        };
        let is_write = matches!(pending.call, AiToolCall::WriteFile { .. });
        let request_preview = is_write && pending.preview.can_request();
        let elevated = if matches!(pending.call, AiToolCall::ExecCommand { .. }) {
            pending.selected_switch_id.is_some()
        } else {
            pending.elevated
        };
        let header_bg = if risky || pending.production {
            theme.danger_soft
        } else if elevated {
            theme.warning_soft
        } else {
            theme.primary_soft
        };
        let header_fg = if risky || pending.production {
            theme.error_text()
        } else if elevated {
            theme.warning_text()
        } else {
            theme.accent_text()
        };
        let title = if is_write {
            tr("请求写入配置（Diff 确认）")
        } else if elevated {
            tr("请求自主提权执行")
        } else if risky {
            tr("高风险命令确认")
        } else {
            tr("等待确认执行")
        };

        let mut body = div().flex().flex_col().gap(px(7.0)).p(px(9.0));
        if let Some(identity) = self.pending_identity(turn_id, cx) {
            body = body.child(div().text_size(px(10.5)).text_color(theme.secondary_text()).child(format!("{} · {}",pending.host_name,identity)));
        }
        if !pending.call.reason().is_empty() {
            body = body.child(
                div()
                    .text_xs()
                    .text_color(theme.secondary_text())
                    .child(kun_core::ai::redact(pending.call.reason())),
            );
        }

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
            let switch_menu = small_icon_button(
                "ai-switch-picker",
                IconName::KeyRound,
                current_switch_label.clone(),
            )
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
                                    .text_size(px(11.))
                                    .text_color(theme.accent_text())
                                    .child(current_switch_label),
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

        if let Some(cmd_input) = &pending.command_input {
            body = body.child(
                Textarea::new(cmd_input)
                    .font_family("monospace")
                    .aria_label(tr("待执行命令")),
            );
        } else if let AiToolCall::WriteFile {
            remote_path,
            backup,
            ..
        } = &pending.call
        {
            let diff_content = match &pending.preview {
                WritePreview::NotRequested => {
                    tr("批准读取原文件后显示 Diff，写入需再次确认。").to_owned()
                }
                WritePreview::Loading => tr("正在读取远端原文件生成 Diff…").to_owned(),
                WritePreview::Failed(error) => {
                    format!("{}\n{}", tr("读取原文件失败，无法应用修改。"), error)
                }
                WritePreview::Ready(preview) if !preview.exists => {
                    format!("{}\n{}", tr("（新建文件）"), preview.diff)
                }
                WritePreview::Ready(preview) => preview.diff.clone(),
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
                                    .min_w_0()
                                    .flex_1()
                                    .text_size(px(11.0))
                                    .font_family("monospace")
                                    .child(remote_path.clone()),
                            )
                            .when(*backup && matches!(&pending.preview, WritePreview::Ready(p) if p.exists), |el| {
                                el.child(
                                    div()
                                        .flex_shrink_0()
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
                            .when(matches!(pending.preview, WritePreview::Failed(_)), |el| el.text_color(theme.error_text()))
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
                small_icon_button("ai-tool-reject", IconName::X, tr("拒绝"))
                    .ghost()
                    .tint(theme.danger_soft, theme.error_text())
                    .text_color(theme.error_text())
                    .on_click(cx.listener(move |ws, _, window, cx| {
                        ws.reject_pending_tool(pending_id, window, cx)
                    })),
            );
        let grant_available = grant.is_some();
        if let Some(grant) = grant {
            let label = match &grant {
                TaskGrant::ElevatedReads(_) => tr("本任务允许只读提权"),
                TaskGrant::SameCommand { .. } => tr("本任务允许相同命令"),
                TaskGrant::ProductionCommands { .. } => tr("本任务允许普通命令"),
            };
            if matches!(grant, TaskGrant::ProductionCommands { .. }) {
                body = body.child(
                    div().text_size(px(11.)).text_color(theme.warning_text())
                        .child(tr("授权后，本任务在此主机上使用同一身份执行其他普通命令（含变更）时将不再询问。")),
                );
            }
            actions = actions.child(
                small_icon_button("ai-tool-allow-session", IconName::ShieldCheck, label).on_click(
                    cx.listener(move |ws, _, window, cx| {
                        ws.approve_pending_tool(pending_id, Some(grant.clone()), window, cx)
                    }),
                ),
            );
        }
        if request_preview {
            let scope = self.copilot.active_scope.clone();
            actions = actions.child(
                small_icon_button("ai-tool-preview", IconName::FileDiff, tr("读取并预览 Diff"))
                    .primary()
                    .on_click(cx.listener(move |panel, _, _, cx| {
                        panel.request_file_preview(&scope, turn_id, pending_id, cx);
                    })),
            );
        } else {
            let label = match &pending.preview {
                WritePreview::Ready(preview) if !preview.exists => tr("批准创建文件"),
                _ if is_write => tr("批准备份并应用"),
                _ if grant_available => tr("仅允许这次"),
                _ => tr("批准执行"),
            };
            actions = actions.child(
                small_icon_button("ai-tool-approve", IconName::Check, label)
                    .primary()
                    .disabled(
                        empty || (is_write && !matches!(pending.preview, WritePreview::Ready(_))),
                    )
                    .on_click(cx.listener(move |ws, _, window, cx| {
                        ws.approve_pending_tool(pending_id, None, window, cx)
                    })),
            );
        }
        body = body.child(actions);

        Some(
            div()
                .flex_shrink_0()
                .flex()
                .flex_col()
                .rounded(px(9.0))
                .border_1()
                .border_color(if risky || pending.production {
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
                                    Icon::new(if elevated {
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
        turn_id: Uuid,
        note: &str,
        theme: &KunTheme,
        cx: &Context<Self>,
    ) -> AnyElement {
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
                        small_icon_button("ai-mem-ignore", IconName::X, tr("忽略")).on_click(
                            cx.listener(move |ws, _, _, cx| {
                                if let Some(turn) =
                                    ws.copilot.turns.iter_mut().find(|t| t.id == turn_id)
                                {
                                    turn.memory_proposal = None;
                                    cx.notify();
                                }
                            }),
                        ),
                    )
                    .child(
                        small_icon_button("ai-mem-save", IconName::Bookmark, tr("记住"))
                            .primary()
                            .on_click(cx.listener(move |ws, _, _, cx| {
                                ws.accept_memory_proposal(turn_id, cx);
                            })),
                    ),
            )
            .into_any_element()
    }
}
