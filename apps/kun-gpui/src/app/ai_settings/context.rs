//! The shared catalog owns the committed preferences. Input drafts are local
//! to each window and never replace unrelated settings on disk.
use super::*;
use crate::app::MainTab;
use crate::views::settings::SettingsTab;
use gpui_kit::component::switch::Switch;
use kun_proto::AiContextSettings as Settings;

pub(crate) fn context_settings(cx: &App) -> Settings {
    cx.try_global::<AiProviders>()
        .and_then(|catalog| catalog.context.clone())
        .unwrap_or_default()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Limit {
    Saved,
    Window,
    Tools,
    Turns,
    Percent,
    Lines,
}

impl Limit {
    fn label(self) -> &'static str {
        tr(match self {
            Self::Saved => "每台主机保留的对话数",
            Self::Window => "默认上下文窗口（tokens）",
            Self::Tools => "每轮工具输出预算（字符）",
            Self::Turns => "发送给模型的历史轮数",
            Self::Percent => "压缩阈值（%）",
            Self::Lines => "附带的终端输出行数",
        })
    }

    fn presets(self) -> &'static [u64] {
        match self {
            Self::Saved => &[20, 50, 100, 200],
            Self::Window => &[0, 128_000, 200_000, 400_000, 1_000_000],
            Self::Tools => &[0, 12_000, 24_000, 48_000, 96_000],
            Self::Turns => &[0, 6, 12, 24, 48],
            Self::Percent => &[60, 70, 80, 90],
            Self::Lines => &[60, 120, 240, 500],
        }
    }

    fn value(self, settings: &Settings) -> u64 {
        match self {
            Self::Saved => settings.history_limit as u64,
            Self::Window => settings.window_tokens.unwrap_or(0),
            Self::Tools => settings.tool_budget_chars.unwrap_or(0) as u64,
            Self::Turns => settings.history_turns.unwrap_or(0) as u64,
            Self::Percent => settings.compact_percent.into(),
            Self::Lines => settings.terminal_lines as u64,
        }
    }

    fn range(self) -> std::ops::RangeInclusive<u64> {
        let range = match self {
            Self::Window => return Settings::WINDOW,
            Self::Tools => Settings::TOOL_BUDGET,
            Self::Saved | Self::Turns => Settings::HISTORY,
            Self::Lines => Settings::TERMINAL_LINES,
            Self::Percent => {
                return u64::from(*Settings::COMPACT_PERCENT.start())
                    ..=u64::from(*Settings::COMPACT_PERCENT.end());
            }
        };
        *range.start() as u64..=*range.end() as u64
    }

    fn apply(self, settings: &mut Settings, n: u64) {
        match self {
            Self::Saved => settings.history_limit = n as usize,
            Self::Window => settings.window_tokens = (n != 0).then_some(n),
            Self::Tools => settings.tool_budget_chars = (n != 0).then_some(n as usize),
            Self::Turns => settings.history_turns = (n != 0).then_some(n as usize),
            Self::Percent => settings.compact_percent = n as u8,
            Self::Lines => settings.terminal_lines = n as usize,
        }
    }
}

pub(super) struct ContextUi {
    editing: Option<Limit>,
    pub(super) custom: Entity<InputState>,
    pub(super) model: Entity<InputState>,
    pub(super) tokens: Entity<InputState>,
}

impl ContextUi {
    pub(super) fn new(window: &mut Window, cx: &mut Context<KunTerminalApp>) -> Self {
        let mut make = |placeholder: &'static str| {
            let field = cx.new(|cx| InputState::new(window, cx));
            crate::i18n::placeholder(&field, placeholder, window, cx);
            field
        };
        let custom = make("输入正整数");
        let model = make("输入模型名称");
        let tokens = make("窗口 tokens");
        cx.subscribe(&custom, |app, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                app.apply_context_limit(cx);
            }
        })
        .detach();
        cx.subscribe_in(&tokens, window, |app, _, event: &InputEvent, window, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                app.save_model_window(window, cx);
            }
        })
        .detach();
        Self {
            editing: None,
            custom,
            model,
            tokens,
        }
    }
}

pub(super) fn parse_window(text: &str) -> Result<u64, String> {
    let range = Settings::WINDOW;
    let err = || {
        format!(
            "{} {}–{}",
            tr("请输入范围内的整数"),
            range.start(),
            range.end()
        )
    };
    let trimmed: String = text
        .trim()
        .chars()
        .filter(|&c| c != ',' && c != '_')
        .collect();
    if trimmed.is_empty() {
        return Err(err());
    }
    let parsed = if let Some(rest) = trimmed.strip_suffix(['k', 'K']) {
        parse_scaled(rest, 1_000.0).ok_or_else(err)?
    } else if let Some(rest) = trimmed.strip_suffix(['m', 'M']) {
        parse_scaled(rest, 1_000_000.0).ok_or_else(err)?
    } else {
        trimmed.parse::<u64>().map_err(|_| err())?
    };
    if range.contains(&parsed) {
        Ok(parsed)
    } else {
        Err(err())
    }
}

fn parse_scaled(raw: &str, scale: f64) -> Option<u64> {
    if raw.is_empty() || raw.starts_with(['+', '-']) {
        return None;
    }
    let value = raw.parse::<f64>().ok()?;
    if !value.is_finite() || value <= 0.0 {
        return None;
    }
    let scaled = (value * scale).round();
    if !scaled.is_finite() || scaled < 0.0 || scaled > u64::MAX as f64 {
        return None;
    }
    Some(scaled as u64)
}

pub(super) fn format_window_compact(tokens: u64) -> String {
    if tokens.is_multiple_of(1_000_000) {
        format!("{}M", tokens / 1_000_000)
    } else if tokens >= 1_000_000 && tokens.is_multiple_of(100_000) {
        format!("{:.1}M", tokens as f64 / 1_000_000.0)
    } else if tokens.is_multiple_of(1_000) {
        format!("{}K", tokens / 1_000)
    } else {
        tokens.to_string()
    }
}

fn parse_limit(text: &str, range: std::ops::RangeInclusive<u64>) -> Result<u64, String> {
    text.trim()
        .parse::<u64>()
        .ok()
        .filter(|n| range.contains(n))
        .ok_or_else(|| {
            format!(
                "{} {}–{}",
                tr("请输入范围内的整数"),
                range.start(),
                range.end()
            )
        })
}

impl KunTerminalApp {
    pub(crate) fn open_ai_context_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.settings_tab = SettingsTab::Ai;
        self.select_ai_context(cx);
        self.switch_tab(MainTab::Settings, window, cx);
    }

    pub(super) fn select_ai_context(&mut self, cx: &mut Context<Self>) {
        let form = &mut self.ai_settings;
        form.show_provider = false;
        form.show_audit = false;
        form.show_context = true;
        form.message = None;
        cx.notify();
    }

    fn save_ai_context(
        &mut self,
        edit: impl FnOnce(&mut Settings),
        cx: &mut Context<Self>,
    ) -> bool {
        match self.config_store.update_ai_context(edit) {
            Ok(settings) => {
                self.config_info.state.settings.ai_context = settings.clone();
                cx.global_mut::<AiProviders>().context = Some(settings);
                self.ai_settings.message = None;
                cx.notify();
                true
            }
            Err(err) => {
                self.ai_settings
                    .show_result(AiFeedback::Error(err.to_string()), cx);
                cx.notify();
                false
            }
        }
    }

    fn begin_context_limit(&mut self, limit: Limit, window: &mut Window, cx: &mut Context<Self>) {
        let current = limit.value(&context_settings(cx));
        self.ai_settings.context.editing = Some(limit);
        self.ai_settings.message = None;
        self.ai_settings.context.custom.update(cx, |field, cx| {
            let value = if current == 0 {
                String::new()
            } else {
                current.to_string()
            };
            field.set_value(value, window, cx);
            field.focus(window, cx);
            field.select_all(window, cx);
        });
        cx.notify();
    }

    fn apply_context_limit(&mut self, cx: &mut Context<Self>) {
        let Some(limit) = self.ai_settings.context.editing else {
            return;
        };
        let text = self.ai_settings.context.custom.read(cx).value();
        match parse_limit(&text, limit.range()) {
            Ok(n) => {
                if self.save_ai_context(|s| limit.apply(s, n), cx) {
                    self.ai_settings.context.editing = None;
                }
            }
            Err(error) => {
                self.ai_settings.show_result(AiFeedback::Error(error), cx);
                cx.notify();
            }
        }
    }

    pub(super) fn edit_model_window(
        &mut self,
        model: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let current = context_settings(cx).model_window(model);
        self.ai_settings.context.model.update(cx, |field, cx| {
            field.set_value(model.to_owned(), window, cx);
        });
        self.ai_settings.context.tokens.update(cx, |field, cx| {
            field.set_value(
                current.map(|v| v.to_string()).unwrap_or_default(),
                window,
                cx,
            );
            field.focus(window, cx);
            field.select_all(window, cx);
        });
        self.ai_settings.message = None;
        cx.notify();
    }

    fn save_model_window(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if cx.global::<AiProviders>().saving {
            return;
        }
        let form = &self.ai_settings.context;
        let model = form.model.read(cx).value().trim().to_owned();
        let tokens = form.tokens.read(cx).value();
        let result = if model.is_empty() || model.contains([',', '\n', '\r']) {
            Err(tr("请输入单个模型名称。").to_owned())
        } else {
            parse_window(&tokens)
        };
        match result {
            Ok(n) => {
                if self.save_ai_context(|s| s.set_model_window(&model, Some(n)), cx) {
                    self.edit_model_window("", window, cx);
                    self.ai_settings
                        .show_result(AiFeedback::Success("已保存模型上下文窗口。"), cx);
                }
            }
            Err(error) => {
                self.ai_settings.show_result(AiFeedback::Error(error), cx);
                cx.notify();
            }
        }
    }
}

fn row(label: &'static str) -> gpui_kit::Div {
    div()
        .flex()
        .items_center()
        .gap(px(12.))
        .justify_between()
        .flex_shrink_0()
        .child(div().min_w_0().text_xs().child(label))
}

fn hint(text: &'static str, theme: &KunTheme) -> gpui_kit::Div {
    div()
        .text_xs()
        .text_color(theme.secondary_text())
        .child(tr(text))
}

fn toggle(
    id: &'static str,
    label: &'static str,
    checked: bool,
    app: &WeakEntity<KunTerminalApp>,
    change: fn(&mut Settings, bool),
) -> gpui_kit::Div {
    let owner = app.clone();
    row(tr(label)).child(
        Switch::new(id)
            .small()
            .checked(checked)
            .accessibility_label(tr(label))
            .on_change(move |value, _, cx| {
                let _ = owner.update(cx, |app, cx| {
                    app.save_ai_context(|s| change(s, *value), cx);
                });
            }),
    )
}

fn limit_row(
    limit: Limit,
    form: &ContextUi,
    settings: &Settings,
    app: &WeakEntity<KunTerminalApp>,
    theme: &KunTheme,
) -> gpui_kit::Div {
    let current = limit.value(settings);
    let controls = div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(px(5.))
        .justify_end();
    let controls = if form.editing == Some(limit) {
        controls
            .child(
                div()
                    .w(px(120.))
                    .child(Input::new(&form.custom).small().aria_label(limit.label())),
            )
            .child(action_button(
                compact_button("ai-context-apply", tr("应用")).primary(),
                app,
                |app, _, cx| app.apply_context_limit(cx),
            ))
            .child(action_button(
                compact_button("ai-context-cancel", tr("取消")),
                app,
                |app, _, cx| {
                    app.ai_settings.context.editing = None;
                    app.ai_settings.message = None;
                    cx.notify();
                },
            ))
    } else {
        let other = !limit.presets().contains(&current);
        let custom = if other {
            format!("{} · {current}", tr("自定义"))
        } else {
            tr("自定义").to_owned()
        };
        controls
            .children(limit.presets().iter().copied().map(|n| {
                let label = match n {
                    0 => tr("自动").to_owned(),
                    1_000_000 => "1M".to_owned(),
                    n if n >= 1_000 => format!("{}k", n / 1_000),
                    n => n.to_string(),
                };
                action_button(
                    toggle_button(
                        SharedString::from(format!("ai-context-{limit:?}-{n}")),
                        label,
                        n == current,
                        theme,
                    ),
                    app,
                    move |app, _, cx| {
                        app.save_ai_context(|s| limit.apply(s, n), cx);
                    },
                )
            }))
            .child(action_button(
                toggle_button(
                    SharedString::from(format!("ai-context-{limit:?}-custom")),
                    custom,
                    other,
                    theme,
                ),
                app,
                move |app, window, cx| app.begin_context_limit(limit, window, cx),
            ))
    };
    row(limit.label()).child(controls)
}

fn model_card(
    form: &ContextUi,
    settings: &Settings,
    app: &WeakEntity<KunTerminalApp>,
    theme: &KunTheme,
    cx: &App,
) -> gpui_kit::Div {
    let catalog = cx.global::<AiProviders>();
    let model = catalog.context_model_name();
    card_frame(theme)
        .p(px(14.))
        .gap(px(10.))
        .flex_shrink_0()
        .child(
            section_header(tr("按模型设置窗口"), IconName::Bot, theme).when(
                !model.is_empty(),
                |header| {
                    header.child(action_button(
                        compact_button("ai-context-use-model", tr("填入当前模型"))
                            .tooltip(model.clone()),
                        app,
                        move |app, window, cx| app.edit_model_window(&model, window, cx),
                    ))
                },
            ),
        )
        .child(hint(
            "模型名称不区分大小写，同名模型共用设置。单独设置优先于默认窗口。",
            theme,
        ))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(Input::new(&form.model).small().aria_label(tr("模型名称"))),
                )
                .child(
                    div().w(px(130.)).child(
                        Input::new(&form.tokens)
                            .small()
                            .aria_label(tr("窗口 tokens")),
                    ),
                )
                .child(action_button(
                    compact_button("ai-context-save-model", tr("保存"))
                        .primary()
                        .disabled(catalog.saving),
                    app,
                    |app, window, cx| app.save_model_window(window, cx),
                )),
        )
        .children(
            settings
                .model_windows
                .iter()
                .enumerate()
                .map(|(i, (model, tokens))| {
                    let edit = model.clone();
                    let remove = model.clone();
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .border_t_1()
                        .border_color(theme.line_soft)
                        .pt(px(8.))
                        .text_xs()
                        .child(div().flex_1().min_w_0().truncate().child(model.clone()))
                        .child(format!("{tokens} tokens"))
                        .child(action_button(
                            icon_button(
                                SharedString::from(format!("ai-context-edit-{i}")),
                                IconName::Pencil,
                                tr("编辑"),
                            ),
                            app,
                            move |app, window, cx| app.edit_model_window(&edit, window, cx),
                        ))
                        .child(action_button(
                            compact_button(
                                SharedString::from(format!("ai-context-remove-{i}")),
                                tr("使用默认值"),
                            )
                            .ghost()
                            .disabled(catalog.saving),
                            app,
                            move |app, _, cx| {
                                app.save_ai_context(|s| s.set_model_window(&remove, None), cx);
                            },
                        ))
                }),
        )
}

pub(super) fn render(
    form: &ContextUi,
    app: &WeakEntity<KunTerminalApp>,
    theme: &KunTheme,
    cx: &App,
) -> AnyElement {
    let settings = context_settings(cx);
    let limit = |field| limit_row(field, form, &settings, app, theme);
    let history = card_frame(theme)
        .p(px(12.))
        .gap(px(7.))
        .flex_shrink_0()
        .child(section_header(
            tr("会话历史"),
            IconName::ClockArrowLeft,
            theme,
        ))
        .child(toggle(
            "ai-context-auto-save",
            "自动保存对话",
            settings.auto_save,
            app,
            |s, v| s.auto_save = v,
        ))
        .child(hint(
            "脱敏记录仅在本机加密保存，不含原图、未发送的消息或临时授权。",
            theme,
        ))
        .child(toggle(
            "ai-context-restore",
            "重新打开时恢复上次对话",
            settings.restore_last,
            app,
            |s, v| s.restore_last = v,
        ))
        .child(limit(Limit::Saved))
        .child(hint(
            "降低上限后，超出数量的旧记录会在打开该主机或保存对话时删除。",
            theme,
        ));
    let context = card_frame(theme)
        .p(px(12.))
        .gap(px(9.))
        .flex_shrink_0()
        .child(section_header(
            tr("模型上下文"),
            IconName::SlidersHorizontal,
            theme,
        ))
        .child(limit(Limit::Window))
        .child(hint(
            "自动模式按模型估算窗口，并根据窗口大小分配历史轮数与工具输出预算。",
            theme,
        ))
        .child(limit(Limit::Tools))
        .child(limit(Limit::Turns))
        .child(limit(Limit::Lines));
    let compact = card_frame(theme)
        .p(px(14.))
        .gap(px(11.))
        .flex_shrink_0()
        .child(section_header(
            tr("历史上下文压缩"),
            IconName::Layers,
            theme,
        ))
        .child(toggle(
            "ai-context-compact",
            "自动压缩历史上下文",
            settings.auto_compact,
            app,
            |s, v| s.auto_compact = v,
        ))
        .when(settings.auto_compact, |card| {
            card.child(limit(Limit::Percent))
        })
        .child(toggle(
            "ai-context-preserve",
            "保留历史工具输出",
            settings.preserve_outputs,
            app,
            |s, v| s.preserve_outputs = v,
        ))
        .child(hint(
            "开启后只压缩发给模型的内容，仍可在对话中查看原始脱敏输出。",
            theme,
        ));
    div()
        .flex_1()
        .min_h_0()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(12.))
        .child(history)
        .child(context)
        .child(model_card(form, &settings, app, theme, cx))
        .child(compact)
        .overflow_y_scrollbar()
        .id("ai-context-settings-scroll")
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::{format_window_compact, parse_window};

    #[test]
    fn parse_window_supports_integers_and_km_suffixes() {
        assert_eq!(parse_window("64k").unwrap(), 64_000);
        assert_eq!(parse_window("128K").unwrap(), 128_000);
        assert_eq!(parse_window("1M").unwrap(), 1_000_000);
        assert_eq!(parse_window("1.5m").unwrap(), 1_500_000);
        assert_eq!(parse_window("128,000").unwrap(), 128_000);
        assert_eq!(parse_window("64000").unwrap(), 64_000);
        assert!(parse_window("-1").is_err());
        assert!(parse_window("0").is_err());
        assert!(parse_window("20M").is_err());
        assert!(parse_window("").is_err());
        assert_eq!(format_window_compact(64_000), "64K");
        assert_eq!(format_window_compact(1_000_000), "1M");
        assert_eq!(format_window_compact(1_500_000), "1.5M");
        assert_eq!(format_window_compact(65_536), "65536");
    }
}
