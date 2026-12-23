//! Per-turn tool limits, independent of provider credentials and channel policy.
use super::*;
use kun_proto::AiInvestigationSettings;

const PRESETS: [usize; 4] = [10, 20, 30, 50];

pub(super) struct InvestigationUi {
    pub(super) show_policy: bool,
    editing: bool,
    pub(super) custom: Entity<InputState>,
}

impl InvestigationUi {
    pub(super) fn new(window: &mut Window, cx: &mut Context<KunTerminalApp>) -> Self {
        let custom = cx.new(|cx| InputState::new(window, cx));
        crate::i18n::placeholder(&custom, "输入正整数", window, cx);
        cx.subscribe(&custom, |app, _, event: &InputEvent, cx| {
            if app.ai_settings.investigation.editing {
                match event {
                    InputEvent::PressEnter { .. } => app.apply_custom_limit(cx),
                    InputEvent::Change => {
                        app.ai_settings.message = None;
                        cx.notify();
                    }
                    _ => {}
                }
            }
        })
        .detach();
        cx.observe_window_activation(window, |app, window, cx| {
            if window.is_window_active() && app.ai_settings.show_audit {
                app.refresh_ai_channel();
                cx.notify();
            }
        })
        .detach();
        Self {
            show_policy: false,
            editing: false,
            custom,
        }
    }
}

impl KunTerminalApp {
    // Tool completions append audit rows on disk, including while the panel
    // is hidden. Refresh only this tab, preserving any provider editor draft.
    pub(in crate::app) fn refresh_ai_channel(&mut self) {
        if !self.ai_settings.show_audit {
            return;
        }
        let config = self.config_store.load_readonly();
        if config.warning.is_some() {
            return;
        }
        self.config_info.state.ai_audit_records = config.state.ai_audit_records;
        let next = config.state.settings.ai_investigation;
        let current = &mut self.config_info.state.settings.ai_investigation;
        if next.max_steps != current.max_steps {
            self.ai_settings.investigation.editing = false;
        }
        *current = next;
    }

    fn change_investigation(
        &mut self,
        edit: impl FnOnce(&mut AiInvestigationSettings),
        cx: &mut Context<Self>,
    ) {
        match self.config_store.update_ai_investigation(edit) {
            Ok(settings) => {
                self.config_info.state.settings.ai_investigation = settings;
                self.ai_settings.message = None;
            }
            Err(err) => self
                .ai_settings
                .show_result(AiFeedback::Error(err.to_string()), cx),
        }
        cx.notify();
    }

    fn edit_limit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.refresh_ai_channel();
        let limit = self.config_info.state.settings.ai_investigation.max_steps;
        self.ai_settings.investigation.editing = true;
        self.ai_settings
            .investigation
            .custom
            .update(cx, |input, cx| {
                input.set_value(limit.map(|n| n.to_string()).unwrap_or_default(), window, cx);
                input.focus(window, cx);
                input.select_all(window, cx);
            });
        cx.notify();
    }

    fn apply_custom_limit(&mut self, cx: &mut Context<Self>) {
        let raw = self.ai_settings.investigation.custom.read(cx).value();
        let Some(limit) = raw.trim().parse::<usize>().ok().filter(|n| *n > 0) else {
            self.ai_settings.show_result(
                AiFeedback::Error(tr("请输入大于零的整数步数。").to_owned()),
                cx,
            );
            cx.notify();
            return;
        };
        self.change_investigation(|s| s.max_steps = Some(limit), cx);
        if self.ai_settings.message.is_none() {
            self.ai_settings.investigation.editing = false;
        }
    }
}

pub(super) fn switch_view(app: &WeakEntity<KunTerminalApp>, show_policy: bool) -> Button {
    let (label, icon) = if show_policy {
        (tr("查看审批策略"), IconName::ShieldAlert)
    } else {
        (tr("返回排查设置"), IconName::ArrowLeft)
    };
    action_button(
        compact_button("ai-investigation-switch-view", label).icon(icon),
        app,
        move |app, _, cx| {
            app.ai_settings.investigation.show_policy = show_policy;
            app.ai_settings.message = None;
            cx.notify();
        },
    )
}

fn row(label: &'static str, theme: &KunTheme) -> gpui_kit::Div {
    div()
        .flex()
        .items_center()
        .flex_shrink_0()
        .gap(px(8.0))
        .child(
            div()
                .w(px(145.0))
                .flex_shrink_0()
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.text)
                .child(label),
        )
}

fn choices() -> gpui_kit::Div {
    div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(px(6.0))
}

fn numeric_choices(
    id: &'static str,
    values: &[usize],
    selected: Option<usize>,
    app: &WeakEntity<KunTerminalApp>,
    theme: &KunTheme,
    set: fn(&mut AiInvestigationSettings, usize),
) -> gpui_kit::Div {
    choices().children(values.iter().copied().map(|value| {
        action_button(
            toggle_button(
                SharedString::from(format!("ai-investigation-{id}-{value}")),
                value.to_string(),
                selected == Some(value),
                theme,
            )
            .min_w(px(42.0)),
            app,
            move |app, _, cx| {
                app.change_investigation(|s| set(s, value), cx);
            },
        )
    }))
}

pub(super) fn render(
    form: &InvestigationUi,
    settings: AiInvestigationSettings,
    app: &WeakEntity<KunTerminalApp>,
    theme: &KunTheme,
) -> AnyElement {
    let step_choices = if form.editing {
        choices()
            .child(
                div().w(px(144.0)).child(
                    Input::new(&form.custom)
                        .small()
                        .aria_label(tr("自定义步数")),
                ),
            )
            .child(action_button(
                compact_button("ai-investigation-apply", tr("应用")).primary(),
                app,
                |app, _, cx| {
                    app.apply_custom_limit(cx);
                },
            ))
            .child(action_button(
                compact_button("ai-investigation-cancel", tr("取消")),
                app,
                |app, _, cx| {
                    app.ai_settings.investigation.editing = false;
                    app.ai_settings.message = None;
                    cx.notify();
                },
            ))
    } else {
        let custom = settings.max_steps.filter(|value| !PRESETS.contains(value));
        let label = custom.map_or_else(
            || tr("自定义").to_owned(),
            |n| format!("{} · {n}", tr("自定义")),
        );
        numeric_choices("limit", &PRESETS, settings.max_steps, app, theme, |s, n| {
            s.max_steps = Some(n)
        })
        .child(action_button(
            toggle_button("ai-investigation-custom", label, custom.is_some(), theme),
            app,
            |app, window, cx| {
                app.edit_limit(window, cx);
            },
        ))
        .child(action_button(
            toggle_button(
                "ai-investigation-unlimited",
                tr("不限"),
                settings.max_steps.is_none(),
                theme,
            )
            .tooltip(tr("不限步数时，审批和暂停保护仍然生效。")),
            app,
            |app, _, cx| {
                app.change_investigation(|s| s.max_steps = None, cx);
            },
        ))
    };
    let enabled = settings.detect_repeats;
    let repeat = toggle_button(
        "ai-investigation-repeats",
        if enabled {
            tr("已开启")
        } else {
            tr("已关闭")
        },
        enabled,
        theme,
    );
    card_frame(theme)
        .id("ai-channel-policy-card")
        .test_support()
        .flex_shrink_0()
        .p(px(14.0))
        .gap(px(9.0))
        .child(
            section_header(tr("AI 排查设置"), IconName::SlidersHorizontal, theme)
                .child(switch_view(app, true)),
        )
        .child(
            div()
                .text_xs()
                .text_color(theme.secondary_text())
                .child(tr("每次工具调用计一步。设置自动保存，从下一轮排查起生效。")),
        )
        .child(row(tr("每轮步数上限"), theme).child(step_choices))
        .child(
            row(tr("每次续跑步数"), theme).child(if settings.max_steps.is_some() {
                numeric_choices(
                    "continue",
                    &[5, 10, 20],
                    Some(settings.continuation_steps),
                    app,
                    theme,
                    |s, n| s.continuation_steps = n,
                )
            } else {
                choices()
                    .text_xs()
                    .text_color(theme.secondary_text())
                    .child(tr("不限模式下，手动续跑也不设步数上限。"))
            }),
        )
        .child(row(tr("连续失败上限"), theme).child(numeric_choices(
            "failures",
            &[2, 3, 5],
            Some(settings.failure_limit),
            app,
            theme,
            |s, n| s.failure_limit = n,
        )))
        .child(
            row(tr("智能重复检测"), theme).child(
                choices()
                    .child(action_button(repeat, app, move |app, _, cx| {
                        app.change_investigation(|s| s.detect_repeats = !enabled, cx)
                    }))
                    .child(
                        div()
                            .text_xs()
                            .flex_1()
                            .min_w_0()
                            .text_color(if enabled {
                                theme.secondary_text()
                            } else {
                                theme.warning_text()
                            })
                            .child(if enabled {
                                tr("连续第三次发起相似调用前暂停。")
                            } else if settings.max_steps.is_none() {
                                tr("重复成功的调用可能一直运行，建议开启检测。")
                            } else {
                                tr("仅在达到步数或连续失败上限时暂停。")
                            }),
                    ),
            ),
        )
        .into_any_element()
}
