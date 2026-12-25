//! Context estimates for the next request and the provider's latest usage.
mod budget;

use std::f32::consts::{FRAC_PI_2, TAU};

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button as NativeButton, ButtonVariants};
use gpui_kit::component::popover::Popover;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{Disableable, Sizable};
use gpui_kit::{
    Anchor, AnyElement, App, Context, FontWeight, PathBuilder, canvas, div, point, prelude::*, px,
};
use kun_core::ai::{AiExecutionChannel, AiPolicyMode, TokenUsage};
use kun_proto::AiContextSettings;
use uuid::Uuid;

use super::AiPanel;
use super::model::{ContextChipKind, Turn, estimate_history};
use crate::app::ai_settings::{AiProviders, context_settings};
use crate::i18n::tr;
use crate::theme::KunTheme;
use crate::views::controls::{Button, enter_floating_popover_above, small_icon_button};
pub(super) use budget::{Budget, Costs, message_tokens};
use budget::{WindowSource, text_tokens};

fn t(zh: &'static str, en: &'static str) -> &'static str {
    if crate::i18n::english() { en } else { zh }
}

// Use the raw model ID for overrides, even if a local CLI displays a separate
// human-readable label. Its discovered default is used only if none was selected.
pub(super) fn model_name(cx: &App) -> String {
    cx.try_global::<AiProviders>()
        .map(AiProviders::context_model_name)
        .unwrap_or_default()
}

pub(super) fn tool_budget(cx: &App) -> usize {
    Budget::new(&model_name(cx), &context_settings(cx)).tool_chars
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum UsageLevel {
    Normal,
    Warn,
    Danger,
}

struct ContextUsage {
    costs: Costs,
    ratio: f32,
    level: UsageLevel,
    measured: Option<TokenUsage>,
    can_compact: bool,
}

impl ContextUsage {
    fn estimate(
        turns: &[Turn],
        active: Option<Uuid>,
        budget: Budget,
        settings: &AiContextSettings,
        base: Costs,
    ) -> Self {
        let (costs, can_compact) = estimate_history(turns, active, budget, settings, base);
        let ratio = costs.total() as f32 / budget.window as f32;
        let level = if ratio >= 0.85 {
            UsageLevel::Danger
        } else if ratio >= 0.65 {
            UsageLevel::Warn
        } else {
            UsageLevel::Normal
        };
        let measured = turns.iter().rev().find_map(|turn| {
            turn.last_usage
                .filter(|u| u.prompt_tokens != 0 || u.completion_tokens != 0 || u.total_tokens != 0)
        });
        Self {
            costs,
            ratio,
            level,
            measured,
            can_compact,
        }
    }

    fn percent(&self) -> String {
        let percent = self.ratio * 100.;
        if percent > 0. && percent < 0.1 {
            "<0.1%".into()
        } else {
            format!("{percent:.1}%")
        }
    }
}

fn count(n: u64) -> String {
    let raw = n.to_string();
    let mut label = String::new();
    for (i, ch) in raw.chars().enumerate() {
        if i != 0 && (raw.len() - i).is_multiple_of(3) {
            label.push(',');
        }
        label.push(ch);
    }
    label
}

fn window_label(n: u64) -> String {
    if n.is_multiple_of(1_000_000) {
        format!("{}M", n / 1_000_000)
    } else if n.is_multiple_of(1_000) {
        format!("{}k", n / 1_000)
    } else {
        count(n)
    }
}

// Count the outgoing payload, not every archived turn, old attachment, or
// chunk of a partially streamed answer. Never put raw input into a tooltip.
fn estimate_panel(
    panel: &AiPanel,
    settings: &AiContextSettings,
    budget: Budget,
    host_memory: Option<&serde_json::Value>,
    cx: &App,
) -> ContextUsage {
    let state = &panel.copilot;
    let exec = state.executions.get(&state.active_scope);
    let active = exec.and_then(|e| state.turns.iter().find(|turn| turn.id == e.turn_id));
    let policy = exec.map(|e| e.policy).unwrap_or_else(|| state.into());
    let channel = active.map_or(state.channel, |turn| turn.channel);
    let ssh = channel == AiExecutionChannel::BackgroundSsh && panel.host.connection_id.is_some();
    let pane = match exec {
        Some(exec) => exec.terminal.as_ref().and_then(|target| target.resolve(cx)),
        None => panel.focused_pane_entity(),
    };
    let has_chip = |kind| state.context_chips.iter().any(|chip| chip.kind == kind);
    let terminal = policy.include_terminal
        || active.map_or_else(
            || has_chip(ContextChipKind::TerminalTail),
            |turn| turn.force_terminal_tail,
        );
    let mut environment = pane.as_ref().filter(|_| terminal).map_or(0, |pane| {
        text_tokens(&pane.read(cx).ai_context_lines(settings.terminal_lines))
    });
    let mut context = String::new();
    if let Some(cwd) = exec.and_then(|e| e.local_cwd.as_ref()) {
        cwd.append_context(&mut context);
    }
    let references = if let Some(turn) = active {
        for file in turn.files() {
            file.append_to(&mut context);
        }
        &turn.knowledge_refs
    } else {
        if let Some(file) = panel.current_file_context() {
            file.append_to(&mut context);
        }
        if let Some(snippet) = &state.attached_snippet {
            environment += text_tokens(snippet);
        }
        if (state.include_memory || has_chip(ContextChipKind::HostMemory))
            && let Some(memory) = host_memory
        {
            for key in ["os", "notes"] {
                if let Some(text) = memory["facts"][key].as_str() {
                    environment += text_tokens(text);
                }
            }
        }
        for quote in &state.quotes {
            environment += text_tokens(quote) + 2;
        }
        &state.manual_knowledge_refs
    };
    environment += text_tokens(&context);
    for reference in references.iter().filter(|item| !item.ignored) {
        environment += text_tokens(&reference.content) + text_tokens(&reference.title) + 6;
    }
    let tools = policy.mode != AiPolicyMode::ReadOnly && (ssh || pane.is_some());
    let draft = state.input.read(cx).value();
    let base = Costs::new(
        if tools { 380 } else { 45 },
        tools,
        ssh,
        policy.allow_privilege,
        if active.is_none() { draft.trim() } else { "" },
        active.map_or(state.attachments.len(), |turn| turn.images.len()),
        environment,
    );
    ContextUsage::estimate(
        &state.turns,
        active.map(|turn| turn.id),
        budget,
        settings,
        base,
    )
}

fn ring_element(ratio: f32, level: UsageLevel, theme: &KunTheme) -> impl IntoElement + use<> {
    let track = theme.line;
    let active = match level {
        UsageLevel::Danger => theme.danger,
        UsageLevel::Warn => theme.warning,
        UsageLevel::Normal => theme.accent_text(),
    };
    let clamped = ratio.clamp(0., 1.);
    canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            let cx = f32::from(bounds.origin.x + bounds.size.width * 0.5);
            let cy = f32::from(bounds.origin.y + bounds.size.height * 0.5);
            let radius =
                (f32::from(bounds.size.width.min(bounds.size.height)) * 0.5 - 2.0).max(4.0);
            let segments = 40usize;

            let mut bg = PathBuilder::stroke(px(2.2));
            for i in 0..=segments {
                let angle = (i as f32 / segments as f32) * TAU - FRAC_PI_2;
                let p = point(px(cx + radius * angle.cos()), px(cy + radius * angle.sin()));
                if i == 0 {
                    bg.move_to(p);
                } else {
                    bg.line_to(p);
                }
            }
            if let Ok(path) = bg.build() {
                window.paint_path(path, track);
            }

            if clamped > 0.0 {
                let arc_steps = ((segments as f32 * clamped).ceil() as usize).max(2);
                let mut fg = PathBuilder::stroke(px(2.2));
                for i in 0..=arc_steps {
                    let frac = (i as f32 / arc_steps as f32) * clamped;
                    let angle = frac * TAU - FRAC_PI_2;
                    let p = point(px(cx + radius * angle.cos()), px(cy + radius * angle.sin()));
                    if i == 0 {
                        fg.move_to(p);
                    } else {
                        fg.line_to(p);
                    }
                }
                if let Ok(path) = fg.build() {
                    window.paint_path(path, active);
                }
            }
        },
    )
    .size(px(18.0))
    .flex_shrink_0()
}

#[allow(clippy::too_many_arguments)]
pub(super) fn render_context_popover(
    panel: &AiPanel,
    include_terminal: bool,
    include_memory: bool,
    host_memory: Option<&serde_json::Value>,
    default_switch_summary: Option<String>,
    drawer_width: f32,
    theme: &KunTheme,
    cx: &Context<AiPanel>,
) -> AnyElement {
    let settings = context_settings(cx);
    let model = model_name(cx);
    let budget = Budget::new(&model, &settings);
    let info = estimate_panel(panel, &settings, budget, host_memory, cx);
    let source = match budget.source {
        WindowSource::Override => t("手动指定", "Manual"),
        WindowSource::Model => t("按模型识别", "Detected by model"),
        WindowSource::Estimate => t("估算窗口", "Estimated window"),
    };
    let model = if model.is_empty() {
        t("未识别模型", "Unknown model").to_owned()
    } else {
        model
    };
    let heading = t("预计上下文", "Estimated context");
    let summary = format!(
        "{} / {} ({})",
        count(info.costs.total()),
        window_label(budget.window),
        info.percent()
    );
    let tooltip = format!("{heading}  {summary}\n{model} · {source}");
    let bar_color = match info.level {
        UsageLevel::Danger => theme.danger,
        UsageLevel::Warn => theme.warning,
        UsageLevel::Normal => theme.primary,
    };
    let stat_color = match info.level {
        UsageLevel::Danger => theme.error_text(),
        UsageLevel::Warn => theme.warning_text(),
        UsageLevel::Normal => theme.text,
    };
    let pop_w = (drawer_width - 24.).clamp(278., 356.);
    let bar_width = (pop_w - 30.) * info.ratio.min(1.);
    let theme = theme.clone();
    let ws = cx.weak_entity();
    let app = panel.app.clone();
    let ring_trigger = Button::new(
        NativeButton::new("ai-context-ring")
            .xsmall()
            .w(px(28.))
            .h(px(28.))
            .rounded(px(6.))
            .accessibility_label(tooltip.clone())
            .child(ring_element(info.ratio, info.level, &theme)),
    )
    .ghost()
    .tooltip(tooltip);
    Popover::new("ai-context-popover")
        .appearance(false)
        .anchor(Anchor::BottomRight)
        .offset(px(8.))
        .trigger(ring_trigger)
        .content(move |_, window, cx| {
            let row = || {
                div()
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(6.))
            };
            let rule = || div().flex_shrink_0().h(px(1.)).bg(theme.line_soft);
            let caption = || div().text_size(px(11.)).text_color(theme.secondary_text());
            let mut card = div()
                .id("ai-context-body")
                .w(px(pop_w))
                .max_h((window.viewport_size().height - px(60.)).max(px(150.)))
                .overflow_y_scroll()
                .px(px(14.))
                .py(px(12.))
                .rounded(px(11.))
                .bg(theme.surface)
                .border_1()
                .border_color(theme.line_soft)
                .shadow_lg()
                .flex()
                .flex_col()
                .gap(px(8.))
                .text_color(theme.text)
                .child(
                    row()
                        .flex_wrap()
                        .child(
                            div()
                                .text_size(px(13.))
                                .font_weight(FontWeight::BOLD)
                                .child(heading),
                        )
                        .child(
                            div()
                                .text_xs()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(stat_color)
                                .child(summary.clone()),
                        ),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .w_full()
                        .h(px(6.))
                        .rounded_full()
                        .bg(theme.line_soft)
                        .overflow_hidden()
                        .child(div().h_full().w(px(bar_width)).rounded_full().bg(bar_color)),
                )
                .child(
                    row()
                        .child(caption().min_w_0().flex_1().truncate().child(model.clone()))
                        .child(caption().flex_shrink_0().child(source)),
                );
            for (label, value) in [
                (tr("系统"), info.costs.system),
                (tr("对话"), info.costs.chat),
                (tr("工具输出"), info.costs.tools),
                (
                    t("终端、记忆与引用", "Terminal, memory & references"),
                    info.costs.environment,
                ),
            ] {
                card = card.child(
                    row().child(caption().child(label)).child(
                        div()
                            .text_size(px(11.))
                            .font_family("monospace")
                            .child(count(value)),
                    ),
                );
            }
            if let Some(usage) = info.measured {
                let total = if usage.total_tokens > 0 {
                    usage.total_tokens
                } else {
                    usage.prompt_tokens.saturating_add(usage.completion_tokens)
                };
                card = card.child(
                    row()
                        .flex_wrap()
                        .child(
                            caption()
                                .child(t("上次响应实测（含输出）", "Last response incl. output")),
                        )
                        .child(caption().child(format!("{} tokens", count(total)))),
                );
            }
            let lines = settings.terminal_lines;
            let terminal_label = if crate::i18n::english() {
                format!("Include last {lines} terminal lines")
            } else {
                format!("附带终端最近 {lines} 行输出")
            };
            let memory_label = tr("自动注入当前主机记忆");
            let tools = count(budget.tool_chars as u64);
            let turns = budget.history_turns;
            let limits = if crate::i18n::english() {
                format!("{tools} tool characters per turn · {turns} past turns")
            } else {
                format!("每轮工具预算 {tools} 字符 · 携带最近 {turns} 轮")
            };
            let compression = if settings.auto_compact {
                if crate::i18n::english() {
                    format!("Auto-compact at {}%", settings.compact_percent)
                } else {
                    format!("达到 {}% 自动压缩", settings.compact_percent)
                }
            } else {
                t("自动压缩已关闭", "Auto-compaction off").to_owned()
            };
            let card = card
                .child(rule())
                .child(
                    row()
                        .child(div().min_w_0().text_xs().child(terminal_label.clone()))
                        .child(
                            Switch::new("ai-ctx-term")
                                .small()
                                .flex_shrink_0()
                                .accessibility_label(terminal_label)
                                .checked(include_terminal)
                                .on_change({
                                    let ws = ws.clone();
                                    move |checked, _, cx| {
                                        let _ = ws.update(cx, |v, cx| {
                                            v.copilot.include_terminal = *checked;
                                            cx.notify();
                                        });
                                    }
                                }),
                        ),
                )
                .child(
                    row()
                        .child(div().min_w_0().text_xs().child(memory_label))
                        .child(
                            Switch::new("ai-ctx-mem")
                                .small()
                                .flex_shrink_0()
                                .accessibility_label(memory_label)
                                .checked(include_memory)
                                .on_change({
                                    let ws = ws.clone();
                                    move |checked, _, cx| {
                                        let _ = ws.update(cx, |v, cx| {
                                            v.copilot.include_memory = *checked;
                                            cx.notify();
                                        });
                                    }
                                }),
                        ),
                )
                .when_some(default_switch_summary.clone(), |el, sw| {
                    el.child(caption().child(format!("{} · {sw}", tr("默认提权动作"))))
                })
                .child(rule())
                .child(caption().child(limits))
                .child(
                    row().flex_wrap().child(caption().child(compression)).child(
                        small_icon_button("ai-compact", IconName::Shrink, tr("压缩历史上下文"))
                            .disabled(!info.can_compact)
                            .on_click({
                                let ws = ws.clone();
                                move |_, _, cx| {
                                    let _ = ws.update(cx, |v, cx| v.compact_ai_history(cx));
                                }
                            }),
                    ),
                )
                .when(!settings.preserve_outputs, |el| {
                    el.child(caption().text_color(theme.warning_text()).child(t(
                        "压缩后仅保留工具输出摘要",
                        "Compaction keeps only tool summaries",
                    )))
                })
                .child(
                    row().child(
                        small_icon_button(
                            "ai-context-settings",
                            IconName::Settings,
                            t("上下文与会话设置", "Context & chat settings"),
                        )
                        .ghost()
                        .text_color(theme.accent_text())
                        .on_click({
                            let app = app.clone();
                            move |_, window, cx| {
                                let _ = app
                                    .update(cx, |app, cx| app.open_ai_context_settings(window, cx));
                            }
                        }),
                    ),
                );
            enter_floating_popover_above(card, "ai-context-popover-card", cx)
        })
        .into_any_element()
}

pub(in crate::terminal_workspace::ai) fn fallback_window_for_model(
    model: &str,
    settings: &AiContextSettings,
) -> u64 {
    let mut base = settings.clone();
    base.model_windows.clear();
    Budget::new(model, &base).window
}

#[cfg(test)]
mod tests;
