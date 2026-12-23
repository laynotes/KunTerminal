//! Model context window estimation, dynamic circular progress ring, and context popover.
use std::f32::consts::{FRAC_PI_2, TAU};

use gpui_kit::component::button::{Button as NativeButton, ButtonVariants};
use gpui_kit::component::popover::Popover;
use gpui_kit::component::{Disableable, Sizable};
use gpui_kit::{
    Anchor, AnyElement, Context, FontWeight, PathBuilder, canvas, div, point, prelude::*, px,
};

use super::AiPanel;
use super::model::{Turn, TurnStep};
use crate::app::ai_settings::AiProviders;
use crate::i18n::tr;
use crate::theme::KunTheme;
use crate::views::controls::{Button, compact_button, enter_floating_popover_above, toggle_button};

const SYSTEM_BASELINE_TOKENS: u64 = 4_200;
const TERMINAL_CONTEXT_TOKENS: u64 = 2_800;
const HOST_MEMORY_TOKENS: u64 = 1_100;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum UsageLevel {
    Normal,
    Warn,
    Danger,
}

#[derive(Clone, Debug)]
pub(super) struct ContextUsage {
    pub used: u64,
    pub window_label: &'static str,
    pub pct: u8,
    pub level: UsageLevel,
    pub measured: bool,
    pub system_tokens: u64,
    pub chat_tokens: u64,
    pub tool_tokens: u64,
    pub env_tokens: u64,
    pub can_compact: bool,
    pub model_label: String,
}

pub(super) fn model_context_window(model_name: &str) -> (u64, &'static str) {
    let lower = model_name.to_ascii_lowercase();
    if lower.contains("gemini") {
        (1_000_000, "1M")
    } else if lower.contains("gpt-5")
        || lower.contains("gpt-4.1")
        || lower.contains("gpt-4-1")
    {
        (400_000, "400k")
    } else if lower.contains("claude")
        || lower.contains("sonnet")
        || lower.contains("opus")
        || lower.contains("haiku")
        || lower.starts_with("o1")
        || lower.starts_with("o3")
        || lower.starts_with("o4")
    {
        (200_000, "200k")
    } else {
        (128_000, "128k")
    }
}

pub(super) fn format_tokens(n: u64) -> String {
    if n >= 1_000_000 {
        if n.is_multiple_of(1_000_000) {
            format!("{}M", n / 1_000_000)
        } else {
            format!("{:.1}M", n as f64 / 1_000_000.0)
        }
    } else if n >= 1_000 {
        let k = n as f64 / 1_000.0;
        if k >= 100.0 {
            format!("{k:.0}k")
        } else {
            format!("{k:.1}k")
        }
    } else {
        n.to_string()
    }
}

pub(super) fn estimate_text_tokens(text: &str) -> u64 {
    if text.is_empty() {
        return 0;
    }
    let mut cjk = 0u64;
    let mut other = 0u64;
    for ch in text.chars() {
        if ch as u32 > 0x7f {
            cjk += 1;
        } else {
            other += 1;
        }
    }
    ((cjk as f64 * 1.15) + (other as f64 * 0.34)).round() as u64
}

pub(super) fn estimate_context_usage(
    turns: &[Turn],
    include_terminal: bool,
    include_memory: bool,
    model_name: &str,
) -> ContextUsage {
    let (window_tokens, window_label) = model_context_window(model_name);
    let system_tokens = SYSTEM_BASELINE_TOKENS;
    let mut chat_tokens = 0u64;
    let mut tool_tokens = 0u64;
    let mut ref_tokens = 0u64;
    let mut measured_total: Option<u64> = None;

    for turn in turns {
        chat_tokens += estimate_text_tokens(&turn.user_prompt) + 60;
        if let Some(snippet) = &turn.attached_snippet {
            chat_tokens += estimate_text_tokens(snippet);
        }
        if let Some(answer) = &turn.final_answer {
            chat_tokens += estimate_text_tokens(answer) + 60;
        }
        if !turn.streaming_text.is_empty() {
            chat_tokens += estimate_text_tokens(&turn.streaming_text);
        }
        for step in &turn.steps {
            match step {
                TurnStep::Thought { text, .. } => {
                    chat_tokens += estimate_text_tokens(text) + 20;
                }
                TurnStep::Tool(run) => {
                    tool_tokens += estimate_text_tokens(&run.command_or_target)
                        + estimate_text_tokens(&run.output)
                        + 90;
                }
            }
        }
        if let Some(plan) = &turn.inline_plan {
            for step in &plan.steps {
                tool_tokens += estimate_text_tokens(&step.proposal.command)
                    + step.result.as_deref().map(estimate_text_tokens).unwrap_or(0)
                    + 50;
            }
        }
        for r in &turn.knowledge_refs {
            if !r.ignored {
                ref_tokens += estimate_text_tokens(&r.content).min(800) + 120;
            }
        }
        if let Some(usage) = turn.last_usage
            && usage.total_tokens > 0
        {
            measured_total = Some(usage.total_tokens);
        }
    }

    let term_tokens = if include_terminal {
        TERMINAL_CONTEXT_TOKENS
    } else {
        0
    };
    let mem_tokens = if include_memory {
        HOST_MEMORY_TOKENS
    } else {
        0
    };
    let env_tokens = term_tokens + mem_tokens + ref_tokens;
    let estimated_sum = system_tokens + chat_tokens + tool_tokens + env_tokens;
    let (used, measured) = match measured_total {
        Some(real) => (real.max(estimated_sum / 2).min(window_tokens), true),
        None => (estimated_sum.min(window_tokens), false),
    };
    let pct = ((used as f64 / window_tokens.max(1) as f64) * 100.0)
        .round()
        .clamp(0.0, 100.0) as u8;
    let level = if pct >= 85 {
        UsageLevel::Danger
    } else if pct >= 65 {
        UsageLevel::Warn
    } else {
        UsageLevel::Normal
    };
    let can_compact = turns.iter().any(Turn::first_compactable_tool);

    ContextUsage {
        used,
        window_label,
        pct,
        level,
        measured,
        system_tokens,
        chat_tokens,
        tool_tokens,
        env_tokens,
        can_compact,
        model_label: model_name.to_owned(),
    }
}

fn ring_element(pct: u8, level: UsageLevel, theme: &KunTheme) -> impl IntoElement + use<> {
    let track = theme.line;
    let active = match level {
        UsageLevel::Danger => theme.danger,
        UsageLevel::Warn => theme.warning,
        UsageLevel::Normal => theme.accent_text(),
    };
    let clamped = if pct > 0 {
        (pct as f32).clamp(4.0, 100.0) / 100.0
    } else {
        0.0
    };
    canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            let cx = f32::from(bounds.origin.x + bounds.size.width * 0.5);
            let cy = f32::from(bounds.origin.y + bounds.size.height * 0.5);
            let radius = (f32::from(bounds.size.width.min(bounds.size.height)) * 0.5 - 2.0).max(4.0);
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

pub(super) fn render_context_popover(
    turns: &[Turn],
    include_terminal: bool,
    include_memory: bool,
    default_switch_summary: Option<String>,
    drawer_width: f32,
    theme: &KunTheme,
    cx: &Context<AiPanel>,
) -> AnyElement {
    let model_name = {
        let providers = cx.global::<AiProviders>();
        let raw = if providers.using_openai() {
            providers.current.openai_model.trim()
        } else {
            providers.current.local_model.trim()
        };
        if raw.is_empty() {
            providers.label()
        } else {
            raw.to_owned()
        }
    };
    let info = estimate_context_usage(turns, include_terminal, include_memory, &model_name);
    let tooltip = format!(
        "{} {} / {} ({}%)",
        tr("上下文"),
        format_tokens(info.used),
        info.window_label,
        info.pct
    );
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
    let bar_ratio = if info.used > 0 {
        (info.pct as f32 / 100.0).clamp(0.02, 1.0)
    } else {
        0.0
    };
    let ctx_theme = theme.clone();
    let ctx_ws = cx.weak_entity();
    let pop_w = (drawer_width - 24.0).clamp(268.0, 348.0);
    let bar_fill_w = ((pop_w - 28.0) * bar_ratio).max(0.0);

    let ring_trigger = Button::new(
        NativeButton::new("ai-context-ring")
            .xsmall()
            .w(px(28.0))
            .h(px(28.0))
            .rounded(px(6.0))
            .accessibility_label(tooltip.clone())
            .child(ring_element(info.pct, info.level, theme)),
    )
    .ghost()
    .tooltip(tooltip);
    Popover::new("ai-context-popover")
        .appearance(false)
        .anchor(Anchor::BottomRight)
        .offset(px(8.0))
        .trigger(ring_trigger)
        .content(move |_, _, cx| {
            let t = &ctx_theme;
            let meta_note = if info.measured {
                tr("根据上一次响应实测值")
            } else {
                tr("根据上一次响应的估算值")
            };
            let card = div()
                .w(px(pop_w))
                .px(px(14.0))
                .py(px(12.0))
                .rounded(px(11.0))
                .bg(t.surface)
                .border_1()
                .border_color(t.line)
                .shadow_lg()
                .flex()
                .flex_col()
                .gap(px(10.0))
                .child(
                    div()
                        .flex_shrink_0()
                        .flex()
                        .items_baseline()
                        .justify_between()
                        .gap(px(8.0))
                        .child(
                            div()
                                .text_size(px(13.0))
                                .font_weight(FontWeight::BOLD)
                                .text_color(t.text)
                                .child(tr("上下文")),
                        )
                        .child(
                            div()
                                .text_xs()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(stat_color)
                                .child(format!(
                                    "{} / {} ({}%)",
                                    format_tokens(info.used),
                                    info.window_label,
                                    info.pct
                                )),
                        ),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .w_full()
                        .h(px(7.0))
                        .rounded_full()
                        .bg(t.line_soft)
                        .overflow_hidden()
                        .when(bar_ratio > 0.0, |track| {
                            track.child(
                                div()
                                    .h_full()
                                    .w(px(bar_fill_w))
                                    .rounded_full()
                                    .bg(bar_color),
                            )
                        }),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .flex()
                        .flex_col()
                        .gap(px(3.0))
                        .child(
                            div()
                                .text_size(px(11.0))
                                .text_color(t.secondary_text())
                                .child(format!("{meta_note} · {}", info.model_label)),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_wrap()
                                .gap(px(8.0))
                                .text_size(px(10.5))
                                .text_color(t.secondary_text())
                                .child(format!("{} {}", tr("系统"), format_tokens(info.system_tokens)))
                                .child(format!("{} {}", tr("对话"), format_tokens(info.chat_tokens)))
                                .child(format!(
                                    "{} {}",
                                    tr("工具输出"),
                                    format_tokens(info.tool_tokens)
                                ))
                                .child(format!(
                                    "{} {}",
                                    tr("终端/记忆"),
                                    format_tokens(info.env_tokens)
                                )),
                        ),
                )
                .child(div().flex_shrink_0().h(px(1.0)).bg(t.line_soft))
                .child(
                    div()
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .child(div().text_xs().child(tr("附带终端最近 120 行输出")))
                        .child(
                            toggle_button(
                                "ai-ctx-term",
                                if include_terminal {
                                    tr("开启")
                                } else {
                                    tr("关闭")
                                },
                                include_terminal,
                                t,
                            )
                            .on_click({
                                let ws = ctx_ws.clone();
                                move |_, _, cx| {
                                    let _ = ws.update(cx, |v, cx| {
                                        v.copilot.include_terminal = !v.copilot.include_terminal;
                                        cx.notify();
                                    });
                                }
                            }),
                        ),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .child(div().text_xs().child(tr("自动注入当前主机记忆")))
                        .child(
                            toggle_button(
                                "ai-ctx-mem",
                                if include_memory {
                                    tr("开启")
                                } else {
                                    tr("关闭")
                                },
                                include_memory,
                                t,
                            )
                            .on_click({
                                let ws = ctx_ws.clone();
                                move |_, _, cx| {
                                    let _ = ws.update(cx, |v, cx| {
                                        v.copilot.include_memory = !v.copilot.include_memory;
                                        cx.notify();
                                    });
                                }
                            }),
                        ),
                )
                .when_some(default_switch_summary.clone(), |el, sw| {
                    el.child(
                        div()
                            .flex_shrink_0()
                            .text_size(px(11.0))
                            .text_color(t.secondary_text())
                            .child(format!("{}：{sw}", tr("默认提权动作"))),
                    )
                })
                .child(
                    div()
                        .flex_shrink_0()
                        .pt(px(2.0))
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .child(
                            div()
                                .text_size(px(10.5))
                                .text_color(t.secondary_text())
                                .child(tr("单轮工具预算 24k 字符")),
                        )
                        .child(
                            compact_button(
                                "ai-compact",
                                if info.can_compact {
                                    tr("压缩历史上下文")
                                } else {
                                    tr("已压缩历史")
                                },
                            )
                            .disabled(!info.can_compact)
                            .on_click({
                                let ws = ctx_ws.clone();
                                move |_, _, cx| {
                                    let _ = ws.update(cx, |v, cx| v.compact_ai_history(cx));
                                }
                            }),
                        ),
                );
            enter_floating_popover_above(card, "ai-context-popover-card", cx)
        })
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terminal_workspace::ai::model::{ToolRun, ToolRunState};
    use kun_core::ai::AiExecutionChannel;
    use uuid::Uuid;

    #[test]
    fn context_usage_scales_across_models_and_drops_after_compaction() {
        let mut turn = Turn::new_user_turn(
            "对当前主机做一次只读健康体检".into(),
            None,
            vec![],
            None,
            None,
            vec![],
            AiExecutionChannel::BackgroundSsh,
        );
        turn.steps.push(TurnStep::Tool(ToolRun {
            info: Default::default(),
            native_call: None,
            id: Uuid::new_v4(),
            tool_name: "exec_command".into(),
            title: "日志".into(),
            command_or_target: "journalctl".into(),
            switched_user: None,
            state: ToolRunState::Succeeded,
            started_at: None,
            exit_code: Some(0),
            duration_ms: Some(200),
            output: "error line repeated\n".repeat(400),
            backup_path: None,
            expanded: false,
            compacted: false,
        }));
        let u_gpt5 = estimate_context_usage(&[turn.clone()], true, true, "gpt-5.4");
        let u_ds = estimate_context_usage(&[turn.clone()], true, true, "deepseek-chat");
        let u_gemini = estimate_context_usage(&[turn.clone()], true, true, "gemini-2.5-pro");
        assert_eq!(u_gpt5.window_label, "400k");
        assert_eq!(u_ds.window_label, "128k");
        assert_eq!(u_gemini.window_label, "1M");
        assert!(u_ds.pct > u_gpt5.pct);
        assert!(u_gpt5.pct >= u_gemini.pct);
        assert!(u_ds.can_compact);

        super::super::model::compact_turns_outputs(std::slice::from_mut(&mut turn));
        let after = estimate_context_usage(&[turn], true, true, "deepseek-chat");
        assert!(after.used < u_ds.used);
    }
}
