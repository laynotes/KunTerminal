use gpui_kit::assets::IconName;
use gpui_kit::base::TestSupportExt;
use gpui_kit::component::button::ButtonVariants;
use gpui_kit::component::input::{Input, NumberInput};
use gpui_kit::component::select::Select;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{Disableable, Sizable};
use gpui_kit::{AnyElement, App, FontWeight, SharedString, WeakEntity, Window, div, prelude::*, px};
use kun_core::ConfigLoadResult;
use kun_proto::{TerminalBellMode, TerminalCursorStyle, TerminalRightClickAction};

use super::{described_row, setting_card, setting_row};
use crate::app::{KunTerminalApp, preferences::PreferenceInputs};
use crate::i18n::tr;
use crate::theme::{KunTheme, ThemeSkin, hsla_from_terminal_rgb, hsla_from_terminal_rgb_alpha};
use crate::views::controls::{compact_button, icon_button, toggle_button};

pub(super) fn render(
    theme: &KunTheme,
    font_size: f32,
    info: &ConfigLoadResult,
    inputs: &PreferenceInputs,
    app: WeakEntity<KunTerminalApp>,
    cx: &App,
    on_set_font_size: impl Fn(f32, &mut Window, &mut App) + Clone + 'static,
) -> AnyElement {
    let saved = &info.state.settings;
    let error = inputs.terminal_error.or(inputs.error.as_deref());
    let effective_skin = ThemeSkin::from_id(&saved.terminal_theme).unwrap_or(theme.skin);
    let term_palette = KunTheme::for_skin(effective_skin).terminal;
    let line_height_percent = saved.terminal_line_height_percent.clamp(100, 200);
    let line_height_ratio = line_height_percent as f32 / 100.0;
    let preview_family = inputs
        .font
        .as_ref()
        .map(|font| font.preview_family(cx))
        .unwrap_or_else(|| "monospace".to_owned());
    let preview_skin_label = if saved.terminal_theme.is_empty() {
        format!("{} ({})", tr("跟随应用皮肤"), tr(effective_skin.label()))
    } else {
        tr(effective_skin.label()).to_owned()
    };

    let cursor_element = |color| match saved.terminal_cursor_style {
        TerminalCursorStyle::Block => div()
            .w(px((font_size * 0.6).round().max(6.0)))
            .h(px((font_size * 1.1).round().max(12.0)))
            .bg(color),
        TerminalCursorStyle::Underline => div()
            .w(px((font_size * 0.6).round().max(6.0)))
            .h(px(2.0))
            .mt(px((font_size * 0.9).round().max(9.0)))
            .bg(color),
        TerminalCursorStyle::Beam => div()
            .w(px(2.0))
            .h(px((font_size * 1.1).round().max(12.0)))
            .bg(color),
    };

    let term_bg = hsla_from_terminal_rgb(term_palette.background);
    let term_fg = hsla_from_terminal_rgb(term_palette.foreground);
    let ansi_green = hsla_from_terminal_rgb(term_palette.ansi[2]);
    let ansi_blue = hsla_from_terminal_rgb(term_palette.ansi[4]);
    let ansi_cyan = hsla_from_terminal_rgb(term_palette.ansi[6]);
    let ansi_yellow = hsla_from_terminal_rgb(term_palette.ansi[3]);
    let ansi_magenta = hsla_from_terminal_rgb(term_palette.ansi[5]);
    let sel_bg = hsla_from_terminal_rgb_alpha(term_palette.selection_bg, 0xd8);
    let cursor_fg = hsla_from_terminal_rgb(term_palette.cursor);
    let preview_line_h = px((font_size * line_height_ratio).ceil());

    let preview = div()
        .id("terminal-live-preview")
        .w_full()
        .min_w_0()
        .rounded(px(8.0))
        .border_1()
        .border_color(theme.line_soft)
        .overflow_hidden()
        .flex()
        .flex_col()
        .child(
            div()
                .px(px(12.0))
                .py(px(6.0))
                .bg(theme.canvas)
                .border_b_1()
                .border_color(theme.line_soft)
                .flex()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .text_xs()
                .text_color(theme.secondary_text())
                .child(format!(
                    "{} · {} · {}px · {:.2}x",
                    tr("终端实时预览"),
                    preview_family,
                    font_size.round() as i32,
                    line_height_ratio
                ))
                .child(preview_skin_label),
        )
        .child(
            div()
                .w_full()
                .min_w_0()
                .px(px(14.0))
                .py(px(12.0))
                .bg(term_bg)
                .text_color(term_fg)
                .font_family(preview_family)
                .font_features(crate::terminal_fonts::grid_features())
                .text_size(px(font_size))
                .flex()
                .flex_col()
                .child(
                    div()
                        .h(preview_line_h)
                        .flex()
                        .items_center()
                        .truncate()
                        .child(div().text_color(ansi_green).child("user@prod"))
                        .child(":")
                        .child(div().text_color(ansi_blue).child("~/src/app"))
                        .child(div().text_color(ansi_cyan).child(" $ "))
                        .child("cargo test --workspace"),
                )
                .child(
                    div()
                        .h(preview_line_h)
                        .flex()
                        .items_center()
                        .truncate()
                        .child(if crate::i18n::english() {
                            "AaBb  0O  1lI  0123456789  {} []  =>  ~/src"
                        } else {
                            "中文  AaBb  0O  1lI  0123456789  {} []  =>  ~/src"
                        }),
                )
                .child(
                    div()
                        .h(preview_line_h)
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .truncate()
                        .child(div().text_color(ansi_yellow).child("WARN"))
                        .child(div().px(px(4.0)).rounded(px(2.0)).bg(sel_bg).child(
                            if crate::i18n::english() {
                                "selected text"
                            } else {
                                "选中文本高亮"
                            },
                        ))
                        .child(div().text_color(ansi_magenta).child("✓ ok")),
                )
                .child(
                    div()
                        .h(preview_line_h)
                        .flex()
                        .items_center()
                        .child(div().text_color(ansi_green).child("user@prod"))
                        .child(":")
                        .child(div().text_color(ansi_blue).child("~/src/app"))
                        .child(div().text_color(ansi_cyan).child(" $ "))
                        .child(cursor_element(cursor_fg)),
                ),
        )
        .test_support();

    let font_controls = if let Some(font) = &inputs.font {
        div()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(
                div().w_full().h(px(34.0)).child(
                    Select::new(&font.select)
                        .w_full()
                        .accessibility_label(tr("终端字体"))
                        .placeholder(tr("选择终端字体"))
                        .search_placeholder(tr("搜索等宽字体"))
                        .menu_max_h(px(340.0))
                        .empty(|_, _| div().p(px(12.0)).text_sm().child(tr("没有匹配的字体"))),
                ),
            )
            .when(font.is_custom(cx), |form| {
                form.child(Input::new(&font.custom).aria_label(tr("自定义字体组合")))
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.secondary_text())
                            .child(tr("可填写多个字体，按顺序尝试。")),
                    )
            })
            .into_any_element()
    } else {
        div()
            .h(px(34.0))
            .flex()
            .items_center()
            .gap(px(8.0))
            .text_sm()
            .text_color(theme.secondary_text())
            .child(Spinner::new().with_size(px(14.0)))
            .child(tr("正在加载字体库…"))
            .into_any_element()
    };

    let dec_font = on_set_font_size.clone();
    let inc_font = on_set_font_size.clone();
    let app_lh_dec = app.clone();
    let app_lh_inc = app.clone();
    let app_lh_reset = app.clone();
    let typography_row = div()
        .flex()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap(px(16.0))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.0))
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.text)
                        .child(tr("终端字号")),
                )
                .child(
                    icon_button("font-dec-btn", IconName::Minus, tr("减小字号"))
                        .outline()
                        .disabled(font_size <= 10.0)
                        .on_click(move |_, window, cx| dec_font(font_size - 1.0, window, cx)),
                )
                .child(
                    div()
                        .w(px(48.0))
                        .text_center()
                        .text_sm()
                        .font_family("monospace")
                        .child(format!("{} px", font_size.round() as i32)),
                )
                .child(
                    icon_button("font-inc-btn", IconName::Plus, tr("增大字号"))
                        .outline()
                        .disabled(font_size >= 32.0)
                        .on_click(move |_, window, cx| inc_font(font_size + 1.0, window, cx)),
                )
                .child(
                    compact_button("font-reset-btn", tr("恢复 14px"))
                        .ghost()
                        .disabled(font_size == 14.0)
                        .on_click(move |_, window, cx| on_set_font_size(14.0, window, cx)),
                ),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.0))
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.text)
                        .child(tr("行高倍率")),
                )
                .child(
                    icon_button("line-height-dec-btn", IconName::Minus, tr("减小行高"))
                        .outline()
                        .disabled(line_height_percent <= 100)
                        .on_click(move |_, _, cx| {
                            let _ = app_lh_dec.update(cx, |app, cx| {
                                app.set_terminal_line_height_percent(
                                    line_height_percent.saturating_sub(5).max(100),
                                    cx,
                                );
                            });
                        }),
                )
                .child(
                    div()
                        .w(px(48.0))
                        .text_center()
                        .text_sm()
                        .font_family("monospace")
                        .child(format!("{line_height_ratio:.2}x")),
                )
                .child(
                    icon_button("line-height-inc-btn", IconName::Plus, tr("增大行高"))
                        .outline()
                        .disabled(line_height_percent >= 200)
                        .on_click(move |_, _, cx| {
                            let _ = app_lh_inc.update(cx, |app, cx| {
                                app.set_terminal_line_height_percent(
                                    line_height_percent.saturating_add(5).min(200),
                                    cx,
                                );
                            });
                        }),
                )
                .child(
                    compact_button("line-height-reset-btn", tr("恢复 1.25"))
                        .ghost()
                        .disabled(line_height_percent == 125)
                        .on_click(move |_, _, cx| {
                            let _ = app_lh_reset.update(cx, |app, cx| {
                                app.set_terminal_line_height_percent(125, cx);
                            });
                        }),
                ),
        );

    let cursor_row = setting_row(
        theme,
        tr("光标样式"),
        div().flex().flex_wrap().gap(px(6.0)).children(
            [
                (
                    TerminalCursorStyle::Block,
                    "cursor-style-block",
                    tr("块状"),
                ),
                (
                    TerminalCursorStyle::Underline,
                    "cursor-style-underline",
                    tr("下划线"),
                ),
                (
                    TerminalCursorStyle::Beam,
                    "cursor-style-beam",
                    tr("竖线"),
                ),
            ]
            .into_iter()
            .map(|(style, id, label)| {
                let app = app.clone();
                toggle_button(id, label, saved.terminal_cursor_style == style, theme).on_click(
                    move |_, _, cx| {
                        let _ = app.update(cx, |app, cx| app.set_terminal_cursor_style(style, cx));
                    },
                )
            }),
        ),
    );

    let app_blink = app.clone();
    let blink_row = described_row(
        theme,
        tr("光标闪烁"),
        tr("开启后终端聚焦时以固定频率闪烁，失焦后自动保持空心框。"),
        Switch::new("terminal-cursor-blink")
            .small()
            .accessibility_label(tr("光标闪烁"))
            .checked(saved.terminal_cursor_blink)
            .on_change(move |enabled, _, cx| {
                let _ = app_blink.update(cx, |app, cx| app.set_terminal_cursor_blink(*enabled, cx));
            })
            .into_any_element(),
    );

    let theme_picker = {
        let app_follow = app.clone();
        let follow_selected = saved.terminal_theme.is_empty();
        div()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .text_xs()
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.text)
                            .child(tr("终端配色方案")),
                    )
                    .child(
                        div()
                            .text_color(theme.secondary_text())
                            .child(tr("可独立于应用皮肤指定深色或浅色终端配色。")),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(6.0))
                    .child(
                        toggle_button(
                            "terminal-theme-follow",
                            tr("跟随应用皮肤"),
                            follow_selected,
                            theme,
                        )
                        .on_click(move |_, _, cx| {
                            let _ = app_follow.update(cx, |app, cx| {
                                app.set_terminal_theme(String::new(), cx);
                            });
                        }),
                    )
                    .children(
                        ThemeSkin::DARK
                            .into_iter()
                            .chain(ThemeSkin::LIGHT)
                            .map(|skin| {
                                let id = SharedString::from(format!("terminal-theme-{}", skin.id()));
                                let selected = saved.terminal_theme.eq_ignore_ascii_case(skin.id());
                                let swatch = KunTheme::for_skin(skin).terminal;
                                let bg = hsla_from_terminal_rgb(swatch.background);
                                let dot = hsla_from_terminal_rgb(swatch.ansi[2]);
                                let hover_bg = theme.surface_hover;
                                let app = app.clone();
                                let skin_id = skin.id().to_owned();
                                div()
                                    .id(id)
                                    .h(px(26.0))
                                    .px(px(8.0))
                                    .rounded(px(6.0))
                                    .border_1()
                                    .cursor_pointer()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.0))
                                    .text_xs()
                                    .when(selected, |el| {
                                        el.bg(theme.primary_soft)
                                            .border_color(theme.primary)
                                            .text_color(theme.accent_text())
                                            .font_weight(FontWeight::SEMIBOLD)
                                    })
                                    .when(!selected, |el| {
                                        el.bg(theme.surface)
                                            .border_color(theme.line)
                                            .text_color(theme.text)
                                            .hover(move |h| h.bg(hover_bg))
                                    })
                                    .child(
                                        div()
                                            .w(px(14.0))
                                            .h(px(14.0))
                                            .rounded(px(3.0))
                                            .border_1()
                                            .border_color(theme.line)
                                            .bg(bg)
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .child(div().size(px(5.0)).rounded_full().bg(dot)),
                                    )
                                    .child(tr(skin.label()))
                                    .on_click(move |_, _, cx| {
                                        let _ = app.update(cx, |app, cx| {
                                            app.set_terminal_theme(skin_id.clone(), cx);
                                        });
                                    })
                                    .test_support()
                            }),
                    ),
            )
    };

    let appearance_card = setting_card(
        theme,
        "外观与排版",
        div()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(preview)
            .child(font_controls)
            .child(typography_row)
            .child(div().h(px(1.0)).bg(theme.line_soft))
            .child(cursor_row)
            .child(blink_row)
            .child(div().h(px(1.0)).bg(theme.line_soft))
            .child(theme_picker)
            .into_any_element(),
    );

    let app_copy = app.clone();
    let app_confirm_paste = app.clone();
    let app_ask_ai = app.clone();
    let app_meta = app.clone();
    let meta_title = if cfg!(target_os = "macos") {
        tr("Option 键作为 Meta 键")
    } else {
        tr("Alt 键作为 Meta 键")
    };
    let meta_hint = if cfg!(target_os = "macos") {
        tr("开启后 Option + 字母/退格将发送 ESC 前缀，方便 Bash/Zsh 按词跳转与删除。")
    } else {
        tr("开启后 Alt + 字母/退格将发送 ESC 前缀，方便终端命令行编辑。")
    };

    let interaction_card = setting_card(
        theme,
        "交互与剪贴板",
        div()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(described_row(
                theme,
                tr("选中文本自动复制"),
                tr("拖选或双击单词时自动写入剪贴板；关闭后仍可用快捷键或右键菜单复制。"),
                Switch::new("terminal-copy-on-select")
                    .small()
                    .accessibility_label(tr("选中文本自动复制"))
                    .checked(saved.terminal_copy_on_select)
                    .on_change(move |enabled, _, cx| {
                        let _ = app_copy.update(cx, |app, cx| {
                            app.set_terminal_copy_on_select(*enabled, cx);
                        });
                    })
                    .into_any_element(),
            ))
            .child(div().h(px(1.0)).bg(theme.line_soft))
            .child(described_row(
                theme,
                tr("右键点击行为"),
                tr("在生产主机上可改为「弹出菜单」或「无操作」，避免误触右键直接粘贴执行命令。"),
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(6.0))
                    .children(
                        [
                            (
                                TerminalRightClickAction::Paste,
                                "right-click-paste",
                                tr("直接粘贴"),
                            ),
                            (
                                TerminalRightClickAction::Menu,
                                "right-click-menu",
                                tr("弹出菜单"),
                            ),
                            (
                                TerminalRightClickAction::None,
                                "right-click-none",
                                tr("无操作"),
                            ),
                        ]
                        .into_iter()
                        .map(|(action, id, label)| {
                            let app = app.clone();
                            toggle_button(
                                id,
                                label,
                                saved.terminal_right_click_action == action,
                                theme,
                            )
                            .on_click(move |_, _, cx| {
                                let _ = app.update(cx, |app, cx| {
                                    app.set_terminal_right_click_action(action, cx);
                                });
                            })
                        }),
                    )
                    .into_any_element(),
            ))
            .child(div().h(px(1.0)).bg(theme.line_soft))
            .child(described_row(
                theme,
                tr("多行粘贴前确认"),
                tr("粘贴包含换行符的文本时弹出预览确认，防止误粘贴多条命令。"),
                Switch::new("terminal-confirm-multiline-paste")
                    .small()
                    .accessibility_label(tr("多行粘贴前确认"))
                    .checked(saved.terminal_confirm_multiline_paste)
                    .on_change(move |enabled, _, cx| {
                        let _ = app_confirm_paste.update(cx, |app, cx| {
                            app.set_terminal_confirm_multiline_paste(*enabled, cx);
                        });
                    })
                    .into_any_element(),
            ))
            .child(div().h(px(1.0)).bg(theme.line_soft))
            .child(described_row(
                theme,
                tr("划选文本显示「问 AI」浮标"),
                tr("关闭后划选终端文本不再弹出浮标，仍可使用快捷键或菜单向 AI 提问。"),
                Switch::new("terminal-selection-ask-ai")
                    .small()
                    .accessibility_label(tr("划选文本显示「问 AI」浮标"))
                    .checked(saved.terminal_selection_ask_ai)
                    .on_change(move |enabled, _, cx| {
                        let _ = app_ask_ai.update(cx, |app, cx| {
                            app.set_terminal_selection_ask_ai(*enabled, cx);
                        });
                    })
                    .into_any_element(),
            ))
            .child(div().h(px(1.0)).bg(theme.line_soft))
            .child(described_row(
                theme,
                meta_title,
                meta_hint,
                Switch::new("terminal-option-as-meta")
                    .small()
                    .accessibility_label(meta_title)
                    .checked(saved.terminal_option_as_meta)
                    .on_change(move |enabled, _, cx| {
                        let _ = app_meta.update(cx, |app, cx| {
                            app.set_terminal_option_as_meta(*enabled, cx);
                        });
                    })
                    .into_any_element(),
            ))
            .into_any_element(),
    );

    let app_shell_auto = app.clone();
    let app_pick_home = app.clone();
    let app_clear_home = app.clone();
    let buffer_card = setting_card(
        theme,
        "缓冲区与本地 Shell",
        div()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(described_row(
                theme,
                tr("回滚缓冲区行数"),
                tr("保留在内存中的历史输出行数，可设置 500–100000 行，修改后即时生效。"),
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(6.0))
                    .children([5_000u32, 10_000, 25_000, 50_000].into_iter().map(|preset| {
                        let app = app.clone();
                        let id = match preset {
                            5_000 => "scrollback-preset-5000",
                            10_000 => "scrollback-preset-10000",
                            25_000 => "scrollback-preset-25000",
                            _ => "scrollback-preset-50000",
                        };
                        let label = match preset {
                            5_000 => "5k",
                            10_000 => "10k",
                            25_000 => "25k",
                            _ => "50k",
                        };
                        toggle_button(id, label, saved.terminal_scrollback_lines == preset, theme)
                            .on_click(move |_, window, cx| {
                                let _ = app.update(cx, |app, cx| {
                                    app.set_terminal_scrollback_lines(preset, window, cx);
                                });
                            })
                    }))
                    .child(
                        NumberInput::new(&inputs.scrollback_lines)
                            .small()
                            .flex_none()
                            .w(px(124.0))
                            .accessibility_label(tr("回滚缓冲区行数")),
                    )
                    .into_any_element(),
            ))
            .child(div().h(px(1.0)).bg(theme.line_soft))
            .child(described_row(
                theme,
                tr("终端提示音 (Bell)"),
                tr("收到 BEL 控制字符（\\x07）时的提示方式，系统提示音在不支持的平台上自动回退为视觉闪烁。"),
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(6.0))
                    .children(
                        [
                            (TerminalBellMode::None, "terminal-bell-none", tr("静音")),
                            (
                                TerminalBellMode::Visual,
                                "terminal-bell-visual",
                                tr("视觉闪烁"),
                            ),
                            (
                                TerminalBellMode::Sound,
                                "terminal-bell-sound",
                                tr("系统提示音"),
                            ),
                        ]
                        .into_iter()
                        .map(|(mode, id, label)| {
                            let app = app.clone();
                            toggle_button(id, label, saved.terminal_bell == mode, theme).on_click(
                                move |_, _, cx| {
                                    let _ = app
                                        .update(cx, |app, cx| app.set_terminal_bell(mode, cx));
                                },
                            )
                        }),
                    )
                    .into_any_element(),
            ))
            .child(div().h(px(1.0)).bg(theme.line_soft))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .text_xs()
                            .child(
                                div()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.text)
                                    .child(tr("默认本地 Shell")),
                            )
                            .child(
                                div()
                                    .text_color(theme.secondary_text())
                                    .child(tr("对新建本地终端标签生效，留空则自动检测系统默认 Shell。")),
                            ),
                    )
                    .child(
                        Input::new(&inputs.terminal_shell)
                            .small()
                            .aria_label(tr("默认本地 Shell")),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap(px(6.0))
                            .child(
                                toggle_button(
                                    "terminal-shell-auto",
                                    tr("自动"),
                                    saved.terminal_shell.is_empty(),
                                    theme,
                                )
                                .on_click(move |_, window, cx| {
                                    let _ = app_shell_auto.update(cx, |app, cx| {
                                        app.set_terminal_shell(String::new(), window, cx);
                                    });
                                }),
                            )
                            .children(inputs.available_shells.iter().enumerate().map(
                                |(idx, shell)| {
                                    let app = app.clone();
                                    let value = shell.clone();
                                    let selected = saved.terminal_shell == *shell;
                                    let label = shell
                                        .rsplit(['/', '\\'])
                                        .next()
                                        .unwrap_or(shell.as_str())
                                        .to_owned();
                                    let id = SharedString::from(format!("terminal-shell-{idx}"));
                                    toggle_button(id, label, selected, theme)
                                        .tooltip(shell.clone())
                                        .on_click(move |_, window, cx| {
                                            let _ = app.update(cx, |app, cx| {
                                                app.set_terminal_shell(value.clone(), window, cx);
                                            });
                                        })
                                },
                            )),
                    ),
            )
            .child(div().h(px(1.0)).bg(theme.line_soft))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .text_xs()
                            .child(
                                div()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.text)
                                    .child(tr("本地终端启动目录")),
                            )
                            .child(
                                div()
                                    .text_color(theme.secondary_text())
                                    .child(tr("对新建本地终端标签生效，支持 ~ 前缀；目录不存在时自动回退到用户主目录。")),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap(px(8.0))
                            .child(
                                div().flex_1().min_w(px(200.0)).child(
                                    Input::new(&inputs.local_home)
                                        .small()
                                        .aria_label(tr("本地终端启动目录")),
                                ),
                            )
                            .child(
                                compact_button("terminal-pick-home", tr("选择目录"))
                                    .icon(IconName::FolderOpen)
                                    .on_click(move |_, window, cx| {
                                        let _ = app_pick_home.update(cx, |app, cx| {
                                            app.pick_local_home(window, cx);
                                        });
                                    }),
                            )
                            .when(!saved.local_home.is_empty(), |el| {
                                el.child(
                                    compact_button("terminal-clear-home", tr("恢复默认"))
                                        .ghost()
                                        .on_click(move |_, window, cx| {
                                            let _ = app_clear_home.update(cx, |app, cx| {
                                                app.set_local_home(String::new(), window, cx);
                                            });
                                        }),
                                )
                            }),
                    ),
            )
            .when_some(error, |el, error| {
                el.child(
                    div()
                        .rounded(px(4.0))
                        .p(px(7.0))
                        .bg(theme.danger_soft)
                        .text_xs()
                        .text_color(theme.error_text())
                        .child(crate::i18n::error(&error)),
                )
            })
            .into_any_element(),
    );

    let ssh_error = inputs.connection_error.or(inputs.error.as_deref());
    let app_reconnect = app.clone();
    let ssh_card = setting_card(
        theme,
        "SSH 连接与传输",
        div()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(described_row(
                theme,
                tr("SSH 心跳发送间隔（秒）"),
                tr("心跳维持网络连接，无法延长 Shell 的输入时限。新间隔对新建的 SSH 和 SFTP 连接生效。"),
                NumberInput::new(&inputs.keepalive)
                    .small()
                    .flex_none()
                    .w(px(120.0))
                    .accessibility_label(tr("SSH 心跳发送间隔（秒）"))
                    .into_any_element(),
            ))
            .child(div().h(px(1.0)).bg(theme.line_soft))
            .child(described_row(
                theme,
                tr("SSH 自动重连"),
                tr("仅在网络中断或心跳超时后重试，间隔逐次加倍。可在单个 SSH 连接中覆盖开关。"),
                Switch::new("ssh-auto-reconnect")
                    .small()
                    .accessibility_label(tr("SSH 自动重连"))
                    .checked(saved.ssh_reconnect.enabled)
                    .on_change(move |on, _, cx| {
                        let _ = app_reconnect.update(cx, |app, cx| app.set_auto_reconnect(*on, cx));
                    })
                    .into_any_element(),
            ))
            .when(saved.ssh_reconnect.enabled, |el| {
                el.child(
                    div()
                        .id("ssh-reconnect-params")
                        .p(px(12.0))
                        .rounded(px(6.0))
                        .bg(theme.canvas)
                        .border_1()
                        .border_color(theme.line_soft)
                        .flex()
                        .flex_wrap()
                        .items_end()
                        .gap(px(16.0))
                        .children(
                            [
                                (tr("最多重试次数"), &inputs.attempts, tr("1–20 次")),
                                (tr("初始间隔（秒）"), &inputs.initial_delay, tr("1–300 秒")),
                                (tr("最大间隔（秒）"), &inputs.max_delay, tr("不小于初始间隔")),
                            ]
                            .into_iter()
                            .map(|(label, field, hint)| {
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(4.0))
                                    .text_xs()
                                    .child(
                                        div()
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(theme.text)
                                            .child(label),
                                    )
                                    .child(
                                        NumberInput::new(field)
                                            .small()
                                            .flex_none()
                                            .w(px(116.0))
                                            .accessibility_label(label),
                                    )
                                    .child(div().text_color(theme.secondary_text()).child(hint))
                            }),
                        )
                        .test_support(),
                )
            })
            .child(div().h(px(1.0)).bg(theme.line_soft))
            .child(described_row(
                theme,
                tr("SFTP 最大并行传输数"),
                tr("同时执行的 SFTP 上传或下载任务上限，修改后即时生效。"),
                NumberInput::new(&inputs.transfers)
                    .small()
                    .flex_none()
                    .w(px(120.0))
                    .accessibility_label(tr("SFTP 最大并行传输数"))
                    .into_any_element(),
            ))
            .when_some(ssh_error, |el, error| {
                el.child(
                    div()
                        .rounded(px(4.0))
                        .p(px(7.0))
                        .bg(theme.danger_soft)
                        .text_xs()
                        .text_color(theme.error_text())
                        .child(crate::i18n::error(&error)),
                )
            })
            .into_any_element(),
    );

    div()
        .flex()
        .flex_col()
        .gap(px(12.0))
        .child(appearance_card)
        .child(interaction_card)
        .child(buffer_card)
        .child(ssh_card)
        .into_any_element()
}
