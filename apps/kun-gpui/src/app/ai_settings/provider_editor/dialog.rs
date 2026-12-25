use super::*;
use gpui_kit::KeyDownEvent;
use gpui_kit::base::{FocusTrapElement, GlobalState, TestSupportExt};
use gpui_kit::component::input::InputContentType;
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::select::Select;
use gpui_kit::component::slider::Slider;
use gpui_kit::component::switch::Switch;

#[cfg(test)]
mod tests;

fn t(zh: &'static str, en: &'static str) -> &'static str {
    if crate::i18n::english() { en } else { zh }
}

impl KunTerminalApp {
    pub(in crate::app) fn render_provider_dialog(
        &self,
        theme: &KunTheme,
        window: &Window,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let draft = self.ai_settings.provider.as_ref()?;
        let editing = draft.original.is_some();
        let title = if editing {
            t("编辑 API 提供商", "Edit API provider")
        } else {
            t("新增 API 提供商", "Add API provider")
        };
        let busy = draft.saving || cx.global::<AiProviders>().saving;
        let request = draft.request.as_ref().map(|probe| probe.kind);
        let validation = draft.validation_error(cx);
        let can_submit = !busy && request.is_none() && validation.is_none();
        let header = div()
            .h(px(48.))
            .flex_shrink_0()
            .px(px(16.))
            .flex()
            .items_center()
            .gap(px(8.))
            .border_b_1()
            .border_color(theme.line_soft)
            .child(
                Icon::new(IconName::Cloud)
                    .size(px(17.))
                    .text_color(theme.accent_text()),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_sm()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(title),
            )
            .child(
                icon_button("provider-close", IconName::X, tr("关闭"))
                    .disabled(draft.saving)
                    .on_click(
                        cx.listener(|app, _, window, cx| app.dismiss_provider_dialog(window, cx)),
                    ),
            );
        let presets = div()
            .flex()
            .flex_wrap()
            .gap(px(5.))
            .children(Brand::PRESETS.map(|brand| {
                let kind = brand_defaults(brand).0;
                toggle_button(
                    SharedString::from(format!("provider-preset-{kind}")),
                    tr(brand.label()),
                    draft.kind == kind,
                    theme,
                )
                .icon(brand)
                .disabled(busy)
                .on_click(cx.listener(move |app, _, window, cx| {
                    app.apply_provider_preset(brand, window, cx);
                }))
            }));
        let key_title = if draft.key.read(cx).value().is_empty() && draft.can_keep_key(cx) {
            t("API 密钥 · 已保存", "API key · Saved")
        } else if !provider_requires_api_key(&draft.base_url.read(cx).value()) {
            t("API 密钥（可选）", "API key (optional)")
        } else {
            tr("API 密钥")
        };
        let body = div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .p(px(16.))
            .child(field(tr("提供商类型"), presets, theme))
            .child(field(
                tr("名称"),
                Input::new(&draft.name)
                    .disabled(busy)
                    .aria_label(tr("提供商名称")),
                theme,
            ))
            .child(field(
                tr("服务地址"),
                Input::new(&draft.base_url)
                    .disabled(busy)
                    .aria_label(tr("服务地址")),
                theme,
            ))
            .child(field(
                key_title,
                Input::new(&draft.key)
                    .content_type(InputContentType::Password)
                    .mask_toggle()
                    .disabled(busy)
                    .aria_label(tr("API 密钥")),
                theme,
            ))
            .child(field(
                tr("默认模型"),
                draft.model_control(busy, request, cx),
                theme,
            ))
            .child(draft.window_control(busy, theme, cx))
            .child(draft.switches(busy, theme, cx))
            .child(draft.advanced_options(busy, theme, cx));
        let feedback = draft
            .feedback
            .as_ref()
            .map(|message| {
                let error = matches!(message, AiFeedback::Error(_));
                let text = message.text();
                div()
                    .id("provider-feedback")
                    .role(Role::Status)
                    .aria_label(text.clone())
                    .flex()
                    .items_start()
                    .gap(px(6.))
                    .text_xs()
                    .text_color(if error {
                        theme.error_text()
                    } else {
                        theme.accent_text()
                    })
                    .child(
                        Icon::new(if error {
                            IconName::CircleAlert
                        } else {
                            IconName::CircleCheck
                        })
                        .size(px(14.))
                        .flex_shrink_0(),
                    )
                    .child(div().min_w_0().flex_1().child(text))
                    .test_support()
                    .into_any_element()
            })
            .or_else(|| {
                validation.map(|text| {
                    div()
                        .text_xs()
                        .text_color(theme.secondary_text())
                        .child(text)
                        .into_any_element()
                })
            });
        let actions = div()
            .flex()
            .items_center()
            .flex_wrap()
            .gap(px(8.))
            .child(
                compact_button("provider-test", tr("测试连接"))
                    .icon(IconName::Activity)
                    .outline()
                    .h(px(32.))
                    .tooltip(t(
                        "请求模型列表以测试连接，不发送聊天内容",
                        "Checks the model endpoint without sending a chat message",
                    ))
                    .loading(request == Some(ProbeKind::Test))
                    .disabled(busy || request.is_some())
                    .on_click(cx.listener(|app, _, window, cx| {
                        app.probe_provider(ProbeKind::Test, window, cx)
                    })),
            )
            .child(div().flex_1())
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(
                        compact_button("provider-cancel", tr("取消"))
                            .h(px(32.))
                            .ghost()
                            .disabled(draft.saving)
                            .on_click(cx.listener(|app, _, window, cx| {
                                app.dismiss_provider_dialog(window, cx)
                            })),
                    )
                    .child(
                        controls::action_button(
                            "save-provider",
                            if editing {
                                t("保存修改", "Save changes")
                            } else {
                                tr("添加")
                            },
                        )
                        .primary()
                        .loading(draft.saving)
                        .disabled(!can_submit)
                        .on_click(
                            cx.listener(|app, _, window, cx| app.save_api_provider(window, cx)),
                        ),
                    ),
            );
        let footer = div()
            .flex()
            .flex_col()
            .flex_shrink_0()
            .gap(px(8.))
            .px(px(16.))
            .py(px(12.))
            .border_t_1()
            .border_color(theme.line_soft)
            .when_some(feedback, |el, message| {
                el.child(
                    div()
                        .id("provider-feedback-area")
                        .max_h(px(64.))
                        .overflow_y_scroll()
                        .child(message),
                )
            })
            .child(actions);
        let panel = div()
            .id("provider-dialog")
            .test_support()
            .role(Role::Dialog)
            .aria_label(title)
            .w(px(540.))
            .max_w_full()
            .max_h_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .bg(theme.surface)
            .text_color(theme.text)
            .rounded(px(10.))
            .border_1()
            .border_color(theme.line)
            .capture_key_down(cx.listener(|app, event: &KeyDownEvent, window, cx| {
                // Let an open searchable model selector consume Escape first.
                if event.keystroke.key == "escape" && !GlobalState::is_in_deferred_context(cx) {
                    cx.stop_propagation();
                    app.dismiss_provider_dialog(window, cx);
                }
            }))
            .child(header)
            .child(
                div()
                    .id("provider-dialog-body")
                    .min_h_0()
                    .overflow_y_scrollbar()
                    .child(body),
            )
            .child(footer)
            .focus_trap("provider-dialog", &draft.focus);
        let compact = window.viewport_size().height < px(540.);
        Some(controls::enter_backdrop(
            div()
                .absolute()
                .inset_0()
                .occlude()
                .bg(theme.overlay)
                .flex()
                .items_center()
                .justify_center()
                .p(px(if compact { 8. } else { 18. }))
                .child(controls::enter_dialog(panel, cx)),
            "provider-dialog-overlay",
            cx,
        ))
    }
}

impl ProviderDraft {
    fn model_control(
        &self,
        busy: bool,
        request: Option<ProbeKind>,
        cx: &Context<KunTerminalApp>,
    ) -> AnyElement {
        let manual = self.manual || self.models.is_empty();
        let model = if manual {
            Input::new(&self.model)
                .disabled(busy)
                .aria_label(tr("默认模型"))
                .into_any_element()
        } else {
            Select::new(&self.select)
                .id("provider-model-select")
                .disabled(busy)
                .w_full()
                .accessibility_label(tr("默认模型"))
                .placeholder(t("选择模型", "Select a model"))
                .search_placeholder(t("搜索模型", "Search models"))
                .menu_max_h(px(240.))
                .into_any_element()
        };
        div()
            .flex()
            .items_center()
            .gap(px(6.))
            .child(div().flex_1().min_w_0().child(model))
            .when(!self.models.is_empty(), |row| {
                row.child(
                    icon_button(
                        "provider-model-mode",
                        if manual {
                            IconName::ChevronDown
                        } else {
                            IconName::Pencil
                        },
                        if manual {
                            t("从列表选择", "Choose from list")
                        } else {
                            t("手动输入模型", "Enter model manually")
                        },
                    )
                    .disabled(busy)
                    .on_click(cx.listener(|app, _, window, cx| app.toggle_model_input(window, cx))),
                )
            })
            .child(
                compact_button("fetch-models", tr("拉取模型"))
                    .h(px(32.))
                    .outline()
                    .icon(IconName::RefreshCw)
                    .loading(request == Some(ProbeKind::Fetch))
                    .disabled(busy || request.is_some())
                    .on_click(cx.listener(|app, _, window, cx| {
                        app.probe_provider(ProbeKind::Fetch, window, cx)
                    })),
            )
            .into_any_element()
    }

    fn window_control(
        &self,
        busy: bool,
        theme: &KunTheme,
        cx: &Context<KunTerminalApp>,
    ) -> AnyElement {
        let disabled = busy || self.model.read(cx).value().trim().is_empty();
        let raw = self.window_tokens.read(cx).value().to_string();
        let parsed = if raw.trim().is_empty() {
            Ok(None)
        } else {
            context::parse_window(&raw).map(Some)
        };
        let fallback = self.fallback_window(cx);
        let active_tokens = parsed.as_ref().ok().and_then(|v| *v);

        let header = div()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(8.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .text_xs()
                    .text_color(theme.secondary_text())
                    .child(tr("此模型的上下文窗口"))
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(theme.muted_strong)
                            .child("(tokens)"),
                    ),
            )
            .child(match parsed {
                Ok(None) => div()
                    .text_xs()
                    .text_color(theme.secondary_text())
                    .child(format!(
                        "{} · {}",
                        t("默认", "Default"),
                        context::format_window_compact(fallback)
                    ))
                    .into_any_element(),
                Ok(Some(n)) => div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.accent_text())
                            .child(format!("{} tokens", context::format_window_compact(n))),
                    )
                    .child(
                        compact_button("provider-window-reset", tr("使用默认值"))
                            .ghost()
                            .h(px(20.))
                            .px(px(6.))
                            .disabled(disabled)
                            .on_click(cx.listener(|app, _, window, cx| {
                                if let Some(draft) = app.ai_settings.provider.as_mut() {
                                    draft.set_window_tokens(None, window, cx);
                                }
                            })),
                    )
                    .into_any_element(),
                Err(_) => div()
                    .text_xs()
                    .text_color(theme.error_text())
                    .child(t("格式无效", "Invalid"))
                    .into_any_element(),
            });

        let ticks = div()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(2.))
            .children(WINDOW_STOPS.iter().enumerate().map(|(idx, &(tokens, label))| {
                let is_active = active_tokens == Some(tokens);
                div()
                    .id(SharedString::from(format!("provider-window-stop-{idx}")))
                    .test_support()
                    .px(px(3.))
                    .py(px(1.))
                    .rounded(px(4.))
                    .text_size(px(10.5))
                    .font_weight(if is_active {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::NORMAL
                    })
                    .text_color(if is_active {
                        theme.accent_text()
                    } else {
                        theme.muted_strong
                    })
                    .when(!disabled, |el| {
                        el.cursor_pointer().hover(|s| s.text_color(theme.text)).on_click(
                            cx.listener(move |app, _, window, cx| {
                                if let Some(draft) = app.ai_settings.provider.as_mut() {
                                    draft.set_window_tokens(Some(tokens), window, cx);
                                }
                            }),
                        )
                    })
                    .child(label)
            }));

        div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(header)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(4.))
                            .child(
                                Slider::new(&self.window_slider)
                                    .horizontal()
                                    .disabled(disabled)
                                    .accessibility_label(tr("此模型的上下文窗口（tokens）")),
                            )
                            .child(ticks),
                    )
                    .child(
                        div()
                            .w(px(108.))
                            .flex_shrink_0()
                            .child(
                                Input::new(&self.window_tokens)
                                    .small()
                                    .disabled(disabled)
                                    .aria_label(tr("此模型的上下文窗口（tokens）")),
                            ),
                    ),
            )
            .into_any_element()
    }

    fn switches(&self, busy: bool, theme: &KunTheme, cx: &Context<KunTerminalApp>) -> AnyElement {
        let current = self.is_current(cx);
        let row = |label: &'static str, hint: Option<&'static str>, switch: Switch| {
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .text_xs()
                .child(label)
                .when_some(hint, |el, hint| {
                    el.child(div().text_color(theme.secondary_text()).child(hint))
                })
                .child(div().flex_1())
                .child(switch.small().accessibility_label(label))
        };
        div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(row(
                tr("多模态"),
                Some(tr("支持发送图片")),
                Switch::new("provider-images")
                    .checked(self.images)
                    .disabled(busy)
                    .on_change(cx.listener(|app, value, _, cx| {
                        if let Some(draft) = &mut app.ai_settings.provider {
                            draft.images = *value;
                            cx.notify();
                        }
                    })),
            ))
            .child(row(
                if current {
                    t("当前使用", "Active provider")
                } else {
                    t("保存后设为当前", "Make active on save")
                },
                None,
                Switch::new("provider-active")
                    .checked(current || self.active)
                    .disabled(busy || current)
                    .on_change(cx.listener(|app, value, _, cx| {
                        if let Some(draft) = &mut app.ai_settings.provider {
                            draft.active = *value;
                            cx.notify();
                        }
                    })),
            ))
            .into_any_element()
    }

    fn advanced_options(
        &self,
        busy: bool,
        theme: &KunTheme,
        cx: &Context<KunTerminalApp>,
    ) -> AnyElement {
        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .pt(px(8.))
            .border_t_1()
            .border_color(theme.line_soft)
            .child(
                div().flex().child(
                    compact_button("provider-advanced", t("高级设置", "Advanced settings"))
                        .ghost()
                        .icon(if self.advanced {
                            IconName::ChevronDown
                        } else {
                            IconName::ChevronRight
                        })
                        .aria_expanded(self.advanced)
                        .on_click(cx.listener(|app, _, _, cx| {
                            if let Some(draft) = &mut app.ai_settings.provider {
                                draft.advanced = !draft.advanced;
                                cx.notify();
                            }
                        })),
                ),
            )
            .when(self.advanced, |el| {
                el.child(field(
                    t("请求超时（秒）", "Request timeout (seconds)"),
                    Input::new(&self.timeout)
                        .disabled(busy)
                        .aria_label(t("请求超时（秒）", "Request timeout (seconds)")),
                    theme,
                ))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(6.))
                        .child(
                            div()
                                .text_xs()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.secondary_text())
                                .child(t("自定义请求头", "Custom headers")),
                        )
                        .child(
                            compact_button("provider-add-header", t("添加请求头", "Add header"))
                                .ghost()
                                .icon(IconName::Plus)
                                .disabled(busy || self.headers.len() >= 16)
                                .on_click(cx.listener(|app, _, window, cx| {
                                    app.add_provider_header(window, cx)
                                })),
                        ),
                )
                .children(self.headers.iter().enumerate().map(|(index, header)| {
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .child(
                            div().flex_1().min_w_0().child(
                                Input::new(&header.name)
                                    .disabled(busy)
                                    .aria_label(t("请求头名称", "Header name")),
                            ),
                        )
                        .child(
                            div().flex_1().min_w_0().child(
                                Input::new(&header.value)
                                    .disabled(busy)
                                    .content_type(InputContentType::Password)
                                    .mask_toggle()
                                    .aria_label(t("请求头值", "Header value")),
                            ),
                        )
                        .child(
                            icon_button(
                                SharedString::from(format!("provider-remove-header-{index}")),
                                IconName::Trash,
                                t("移除请求头", "Remove header"),
                            )
                            .disabled(busy)
                            .on_click(cx.listener(
                                move |app, _, _, cx| app.remove_provider_header(index, cx),
                            )),
                        )
                }))
            })
            .into_any_element()
    }
}
