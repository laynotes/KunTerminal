//! Window table preferences. Sorting changes the view only, never the saved drag order.
mod order_menu;

use super::*;
use crate::views::controls::styled_checkbox;
use gpui_kit::base::{Checkbox, CheckboxState};
use gpui_kit::{CursorStyle, DragMoveEvent};
use serde::{Deserialize, Serialize};
use std::cmp::Reverse;
use std::net::IpAddr;

fn text(zh: &'static str, en: &'static str) -> &'static str {
    if crate::i18n::english() { en } else { zh }
}

// Alias and host are two independent sort keys in the same physical column.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Field {
    Name,
    Host,
    Tags,
    Port,
    Jump,
    Auth,
    Recent,
    Status,
}

const EXTRA: [Field; 6] = [
    Field::Tags,
    Field::Port,
    Field::Jump,
    Field::Auth,
    Field::Recent,
    Field::Status,
];
const SELECTION: f32 = 28.;
const PADDING: f32 = 20.;
const GRIP: f32 = 10.;

fn selection_checkbox(
    id: impl Into<gpui_kit::ElementId>,
    state: CheckboxState,
    disabled: bool,
    theme: &KunTheme,
) -> Checkbox {
    styled_checkbox(id, state, disabled, theme)
        .w(px(SELECTION))
        .h(px(24.))
        .flex_shrink_0()
        .justify_start()
        .when(!disabled, |el| el.cursor_pointer())
}

pub(super) fn row_checkbox(
    conn: &Connection,
    selected: bool,
    theme: &KunTheme,
    cx: &Context<KunTerminalApp>,
) -> Checkbox {
    let owner = cx.weak_entity();
    let id = conn.id.clone();
    let state = if selected {
        CheckboxState::Checked
    } else {
        CheckboxState::Unchecked
    };
    selection_checkbox(
        SharedString::from(format!("connection-select-{id}")),
        state,
        false,
        theme,
    )
    .accessibility_label(format!("{} {}", tr("选择"), conn.name))
    .on_change(move |_, event, window, cx| {
        let _ = owner.update(cx, |app, cx| {
            app.select_connection(&id, true, event.modifiers().shift, window, cx)
        });
    })
}

impl Field {
    fn key(self) -> &'static str {
        match self {
            Self::Name => "name",
            Self::Host => "host",
            Self::Tags => "tags",
            Self::Port => "port",
            Self::Jump => "jump",
            Self::Auth => "auth",
            Self::Recent => "recent",
            Self::Status => "status",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Name => text("别名", "Name"),
            Self::Host => text("主机", "Host"),
            Self::Tags => text("标签", "Tags"),
            Self::Port => tr("协议端口"),
            Self::Jump => tr("跳板机"),
            Self::Auth => tr("认证方式"),
            Self::Recent => tr("最近连接"),
            Self::Status => tr("状态"),
        }
    }

    fn default_width(self) -> f32 {
        let en = crate::i18n::english();
        match self {
            Self::Name | Self::Host => 164.,
            Self::Tags => 128.,
            Self::Port => {
                if en {
                    104.
                } else {
                    86.
                }
            }
            Self::Jump => {
                if en {
                    106.
                } else {
                    96.
                }
            }
            Self::Auth => {
                if en {
                    100.
                } else {
                    72.
                }
            }
            Self::Recent => 124.,
            Self::Status => status_width(),
        }
    }

    fn clamp(self, width: f32) -> f32 {
        match self {
            Self::Name | Self::Host => width.clamp(164., 2400.),
            Self::Tags => width.clamp(84., 420.),
            Self::Jump => width.clamp(72., 600.),
            Self::Auth => width.clamp(68., 420.),
            Self::Port | Self::Recent | Self::Status => width.clamp(72., 420.),
        }
        .round()
    }

    fn descending_first(self) -> bool {
        matches!(self, Self::Recent | Self::Status)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
struct Sort {
    field: Field,
    descending: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Columns {
    pub(super) compact: bool,
    // Keep the legacy order key for All. A saved host sort from an
    // older version must not override recency in every group.
    order: Option<Sort>,
    #[serde(skip_serializing_if = "Option::is_none")]
    favorites_order: Option<Sort>,
    #[serde(skip_serializing_if = "Option::is_none")]
    connected_order: Option<Sort>,
    // An empty name is the default group. User names never collide with filters.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    group_orders: BTreeMap<String, Sort>,
    widths: BTreeMap<Field, u16>,
    hidden: BTreeSet<Field>,
}

#[derive(Ord, PartialOrd, PartialEq, Eq)]
enum SortKey {
    Ip(IpAddr),
    Number(i32),
    Text(String),
}

fn address_key(s: &str) -> SortKey {
    let s = s.trim();
    s.trim_start_matches('[')
        .trim_end_matches(']')
        .parse()
        .map(SortKey::Ip)
        .unwrap_or_else(|_| SortKey::Text(s.to_lowercase()))
}

pub(super) fn port(conn: &Connection) -> i32 {
    if conn.port > 0 {
        conn.port
    } else if is_ftp(conn) {
        21
    } else {
        22
    }
}

pub(super) fn auth(conn: &Connection) -> &'static str {
    if conn.auth_type.trim().eq_ignore_ascii_case("key") {
        tr("私钥")
    } else {
        tr("密码")
    }
}

impl Columns {
    fn active_order(&self, filter: &ConnectionFilter) -> Option<Sort> {
        match filter {
            ConnectionFilter::All => self.order,
            ConnectionFilter::Favorites => self.favorites_order,
            ConnectionFilter::Connected => self.connected_order,
            ConnectionFilter::RecentImported | ConnectionFilter::NeedsCredentials => self.order,
            ConnectionFilter::Group(group) => self.group_orders.get(group).copied(),
        }
        .filter(|s| s.field != Field::Tags && self.visible(s.field))
    }

    pub(crate) fn order_changed(&self, next: &Self, filter: &ConnectionFilter) -> bool {
        self.active_order(filter) != next.active_order(filter)
    }

    pub(crate) fn is_manual(&self, filter: &ConnectionFilter) -> bool {
        self.active_order(filter).is_none()
    }

    fn set_order(&mut self, filter: &ConnectionFilter, order: Option<Sort>) {
        match filter {
            ConnectionFilter::All => self.order = order,
            ConnectionFilter::Favorites => self.favorites_order = order,
            ConnectionFilter::Connected => self.connected_order = order,
            ConnectionFilter::RecentImported | ConnectionFilter::NeedsCredentials => {
                self.order = order;
            }
            ConnectionFilter::Group(group) => {
                if let Some(order) = order {
                    self.group_orders.insert(group.clone(), order);
                } else {
                    self.group_orders.remove(group);
                }
            }
        }
    }

    pub(crate) fn rename_group(&mut self, from: &str, to: &str) {
        if let Some(order) = self.group_orders.remove(from) {
            self.group_orders.entry(to.to_owned()).or_insert(order);
        }
    }

    pub(crate) fn remove_group(&mut self, group: &str) {
        self.group_orders.remove(group);
    }

    fn cycle(&mut self, filter: &ConnectionFilter, field: Field) {
        if field == Field::Tags || !self.visible(field) {
            return;
        }
        let initial = field.descending_first();
        let next = match self.active_order(filter) {
            Some(s) if s.field == field && s.descending != initial => None,
            Some(s) if s.field == field => Some(Sort {
                field,
                descending: !initial,
            }),
            _ => Some(Sort {
                field,
                descending: initial,
            }),
        };
        self.set_order(filter, next);
    }

    pub(crate) fn sort(
        &self,
        filter: &ConnectionFilter,
        rows: &mut [&Connection],
        connected_ids: &[String],
        all: &[Connection],
        group_jump_hosts: &BTreeMap<String, String>,
    ) {
        marks::sort_by_priority(rows, !matches!(filter, ConnectionFilter::Connected));
        let Some(order) = self.active_order(filter) else {
            return;
        };
        // Stable ties preserve manual ordering. Expensive route lookup happens once per row.
        let key = |conn: &Connection| match order.field {
            Field::Name => Some(address_key(&conn.name)),
            Field::Host => Some(address_key(&conn.host)),
            Field::Tags => None,
            Field::Port => Some(SortKey::Number(port(conn))),
            Field::Auth => Some(SortKey::Text(auth(conn).to_owned())),
            Field::Status => Some(SortKey::Number(i32::from(connected_ids.contains(&conn.id)))),
            Field::Recent => match marks::recent_sort_key(&conn.last_connected) {
                "" => None,
                value => Some(SortKey::Text(value.to_owned())),
            },
            Field::Jump => {
                if is_ftp(conn) {
                    None
                } else {
                    let name = resolve_jump_chain(conn, all, group_jump_hosts)
                        .map(|chain| {
                            chain
                                .hops
                                .last()
                                .map(conn_short_label)
                                .unwrap_or_else(|| tr("直连").to_owned())
                        })
                        .unwrap_or_else(|_| tr("链路异常").to_owned());
                    Some(address_key(&name))
                }
            }
        };
        if order.descending {
            rows.sort_by_cached_key(|conn| {
                let value = key(conn);
                (!conn.marks.pinned, value.is_none(), Reverse(value))
            });
        } else {
            rows.sort_by_cached_key(|conn| {
                let value = key(conn);
                (!conn.marks.pinned, value.is_none(), value)
            });
        }
    }

    pub(super) fn visible(&self, field: Field) -> bool {
        matches!(field, Field::Name | Field::Host) || !self.hidden.contains(&field)
    }

    fn toggle(&mut self, filter: &ConnectionFilter, field: Field) {
        if !self.hidden.remove(&field) {
            if self.active_order(filter).is_some_and(|s| s.field == field) {
                self.set_order(filter, None);
            }
            self.hidden.insert(field);
        }
    }

    fn reset_layout(&mut self, filter: &ConnectionFilter) {
        self.widths.clear();
        self.hidden.clear();
        self.compact = false;
        self.set_order(filter, None);
    }

    fn width(&self, field: Field) -> f32 {
        self.widths
            .get(&field)
            .map_or_else(|| field.default_width(), |n| field.clamp(f32::from(*n)))
    }

    fn fixed_width(&self) -> f32 {
        2. * PADDING
            + SELECTION
            + actions_width()
            + EXTRA
                .into_iter()
                .filter(|f| self.visible(*f))
                .map(|f| self.width(f))
                .sum::<f32>()
    }

    pub(super) fn min_width(&self) -> f32 {
        self.fixed_width() + self.width(Field::Name)
    }

    fn name_cell(&self) -> gpui_kit::Div {
        let cell = div().min_w_0();
        if self.widths.contains_key(&Field::Name) {
            cell.w(px(self.width(Field::Name))).flex_shrink_0()
        } else {
            cell.flex_1()
        }
    }

    pub(super) fn identity(&self) -> gpui_kit::Div {
        self.name_cell().pr(px(8.))
    }

    pub(super) fn cell<E: IntoElement>(
        &self,
        field: Field,
        render: impl FnOnce(gpui_kit::Div) -> E,
    ) -> Option<E> {
        self.visible(field).then(|| {
            render(
                div()
                    .w(px(self.width(field)))
                    .pr(px(8.))
                    .flex_shrink_0()
                    .overflow_hidden(),
            )
        })
    }

    fn resize(&mut self, field: Field, table: f32, x: f32) {
        // Freeze the measured flexible column when the user starts resizing.
        // Otherwise it would eat the delta and the handle would not move.
        let measured = Field::Name.clamp(table - self.fixed_width());
        self.widths.entry(Field::Name).or_insert(measured as u16);
        let before = if field == Field::Name {
            0.
        } else {
            self.width(Field::Name)
                + EXTRA
                    .into_iter()
                    .take_while(|f| *f != field)
                    .filter(|f| self.visible(*f))
                    .map(|f| self.width(f))
                    .sum::<f32>()
        };
        self.widths.insert(
            field,
            field.clamp(x - PADDING - SELECTION - before + GRIP / 2.) as u16,
        );
    }

    pub(super) fn menu(
        &self,
        filter: &ConnectionFilter,
        cx: &Context<KunTerminalApp>,
    ) -> impl IntoElement + use<> {
        let settings = self.clone();
        let filter = filter.clone();
        let owner = cx.weak_entity();
        icon_button(
            "connections-columns",
            IconName::Settings2,
            text("列表显示设置", "Table settings"),
        )
        .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
            let option = |label: &'static str, selected: bool, action: Setting| {
                let owner = owner.clone();
                let filter = filter.clone();
                PopupMenuItem::new(label)
                    .checked(selected)
                    .on_click(move |_, _, cx| {
                        let _ = owner.update(cx, |app, cx| {
                            if app.connection_ui.filter == filter {
                                app.update_columns(
                                    |cols, view| match action {
                                        Setting::Manual => cols.set_order(view, None),
                                        Setting::Compact => cols.compact = !cols.compact,
                                        Setting::Toggle(field) => cols.toggle(view, field),
                                        Setting::Reset => cols.reset_layout(view),
                                    },
                                    cx,
                                );
                            }
                        });
                    })
            };
            let mut menu = menu
                .item(option(
                    text("紧凑模式", "Compact rows"),
                    settings.compact,
                    Setting::Compact,
                ))
                .item(option(
                    text("默认排序", "Default order"),
                    settings.is_manual(&filter),
                    Setting::Manual,
                ))
                .separator()
                .label(text("显示列", "Visible columns"));
            for field in EXTRA {
                menu = menu.item(option(
                    field.label(),
                    settings.visible(field),
                    Setting::Toggle(field),
                ));
            }
            menu.separator().item(option(
                text("恢复默认布局", "Reset table layout"),
                false,
                Setting::Reset,
            ))
        })
    }

    fn sort_button(
        &self,
        order: Option<Sort>,
        field: Field,
        theme: &KunTheme,
        cx: &Context<KunTerminalApp>,
    ) -> AnyElement {
        let direction = order.filter(|s| s.field == field).map(|s| s.descending);
        let accent = theme.accent_text();
        let label = field.label();
        let tip = match direction {
            Some(desc) if desc != field.descending_first() => {
                text("恢复默认排序", "Restore default order")
            }
            Some(false) => text("降序排列", "Sort descending"),
            Some(true) => text("升序排列", "Sort ascending"),
            None if field.descending_first() => text("降序排列", "Sort descending"),
            None => text("升序排列", "Sort ascending"),
        };
        div()
            .id(SharedString::from(format!(
                "connection-sort-{}",
                field.key()
            )))
            .role(Role::Button)
            .aria_label(label)
            .h_full()
            .min_w_0()
            .flex()
            .gap(px(3.))
            .items_center()
            .cursor_pointer()
            .when(!matches!(field, Field::Name | Field::Host), |el| {
                el.flex_1()
            })
            .when(direction.is_some(), |el| el.text_color(accent))
            .hover(move |el| el.text_color(accent))
            .tooltip(move |window, cx| Tooltip::new(format!("{label} · {tip}")).build(window, cx))
            .on_click(cx.listener(move |app, _, _, cx| {
                cx.stop_propagation();
                app.update_columns(|cols, filter| cols.cycle(filter, field), cx);
            }))
            .child(div().min_w_0().truncate().child(label))
            .when_some(direction, |el, desc| {
                el.child(
                    Icon::new(if desc {
                        IconName::ArrowDown
                    } else {
                        IconName::ArrowUp
                    })
                    .size(px(12.))
                    .flex_shrink_0(),
                )
            })
            .test_support()
            .into_any_element()
    }

    fn header_cell(
        &self,
        order: Option<Sort>,
        field: Field,
        theme: &KunTheme,
        cx: &Context<KunTerminalApp>,
    ) -> AnyElement {
        let active = theme.primary;
        let is_name = field == Field::Name;
        let base = if is_name {
            self.name_cell()
        } else {
            div().w(px(self.width(field))).flex_shrink_0()
        };
        let label: AnyElement = if field == Field::Tags {
            div()
                .id("connection-header-tags")
                .h_full()
                .flex_1()
                .min_w_0()
                .flex()
                .items_center()
                .child(div().min_w_0().truncate().child(field.label()))
                .test_support()
                .into_any_element()
        } else {
            self.sort_button(order, field, theme, cx)
        };
        base.h_full()
            .flex()
            .items_center()
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .h_full()
                    .flex()
                    .items_center()
                    .gap(px(5.))
                    .child(label)
                    .when(is_name, |el| {
                        el.child("/")
                            .child(self.sort_button(order, Field::Host, theme, cx))
                    }),
            )
            .child(
                div()
                    .id(SharedString::from(format!(
                        "connection-resize-{}",
                        field.key()
                    )))
                    .w(px(GRIP))
                    .h_full()
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor(CursorStyle::ResizeLeftRight)
                    .group("connection-resize")
                    .aria_label(text(
                        "拖动调整列宽，双击还原",
                        "Drag to resize, double-click to reset",
                    ))
                    .on_click(cx.listener(move |app, e: &ClickEvent, _, cx| {
                        cx.stop_propagation();
                        if e.click_count() == 2 {
                            app.update_columns(
                                |cols, _| {
                                    cols.widths.remove(&field);
                                },
                                cx,
                            );
                        }
                    }))
                    .on_drag(Resize(field), |_, _, _, cx| cx.new(|_| Grip))
                    .child(
                        div()
                            .w(px(1.))
                            .h(px(15.))
                            .bg(theme.line)
                            .group_hover("connection-resize", move |el| {
                                el.bg(active).w(px(2.)).h(px(22.))
                            }),
                    )
                    .test_support(),
            )
            .into_any_element()
    }

    pub(super) fn header(
        &self,
        filter: &ConnectionFilter,
        selected: usize,
        visible: usize,
        theme: &KunTheme,
        cx: &Context<KunTerminalApp>,
    ) -> AnyElement {
        let owner = cx.weak_entity();
        let order = self.active_order(filter);
        let state = if selected == 0 {
            CheckboxState::Unchecked
        } else if selected == visible {
            CheckboxState::Checked
        } else {
            CheckboxState::Indeterminate
        };
        let select_all = selection_checkbox("connections-select-all", state, visible == 0, theme)
            .accessibility_label(tr("选择当前列表中的所有条目"))
            .on_change(move |value, _, window, cx| {
                let _ = owner.update(cx, |app, cx| {
                    if value == CheckboxState::Checked {
                        app.select_all_visible_connections(window, cx);
                    } else {
                        app.clear_connection_selection(window, cx);
                    }
                });
            });
        table_line(theme)
            .id("connections-header")
            .flex_shrink_0()
            .h(px(if self.compact { 34. } else { 40. }))
            .bg(theme.canvas)
            .text_xs()
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(theme.muted_strong)
            .on_drag_move(cx.listener(|app, e: &DragMoveEvent<Resize>, _, cx| {
                let field = e.drag(cx).0;
                app.update_columns(
                    |cols, _| {
                        cols.resize(
                            field,
                            e.bounds.size.width.into(),
                            (e.event.position.x - e.bounds.left()).into(),
                        )
                    },
                    cx,
                );
            }))
            .on_click(|_, _, cx| cx.stop_propagation())
            .child(select_all)
            .child(self.header_cell(order, Field::Name, theme, cx))
            .children(
                EXTRA
                    .into_iter()
                    .filter(|f| self.visible(*f))
                    .map(|f| self.header_cell(order, f, theme, cx)),
            )
            .when(self.widths.contains_key(&Field::Name), |el| {
                el.child(div().flex_1())
            })
            .child(
                div()
                    .id("connection-header-actions")
                    .w(px(actions_width()))
                    .pl(px(4.0))
                    .flex_shrink_0()
                    .text_center()
                    .child(tr("操作"))
                    .test_support(),
            )
            .into_any_element()
    }
}

impl KunTerminalApp {
    fn set_connection_sort(
        &mut self,
        filter: &ConnectionFilter,
        order: Option<Sort>,
        cx: &mut Context<Self>,
    ) {
        if self.connection_ui.filter == *filter {
            self.update_columns(|cols, view| cols.set_order(view, order), cx);
        }
    }
}

#[derive(Clone, Copy)]
enum Setting {
    Compact,
    Manual,
    Toggle(Field),
    Reset,
}

struct Resize(Field);
struct Grip;
impl Render for Grip {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

#[cfg(test)]
mod tests;
