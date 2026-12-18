use super::*;
use gpui_kit::base::Popover;
use gpui_kit::{Anchor, Focusable};

impl TerminalWorkspace {
    pub(in crate::terminal_workspace) fn tab_list(
        &self,
        theme: &KunTheme,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let theme = theme.clone();
        let workspace = cx.weak_entity();
        let search = self.tab_tools.search.clone();
        let focus = search.read(cx).focus_handle(cx);
        let reset = search.clone();
        Popover::new("terminal-tab-list")
            .anchor(Anchor::TopRight)
            .offset(px(4.))
            .track_focus(&focus)
            .flex_shrink_0()
            .trigger_with(move |open, _, _| {
                icon_button(
                    "tab-list-trigger",
                    IconName::ChevronDown,
                    t("查找标签", "Find tab"),
                )
                .selected(open)
                .into_any_element()
            })
            .on_open_change(move |open, window, cx| {
                if !open {
                    reset.update(cx, |input, cx| input.set_value("", window, cx));
                } else {
                    reset.update(cx, |input, cx| {
                        input.set_placeholder(
                            t("搜索标签、用户或主机", "Search tabs, users or hosts"),
                            window,
                            cx,
                        )
                    });
                }
            })
            .content(move |_, window, cx| {
                let query = search.read(cx).value().trim().to_lowercase();
                let pop = cx.weak_entity();
                let Some(ws) = workspace.upgrade() else {
                    return div();
                };
                let state = ws.read(cx);
                let entries = state
                    .tabs
                    .iter()
                    .filter_map(|tab| {
                        let name = tab.title(state.tab_local(tab, cx));
                        let details = state.tab_details(tab, cx);
                        let prod = tab.layout.pane_ids().iter().any(|id| {
                            state.panes.get(id).is_some_and(|p| {
                                state.production_profile(p.read(cx).connection_id.as_deref(), cx)
                            })
                        });
                        (name.to_lowercase().contains(&query)
                            || details.to_lowercase().contains(&query))
                        .then(|| (tab.id.clone(), name, details, tab.options.clone(), prod))
                    })
                    .collect::<Vec<_>>();
                let len = entries.len();
                let selected = state.tab_tools.selected.min(len.saturating_sub(1));
                let picked = entries.get(selected).map(|e| e.0.clone());
                let popup = pop.clone();
                let nav = workspace.clone();
                let redo = workspace.clone();
                let reopen = pop.clone();
                let mut list = div()
                    .id("tab-search-options")
                    .min_h_0()
                    .max_h((window.viewport_size().height - px(170.)).clamp(px(60.), px(350.)))
                    .overflow_y_scroll()
                    .track_scroll(&state.tab_tools.scroll)
                    .flex()
                    .flex_col()
                    .gap(px(3.));
                for (idx, (id, title, details, opts, prod)) in entries.into_iter().enumerate() {
                    let target = workspace.clone();
                    let menu = pop.clone();
                    let active = state.active_tab_id.as_ref() == Some(&id);
                    let row =
                        gpui_kit::base::Button::new(SharedString::from(format!("switch-tab-{id}")))
                            .accessibility_label(title.clone())
                            .flex_shrink_0()
                            .justify_start()
                            .px(px(8.))
                            .h(px(36.))
                            .w_full()
                            .gap(px(6.))
                            .rounded(px(5.))
                            .when(idx == selected, |el| el.bg(theme.primary_soft))
                            .hover(|el| el.bg(theme.surface_hover))
                            .when_some(opts.color.color(), |el, color| {
                                el.child(div().size(px(7.)).rounded_full().bg(color))
                            })
                            .when(opts.pinned, |el| {
                                el.child(
                                    Icon::new(IconName::Pin)
                                        .size(px(12.))
                                        .text_color(theme.accent_text()),
                                )
                            })
                            .when(prod, |el| {
                                el.child(marks::production_badge(
                                    format!("prod-switch-{id}"),
                                    &theme,
                                ))
                            })
                            .child(
                                div()
                                    .min_w_0()
                                    .flex_1()
                                    .flex()
                                    .flex_col()
                                    .text_xs()
                                    .child(div().truncate().child(title.clone()))
                                    .when(!details.is_empty() && details != title, |el| {
                                        el.child(
                                            div()
                                                .text_size(px(10.))
                                                .truncate()
                                                .text_color(theme.secondary_text())
                                                .child(details.replace('\n', " • ")),
                                        )
                                    }),
                            )
                            .when(active, |el| {
                                el.child(
                                    Icon::new(IconName::Check)
                                        .size(px(14.))
                                        .text_color(theme.accent_text()),
                                )
                            })
                            .on_click(move |_, window, cx| {
                                let _ = menu.update(cx, |p, cx| p.dismiss(window, cx));
                                let _ =
                                    target.update(cx, |ws, cx| ws.activate_listed(&id, window, cx));
                            });
                    list = list.child(row);
                }
                div()
                    .w(px(325.))
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .p(px(8.))
                    .rounded(px(8.))
                    .shadow_lg()
                    .bg(theme.surface)
                    .text_color(theme.text)
                    .border_1()
                    .border_color(theme.line)
                    .capture_key_down(move |ev: &KeyDownEvent, window, cx| {
                        match ev.keystroke.key.as_str() {
                            "enter" if picked.is_some() => {
                                let _ = popup.update(cx, |p, cx| p.dismiss(window, cx));
                                let _ = nav.update(cx, |ws, cx| {
                                    ws.activate_listed(picked.as_deref().unwrap(), window, cx)
                                });
                            }
                            key @ ("up" | "down") if len > 0 => {
                                let _ = nav.update(cx, |ws, cx| {
                                    let next = if key == "down" {
                                        (selected + 1) % len
                                    } else {
                                        (selected + len - 1) % len
                                    };
                                    ws.tab_tools.selected = next;
                                    ws.tab_tools.scroll.scroll_to_item(next);
                                    cx.notify();
                                });
                            }
                            _ => return,
                        }
                        cx.stop_propagation();
                    })
                    .child(
                        Input::new(&search)
                            .small()
                            .prefix(Icon::new(IconName::Search).size(px(14.))),
                    )
                    .when(len == 0, |el| {
                        el.child(
                            div()
                                .text_xs()
                                .p(px(9.))
                                .text_color(theme.secondary_text())
                                .child(t("无匹配标签", "No matching tabs")),
                        )
                    })
                    .child(list)
                    .when(state.tab_tools.can_reopen(), |el| {
                        el.child(
                            crate::views::controls::compact_button(
                                "reopen-tab",
                                t("重新打开刚关闭的标签", "Reopen closed tab"),
                            )
                            .icon(IconName::Undo2)
                            .on_click(move |_, window, cx| {
                                let _ = reopen.update(cx, |p, cx| p.dismiss(window, cx));
                                let _ = redo.update(cx, |ws, cx| ws.reopen_tab(window, cx));
                            }),
                        )
                    })
            })
    }

    fn activate_listed(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.tabs.iter().any(|tab| tab.id == id) {
            self.select_tab(Some(id.to_owned()), cx);
            self.focus_active_terminal(window, cx);
            cx.notify();
        }
    }
}
