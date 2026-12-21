use super::*;
use crate::theme::KunTheme;
use crate::views::controls::{compact_button, icon_button, micro_button};
use gpui_kit::assets::IconName;
use gpui_kit::base::TestSupportExt;
use gpui_kit::component::button::ButtonVariants;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Disableable, Icon};
use gpui_kit::{Div, Entity, FontWeight, Role, SharedString, div, prelude::*, px};

pub(super) fn render(
    state: &Center,
    editor: &Entity<mirror_form::Editor>,
    theme: &KunTheme,
    cx: &App,
) -> Div {
    let enabled = state.prefs.mirrors_enabled();
    let sources = state.active_sources();
    let count = sources.iter().len();
    let mut header = div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(px(6.))
        .pb(px(6.))
        .child(
            div()
                .flex_grow(1.)
                .font_weight(FontWeight::SEMIBOLD)
                .child(t("更新来源", "Update sources")),
        );
    if enabled {
        let add = editor.clone();
        header = header
            .when(sources != state.prefs.ordered_sources(&[]), |el| {
                el.child(
                    compact_button("update-mirrors-reset", t("恢复默认顺序", "Reset order"))
                        .ghost()
                        .icon(IconName::RotateCcw)
                        .on_click(|_, _, cx| {
                            cx.global_mut::<Center>()
                                .configure(|p| p.mirror_order.clear());
                        }),
                )
            })
            .when(!state.prefs.removed_mirrors.is_empty(), |el| {
                el.child(
                    compact_button(
                        "update-mirrors-restore",
                        t("恢复内置镜像", "Restore built-ins"),
                    )
                    .ghost()
                    .icon(IconName::RotateCw)
                    .on_click(|_, _, cx| {
                        cx.global_mut::<Center>()
                            .configure(|p| p.removed_mirrors.clear());
                    }),
                )
            })
            .when(count > 1, |el| {
                el.child(
                    compact_button("update-mirrors-test-all", t("测试全部", "Test all"))
                        .outline()
                        .icon(IconName::Activity)
                        .disabled(
                            state
                                .probes
                                .values()
                                .any(|p| matches!(p, Probe::Running(_))),
                        )
                        .on_click(|_, _, cx| {
                            let sources = cx.global::<Center>().active_sources();
                            for mirror in sources.iter() {
                                Center::test_source(mirror.cloned(), cx);
                            }
                        }),
                )
            })
            .child(
                compact_button("update-mirror-add", t("添加镜像", "Add mirror"))
                    .outline()
                    .icon(IconName::Plus)
                    .on_click(move |_, window, cx| mirror_form::open(&add, None, window, cx)),
            );
    }
    let mut panel = div().min_w_0().pt(px(4.)).pb(px(10.)).child(header);
    if enabled && let Some(form) = mirror_form::render(editor, theme, cx) {
        panel = panel.child(form);
    }
    panel.children(
        sources
            .iter()
            .enumerate()
            .map(|(index, mirror)| row(state, editor, index, count, mirror, theme)),
    )
}

fn row(
    state: &Center,
    editor: &Entity<mirror_form::Editor>,
    index: usize,
    count: usize,
    mirror: Option<&Mirror>,
    theme: &KunTheme,
) -> Div {
    let id = mirror.map_or(GITHUB_ID, |m| m.id.as_ref());
    let name = mirror.map_or("GitHub", |m| m.name.as_ref());
    let probe = state.probes.get(id);
    let testing = matches!(probe, Some(Probe::Running(_)));
    let key = |action: &str| SharedString::from(format!("update-mirror-{action}-{id}"));
    let mut label = div()
        .flex()
        .items_center()
        .gap(px(6.))
        .min_w_0()
        .flex_1()
        .child(
            div()
                .w(px(16.))
                .flex_shrink_0()
                .text_color(theme.secondary_text())
                .child((index + 1).to_string()),
        )
        .child(
            div()
                .id(key("name"))
                .test_support()
                .aria_label(name.to_owned())
                .min_w_0()
                .truncate()
                .child(name.to_owned()),
        );
    if mirror.is_none() {
        label = label.child(
            div()
                .flex_shrink_0()
                .px(px(6.))
                .py(px(2.))
                .rounded(px(4.))
                .bg(theme.primary_soft)
                .text_color(theme.accent_text())
                .child(t("直连", "Direct")),
        );
    }
    // Keep both outcomes in the same column. A long error can shrink before
    // it would displace the controls, with the full reason available on hover.
    let mut summary = div()
        .flex()
        .flex_1()
        .min_w(px(136.))
        .items_center()
        .gap(px(6.))
        .child(label.min_w(px(120.)));
    if let Some(Probe::Finished(result)) = probe {
        let (icon, color, text) = match result {
            Ok(elapsed) => (
                IconName::Check,
                theme.accent_text(),
                format!("{} ms", elapsed.as_millis()),
            ),
            Err(message) => (
                IconName::CircleAlert,
                theme.error_text(),
                crate::i18n::error(message).replace("GitHub", name),
            ),
        };
        let tip = text.clone();
        summary = summary.min_w(px(210.)).child(
            div()
                .id(key("status"))
                .test_support()
                .role(Role::Status)
                .aria_label(text.clone())
                .flex()
                .min_w_0()
                .items_center()
                .gap(px(4.))
                .mr(px(6.))
                .text_color(color)
                .when(result.is_err(), |el| {
                    el.tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                })
                .child(
                    Icon::new(icon)
                        .size(px(13.))
                        .flex_shrink_0()
                        .text_color(color),
                )
                .child(div().min_w_0().truncate().child(text)),
        );
    }
    let mut tools = div()
        .flex()
        .flex_wrap()
        .justify_end()
        .items_center()
        .gap(px(2.))
        .max_w_full();
    if let Some(source) = mirror.filter(|m| m.is_custom()) {
        let editor = editor.clone();
        let edit = source.clone();
        tools = tools.child(
            icon_button(key("edit"), IconName::Pencil, t("编辑镜像", "Edit mirror"))
                .on_click(move |_, window, cx| mirror_form::open(&editor, Some(&edit), window, cx)),
        );
    }
    if count > 1 {
        for (action, icon, caption, delta, disabled) in [
            (
                "up",
                IconName::ChevronUp,
                t("上移", "Move up"),
                -1,
                index == 0,
            ),
            (
                "down",
                IconName::ChevronDown,
                t("下移", "Move down"),
                1,
                index + 1 == count,
            ),
        ] {
            tools = tools.child(
                icon_button(key(action), icon, caption)
                    .disabled(disabled)
                    .on_click(move |_, _, cx| {
                        cx.global_mut::<Center>().configure(|prefs| {
                            prefs.move_source(index, delta);
                        });
                    }),
            );
        }
    }
    if mirror.is_some() {
        let remove_id = id.to_owned();
        let editor = editor.clone();
        tools = tools.child(
            icon_button(
                key("delete"),
                IconName::Trash,
                t("删除镜像", "Delete mirror"),
            )
            .on_click(move |_, window, cx| {
                if cx.global_mut::<Center>().remove_mirror(&remove_id)
                    && editor.read(cx).editing(&remove_id)
                {
                    mirror_form::close(&editor, window, cx);
                }
            }),
        );
    } else if count > 1 {
        // Keep the move buttons aligned with rows that have a delete button.
        tools = tools.child(div().w(px(28.)).flex_shrink_0());
    }
    let target = mirror.cloned();
    tools = tools.child(
        micro_button(
            key("test"),
            if testing {
                t("测试中…", "Testing…")
            } else {
                t("测试连接", "Test connection")
            },
        )
        .outline()
        .ml(px(6.))
        .disabled(testing)
        .tooltip(t(
            "仅测试此来源，耗时包含获取和验证更新清单。",
            "Fetch and verify the signed update manifest from this source only.",
        ))
        .on_click(move |_, _, cx| Center::test_source(target.clone(), cx)),
    );
    div()
        .min_w_0()
        .border_t_1()
        .border_color(theme.line_soft)
        .py(px(5.))
        .flex()
        .flex_wrap()
        .items_center()
        .justify_end()
        .gap(px(4.))
        .child(summary)
        .child(tools)
}
