//! A direct way to change the current list's order without changing table layout.
use super::*;
use gpui_kit::component::button::Button as NativeButton;

fn default_order_hint(filter: &ConnectionFilter) -> &'static str {
    match filter {
        ConnectionFilter::Favorites | ConnectionFilter::Connected => text(
            "置顶优先，其余按最近连接时间从新到旧排列。",
            "Pinned first, then most recently connected.",
        ),
        ConnectionFilter::All
        | ConnectionFilter::Group(_)
        | ConnectionFilter::RecentImported
        | ConnectionFilter::NeedsCredentials => text(
            "置顶优先，其次是收藏，再按最近连接时间从新到旧排列。",
            "Pinned first, then favorites, then most recently connected.",
        ),
    }
}

fn direction_label(order: Sort) -> &'static str {
    match (order.field, order.descending) {
        (Field::Recent, true) => text("最新优先", "Newest first"),
        (Field::Recent, false) => text("最早优先", "Oldest first"),
        (Field::Status, true) => text("已连接优先", "Connected first"),
        (Field::Status, false) => text("未连接优先", "Disconnected first"),
        (_, true) => text("降序", "Descending"),
        (_, false) => text("升序", "Ascending"),
    }
}

impl Columns {
    pub(in crate::views::connections) fn order_menu(
        &self,
        filter: &ConnectionFilter,
        theme: &KunTheme,
        cx: &Context<KunTerminalApp>,
    ) -> AnyElement {
        let active = self.active_order(filter);
        let default_label = text("默认排序", "Default order");
        let (icon, label, accessible, hint) = match active {
            None => (
                IconName::ArrowUpDown,
                default_label,
                default_label.to_owned(),
                default_order_hint(filter),
            ),
            Some(order) => (
                if order.descending {
                    IconName::ArrowDown
                } else {
                    IconName::ArrowUp
                },
                order.field.label(),
                format!("{} · {}", order.field.label(), direction_label(order)),
                text(
                    "仅对当前列表生效，置顶连接始终排在前面。",
                    "Applies to this list only. Pinned connections stay first.",
                ),
            ),
        };
        let owner = cx.weak_entity();
        let filter = filter.clone();
        let fields = [
            Field::Recent,
            Field::Name,
            Field::Host,
            Field::Status,
            Field::Port,
            Field::Jump,
            Field::Auth,
        ]
        .into_iter()
        .filter(|field| self.visible(*field))
        .collect::<Vec<_>>();
        Button::new(
            NativeButton::new("connections-sort-menu")
                .xsmall()
                .h(px(28.))
                .max_w(px(162.))
                .px(px(8.))
                .rounded(px(6.))
                .font_weight(FontWeight::MEDIUM)
                .label(label)
                .accessibility_label(accessible.clone()),
        )
        .icon(icon)
        .dropdown_caret(true)
        .tooltip(format!("{accessible}\n{hint}"))
        .when(active.is_some(), |el| {
            el.bg(theme.primary_soft)
                .text_color(theme.accent_text())
                .tint(theme.primary_soft, theme.accent_text())
        })
        .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
            let item = |label: &'static str, checked: bool, next: Option<Sort>| {
                let owner = owner.clone();
                let filter = filter.clone();
                PopupMenuItem::new(label)
                    .checked(checked)
                    .on_click(move |_, _, cx| {
                        let _ =
                            owner.update(cx, |app, cx| app.set_connection_sort(&filter, next, cx));
                    })
            };
            let reset = if active.is_some() {
                text("恢复默认排序", "Restore default order")
            } else {
                default_label
            };
            let mut menu = menu
                .accessibility_label(text("当前列表排序", "Sort this list"))
                .min_w(px(192.))
                .scrollable(true)
                .item(item(reset, active.is_none(), None))
                .separator();
            for &field in &fields {
                let current = active.filter(|sort| sort.field == field);
                let next = current.unwrap_or(Sort {
                    field,
                    descending: field.descending_first(),
                });
                menu = menu.item(item(field.label(), current.is_some(), Some(next)));
            }
            if let Some(sort) = active {
                menu = menu.separator();
                for descending in [
                    sort.field.descending_first(),
                    !sort.field.descending_first(),
                ] {
                    let next = Sort { descending, ..sort };
                    menu = menu.item(item(direction_label(next), next == sort, Some(next)));
                }
            }
            menu
        })
        .into_any_element()
    }
}
