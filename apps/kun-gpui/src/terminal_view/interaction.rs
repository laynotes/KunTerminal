use gpui_kit::assets::IconName;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{Disableable, Icon, Sizable};
use gpui_kit::{AnyElement, AppContext, Context, Entity, Window, div, prelude::*, px};
use kun_terminal::engine::TerminalMatch;

use super::{GridCellPoint, KunTheme, TerminalEngine, TerminalSelection, TerminalView};
use crate::views::controls::{enter_popover, small_icon_button};

pub(super) struct TerminalSearch {
    input: Entity<InputState>,
    current: Option<TerminalMatch>,
    index: usize,
    total: usize,
}

impl TerminalView {
    pub(crate) fn reveal_history(
        &mut self,
        command: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.engine.is_alt_screen() || self.engine.search_text(command).is_empty() {
            return false;
        }
        self.open_search(window, cx);
        if let Some(search) = &self.search {
            search.input.clone().update(cx, |input, cx| {
                input.set_value(command.to_owned(), window, cx)
            });
        }
        true
    }

    pub(crate) fn open_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.dismiss_selection_offer(cx);
        if let Some(search) = &self.search {
            let input = search.input.clone();
            cx.focus_view(&input, window);
            input.update(cx, |input, cx| input.select_all(window, cx));
            return;
        }
        let input = cx.new(|cx| InputState::new(window, cx));
        crate::i18n::placeholder(&input, "搜索终端缓冲区", window, cx);
        cx.subscribe_in(&input, window, |view, _, event, _, cx| match event {
            InputEvent::Change => view.search_buffer(0, cx),
            InputEvent::PressEnter { shift, .. } => {
                view.search_buffer(if *shift { -1 } else { 1 }, cx)
            }
            _ => {}
        })
        .detach();
        cx.focus_view(&input, window);
        self.search = Some(TerminalSearch {
            input,
            current: None,
            index: 0,
            total: 0,
        });
        cx.notify();
    }

    pub(super) fn close_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.search = None;
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    fn search_buffer(&mut self, step: isize, cx: &mut Context<Self>) {
        let Some(search) = &mut self.search else {
            return;
        };
        let query = search.input.read(cx).value();
        let results = self.engine.search_text(query.as_ref());
        search.total = results.len();
        search.current = None;
        if !results.is_empty() {
            search.index = if step == 0 {
                results.len() - 1
            } else {
                (search.index as isize + step).rem_euclid(results.len() as isize) as usize
            };
            let hit = &results[search.index];
            let (offset, _) = self.engine.scroll_position();
            let top = -(offset as i32);
            let row = hit.start().line.0;
            search.current = Some(hit.clone());
            self.drag_anchor = None;
            self.selection = None;
            if row < top || row >= top + self.engine.rows() as i32 {
                self.engine.scroll_display(top - row);
                self.reveal_scrollbar(cx);
            }
        }
        cx.notify();
    }

    pub(super) fn visible_search_match(&self) -> Option<TerminalSelection> {
        let hit = self.search.as_ref()?.current.as_ref()?;
        let (offset, _) = self.engine.scroll_position();
        let start = hit.start().line.0 + offset as i32;
        let end = hit.end().line.0 + offset as i32;
        let height = self.engine.rows() as i32;
        if start >= height || end < 0 {
            return None;
        }
        Some(TerminalSelection {
            anchor: GridCellPoint {
                row: start.max(0) as usize,
                col: if start < 0 { 0 } else { hit.start().column.0 },
            },
            head: GridCellPoint {
                row: end.min(height - 1) as usize,
                col: if end >= height {
                    self.engine.cols() - 1
                } else {
                    hit.end().column.0
                },
            },
        })
    }

    pub(super) fn render_search(
        &self,
        theme: &KunTheme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let search = self.search.as_ref()?;
        let has_query = !search.input.read(cx).value().trim().is_empty();
        let count = if search.total == 0 {
            crate::i18n::tr("无匹配").into()
        } else {
            format!("{} / {}", search.index + 1, search.total)
        };
        let matched = search.total != 0;
        Some(enter_popover(
            div()
                .id("terminal-buffer-search")
                .absolute()
                .top(px(8.0))
                .right(px(17.0))
                .w(px(339.0))
                .max_w_full()
                .occlude()
                .on_any_mouse_down(|_, _, cx| cx.stop_propagation())
                .bg(theme.surface)
                .border_1()
                .border_color(theme.line)
                .rounded(px(6.0))
                .shadow_md()
                .p(px(5.0))
                .flex()
                .items_center()
                .gap(px(3.0))
                .text_xs()
                .text_color(theme.text)
                .child(
                    div().flex_1().min_w_0().child(
                        Input::new(&search.input)
                            .small()
                            .aria_label(crate::i18n::tr("搜索终端缓冲区"))
                            .prefix(
                                Icon::new(IconName::Search)
                                    .size(px(13.0))
                                    .text_color(theme.secondary_text()),
                            ),
                    ),
                )
                .when(has_query, |el| {
                    el.child(
                        div()
                            .flex_shrink_0()
                            .px(px(4.0))
                            .text_size(px(11.0))
                            .font_family("monospace")
                            .text_color(if matched {
                                theme.secondary_text()
                            } else {
                                theme.warning_text()
                            })
                            .child(count),
                    )
                })
                .child(
                    small_icon_button(
                        "search-prev",
                        IconName::ArrowUp,
                        crate::i18n::tr("上一个匹配 · Shift+Enter"),
                    )
                    .disabled(!matched)
                    .on_click(cx.listener(|view, _, window, cx| {
                        view.search_buffer(-1, cx);
                        view.open_search(window, cx);
                    })),
                )
                .child(
                    small_icon_button(
                        "search-next",
                        IconName::ArrowDown,
                        crate::i18n::tr("下一个匹配 · Enter"),
                    )
                    .disabled(!matched)
                    .on_click(cx.listener(|view, _, window, cx| {
                        view.search_buffer(1, cx);
                        view.open_search(window, cx);
                    })),
                )
                .child(
                    small_icon_button(
                        "search-close",
                        IconName::X,
                        crate::i18n::tr("关闭搜索 · Esc"),
                    )
                    .on_click(cx.listener(|view, _, window, cx| view.close_search(window, cx))),
                ),
            "terminal-search-enter",
            cx,
        ))
    }
}
