//! Connection and group drags are local to this window. A drag carries only
//! public labels and profile IDs, never a Connection or a resolved route.
use super::*;
use gpui_kit::base::ScrollBounce;
use gpui_kit::component::scroll::AutoScroll;
use gpui_kit::{Div, EntityId, Pixels, Point, ScrollHandle, Stateful, Subscription};

#[derive(Clone, Default)]
pub(crate) struct DragState {
    pub(crate) rows: ScrollHandle,
    pub(crate) groups: ScrollHandle,
}

pub(super) fn viewport(
    id: &'static str,
    element: Stateful<Div>,
    scroll: &ScrollHandle,
    theme: &KunTheme,
) -> impl IntoElement + use<> {
    let list = element
        .size_full()
        .overflow_y_scroll()
        .lock_scroll_axis()
        .track_scroll(scroll);
    div()
        .id(id)
        .relative()
        .flex_1()
        .min_h_0()
        .overflow_hidden()
        .child(ScrollBounce::new("bounce", scroll, list))
        .child(ListScrollbar(
            Scrollbar::vertical(scroll),
            theme.secondary_text(),
        ))
}

struct Rows {
    ids: Vec<String>,
    group: Option<String>,
    pinned: Option<bool>,
    favorite_section: Option<bool>,
    recent_section: Option<String>,
    favorite: bool,
}

impl Rows {
    fn from(rows: &[&Connection]) -> Self {
        let group = rows.first().map(|row| group_name(row));
        let pinned = rows.first().map(|row| row.marks.pinned);
        let favorite_section = rows.first().map(|row| row.marks.favorite);
        let recent_section = rows
            .first()
            .map(|row| marks::recent_sort_key(&row.last_connected));
        Self {
            ids: rows.iter().map(|row| row.id.clone()).collect(),
            group: group
                .filter(|&g| rows.iter().all(|row| group_name(row) == g))
                .map(str::to_owned),
            pinned: pinned.filter(|&p| rows.iter().all(|row| row.marks.pinned == p)),
            favorite_section: favorite_section
                .filter(|&f| rows.iter().all(|row| row.marks.favorite == f)),
            recent_section: recent_section
                .filter(|&r| {
                    rows.iter()
                        .all(|row| marks::recent_sort_key(&row.last_connected) == r)
                })
                .map(str::to_owned),
            favorite: rows.iter().all(|row| row.marks.favorite),
        }
    }

    fn reorders_at(
        &self,
        id: &str,
        group: &str,
        pinned: bool,
        favorite: bool,
        recent: &str,
    ) -> bool {
        self.group.as_deref() == Some(group)
            && self.pinned == Some(pinned)
            && self.favorite_section == Some(favorite)
            && self.recent_section.as_deref() == Some(recent)
            && !self.ids.iter().any(|row| row == id)
    }

    fn moves_to(&self, group: &str) -> bool {
        self.group.as_deref() != Some(group)
    }
}

#[derive(Clone)]
enum Item {
    Connections(Rc<Rows>),
    Group(String),
}

struct Payload {
    owner: EntityId,
    item: Item,
}

impl Payload {
    fn from_window(value: &dyn std::any::Any, owner: EntityId) -> Option<&Item> {
        let drag = value.downcast_ref::<Self>()?;
        (drag.owner == owner).then_some(&drag.item)
    }
}

struct Preview {
    item: Item,
    label: String,
    groups: Rc<[String]>,
    handles: DragState,
    grab: Point<Pixels>,
    theme: KunTheme,
    _escape: Subscription,
}

// ScrollHandle reports each child's layout bounds before the scroll offset.
fn insert_after(scroll: &ScrollHandle, index: usize, window: &Window) -> bool {
    scroll
        .bounds_for_item(index)
        .is_some_and(|bounds| window.mouse_position().y >= bounds.center().y + scroll.offset().y)
}

fn auto_scroll(handle: &ScrollHandle, window: &Window) {
    let cursor = window.mouse_position();
    let bounds = handle.bounds();
    if !bounds.contains(&cursor) {
        return;
    }
    let Some(delta) = AutoScroll::compute_delta(cursor.y, bounds) else {
        return;
    };
    let mut next = handle.offset();
    let y = (next.y - delta * 0.55).clamp(-handle.max_offset().y, px(0.));
    if y != next.y {
        next.y = y;
        handle.set_offset(next);
        // Re-arm only while the drag preview exists and scrolling can progress.
        window.request_animation_frame();
    }
}

impl Preview {
    fn destination(&self, cursor: Point<Pixels>) -> Option<String> {
        let Item::Connections(rows) = &self.item else {
            return None;
        };
        let scroll = &self.handles.groups;
        if !scroll.bounds().contains(&cursor) {
            return None;
        }
        let point = cursor - scroll.offset();
        let (_, key) = self.groups.iter().enumerate().find(|(index, key)| {
            rows.moves_to(key)
                && scroll
                    .bounds_for_item(*index)
                    .is_some_and(|b| b.contains(&point))
        })?;
        let target = group_label(key);
        Some(if crate::i18n::english() {
            format!("Move to {target}")
        } else {
            format!("移动到「{target}」")
        })
    }
}

impl Render for Preview {
    fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let cursor = window.mouse_position();
        let hint = self.destination(cursor);
        auto_scroll(&self.handles.groups, window);
        if matches!(self.item, Item::Connections(_))
            && cursor.x >= self.handles.groups.bounds().right()
        {
            auto_scroll(&self.handles.rows, window);
        }
        let theme = &self.theme;
        let icon = match self.item {
            Item::Group(_) => IconName::Layers,
            Item::Connections(_) => IconName::Server,
        };
        // GPUI anchors a preview at the source's origin. Keep the smaller
        // preview beside the pointer even if the user grabbed a wide row.
        let size = window.viewport_size();
        let x = (cursor.x + px(12.)).min(size.width - px(222.));
        let y = (cursor.y + px(12.)).min(size.height - px(42.));
        let title = hint.unwrap_or_else(|| self.label.clone());
        div()
            .id("connection-drag-preview")
            .aria_label(title.clone())
            .test_support()
            .relative()
            .left(self.grab.x + x - cursor.x)
            .top(self.grab.y + y - cursor.y)
            .w(px(210.))
            .h(px(34.))
            .flex()
            .items_center()
            .gap(px(7.))
            .px(px(10.))
            .rounded(px(7.))
            .shadow_md()
            .opacity(0.92)
            .border_1()
            .border_color(theme.primary)
            .bg(theme.surface)
            .text_xs()
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(theme.accent_text())
            .child(Icon::new(icon).size(px(14.)).flex_shrink_0())
            .child(div().min_w_0().truncate().child(title))
    }
}

/// Build the selected payload once per render, preserving the visible order.
/// Hidden results never join a drag. Dragging an unselected row moves only it.
pub(super) struct Sources {
    owner: EntityId,
    selected: Rc<Rows>,
    groups: Rc<[String]>,
    handles: DragState,
    manual: bool,
}

impl Sources {
    pub(super) fn new(
        selected: &[&Connection],
        groups: &[GroupSidebarItem],
        state: &ConnectionUi,
        query: &str,
        cx: &Context<KunTerminalApp>,
    ) -> Self {
        Self {
            owner: cx.weak_entity().entity_id(),
            selected: Rc::new(Rows::from(selected)),
            groups: groups.iter().map(|g| g.key.clone()).collect(),
            handles: state.drag.clone(),
            manual: query.is_empty()
                && state.columns.is_manual(&state.filter)
                && matches!(
                    state.filter,
                    ConnectionFilter::Group(_) | ConnectionFilter::All
                ),
        }
    }

    fn source(
        &self,
        element: Stateful<Div>,
        item: Item,
        label: String,
        theme: &KunTheme,
    ) -> Stateful<Div> {
        let handles = self.handles.clone();
        let groups = self.groups.clone();
        let theme = theme.clone();
        let payload = Payload {
            owner: self.owner,
            item,
        };
        element.on_drag(payload, move |drag, grab, window, cx| {
            let id = window.window_handle().window_id();
            let escape = cx.intercept_keystrokes(move |event, window, cx| {
                if event.keystroke.key == "escape"
                    && window.window_handle().window_id() == id
                    && cx.stop_active_drag(window)
                {
                    cx.stop_propagation();
                }
            });
            cx.new(|_| Preview {
                item: drag.item.clone(),
                label: label.clone(),
                groups: groups.clone(),
                handles: handles.clone(),
                grab,
                theme: theme.clone(),
                _escape: escape,
            })
        })
    }

    pub(super) fn row_source(
        &self,
        el: Stateful<Div>,
        conn: &Connection,
        selected: bool,
        theme: &KunTheme,
    ) -> Stateful<Div> {
        let rows = if selected {
            self.selected.clone()
        } else {
            Rc::new(Rows::from(&[conn]))
        };
        let label = if rows.ids.len() > 1 {
            format_group_connection_count(rows.ids.len())
        } else {
            conn_short_label(conn)
        };
        self.source(el, Item::Connections(rows), label, theme)
    }

    pub(super) fn row_target(
        &self,
        el: Stateful<Div>,
        conn: &Connection,
        index: usize,
        busy: bool,
        theme: &KunTheme,
        cx: &Context<KunTerminalApp>,
    ) -> Stateful<Div> {
        if busy || !self.manual {
            return el;
        }
        let owner = self.owner;
        let id = conn.id.clone();
        let group = group_name(conn).to_owned();
        let pinned = conn.marks.pinned;
        let favorite = conn.marks.favorite;
        let recent = marks::recent_sort_key(&conn.last_connected).to_owned();
        let target = id.clone();
        let outline = theme.primary;
        let scroll = self.handles.rows.clone();
        let position = scroll.clone();
        el.can_drop(move |value, _, _| {
            let Some(Item::Connections(rows)) = Payload::from_window(value, owner) else {
                return false;
            };
            rows.reorders_at(&target, &group, pinned, favorite, &recent)
        })
        .drag_over::<Payload>(move |style, _, window, _| {
            let style = style.border_0().border_color(outline);
            if insert_after(&position, index, window) {
                style.border_b_2()
            } else {
                style.border_t_2()
            }
        })
        .on_drop(cx.listener(move |app, drag: &Payload, window, cx| {
            if let Item::Connections(rows) = &drag.item {
                app.reorder_connections(
                    rows.ids.clone(),
                    id.clone(),
                    insert_after(&scroll, index, window),
                    cx,
                );
            }
        }))
    }

    pub(super) fn group(
        &self,
        mut el: Stateful<Div>,
        index: usize,
        key: &str,
        busy: bool,
        theme: &KunTheme,
        cx: &Context<KunTerminalApp>,
    ) -> Stateful<Div> {
        if busy {
            return el;
        }
        if !key.is_empty() {
            el = self.source(el, Item::Group(key.to_owned()), key.to_owned(), theme);
        }
        let owner = self.owner;
        let dest = key.to_owned();
        let group = dest.clone();
        let (line, bg) = (theme.primary, theme.primary_soft);
        let scroll = self.handles.groups.clone();
        let position = scroll.clone();
        el.can_drop(
            move |value, _, _| match Payload::from_window(value, owner) {
                Some(Item::Connections(rows)) => rows.moves_to(&group),
                Some(Item::Group(from)) => !group.is_empty() && from != &group,
                None => false,
            },
        )
        .drag_over::<Payload>(move |style, drag, window, _| {
            let style = style.border_color(line);
            match drag.item {
                Item::Connections(_) => style.rounded(px(6.)).bg(bg).border_1(),
                Item::Group(_) if insert_after(&position, index, window) => style.border_b_2(),
                Item::Group(_) => style.border_t_2(),
            }
        })
        .on_drop(
            cx.listener(move |app, drag: &Payload, window, cx| match &drag.item {
                Item::Connections(rows) => {
                    app.move_connections(rows.ids.clone(), dest.clone(), window, cx)
                }
                Item::Group(from) => app.reorder_group(
                    from.clone(),
                    dest.clone(),
                    insert_after(&scroll, index, window),
                    cx,
                ),
            }),
        )
    }
}

pub(super) fn favorites(
    el: Stateful<Div>,
    busy: bool,
    theme: &KunTheme,
    cx: &Context<KunTerminalApp>,
) -> Stateful<Div> {
    let owner = cx.weak_entity().entity_id();
    let (line, bg) = (theme.primary, theme.primary_soft);
    el.can_drop(move |value, _, _| {
        let Some(Item::Connections(rows)) = Payload::from_window(value, owner) else {
            return false;
        };
        !busy && !rows.favorite
    })
    .drag_over::<Payload>(move |style, _, _, _| style.border_1().border_color(line).bg(bg))
    .on_drop(cx.listener(move |app, drag: &Payload, _, cx| {
        if let Item::Connections(rows) = &drag.item {
            app.favorite_connections(rows.ids.clone(), cx);
        }
    }))
}
