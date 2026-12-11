use gpui_kit::assets::IconName;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{Disableable, Icon, Sizable};
use gpui_kit::{
    AnyElement, AppContext, Context, Entity, MouseButton, MouseDownEvent, Pixels, Window, div,
    prelude::*, px, relative,
};
use kun_terminal::engine::TerminalMatch;

use super::{GridCellPoint, KunTheme, TerminalEngine, TerminalSelection, TerminalView};
use crate::views::controls::icon_button;

pub(super) struct TerminalSearch {
    input: Entity<InputState>,
    current: Option<TerminalMatch>,
    index: usize,
    total: usize,
}

impl TerminalView {
    pub(super) fn open_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(search) = &self.search {
            cx.focus_view(&search.input, window);
            return;
        }
        let input =
            cx.new(|cx| InputState::new(window, cx).placeholder(crate::i18n::tr("搜索终端缓冲区")));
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
            if row < top || row >= top + self.engine.rows() as i32 {
                self.engine.scroll_display(top - row);
            }
            search.current = Some(hit.clone());
            self.selection = None;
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
            "无匹配".into()
        } else {
            format!("{} / {}", search.index + 1, search.total)
        };
        let matched = search.total != 0;
        Some(
            div()
                .id("terminal-buffer-search")
                .absolute()
                .top(px(8.0))
                .right(px(17.0))
                .w(px(339.0))
                .max_w_full()
                .occlude()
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
                    icon_button("search-prev", IconName::ArrowUp, "上一个匹配 · Shift+Enter")
                        .disabled(!matched)
                        .on_click(cx.listener(|view, _, window, cx| {
                            view.search_buffer(-1, cx);
                            view.open_search(window, cx);
                        })),
                )
                .child(
                    icon_button("search-next", IconName::ArrowDown, "下一个匹配 · Enter")
                        .disabled(!matched)
                        .on_click(cx.listener(|view, _, window, cx| {
                            view.search_buffer(1, cx);
                            view.open_search(window, cx);
                        })),
                )
                .child(
                    icon_button("search-close", IconName::X, "关闭搜索 · Esc")
                        .on_click(cx.listener(|view, _, window, cx| view.close_search(window, cx))),
                )
                .into_any_element(),
        )
    }

    pub(super) fn scroll_from_pointer(&mut self, y: Pixels, cx: &mut Context<Self>) {
        let Some(bounds) = self.last_bounds else {
            return;
        };
        let (offset, history) = self.engine.scroll_position();
        let progress = ((y - bounds.top()) / bounds.size.height.max(px(1.0))).clamp(0.0, 1.0);
        let desired = ((1.0 - progress) * history as f32).round() as i32;
        self.engine.scroll_display(desired - offset as i32);
        cx.notify();
    }

    pub(super) fn scrollbar(&self, theme: &KunTheme, cx: &mut Context<Self>) -> AnyElement {
        let (offset, history) = self.engine.scroll_position();
        let visible = self.engine.rows() as f32;
        let minimum = self.last_bounds.map_or(0.0, |bounds| {
            (px(12.0) / bounds.size.height.max(px(12.0))).min(1.0)
        });
        let fraction = (visible / (history as f32 + visible)).max(minimum);
        let position =
            (1.0 - fraction) * (history.saturating_sub(offset)) as f32 / history.max(1) as f32;
        div()
            .id("terminal-scrollbar")
            .relative()
            .flex_shrink_0()
            .w(px(8.0))
            .h_full()
            .when(history > 0, |el| {
                el.bg(theme.surface)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|view, event: &MouseDownEvent, _, cx| {
                            view.scrollbar_dragging = true;
                            view.scroll_from_pointer(event.position.y, cx);
                            cx.stop_propagation();
                        }),
                    )
                    .child(
                        div()
                            .absolute()
                            .left_0()
                            .w_full()
                            .top(relative(position))
                            .h(relative(fraction))
                            .rounded(px(4.0))
                            .bg(theme.secondary_text().opacity(0.68)),
                    )
            })
            .into_any_element()
    }
}
