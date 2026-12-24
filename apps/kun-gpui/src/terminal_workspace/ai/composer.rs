//! Airy composer dock with live `/` skill & `@` context autocomplete,
//! permission-only mode capsule, model picker, circular context progress ring,
//! and full-lifecycle Send / Stop button.
mod images;
#[cfg(test)]
mod tests;

use gpui_kit::assets::IconName;
use gpui_kit::base::TestSupportExt;
use gpui_kit::component::button::{Button as NativeButton, ButtonVariants};
use gpui_kit::component::input::{self, Textarea};
use gpui_kit::component::menu::{DropdownMenu, PopupMenuItem};
use gpui_kit::component::popover::Popover;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{Disableable, Icon, Sizable};
use gpui_kit::{
    Anchor, AnyElement, Context, FontWeight, SharedString, Window, div, prelude::*, px,
};
use kun_core::ai::{AiExecutionChannel, AiPolicyMode, BUILTIN_SKILLS, SwitchActionInfo};

use super::AiPanel;
use super::context::render_context_popover;
use super::model::{
    AutocompleteAction, AutocompleteEntry, AutocompleteKind, ContextChip, ContextChipKind,
    KnowledgeRef, KnowledgeRefKind,
};
use crate::app::ai_settings::AiProviders;
use crate::i18n::tr;
use crate::theme::KunTheme;
use crate::views::controls::{
    Button, enter_feedback, enter_floating_popover_above, icon_button, micro_button,
    small_icon_button, toggle_button,
};

impl AiPanel {
    pub(super) fn sync_ai_autocomplete(&mut self, cx: &Context<Self>) {
        let raw = self.copilot.input.read(cx).value().to_string();
        self.copilot.autocomplete = if raw.starts_with('/') && !raw.contains(char::is_whitespace) {
            Some(AutocompleteKind::Slash)
        } else if let Some((prefix, query)) = raw.rsplit_once('@')
            && (prefix.is_empty() || prefix.ends_with(char::is_whitespace))
            && !query.contains(char::is_whitespace)
        {
            Some(AutocompleteKind::At)
        } else {
            None
        };
        self.copilot.autocomplete_index = 0;
        self.copilot.autocomplete_scroll.scroll_to_item(0);
    }

    fn menu_active(&self, cx: &Context<Self>) -> bool {
        self.copilot.autocomplete.is_some() && !self.copilot.input.read(cx).is_composing()
    }

    fn move_completion(&mut self, up: bool, count: usize, cx: &mut Context<Self>) {
        if !self.menu_active(cx) || count == 0 {
            return;
        }
        let current = self.copilot.autocomplete_index.min(count - 1);
        let next = (current + if up { count - 1 } else { 1 }) % count;
        self.copilot.autocomplete_index = next;
        self.copilot.autocomplete_scroll.scroll_to_item(next);
        cx.stop_propagation();
        cx.notify();
    }

    fn confirm_completion(
        &mut self,
        entries: &[AutocompleteEntry],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.menu_active(cx) && !entries.is_empty() {
            let i = self.copilot.autocomplete_index.min(entries.len() - 1);
            self.apply_autocomplete(entries[i].action.clone(), window, cx);
            cx.stop_propagation();
        }
    }

    // Textarea consumes the bound actions before raw key-down. Capture only
    // those actions inside the input, leaving IME composition and Shift+Enter alone.
    fn composer_input(
        &self,
        entries: Vec<AutocompleteEntry>,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let count = entries.len();
        let entries = std::rc::Rc::new(entries);
        let tab_entries = entries.clone();
        let panel = cx.weak_entity();
        div()
            .w_full()
            .min_w_0()
            .capture_action(cx.listener(move |ws, _: &input::MoveDown, _, cx| {
                ws.move_completion(false, count, cx);
            }))
            .capture_action(cx.listener(move |ws, _: &input::MoveUp, _, cx| {
                ws.move_completion(true, count, cx);
            }))
            .capture_action(cx.listener(move |ws, action: &input::Enter, window, cx| {
                if !action.shift && !action.secondary {
                    ws.confirm_completion(&entries, window, cx);
                }
            }))
            .capture_action(cx.listener(move |ws, _: &input::IndentInline, window, cx| {
                ws.confirm_completion(&tab_entries, window, cx);
            }))
            .capture_action(cx.listener(|ws, _: &input::Escape, _, cx| {
                if ws.menu_active(cx) {
                    ws.handle_ai_escape(cx);
                    cx.stop_propagation();
                }
            }))
            .child(
                Textarea::new(&self.copilot.input)
                    .appearance(false)
                    .aria_label(tr("AI 消息"))
                    .on_paste(move |item, _, cx| {
                        panel
                            .update(cx, |ws, cx| ws.paste_ai_images(item, cx))
                            .unwrap_or(false)
                    })
                    .text_size(px(13.0)),
            )
    }

    fn autocomplete_entries(
        &self,
        kind: AutocompleteKind,
        custom_skills: &[(String, String)],
        knowledge_docs: &[serde_json::Value],
        cx: &Context<Self>,
    ) -> Vec<AutocompleteEntry> {
        let raw = self.copilot.input.read(cx).value().to_string();
        match kind {
            AutocompleteKind::Slash => {
                let q = raw.strip_prefix('/').unwrap_or("").to_lowercase();
                let mut entries: Vec<AutocompleteEntry> = BUILTIN_SKILLS
                    .iter()
                    .filter(|s| {
                        q.is_empty()
                            || s.slash.to_lowercase().contains(&q)
                            || s.name.to_lowercase().contains(&q)
                            || tr(s.name).to_lowercase().contains(&q)
                    })
                    .map(|s| AutocompleteEntry {
                        label: format!("{} · {}", s.slash, tr(s.name)),
                        subtitle: tr(s.permission_hint).to_owned(),
                        action: AutocompleteAction::Skill {
                            id: s.id.to_owned(),
                        },
                    })
                    .collect();
                for (id, name) in custom_skills {
                    if q.is_empty() || name.to_lowercase().contains(&q) {
                        entries.push(AutocompleteEntry {
                            label: name.clone(),
                            subtitle: tr("自定义技能").to_owned(),
                            action: AutocompleteAction::Skill { id: id.clone() },
                        });
                    }
                    if entries.len() >= 40 {
                        break;
                    }
                }
                entries
            }
            AutocompleteKind::At => {
                let q = raw
                    .rfind('@')
                    .map(|i| raw[i + 1..].to_lowercase())
                    .unwrap_or_default();
                let mut entries = vec![
                    AutocompleteEntry {
                        label: tr("@终端最近输出").into(),
                        subtitle: tr("最近 120 行").into(),
                        action: AutocompleteAction::Context {
                            chip: ContextChip {
                                id: "ctx-tail".into(),
                                label: tr("终端输出 (120行)").into(),
                                kind: ContextChipKind::TerminalTail,
                            },
                        },
                    },
                    AutocompleteEntry {
                        label: tr("@当前选中文本").into(),
                        subtitle: tr("终端选区").into(),
                        action: AutocompleteAction::Context {
                            chip: ContextChip {
                                id: "ctx-sel".into(),
                                label: tr("终端选中片段").into(),
                                kind: ContextChipKind::TerminalSelection,
                            },
                        },
                    },
                    AutocompleteEntry {
                        label: tr("@主机记忆").into(),
                        subtitle: tr("OS 与备注").into(),
                        action: AutocompleteAction::Context {
                            chip: ContextChip {
                                id: "ctx-mem".into(),
                                label: tr("主机记忆").into(),
                                kind: ContextChipKind::HostMemory,
                            },
                        },
                    },
                ];
                for doc in knowledge_docs {
                    let Some(title) = doc["title"].as_str().filter(|s| !s.trim().is_empty()) else {
                        continue;
                    };
                    if !q.is_empty()
                        && !title.to_lowercase().contains(&q)
                        && !tr("知识库").to_lowercase().contains(&q)
                        && !tr("知识文档").to_lowercase().contains(&q)
                    {
                        continue;
                    }
                    if entries.len() >= 40 {
                        break;
                    }
                    let Some(content) = doc["content"].as_str() else {
                        continue;
                    };
                    let id = doc["id"]
                        .as_str()
                        .filter(|s| !s.is_empty())
                        .map(|s| format!("kb:{s}"))
                        .unwrap_or_else(|| format!("kb:{title}"));
                    let preview: String = content.chars().take(120).collect();
                    entries.push(AutocompleteEntry {
                        label: format!("@{}/{}", tr("知识库"), title),
                        subtitle: tr("知识文档").into(),
                        action: AutocompleteAction::Knowledge {
                            ref_item: KnowledgeRef {
                                id,
                                kind: KnowledgeRefKind::Document,
                                title: title.to_owned(),
                                preview,
                                content: content.chars().take(1200).collect(),
                                ignored: false,
                            },
                        },
                    });
                }
                entries
                    .into_iter()
                    .filter(|e| {
                        q.is_empty()
                            || e.label.to_lowercase().contains(&q)
                            || e.subtitle.to_lowercase().contains(&q)
                    })
                    .collect()
            }
        }
    }

    fn apply_autocomplete(
        &mut self,
        action: AutocompleteAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let current = self.copilot.input.read(cx).value().to_string();
        let start = match self.copilot.autocomplete {
            Some(AutocompleteKind::Slash) if current.starts_with('/') => 0,
            Some(AutocompleteKind::At) => {
                let Some((prefix, _)) = current.rsplit_once('@') else {
                    return;
                };
                prefix.trim_end().len()
            }
            _ => return,
        };
        match action {
            AutocompleteAction::Skill { id } => self.copilot.skill = Some(id),
            AutocompleteAction::Context { chip } => {
                if !self.copilot.context_chips.iter().any(|c| c.id == chip.id) {
                    self.copilot.context_chips.push(chip);
                }
            }
            AutocompleteAction::Knowledge { ref_item } => {
                if !self
                    .copilot
                    .manual_knowledge_refs
                    .iter()
                    .any(|r| r.id == ref_item.id)
                {
                    self.copilot.manual_knowledge_refs.push(ref_item);
                }
            }
        }
        // Replacing a whole textarea resets its caret to byte zero. Remove
        // only the trigger/query so normal typing resumes after the draft.
        self.copilot.input.update(cx, |input, cx| {
            input.set_selected_range(start..current.len(), cx);
            input.replace("", window, cx);
        });
        self.copilot.autocomplete = None;
        self.copilot.autocomplete_index = 0;
        cx.focus_view(&self.copilot.input, window);
        cx.notify();
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn render_ai_composer(
        &self,
        width: f32,
        production: bool,
        switches: &[SwitchActionInfo],
        host_memory: Option<&serde_json::Value>,
        knowledge_docs: &[serde_json::Value],
        theme: &KunTheme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let state = &self.copilot;
        let running = state.is_active_turn_running();
        let (provider_hint, saving, images_enabled, custom_skills) = {
            let providers = cx.global::<AiProviders>();
            let hint = providers.local_unavailable().then(|| {
                if providers.scanning {
                    tr("正在检测本地 CLI…")
                } else {
                    tr("请重新检测本地 CLI，或在 AI 设置中填写命令")
                }
            });
            (
                hint,
                providers.saving,
                providers.supports_images(),
                providers.skills.clone(),
            )
        };
        let input_value = state.input.read(cx).value().to_string();
        let can_send = !saving
            && provider_hint.is_none()
            && !state.loading_images()
            && (!input_value.trim().is_empty() || !state.attachments.is_empty());
        let enqueue = self.queue_busy() || !state.outbox.is_empty();

        let provider_menu = state
            .model_picker
            .render(&self.app, theme, running, width, cx);

        let plus_menu = icon_button("ai-plus", IconName::Plus, tr("添加附件或技能"))
            .dropdown_menu_with_anchor(Anchor::BottomLeft, {
                let ws = cx.weak_entity();
                let custom_skills = custom_skills.clone();
                move |mut menu, _, _| {
                    if images_enabled {
                        let ws_img = ws.clone();
                        menu = menu.item(
                            PopupMenuItem::new(tr("添加图片")).on_click(move |_, _, cx| {
                                let _ = ws_img.update(cx, |v, cx| v.attach_ai_image(cx));
                            }),
                        );
                    }
                    let ws_sel = ws.clone();
                    menu = menu.item(
                        PopupMenuItem::new(tr("附带终端选中文本")).on_click(move |_, _, cx| {
                            let _ = ws_sel.update(cx, |v, cx| v.attach_terminal_selection(cx));
                        }),
                    );
                    for skill in BUILTIN_SKILLS {
                        let ws_s = ws.clone();
                        let id = skill.id.to_owned();
                        menu = menu.item(
                            PopupMenuItem::new(format!("{} · {}", skill.slash, tr(skill.name)))
                                .on_click(move |_, _, cx| {
                                    let _ = ws_s.update(cx, |v, cx| {
                                        v.copilot.skill = Some(id.clone());
                                        cx.notify();
                                    });
                                }),
                        );
                    }
                    for (id, name) in &custom_skills {
                        let ws_c = ws.clone();
                        let id = id.clone();
                        menu = menu.item(PopupMenuItem::new(name.clone()).on_click(
                            move |_, _, cx| {
                                let _ = ws_c.update(cx, |v, cx| {
                                    v.copilot.skill = Some(id.clone());
                                    cx.notify();
                                });
                            },
                        ));
                    }
                    menu
                }
            });

        // Permission-only capsule (no channel suffix, per approved v3 prototype)
        let cur_policy = state.policy_mode;
        let cur_channel = state.channel;
        let is_local = self.host.is_local_terminal();
        let target_available = (cur_channel == AiExecutionChannel::BackgroundSsh
            && self.host.connection_id.is_some())
            || self.focused_pane_entity().is_some_and(|pane| {
                let view = pane.read(cx);
                view.status == super::TerminalSessionStatus::Active
                    && !view.session_id.is_empty()
                    && view.connection_id == self.host.connection_id
            });
        let cur_priv = state.allow_privilege_escalation;
        let cur_prod_guard = state.production_guard;
        let granted_turn = state.executions.get(&state.active_scope)
            .filter(|exec| !exec.grants.is_empty())
            .map(|exec| exec.turn_id);
        let mode_label = permission_capsule_label(cur_policy);
        let route_hint = if cur_policy == AiPolicyMode::ReadOnly {
            tr("只读问答不调用执行工具。")
        } else if !target_available {
            tr("当前通道没有可用的执行目标，仅支持问答。")
        } else if cur_channel == AiExecutionChannel::ForegroundPty {
            tr("命令在当前终端的子 Shell 中执行，目录和环境变量的更改仅对本次命令生效。")
        } else if is_local {
            tr("内置命令在独立的后台本地进程中执行，不写入当前终端，仅支持执行命令。")
        } else {
            tr("内置工具通过独立的 SSH/SFTP 通道执行，无需开启 MCP 服务。")
        };
        let mode_tooltip = format!(
            "{} · {}（{}）\n{route_hint}",
            policy_short_label(cur_policy),
            channel_short_label(cur_channel, is_local),
            tr("点击调整")
        );
        let is_open = cur_policy == AiPolicyMode::Open;
        let is_prod_standard = production && cur_policy == AiPolicyMode::Standard;
        let capsule_fg = if is_open {
            theme.error_text()
        } else if is_prod_standard {
            theme.warning_text()
        } else {
            theme.text
        };
        let capsule_bg = if is_open {
            theme.danger_soft
        } else if is_prod_standard {
            theme.warning_soft
        } else {
            theme.surface
        };
        let capsule_border = if is_open {
            theme.danger.opacity(0.45)
        } else if is_prod_standard {
            theme.warning.opacity(0.5)
        } else {
            theme.line
        };
        let shield_theme = theme.clone();
        let shield_ws = cx.weak_entity();
        let policy_scope = state.active_scope.clone();
        let scope_label = state.policy_scope_label();
        let shield_trigger = Button::new(
            NativeButton::new("ai-shield")
                .xsmall()
                .h(px(26.0))
                .px(px(8.0))
                .rounded_full()
                .accessibility_label(mode_label)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(4.0))
                        .child(Icon::new(IconName::ShieldAlert).size(px(12.0)))
                        .child(
                            div()
                                .text_size(px(11.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(mode_label),
                        )
                        .when(granted_turn.is_some(), |row| {
                            row.child(div().text_size(px(10.)).child(tr("任务已授权")))
                        })
                        .child(Icon::new(IconName::ChevronDown).size(px(11.0))),
                ),
        )
        .ghost()
        .border_1()
        .border_color(capsule_border)
        .bg(capsule_bg)
        .text_color(capsule_fg)
        .tooltip(mode_tooltip);
        let shield_popover = Popover::new("ai-shield-popover")
            .appearance(false)
            .anchor(Anchor::BottomLeft)
            .offset(px(8.0))
            .trigger(shield_trigger)
            .content(move |_, window, cx| {
                let t = &shield_theme;
                let modes = [
                    (AiPolicyMode::ReadOnly, tr("只读问答")),
                    (AiPolicyMode::Strict, tr("严格代理")),
                    (AiPolicyMode::Standard, tr("标准代理")),
                    (AiPolicyMode::Open, tr("放开代理")),
                ];
                let privilege_label = tr("允许请求已保存的自主提权动作");
                let guard_label = tr("生产主机变更 / 提权强制确认");
                let pop_w = px((width - 24.0).clamp(276.0, 360.0));
                let card = div()
                    .id("ai-policy-card")
                    .w(pop_w)
                    .max_h((window.viewport_size().height - px(32.)).max(px(140.)))
                    .overflow_y_scroll()
                    .p(px(12.0))
                    .rounded(px(11.0))
                    .bg(t.surface)
                    .border_1()
                    .border_color(t.line)
                    .shadow_lg()
                    .flex()
                    .flex_col()
                    .gap(px(9.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(6.))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(t.text)
                                            .child(tr("内置工具与执行通道")),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(11.))
                                            .text_color(t.secondary_text())
                                            .child(scope_label),
                                    ),
                            )
                            .child(
                                micro_button("ai-policy-reset", tr("恢复默认"))
                                    .ghost()
                                    .text_color(t.accent_text())
                                    .on_click({
                                        let ws = shield_ws.clone();
                                        let scope = policy_scope.clone();
                                        move |_, _, cx| {
                                            let _ =
                                                ws.update(cx, |v, cx| v.reset_policy(&scope, cx));
                                        }
                                    }),
                            ),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(t.secondary_text())
                            .child(route_hint),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap(px(5.0))
                            .children(modes.into_iter().map(|(mode, label)| {
                                let ws = shield_ws.clone();
                                let scope = policy_scope.clone();
                                toggle_button(
                                    SharedString::from(format!("ai-mode-{mode:?}")),
                                    label,
                                    cur_policy == mode,
                                    t,
                                )
                                .on_click(move |_, _, cx| {
                                    let _ = ws.update(cx, |v, cx| {
                                        v.edit_policy(&scope, |s| s.set_mode(mode), cx);
                                    });
                                })
                            })),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(5.0))
                            .children(
                                [
                                    (
                                        AiExecutionChannel::BackgroundSsh,
                                        if is_local {
                                            tr("后台本地通道（推荐）")
                                        } else {
                                            tr("后台 SSH / SFTP 通道（推荐）")
                                        },
                                        if is_local {
                                            tr("在隐藏的后台本地进程执行命令，不占用也不污染当前终端")
                                        } else {
                                            tr("独立通道执行命令、读写文件与安全提权，不污染前台终端")
                                        },
                                    ),
                                    (
                                        AiExecutionChannel::ForegroundPty,
                                        tr("当前前台终端通道（PTY）"),
                                        tr("在当前终端显示命令和输出，每条命令独立执行"),
                                    ),
                                ]
                                .into_iter()
                                .map(|(ch, label, desc)| {
                                    let ws = shield_ws.clone();
                                    let scope = policy_scope.clone();
                                    let sel = cur_channel == ch;
                                    div()
                                        .id(SharedString::from(format!("ai-ch-{ch:?}")))
                                        .p(px(7.0))
                                        .rounded(px(7.0))
                                        .border_1()
                                        .border_color(if sel { t.primary } else { t.line_soft })
                                        .bg(if sel { t.primary_soft } else { t.canvas })
                                        .cursor_pointer()
                                        .on_click(move |_, _, cx| {
                                            let _ = ws.update(cx, |v, cx| {
                                                v.edit_policy(&scope, |s| s.channel = ch, cx);
                                            });
                                        })
                                        .child(
                                            div()
                                                .text_xs()
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(if sel {
                                                    t.accent_text()
                                                } else {
                                                    t.text
                                                })
                                                .child(label),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(10.5))
                                                .text_color(t.secondary_text())
                                                .child(desc),
                                        )
                                }),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(6.0))
                            .child(div().min_w_0().text_xs().child(privilege_label))
                            .child(
                                Switch::new("ai-toggle-priv")
                                    .small()
                                    .flex_shrink_0()
                                    .accessibility_label(privilege_label)
                                    .checked(cur_priv)
                                    .on_change({
                                        let ws = shield_ws.clone();
                                        let scope = policy_scope.clone();
                                        move |enabled, _, cx| {
                                            let _ = ws.update(cx, |v, cx| {
                                                v.edit_policy(
                                                    &scope,
                                                    |s| s.allow_privilege = *enabled,
                                                    cx,
                                                );
                                            });
                                        }
                                    }),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(6.0))
                            .child(div().min_w_0().text_xs().child(guard_label))
                            .child(
                                Switch::new("ai-toggle-prod")
                                    .small()
                                    .flex_shrink_0()
                                    .accessibility_label(guard_label)
                                    .checked(cur_prod_guard)
                                    .on_change({
                                        let ws = shield_ws.clone();
                                        let scope = policy_scope.clone();
                                        move |enabled, _, cx| {
                                            let _ = ws.update(cx, |v, cx| {
                                                v.edit_policy(
                                                    &scope,
                                                    |s| s.set_production_guard(cur_policy, *enabled),
                                                    cx,
                                                );
                                            });
                                        }
                                    }),
                            ),
                    );
                let card = card.when_some(granted_turn, |card, id| {
                    let ws = shield_ws.clone();
                    let scope = policy_scope.clone();
                    card.child(
                        micro_button("ai-revoke-task-grants", tr("撤销本次任务授权"))
                            .ghost()
                            .text_color(t.accent_text())
                            .on_click(move |_, _, cx| {
                                let _ = ws.update(cx, |v, cx| v.revoke_task_grants(&scope, id, cx));
                            }),
                    )
                });
                enter_floating_popover_above(card, "ai-shield-popover-card", cx)
            });

        let default_switch_summary = switches
            .first()
            .map(|s| format!("{} ({})", s.name, s.strategy_display));
        let context_popover = render_context_popover(
            self,
            state.include_terminal,
            state.include_memory,
            host_memory,
            default_switch_summary,
            width,
            theme,
            cx,
        );

        let autocomplete_kind = state.autocomplete;
        let auto_entries = autocomplete_kind
            .map(|k| self.autocomplete_entries(k, &custom_skills, knowledge_docs, cx))
            .unwrap_or_default();
        let selected_idx = if auto_entries.is_empty() {
            0
        } else {
            state.autocomplete_index.min(auto_entries.len() - 1)
        };
        let auto_entries_for_keys = auto_entries.clone();

        let file_chip = self.file_chip(width, theme, cx);
        let has_chips = file_chip.is_some() || !state.attachments.is_empty()
            || state.skill.is_some()
            || state.attached_snippet.is_some()
            || !state.context_chips.is_empty()
            || !state.manual_knowledge_refs.is_empty();
        let active_skill_label = state.skill.as_deref().map(|id| {
            BUILTIN_SKILLS
                .iter()
                .find(|s| s.id == id)
                .map(|s| format!("{} · {}", s.slash, tr(s.name)))
                .or_else(|| {
                    custom_skills
                        .iter()
                        .find(|(cid, _)| cid == id)
                        .map(|(_, name)| name.clone())
                })
                .unwrap_or_else(|| id.to_owned())
        });

        div()
            .flex_shrink_0()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .px(px(10.0))
            .pt(px(6.0))
            .pb(px(10.0))
            .border_t_1()
            .border_color(theme.line_soft)
            .bg(theme.surface)
            .children(self.render_outbox(theme, cx))
            .when(state.loading_images(), |el| {
                el.child(
                    div()
                        .text_xs()
                        .text_color(theme.secondary_text())
                        .child(tr("正在处理图片…")),
                )
            })
            .when_some(autocomplete_kind, |el, kind| {
                let heading = match kind {
                    AutocompleteKind::Slash => tr("选择运维技能（/）"),
                    AutocompleteKind::At => tr("引用上下文（@）"),
                };
                el.child(
                    div()
                        .p(px(6.0))
                        .rounded(px(10.0))
                        .border_1()
                        .border_color(theme.line)
                        .bg(theme.surface)
                        .shadow_md()
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .child(
                            div()
                                .px(px(6.0))
                                .py(px(3.0))
                                .flex()
                                .items_center()
                                .justify_between()
                                .text_size(px(10.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.secondary_text())
                                .child(heading)
                                .child(tr("↑↓ 选择 · Enter 确认")),
                        )
                        .when(auto_entries.is_empty(), |menu| {
                            menu.child(
                                div()
                                    .px(px(8.0))
                                    .py(px(6.0))
                                    .text_xs()
                                    .text_color(theme.secondary_text())
                                    .child(tr("无匹配项")),
                            )
                        })
                        .child(
                            div()
                                .id("ai-completion-list")
                                .max_h(px(164.0))
                                .overflow_y_scroll()
                                .track_scroll(&state.autocomplete_scroll)
                                .test_support()
                                .flex()
                                .flex_col()
                                .gap(px(2.0))
                                .children(auto_entries.into_iter().enumerate().map(|(i, entry)| {
                                    let action = entry.action;
                                    let sel = i == selected_idx;
                                    div()
                                        .id(("ai-auto-item", i))
                                        .flex_shrink_0()
                                        .test_support()
                                        .px(px(7.0))
                                        .py(px(5.0))
                                        .rounded(px(6.0))
                                        .cursor_pointer()
                                        .when(sel, |s| s.bg(theme.primary_soft))
                                        .when(!sel, |s| s.hover(|s| s.bg(theme.surface_hover)))
                                        .on_click(cx.listener(move |ws, _, window, cx| {
                                            ws.apply_autocomplete(action.clone(), window, cx);
                                        }))
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .gap(px(8.0))
                                        .child(
                                            div()
                                                .min_w_0()
                                                .flex_1()
                                                .text_xs()
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(if sel {
                                                    theme.accent_text()
                                                } else {
                                                    theme.text
                                                })
                                                .truncate()
                                                .child(entry.label),
                                        )
                                        .child(
                                            div()
                                                .flex_shrink_0()
                                                .text_size(px(10.0))
                                                .text_color(theme.secondary_text())
                                                .child(entry.subtitle),
                                        )
                                })),
                        ),
                )
            })
            .when_some(provider_hint, |el, hint| {
                el.child(
                    div()
                        .text_xs()
                        .text_color(theme.secondary_text())
                        .child(hint),
                )
            })
            .when_some(state.notice.as_deref(), |el, message| {
                el.child(enter_feedback(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .px(px(8.0))
                        .py(px(5.0))
                        .rounded(px(7.0))
                        .bg(theme.primary_soft)
                        .text_color(theme.accent_text())
                        .text_xs()
                        .child(
                            Icon::new(IconName::CircleCheck)
                                .size(px(13.0))
                                .flex_shrink_0(),
                        )
                        .child(div().min_w_0().flex_1().child(message.to_owned()))
                        .child(
                            small_icon_button("ai-dismiss-notice", IconName::X, tr("关闭提示"))
                                .on_click(cx.listener(|ws, _, _, cx| {
                                    ws.copilot.notice = None;
                                    cx.notify();
                                })),
                        ),
                    "ai-notice-enter",
                    cx,
                ))
            })
            .when_some(state.error.as_deref(), |el, message| {
                el.child(enter_feedback(
                    div()
                        .flex()
                        .items_start()
                        .gap(px(6.0))
                        .p(px(7.0))
                        .rounded(px(7.0))
                        .bg(theme.danger_soft)
                        .text_color(theme.error_text())
                        .text_xs()
                        .child(
                            Icon::new(IconName::CircleAlert)
                                .size(px(14.0))
                                .flex_shrink_0(),
                        )
                        .child(div().min_w_0().flex_1().child(crate::i18n::error(message)))
                        .child(
                            small_icon_button("ai-dismiss-error", IconName::X, tr("关闭提示"))
                                .on_click(cx.listener(|workspace, _, _, cx| {
                                    workspace.copilot.error = None;
                                    cx.notify();
                                })),
                        ),
                    "ai-error-enter",
                    cx,
                ))
            })
            .child(
                div()
                    .min_w_0()
                    .px(px(10.0))
                    .pt(px(9.0))
                    .pb(px(7.0))
                    .border_1()
                    .border_color(theme.line)
                    .rounded(px(14.0))
                    .bg(theme.canvas)
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .when(has_chips, |el| {
                        el.child(
                            div()
                                .flex()
                                .gap(px(4.0))
                                .flex_wrap()
                                .children(file_chip)
                                .when_some(active_skill_label, |row, lbl| {
                                    row.child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(4.0))
                                            .pl(px(7.0))
                                            .pr(px(3.0))
                                            .py(px(1.0))
                                            .rounded_full()
                                            .bg(theme.primary_soft)
                                            .text_color(theme.accent_text())
                                            .text_size(px(10.5))
                                            .child(lbl)
                                            .child(
                                                small_icon_button(
                                                    "ai-clear-skill",
                                                    IconName::X,
                                                    tr("移除技能"),
                                                )
                                                .on_click(cx.listener(|ws, _, _, cx| {
                                                    ws.copilot.skill = None;
                                                    cx.notify();
                                                })),
                                            ),
                                    )
                                })
                                .children(state.context_chips.iter().enumerate().map(|(ci, chip)| {
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(4.0))
                                        .pl(px(7.0))
                                        .pr(px(3.0))
                                        .py(px(1.0))
                                        .rounded_full()
                                        .bg(theme.surface)
                                        .border_1()
                                        .border_color(theme.line)
                                        .text_size(px(10.5))
                                        .child(chip.label.clone())
                                        .child(
                                            small_icon_button(
                                                SharedString::from(format!("ai-clear-ctx-{ci}")),
                                                IconName::X,
                                                tr("移除上下文"),
                                            )
                                            .on_click(cx.listener(move |ws, _, _, cx| {
                                                if ci < ws.copilot.context_chips.len() {
                                                    ws.copilot.context_chips.remove(ci);
                                                    cx.notify();
                                                }
                                            })),
                                        )
                                }))
                                .children(state.manual_knowledge_refs.iter().enumerate().map(
                                    |(ki, r)| {
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(4.0))
                                            .pl(px(7.0))
                                            .pr(px(3.0))
                                            .py(px(1.0))
                                            .rounded_full()
                                            .bg(theme.surface)
                                            .border_1()
                                            .border_color(theme.line)
                                            .text_size(px(10.5))
                                            .child(format!("{} · {}", tr("知识"), r.title))
                                            .child(
                                                small_icon_button(
                                                    SharedString::from(format!("ai-clear-kb-{ki}")),
                                                    IconName::X,
                                                    tr("移除知识引用"),
                                                )
                                                .on_click(cx.listener(move |ws, _, _, cx| {
                                                    if ki < ws.copilot.manual_knowledge_refs.len() {
                                                        ws.copilot.manual_knowledge_refs.remove(ki);
                                                        cx.notify();
                                                    }
                                                })),
                                            )
                                    },
                                ))
                                .when(state.attached_snippet.is_some(), |row| {
                                    row.child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(4.0))
                                            .pl(px(7.0))
                                            .pr(px(3.0))
                                            .py(px(1.0))
                                            .rounded_full()
                                            .bg(theme.surface)
                                            .border_1()
                                            .border_color(theme.line)
                                            .text_size(px(10.5))
                                            .child(tr("终端选中片段"))
                                            .child(
                                                small_icon_button(
                                                    "ai-clear-snippet",
                                                    IconName::X,
                                                    tr("移除片段"),
                                                )
                                                .on_click(cx.listener(|ws, _, _, cx| {
                                                    ws.copilot.attached_snippet = None;
                                                    cx.notify();
                                                })),
                                            ),
                                    )
                                })
                                .children(state.attachments.iter().enumerate().map(
                                    |(index, attachment)| {
                                        div()
                                            .max_w(px(160.0))
                                            .flex()
                                            .items_center()
                                            .gap(px(4.0))
                                            .pl(px(6.0))
                                            .pr(px(2.0))
                                            .bg(theme.surface)
                                            .rounded_full()
                                            .border_1()
                                            .border_color(theme.line)
                                            .child(
                                                Icon::new(IconName::Image)
                                                    .size(px(11.0))
                                                    .text_color(theme.accent_text()),
                                            )
                                            .child(
                                                div()
                                                    .min_w_0()
                                                    .flex_1()
                                                    .text_size(px(10.0))
                                                    .truncate()
                                                    .child(attachment.name.clone()),
                                            )
                                            .child(
                                                small_icon_button(
                                                    SharedString::from(format!("ai-remove-{index}")),
                                                    IconName::X,
                                                    tr("移除图片"),
                                                )
                                                .on_click(cx.listener(
                                                    move |workspace, _, _, cx| {
                                                        if index
                                                            < workspace.copilot.attachments.len()
                                                        {
                                                            workspace
                                                                .copilot
                                                                .attachments
                                                                .remove(index);
                                                            cx.notify();
                                                        }
                                                    },
                                                )),
                                            )
                                    },
                                )),
                        )
                    })
                    .child(self.composer_input(auto_entries_for_keys, cx))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(4.0))
                            .child(plus_menu)
                            .child(shield_popover)
                            .child(div().flex_1().min_w(px(4.0)))
                            .child(provider_menu)
                            .child(context_popover)
                            .when(running, |el| {
                                el.child(
                                    icon_button("ai-stop", IconName::Square, tr("停止当前任务"))
                                        .rounded_full()
                                        .danger()
                                        .on_click(cx.listener(|workspace, _, _, cx| {
                                            workspace.abort_active_turn(cx);
                                        })),
                                )
                            })
                            .when(!running || can_send, |el| {
                                let (icon, tip) = if enqueue {
                                    (IconName::ListChecks, tr("加入队列 · Enter"))
                                } else {
                                    (IconName::ArrowUp, tr("发送 · Enter"))
                                };
                                el.child(
                                    icon_button("ai-send", icon, tip)
                                        .rounded_full()
                                        .primary()
                                        .disabled(!can_send)
                                        .when_some(provider_hint, |button, hint| {
                                            button.tooltip(hint)
                                        })
                                        .on_click(cx.listener(|workspace, _, window, cx| {
                                            workspace.send_ai_message(window, cx)
                                        })),
                                )
                            }),
                    ),
            )
            .into_any_element()
    }
}

fn permission_capsule_label(mode: AiPolicyMode) -> &'static str {
    match mode {
        AiPolicyMode::ReadOnly => tr("只读"),
        AiPolicyMode::Strict => tr("严格"),
        AiPolicyMode::Standard => tr("标准"),
        AiPolicyMode::Open => tr("放开"),
    }
}

fn policy_short_label(mode: AiPolicyMode) -> &'static str {
    match mode {
        AiPolicyMode::ReadOnly => tr("只读问答"),
        AiPolicyMode::Strict => tr("严格代理"),
        AiPolicyMode::Standard => tr("标准代理"),
        AiPolicyMode::Open => tr("放开代理"),
    }
}

fn channel_short_label(ch: AiExecutionChannel, is_local: bool) -> &'static str {
    match ch {
        AiExecutionChannel::BackgroundSsh if is_local => tr("后台本地通道"),
        AiExecutionChannel::BackgroundSsh => tr("后台 SSH 通道"),
        AiExecutionChannel::ForegroundPty => tr("当前终端通道"),
    }
}
