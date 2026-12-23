use std::time::Duration;

use gpui_kit::base::motion;
use gpui_kit::{
    AnyElement, Context, MouseButton, MouseDownEvent, Pixels, ScrollEvent, Task, TouchPhase,
    Window, div, prelude::*, px, relative,
};
use kun_terminal::TerminalEngine;

use super::{KunTheme, TerminalView};

const IDLE_DELAY: Duration = Duration::from_millis(800);
const TRACK_WIDTH: Pixels = px(12.0);

#[derive(Default)]
pub(super) struct TerminalScrollbar {
    /// Fraction of the thumb length grabbed by the pointer.
    pub(super) grab: Option<f32>,
    hide_timer: Option<Task<()>>,
    pending_lines: f32,
}

impl TerminalScrollbar {
    fn opacity(&self, hovered: bool) -> f32 {
        if self.grab.is_some() {
            0.62
        } else if hovered {
            0.48
        } else if self.hide_timer.is_some() {
            0.28
        } else {
            0.0
        }
    }

    fn take_lines(&mut self, delta: f32, phase: TouchPhase) -> i32 {
        if phase == TouchPhase::Cancelled {
            self.pending_lines = 0.0;
            return 0;
        }
        if phase == TouchPhase::Started || self.pending_lines * delta < 0.0 {
            self.pending_lines = 0.0;
        }
        self.pending_lines += delta;
        let lines = self.pending_lines.trunc();
        self.pending_lines -= lines;
        lines as i32
    }
}

/// Coordinates are fractions of the track. Terminal offsets count rows up from the bottom.
struct Thumb {
    top: f32,
    length: f32,
}

impl Thumb {
    fn new(offset: usize, history: usize, rows: usize, height: Pixels) -> Option<Self> {
        if history == 0 || height <= px(0.0) {
            return None;
        }
        let minimum = (px(20.0) / height).min(0.5);
        let length = (rows as f32 / (rows + history) as f32).max(minimum);
        let top = (1.0 - length) * history.saturating_sub(offset) as f32 / history as f32;
        Some(Self { top, length })
    }

    fn grab_at(&self, pointer: f32) -> f32 {
        if (self.top..=self.top + self.length).contains(&pointer) {
            ((pointer - self.top) / self.length).clamp(0.0, 1.0)
        } else {
            // A track click centers the thumb on the pointer.
            0.5
        }
    }

    fn offset_at(&self, pointer: f32, grab: f32, history: usize) -> usize {
        let progress = ((pointer - grab * self.length) / (1.0 - self.length)).clamp(0.0, 1.0);
        ((1.0 - progress) * history as f32).round() as usize
    }
}

impl TerminalView {
    pub(super) fn on_scroll_wheel(
        &mut self,
        event: &ScrollEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.dismiss_selection_offer(cx);
        let height = self.line_height.max(px(1.0));
        let delta = event.delta.pixel_delta(height).y / height;
        let lines = self.scrollbar.take_lines(delta, event.touch_phase);
        if lines == 0 {
            return;
        }
        if self.engine.is_alt_screen() {
            let seq = if lines > 0 { b"\x1b[A" } else { b"\x1b[B" };
            for _ in 0..lines.unsigned_abs().min(5) {
                let _ = self.transport.write(seq);
            }
            return;
        }
        let (offset, _) = self.engine.scroll_position();
        self.engine.scroll_display(lines);
        if self.engine.scroll_position().0 != offset {
            self.reveal_scrollbar(cx);
            cx.notify();
        }
    }

    // Only intentional navigation reveals the thumb. Streaming output can run indefinitely.
    pub(super) fn reveal_scrollbar(&mut self, cx: &mut Context<Self>) {
        self.scrollbar.hide_timer = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(IDLE_DELAY).await;
            let _ = this.update(cx, |view, cx| {
                view.scrollbar.hide_timer = None;
                cx.notify();
            });
        }));
    }

    pub(super) fn scroll_from_pointer(&mut self, y: Pixels, cx: &mut Context<Self>) {
        let Some(bounds) = self.last_bounds else {
            return;
        };
        let (offset, history) = self.engine.scroll_position();
        let Some(thumb) = Thumb::new(offset, history, self.engine.rows(), bounds.size.height)
        else {
            return;
        };
        let pointer = (y - bounds.top()) / bounds.size.height;
        let grab = *self
            .scrollbar
            .grab
            .get_or_insert_with(|| thumb.grab_at(pointer));
        let desired = thumb.offset_at(pointer, grab, history);
        if desired != offset {
            self.engine.scroll_display(desired as i32 - offset as i32);
            cx.notify();
        }
    }

    pub(super) fn render_scrollbar(
        &self,
        theme: &KunTheme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let hover = window.use_state(cx, |_, _| false);
        let hovered = *hover.read(cx) && self.drag_anchor.is_none();
        // Keep the hit area fixed so showing the thumb never changes the PTY column count.
        let track = div()
            .id("terminal-scrollbar")
            .relative()
            .flex_shrink_0()
            .cursor_default()
            .w(TRACK_WIDTH)
            .h_full()
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .on_hover(move |over, _, cx| {
                hover.update(cx, |hovered, cx| {
                    *hovered = *over;
                    cx.notify();
                });
            });
        let (offset, history) = self.engine.scroll_position();
        let height = self
            .last_bounds
            .map_or(px(0.0), |bounds| bounds.size.height);
        let Some(thumb) = Thumb::new(offset, history, self.engine.rows(), height) else {
            return track.into_any_element();
        };

        let expanded = self.scrollbar.grab.is_some() || hovered;
        let alpha = self.scrollbar.opacity(hovered);
        let opacity = motion::transition(
            "terminal-thumb-opacity",
            alpha,
            motion::Transition::new(Duration::from_millis(if alpha > 0.0 { 65 } else { 180 })),
            window,
            cx,
        );
        let width = motion::transition(
            "terminal-thumb-width",
            px(if expanded { 5.0 } else { 3.0 }),
            motion::Transition::new(Duration::from_millis(120)),
            window,
            cx,
        );
        track
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|view, event: &MouseDownEvent, window, cx| {
                    window.prevent_default();
                    cx.stop_propagation();
                    view.drag_anchor = None;
                    view.scrollbar.pending_lines = 0.0;
                    view.scroll_from_pointer(event.position.y, cx);
                    cx.notify();
                }),
            )
            .when(opacity > 0.0, |el| {
                el.child(
                    div()
                        .absolute()
                        .right(px(3.0))
                        .w(width)
                        .top(relative(thumb.top))
                        .h(relative(thumb.length))
                        .rounded_full()
                        .bg(theme.secondary_text().opacity(opacity)),
                )
            })
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn idle_panes_hide_independently_and_dragging_keeps_the_thumb_visible() {
        let mut left = TerminalScrollbar::default();
        let right = TerminalScrollbar::default();
        assert_eq!(left.opacity(false), 0.0);
        left.hide_timer = Some(Task::ready(()));
        assert!(left.opacity(false) > 0.0);
        assert!(left.opacity(true) > left.opacity(false));
        assert_eq!(right.opacity(false), 0.0);
        left.grab = Some(0.25);
        left.hide_timer = None;
        assert!(left.opacity(false) > 0.0);
        left.grab = None;
        assert_eq!(left.opacity(false), 0.0);
    }

    #[test]
    fn grabbing_the_thumb_preserves_the_current_row() {
        for history in [1, 40, 10_000] {
            for offset in [0, history / 2, history] {
                let thumb = Thumb::new(offset, history, 40, px(800.0)).unwrap();
                for fraction in [0.05, 0.5, 0.95] {
                    let pointer = thumb.top + fraction * thumb.length;
                    let grab = thumb.grab_at(pointer);
                    assert_eq!(thumb.offset_at(pointer, grab, history), offset);
                    assert_eq!(thumb.offset_at(-0.1, grab, history), history);
                    assert_eq!(thumb.offset_at(1.1, grab, history), 0);
                }
            }
        }
    }

    #[test]
    fn track_clicks_center_the_thumb_and_empty_buffers_have_no_thumb() {
        assert!(Thumb::new(0, 0, 30, px(600.0)).is_none());
        assert!(Thumb::new(0, 10, 30, px(0.0)).is_none());
        let thumb = Thumb::new(0, 10_000, 30, px(600.0)).unwrap();
        assert_eq!(thumb.length, 20.0 / 600.0);
        let grab = thumb.grab_at(0.5);
        assert_eq!(thumb.offset_at(0.5, grab, 10_000), 5_000);
    }

    #[test]
    fn fine_wheel_deltas_accumulate_per_gesture_and_direction() {
        let mut bar = TerminalScrollbar::default();
        assert_eq!(bar.take_lines(0.25, TouchPhase::Started), 0);
        assert_eq!(bar.take_lines(0.25, TouchPhase::Moved), 0);
        assert_eq!(bar.take_lines(0.75, TouchPhase::Moved), 1);
        assert_eq!(bar.take_lines(-0.5, TouchPhase::Moved), 0);
        assert_eq!(bar.take_lines(-0.5, TouchPhase::Moved), -1);
        assert_eq!(bar.take_lines(0.75, TouchPhase::Moved), 0);
        assert_eq!(bar.take_lines(0.5, TouchPhase::Started), 0);
        assert_eq!(bar.take_lines(1.0, TouchPhase::Cancelled), 0);
        assert_eq!(bar.take_lines(0.5, TouchPhase::Moved), 0);
    }
}
