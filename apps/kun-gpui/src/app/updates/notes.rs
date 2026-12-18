//! Release notes share the application's Markdown typography without any
//! terminal command actions, HTML interpretation or remote media requests.
use std::sync::Arc;

use crate::theme::KunTheme;
use gpui_kit::{
    AnyElement, App, ImageSource, StyleRefinement,
    base::TestSupportExt,
    component::text::{MarkdownExtensions, TextView, TextViewStyle},
    div,
    prelude::*,
    px, rems,
};

pub(super) fn render(id: &'static str, source: &str, theme: &KunTheme, _cx: &App) -> AnyElement {
    document(
        id,
        TextView::markdown("release-content", source.trim().to_owned()),
        theme,
    )
}

fn document(id: &'static str, view: TextView, theme: &KunTheme) -> AnyElement {
    let style = TextViewStyle::default()
        .paragraph_gap(rems(0.45))
        .heading_font_size(|level, _| {
            px(match level {
                1 => 16.,
                2 => 15.,
                _ => 13.5,
            })
        })
        .code_block(
            StyleRefinement::default()
                .bg(theme.canvas)
                .border_1()
                .border_color(theme.line_soft)
                .rounded(px(6.))
                .p(px(9.)),
        );
    let text = view
        .selectable(true)
        .style(style)
        .inline_code_style(
            StyleRefinement::default()
                .bg(theme.muted_soft)
                .text_color(theme.accent_text())
                .rounded(px(3.))
                .px(px(3.)),
        )
        .list_style(StyleRefinement::default().text_color(theme.accent_text()))
        .markdown_extensions(MarkdownExtensions::default().raw_html(false))
        .image_source(|_| ImageSource::Custom(Arc::new(|_, _| None)))
        // The explicit version history button handles outbound navigation.
        .link(|_, _| None);
    div()
        .id(id)
        .test_support()
        .w_full()
        .min_w_0()
        .text_size(px(13.))
        .line_height(px(20.))
        .whitespace_normal()
        .text_color(theme.text)
        .child(text)
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::ThemeSkin;
    use gpui_kit::{
        AppContext, Context, Entity, Render, TestAppContext, Window, base::Root,
        component::text::TextViewState, size, test::TestWindowExt,
    };

    struct Notes(Entity<TextViewState>);

    impl Render for Notes {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            document(
                "test-release-contents",
                TextView::new(&self.0),
                &KunTheme::for_skin(ThemeSkin::Paper),
            )
        }
    }

    #[gpui_kit::test]
    fn installed_notes_render_in_dark_mode_and_links_are_inert(cx: &mut TestAppContext) {
        struct Installed;
        impl Render for Installed {
            fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
                let theme = KunTheme::for_skin(ThemeSkin::Graphite);
                let source = concat!(
                    "[Open a file](file:///example.invalid) ",
                    "![image](https://example.invalid/image.png)"
                );
                let installed = include_str!("../../../../../packaging/release-notes.md");
                div()
                    .flex()
                    .flex_col()
                    .bg(theme.surface)
                    .child(super::render("test-link", source, &theme, cx))
                    .child(super::render("test-installed", installed, &theme, cx))
            }
        }
        cx.update(gpui_kit::init);
        let (_, cx) = cx.add_window_view(|window, cx| Root::new(cx.new(|_| Installed), window, cx));
        cx.simulate_resize(size(px(365.), px(650.)));
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.render_frame(cx);
            let notes = window.find("test-installed").bounds();
            assert!(notes.size.height > px(0.) && notes.size.width <= px(365.));
            window.click_at("test-link", gpui_kit::point(px(8.), px(9.)), cx);
        });
        assert_eq!(cx.opened_url(), None);
    }

    #[gpui_kit::test]
    fn readable_markdown_reflows_in_a_narrow_settings_page(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let source = concat!(
            "## 终端更新\n\n- **多平台** 打包\n- *改进* `SSH` 提示\n\n",
            "1. 选择服务器\n2. 连接\n\n",
            "The release notes should wrap on narrow displays without clipping the final words. ",
            "不同宽度下，中文和英文都应完整显示。\n\n",
            "```sh\necho hello\n```\n\n",
            "[说明](file:///etc/hosts)\n\n<img src=\"https://example.invalid/a\">"
        );
        let mut state = None;
        let (_, cx) = cx.add_window_view(|window, cx| {
            let text = cx.new(|cx| TextViewState::markdown(source, cx));
            state = Some(text.clone());
            Root::new(cx.new(|_| Notes(text)), window, cx)
        });
        let state = state.unwrap();
        let mut measure = |width| {
            cx.simulate_resize(size(px(width), px(780.)));
            cx.run_until_parked();
            cx.update(|window, cx| {
                window.render_frame(cx);
                let view = state.read(cx);
                let rendered = view.rendered_text();
                let text = rendered.as_str();
                for phrase in [
                    "终端更新",
                    "多平台",
                    "SSH",
                    "选择服务器",
                    "echo hello",
                    "说明",
                    "<img src=",
                ] {
                    assert!(text.contains(phrase), "{text}");
                }
                for marker in [
                    "## 终端",
                    "**多平台**",
                    "`SSH`",
                    "```sh",
                    "file:///etc/hosts",
                ] {
                    assert!(!text.contains(marker), "{text}");
                }
                let bounds = view.bounds();
                assert!(bounds.size.width > px(0.) && bounds.size.width <= px(width));
                bounds.size.height
            })
        };
        let wide = measure(760.);
        let narrow = measure(236.);
        assert!(narrow > wide, "narrow={narrow:?}, wide={wide:?}");
    }
}
