use gpui_kit::assets::IconName;
use gpui_kit::base::TestSupportExt;
use gpui_kit::component::Selectable;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::{Context, FontWeight, div, prelude::*, px};

use super::{AiPanel, SubDrawer};
use crate::i18n::tr;
use crate::theme::KunTheme;
use crate::views::controls::{Button, icon_button, icon_tile};

impl AiPanel {
    fn drawer_button(&self, drawer: SubDrawer, cx: &Context<Self>) -> Button {
        let (id, icon, label) = match drawer {
            SubDrawer::Memory => ("ai-peek-memory", IconName::Bookmark, tr("主机记忆")),
            SubDrawer::History => ("ai-history", IconName::ClockArrowLeft, tr("历史会话")),
        };
        let open = self.copilot.sub_drawer == Some(drawer);
        icon_button(id, icon, label)
            .selected(open)
            .aria_expanded(open)
            .on_click(cx.listener(move |panel, _, window, cx| {
                panel.copilot.sub_drawer =
                    (panel.copilot.sub_drawer != Some(drawer)).then_some(drawer);
                if panel.copilot.sub_drawer == Some(SubDrawer::History) {
                    panel.open_history(window, cx);
                }
                cx.notify();
            }))
    }

    pub(super) fn render_header(
        &self,
        production: bool,
        theme: &KunTheme,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let title = self.host.title.clone();
        // Only text yields space when the panel narrows. Keep the production
        // badge and all four hit targets outside the truncation area.
        let identity = div()
            .min_w_0()
            .flex_1()
            .flex()
            .flex_col()
            .gap(px(2.))
            .child(
                div()
                    .flex()
                    .min_w_0()
                    .items_center()
                    .gap(px(5.))
                    .child(
                        div()
                            .id("ai-header-title")
                            .min_w_0()
                            .truncate()
                            .text_xs()
                            .line_height(px(16.))
                            .font_weight(FontWeight::BOLD)
                            .child(tr("运维 AI 助手"))
                            .test_support(),
                    )
                    .when(production, |row| {
                        row.child(
                            div()
                                .id("ai-header-production")
                                .flex_shrink_0()
                                .px(px(5.))
                                .rounded(px(4.))
                                .bg(theme.danger_soft)
                                .text_color(theme.error_text())
                                .text_size(px(10.))
                                .line_height(px(15.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(tr("生产"))
                                .test_support(),
                        )
                    }),
            )
            .child(
                div()
                    .id("ai-header-host")
                    .min_w_0()
                    .truncate()
                    .text_size(px(11.))
                    .line_height(px(14.))
                    .text_color(theme.secondary_text())
                    .child(title.clone())
                    .tooltip(move |window, cx| Tooltip::new(title.clone()).build(window, cx))
                    .test_support(),
            );
        let actions = div()
            .flex_shrink_0()
            .flex()
            .items_center()
            .gap(px(2.))
            .child(
                icon_button("ai-new-chat", IconName::Plus, tr("新建对话")).on_click(
                    cx.listener(|panel, _, window, cx| panel.start_new_ai_chat(window, cx)),
                ),
            )
            .child(self.drawer_button(SubDrawer::History, cx))
            .when(self.host.connection_id.is_some(), |row| {
                row.child(self.drawer_button(SubDrawer::Memory, cx))
            })
            .child(
                icon_button("ai-close", IconName::X, tr("收起 AI 助手"))
                    .on_click(cx.listener(|panel, _, _, cx| panel.dismiss(cx))),
            );
        div()
            .id("ai-header")
            .h(px(48.))
            .flex_shrink_0()
            .flex()
            .items_center()
            .gap(px(8.))
            .px(px(10.))
            .border_b_1()
            .border_color(theme.line_soft)
            .child(icon_tile(theme, IconName::Sparkles))
            .child(identity)
            .child(actions)
            .test_support()
    }
}

#[cfg(test)]
mod tests {
    use super::super::AiHost;
    use super::*;
    use crate::app::ai_settings::AiProviders;
    use gpui_kit::{AppContext, TestAppContext, WeakEntity, base::Root, size, test::TestWindowExt};
    use kun_proto::Connection;

    #[gpui_kit::test]
    fn narrow_header_reserves_room_for_host_and_memory_actions(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            cx.set_global(AiProviders::default());
            cx.set_reduce_motion(true);
        });
        let mut panel = None;
        let (_, cx) = cx.add_window_view(|window, cx| {
            let view = cx.new(|cx| {
                let mut view = AiPanel::new(WeakEntity::new_invalid(), window, cx);
                let mut profile = Connection {
                    id: "header-test".into(),
                    name: "production-cluster-primary-api-node".repeat(5),
                    ..Default::default()
                };
                profile.marks.production = true;
                view.mount(
                    AiHost::ide(Some(&profile), None, cx),
                    340.,
                    &KunTheme::light(),
                    false,
                    window,
                    cx,
                );
                view
            });
            panel = Some(view.clone());
            Root::new(view, window, cx)
        });
        let panel = panel.unwrap();
        cx.simulate_resize(size(px(340.), px(700.)));
        cx.run_until_parked();
        for locale in ["zh", "en"] {
            cx.update(|window, cx| {
                crate::i18n::set_language(locale, cx);
                window.render_frame(cx);
                let header = window.find("ai-header").bounds();
                let title = window.find("ai-header-title").bounds();
                let prod = window.find("ai-header-production").bounds();
                let host = window.find("ai-header-host").bounds();
                assert!(title.top() >= header.top() + px(5.));
                assert!(title.bottom() <= host.top());
                assert!(title.right() < prod.left());
                assert!(host.bottom() <= header.bottom() - px(5.));
                let mut edge = prod.right().max(host.right());
                for id in ["ai-new-chat", "ai-history", "ai-peek-memory", "ai-close"] {
                    let action = window.find(id).bounds();
                    assert!(
                        edge < action.left() && action.right() < header.right(),
                        "{id}: {action:?}"
                    );
                    assert_eq!(action.size, size(px(28.), px(28.)));
                    assert!((action.center().y - header.center().y).abs() <= px(1.));
                    edge = action.right();
                }
                window.click("ai-peek-memory", cx);
                window.render_frame(cx);
                assert!(window.find("ai-open-mem-settings").visible());
                assert!(panel.read(cx).copilot.sub_drawer == Some(SubDrawer::Memory));
                window.click("ai-history", cx);
                window.render_frame(cx);
                assert!(window.find_all("ai-open-mem-settings").is_empty());
                assert!(panel.read(cx).copilot.sub_drawer == Some(SubDrawer::History));
                window.click("ai-history", cx);
                assert!(panel.read(cx).copilot.sub_drawer.is_none());
            });
        }
        cx.update(|window, cx| {
            crate::i18n::set_language("zh", cx);
            panel.update(cx, |panel, cx| {
                panel.bind_host(AiHost::terminal(None, cx), window, cx);
                cx.notify();
            });
            window.render_frame(cx);
            assert!(window.find_all("ai-peek-memory").is_empty());
            assert!(window.find_all("ai-header-production").is_empty());
        });
    }
}
