use gpui_kit::assets::IconName;
use gpui_kit::component::Icon;
use gpui_kit::{AnyElement, div, prelude::*, px};

use crate::theme::KunTheme;

pub fn render_ide_view(theme: &KunTheme) -> AnyElement {
    div()
        .size_full()
        .flex()
        .flex_row()
        .bg(theme.canvas)
        .text_color(theme.text)
        .child(
            // Left FileTreePanel (260px matching IdeView.tsx)
            div()
                .w(px(260.0))
                .h_full()
                .flex_shrink_0()
                .bg(theme.surface)
                .border_r_1()
                .border_color(theme.line)
                .flex()
                .flex_col()
                .child(
                    div()
                        .h(px(40.0))
                        .px(px(12.0))
                        .border_b_1()
                        .border_color(theme.line_soft)
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .child(Icon::new(IconName::Folder).size(px(15.0)).text_color(theme.primary))
                        .child(
                            div()
                                .text_xs()
                                .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                .child("EXPLORER"),
                        ),
                )
                .child(
                    div()
                        .p(px(14.0))
                        .text_xs()
                        .text_color(theme.muted)
                        .child("M1 保留 Cloud IDE 三栏布局壳；远端文件树将在 M4 对接 SFTP。"),
                ),
        )
        .child(
            // Right column: EditorPanel + bottom TerminalPanel (250px matching IdeView.tsx)
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .flex()
                        .flex_col()
                        .items_center()
                        .justify_center()
                        .gap(px(10.0))
                        .child(Icon::new(IconName::Code).size(px(36.0)).text_color(theme.primary))
                        .child(
                            div()
                                .text_sm()
                                .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                .child("Cloud IDE 编辑器区"),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(theme.muted)
                                .child("后续基于 GPUI 编辑器接入语法高亮与远端保存。"),
                        ),
                )
                .child(
                    div()
                        .h(px(250.0))
                        .bg(theme.surface)
                        .border_t_1()
                        .border_color(theme.line)
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .h(px(32.0))
                                .px(px(12.0))
                                .border_b_1()
                                .border_color(theme.line_soft)
                                .flex()
                                .items_center()
                                .gap(px(8.0))
                                .child(
                                    Icon::new(IconName::Terminal)
                                        .size(px(14.0))
                                        .text_color(theme.muted_strong),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                        .text_color(theme.muted_strong)
                                        .child("IDE TERMINAL"),
                                ),
                        )
                        .child(
                            div()
                                .flex_1()
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_xs()
                                .text_color(theme.muted)
                                .child("IDE 内嵌终端槽位将在 M3/M4 复用 TerminalView 组件。"),
                        ),
                ),
        )
        .into_any_element()
}
