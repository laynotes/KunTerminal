//! Reveal an inline action once, after its real (possibly wrapped) height
//! is known. Tracking the panel's own viewport keeps nested scrolling local.
use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gpui_kit::base::ScrollBounce;
use gpui_kit::component::InteractiveElementExt;
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::{AnyElement, Bounds, Pixels, ScrollHandle, div, prelude::*, px};

#[derive(Default)]
pub(super) struct PanelScroll {
    pub(super) handle: ScrollHandle,
    requested: RefCell<Option<String>>,
    previous: Rc<Cell<Option<(Pixels, Pixels)>>>,
}

impl PanelScroll {
    pub(super) fn viewport(&self, id: &'static str, content: impl IntoElement) -> AnyElement {
        // The children have already been built. An unmatched request (e.g.
        // a saved item hidden by a search filter) must not fire much later.
        self.requested.take();
        let area = div()
            .id("area")
            .size_full()
            .overflow_y_scroll()
            .lock_scroll_axis()
            .track_scroll(&self.handle)
            .child(content);
        div()
            .id(id)
            .relative()
            .flex_1()
            .min_h_0()
            .overflow_hidden()
            .child(ScrollBounce::new("bounce", &self.handle, area))
            .vertical_scrollbar(&self.handle)
            .into_any_element()
    }

    pub(super) fn request(&self, key: String) {
        self.previous.set(None);
        self.requested.replace(Some(key));
    }

    /// Undo only our own movement. A later wheel/trackpad gesture wins.
    pub(super) fn restore(&self) {
        self.requested.take();
        if let Some((before, after)) = self.previous.take() {
            let mut offset = self.handle.offset();
            if offset.y == after {
                offset.y = before;
                self.handle.set_offset(offset);
            }
        }
    }

    pub(super) fn reveal(&self, key: &str, content: impl IntoElement) -> AnyElement {
        self.reveal_edge(key, content, false)
    }

    pub(super) fn reveal_start(&self, key: &str, content: impl IntoElement) -> AnyElement {
        self.reveal_edge(key, content, true)
    }

    fn reveal_edge(&self, key: &str, content: impl IntoElement, start: bool) -> AnyElement {
        let container = div().flex_shrink_0().child(content);
        if self.requested.borrow().as_deref() != Some(key) {
            return container.into_any_element();
        }
        self.requested.take();
        let handle = self.handle.clone();
        let previous = self.previous.clone();
        container
            .on_children_prepainted(move |children, window, _| {
                let Some(&target) = children.first() else {
                    return;
                };
                let mut offset = handle.offset();
                let next = (offset.y + reveal_delta(handle.bounds(), target, start))
                    .clamp(-handle.max_offset().y, px(0.));
                if next != offset.y {
                    previous.set(Some((offset.y, next)));
                    offset.y = next;
                    handle.set_offset(offset);
                    window.request_animation_frame();
                }
            })
            .into_any_element()
    }
}

fn reveal_delta(view: Bounds<Pixels>, target: Bounds<Pixels>, start: bool) -> Pixels {
    if view.size.height <= px(0.) || target.size.height <= px(0.) {
        return px(0.);
    }
    let margin = px(8.);
    let top = view.top() + margin;
    let bottom = view.bottom() - margin;
    // For a very tall confirmation prioritize its action row. A newly
    // expanded group, conversely, should start at its heading.
    if target.size.height > view.size.height {
        return if start {
            top - target.top()
        } else {
            bottom - target.bottom()
        };
    }
    if target.bottom() > view.bottom() {
        (bottom - target.bottom()).max(view.top() - target.top())
    } else if target.top() < view.top() {
        (top - target.top()).min(view.bottom() - target.bottom())
    } else {
        px(0.)
    }
}
