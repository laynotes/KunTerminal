//! Airy composer dock with live `/` skill & `@` context autocomplete,
//! permission-only mode capsule, model picker, circular context progress ring,
//! and full-lifecycle Send / Stop button.
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button as NativeButton, ButtonVariants};
use gpui_kit::component::input::Textarea;
use gpui_kit::component::menu::{DropdownMenu, PopupMenuItem};
use gpui_kit::component::popover::Popover;
use gpui_kit::component::{Disableable, Icon, Sizable};
use gpui_kit::{
    Anchor, AnyElement, Context, FontWeight, KeyDownEvent, SharedString, Window, div, prelude::*,
    px,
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
    Button, enter_feedback, enter_floating_popover_above, icon_button, small_icon_button,
    toggle_button,
};

impl AiPanel {
    pub(super) fn sync_ai_autocomplete(&mut self, cx: &Context<Self>) {
        let raw = self.copilot.input.read(cx).value().to_string();
        if raw.starts_with('/') && !raw.contains(char::is_whitespace) {
            if self.copilot.autocomplete != Some(AutocompleteKind::Slash) {
                self.copilot.autocomplete = Some(AutocompleteKind::Slash);
                self.copilot.autocomplete_index = 0;
            }
        } else if let Some(at_pos) = raw.rfind('@')
            && (at_pos == 0
                || raw[..at_pos]
                    .chars()
                    .last()
                    .is_some_and(char::is_whitespace))
            && !raw[at_pos + 1..].contains(char::is_whitespace)
        {
            if self.copilot.autocomplete != Some(AutocompleteKind::At) {
                self.copilot.autocomplete = Some(AutocompleteKind::At);
                self.copilot.autocomplete_index = 0;
            }
        } else {
            self.copilot.autocomplete = None;
            self.copilot.autocomplete_index = 0;
        }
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
                    .take(6)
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
                    if entries.len() >= 8 {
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
                for doc in knowledge_docs.iter().take(20) {
                    let Some(title) = doc["title"].as_str().filter(|s| !s.trim().is_empty()) else {
                        continue;
                    };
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
                    .take(7)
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
        match action {
            AutocompleteAction::Skill { id } => {
                self.copilot.skill = Some(id);
                if current.starts_with('/') && !current.contains(char::is_whitespace) {
                    self.copilot
                        .input
                        .update(cx, |inp, cx| inp.set_value("", window, cx));
                }
            }
            AutocompleteAction::Context { chip } => {
                if !self.copilot.context_chips.iter().any(|c| c.id == chip.id) {
                    self.copilot.context_chips.push(chip);
                }
                if let Some(idx) = current.rfind('@') {
                    let trimmed = current[..idx].trim_end().to_owned();
                    self.copilot
                        .input
                        .update(cx, |inp, cx| inp.set_value(trimmed, window, cx));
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
                if let Some(idx) = current.rfind('@') {
                    let trimmed = current[..idx].trim_end().to_owned();
                    self.copilot
                        .input
                        .update(cx, |inp, cx| inp.set_value(trimmed, window, cx));
                }
            }
        }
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
            && !input_value.trim().is_empty()
            && state.pending_action.is_none();

        let provider_menu = state
            .model_picker
            .render(&self.app, theme, running, width, cx);

        let plus_menu = icon_button("ai-plus", IconName::Plus, tr("添加附件或技能"))
            .disabled(running)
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
        let cur_priv = state.allow_privilege_escalation;
        let cur_prod_guard = state.production_guard;
        let mode_label = permission_capsule_label(cur_policy);
        let mode_tooltip = format!(
            "{} · {}（{}）",
            policy_short_label(cur_policy),
            channel_short_label(cur_channel),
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
            .content(move |_, _, cx| {
                let t = &shield_theme;
                let modes = [
                    (AiPolicyMode::ReadOnly, tr("只读问答")),
                    (AiPolicyMode::Strict, tr("严格代理")),
                    (AiPolicyMode::Standard, tr("标准代理")),
                    (AiPolicyMode::Open, tr("放开代理")),
                ];
                let pop_w = px((width - 24.0).clamp(276.0, 360.0));
                let card = div()
                    .w(pop_w)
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
                            .text_xs()
                            .font_weight(FontWeight::BOLD)
                            .text_color(t.secondary_text())
                            .child(tr("执行模式与通道（复用 MCP 内核）")),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap(px(5.0))
                            .children(modes.into_iter().map(|(mode, label)| {
                                let ws = shield_ws.clone();
                                toggle_button(
                                    SharedString::from(format!("ai-mode-{mode:?}")),
                                    label,
                                    cur_policy == mode,
                                    t,
                                )
                                .on_click(move |_, _, cx| {
                                    let _ = ws.update(cx, |v, cx| {
                                        v.copilot.policy_mode = mode;
                                        cx.notify();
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
                                        tr("后台 SSH / SFTP 通道（推荐）"),
                                        tr("独立通道执行命令、读写文件与安全提权，不污染前台终端"),
                                    ),
                                    (
                                        AiExecutionChannel::ForegroundPty,
                                        tr("当前前台终端通道（PTY）"),
                                        tr("复用当前终端目录与环境变量，命令直接在终端可见"),
                                    ),
                                ]
                                .into_iter()
                                .map(|(ch, label, desc)| {
                                    let ws = shield_ws.clone();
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
                                                v.copilot.channel = ch;
                                                cx.notify();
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
                            .child(div().text_xs().child(tr("允许请求已保存的自主提权动作")))
                            .child(
                                toggle_button(
                                    "ai-toggle-priv",
                                    if cur_priv { tr("已开启") } else { tr("已关闭") },
                                    cur_priv,
                                    t,
                                )
                                .on_click({
                                    let ws = shield_ws.clone();
                                    move |_, _, cx| {
                                        let _ = ws.update(cx, |v, cx| {
                                            v.copilot.allow_privilege_escalation =
                                                !v.copilot.allow_privilege_escalation;
                                            cx.notify();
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
                            .child(div().text_xs().child(tr("生产主机变更 / 提权强制确认")))
                            .child(
                                toggle_button(
                                    "ai-toggle-prod",
                                    if cur_prod_guard {
                                        tr("已开启")
                                    } else {
                                        tr("已关闭")
                                    },
                                    cur_prod_guard,
                                    t,
                                )
                                .on_click({
                                    let ws = shield_ws.clone();
                                    move |_, _, cx| {
                                        let _ = ws.update(cx, |v, cx| {
                                            v.copilot.production_guard =
                                                !v.copilot.production_guard;
                                            cx.notify();
                                        });
                                    }
                                }),
                            ),
                    );
                enter_floating_popover_above(card, "ai-shield-popover-card", cx)
            });

        let default_switch_summary = switches
            .first()
            .map(|s| format!("{} ({})", s.name, s.strategy_display));
        let context_popover = render_context_popover(
            &state.turns,
            state.include_terminal,
            state.include_memory,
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
            .capture_key_down(cx.listener(move |ws, e: &KeyDownEvent, window, cx| {
                let Some(_kind) = ws.copilot.autocomplete else {
                    return;
                };
                if auto_entries_for_keys.is_empty() {
                    if e.keystroke.key == "escape" {
                        ws.copilot.autocomplete = None;
                        cx.stop_propagation();
                        cx.notify();
                    }
                    return;
                }
                match e.keystroke.key.as_str() {
                    "down" => {
                        ws.copilot.autocomplete_index =
                            (ws.copilot.autocomplete_index + 1) % auto_entries_for_keys.len();
                        cx.stop_propagation();
                        cx.notify();
                    }
                    "up" => {
                        ws.copilot.autocomplete_index = (ws.copilot.autocomplete_index
                            + auto_entries_for_keys.len()
                            - 1)
                            % auto_entries_for_keys.len();
                        cx.stop_propagation();
                        cx.notify();
                    }
                    "tab" | "enter" if !e.keystroke.modifiers.shift => {
                        let idx = ws
                            .copilot
                            .autocomplete_index
                            .min(auto_entries_for_keys.len() - 1);
                        let action = auto_entries_for_keys[idx].action.clone();
                        ws.apply_autocomplete(action, window, cx);
                        cx.stop_propagation();
                    }
                    "escape" => {
                        ws.copilot.autocomplete = None;
                        ws.copilot.autocomplete_index = 0;
                        cx.stop_propagation();
                        cx.notify();
                    }
                    _ => {}
                }
            }))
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
                        .children(auto_entries.into_iter().enumerate().map(|(i, entry)| {
                            let action = entry.action;
                            let sel = i == selected_idx;
                            div()
                                .id(("ai-auto-item", i))
                                .px(px(7.0))
                                .py(px(5.0))
                                .rounded(px(6.0))
                                .cursor_pointer()
                                .when(sel, |s| s.bg(theme.primary_soft))
                                .hover(|s| s.bg(theme.primary_soft))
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
                    .child(
                        Textarea::new(&state.input)
                            .appearance(false)
                            .aria_label(tr("AI 消息"))
                            .text_size(px(13.0)),
                    )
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
                            .child(if running {
                                icon_button("ai-stop", IconName::Square, tr("停止当前任务"))
                                    .rounded_full()
                                    .danger()
                                    .on_click(cx.listener(|workspace, _, _, cx| {
                                        workspace.abort_active_turn(cx);
                                    }))
                            } else {
                                icon_button("ai-send", IconName::ArrowUp, tr("发送 · Enter"))
                                    .rounded_full()
                                    .primary()
                                    .disabled(!can_send)
                                    .when_some(provider_hint, |button, hint| button.tooltip(hint))
                                    .on_click(cx.listener(|workspace, _, window, cx| {
                                        workspace.send_ai_message(window, cx)
                                    }))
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

fn channel_short_label(ch: AiExecutionChannel) -> &'static str {
    match ch {
        AiExecutionChannel::BackgroundSsh => tr("后台 SSH 通道"),
        AiExecutionChannel::ForegroundPty => tr("当前终端通道"),
    }
}
