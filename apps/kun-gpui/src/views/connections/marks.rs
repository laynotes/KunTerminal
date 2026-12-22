//! Shared connection markings and priority ordering across views and pickers.
use super::*;
use gpui_kit::base::TestSupportExt;
use kun_proto::ConnectionMarks;
use std::cmp::Reverse;

fn text(zh: &'static str, en: &'static str) -> &'static str {
    if crate::i18n::english() { en } else { zh }
}

pub(super) fn favorites_label() -> &'static str {
    text("我的收藏", "Favorites")
}

pub(super) fn no_favorites() -> &'static str {
    text(
        "暂无收藏，可在右键菜单或批量操作中收藏连接",
        "Use the context menu or selection toolbar to favorite connections",
    )
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Mark {
    Favorite,
    Pinned,
    Production,
}

impl Mark {
    pub(super) const ALL: [Self; 3] = [Self::Favorite, Self::Pinned, Self::Production];

    pub(super) fn enabled(self, marks: ConnectionMarks) -> bool {
        match self {
            Self::Favorite => marks.favorite,
            Self::Pinned => marks.pinned,
            Self::Production => marks.production,
        }
    }

    pub(crate) fn set(self, marks: &mut ConnectionMarks, enabled: bool) {
        match self {
            Self::Favorite => marks.favorite = enabled,
            Self::Pinned => marks.pinned = enabled,
            Self::Production => marks.production = enabled,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Favorite => text("收藏", "Favorite"),
            Self::Pinned => text("置顶", "Pin"),
            Self::Production => text("生产环境", "Production"),
        }
    }

    pub(super) fn action(self, enabled: bool) -> &'static str {
        match (self, enabled) {
            (Self::Favorite, true) => text("取消收藏", "Remove from favorites"),
            (Self::Pinned, true) => text("取消置顶", "Unpin"),
            (Self::Production, true) => text("取消生产环境标识", "Remove production label"),
            (Self::Production, false) => text("标记为生产环境", "Mark as production"),
            _ => self.label(),
        }
    }

    fn key(self) -> &'static str {
        match self {
            Self::Favorite => "favorite",
            Self::Pinned => "pinned",
            Self::Production => "production",
        }
    }

    pub(super) fn icon(self, enabled: bool) -> IconName {
        match self {
            Self::Favorite if enabled => IconName::StarFill,
            Self::Favorite => IconName::Star,
            Self::Pinned => IconName::Pin,
            Self::Production => IconName::ShieldAlert,
        }
    }

    fn colors(self, theme: &KunTheme) -> (Hsla, Hsla) {
        match self {
            Self::Favorite => (theme.warning_soft, theme.warning_text()),
            Self::Pinned => (theme.primary_soft, theme.accent_text()),
            Self::Production => (theme.danger_soft, theme.error_text()),
        }
    }
}

impl ConnectionEditor {
    pub(crate) fn set_mark(&mut self, mark: Mark, enabled: bool) {
        mark.set(&mut self.original.marks, enabled);
    }

    // Respect unsaved edits while picking up changes from another window.
    pub(crate) fn sync_marks(
        &mut self,
        id: &str,
        previous: ConnectionMarks,
        current: ConnectionMarks,
    ) {
        if self.original.id == id {
            for mark in Mark::ALL {
                if mark.enabled(self.original.marks) == mark.enabled(previous) {
                    self.set_mark(mark, mark.enabled(current));
                }
            }
        }
    }
}

pub(crate) fn recent_sort_key(last_connected: &str) -> &str {
    match last_connected.trim() {
        "-" | "—" => "",
        stamp => stamp,
    }
}

/// Shared priority ordering for server lists and pickers:
/// pinned -> favorite -> most recently connected -> saved order.
pub(crate) fn ordered(connections: &[Connection]) -> Vec<&Connection> {
    let mut indexed: Vec<(usize, &Connection)> = connections.iter().enumerate().collect();
    indexed.sort_by(|(idx_a, a), (idx_b, b)| {
        (
            !a.marks.pinned,
            !a.marks.favorite,
            Reverse(recent_sort_key(&a.last_connected)),
            idx_a,
        )
            .cmp(&(
                !b.marks.pinned,
                !b.marks.favorite,
                Reverse(recent_sort_key(&b.last_connected)),
                idx_b,
            ))
    });
    indexed.into_iter().map(|(_, conn)| conn).collect()
}

pub(crate) fn production_label() -> &'static str {
    text("生产", "PROD")
}

pub(crate) fn production_badge(id: String, theme: &KunTheme) -> AnyElement {
    div()
        .id(SharedString::from(id))
        .flex_shrink_0()
        .px(px(5.0))
        .py(px(1.0))
        .rounded(px(4.0))
        .text_size(px(10.0))
        .font_weight(FontWeight::BOLD)
        .text_color(theme.error_text())
        .bg(theme.danger_soft)
        .tooltip(|window, cx| Tooltip::new(Mark::Production.label()).build(window, cx))
        .child(production_label())
        .test_support()
        .into_any_element()
}

pub(super) fn editor_buttons(
    marks: ConnectionMarks,
    busy: bool,
    theme: &KunTheme,
    cx: &Context<KunTerminalApp>,
) -> AnyElement {
    div()
        .flex()
        .gap(px(6.))
        .children(Mark::ALL.into_iter().map(|mark| {
            let active = mark.enabled(marks);
            let (bg, fg) = mark.colors(theme);
            dispatch_button(
                toggle_button(
                    SharedString::from(format!("editor-{}", mark.key())),
                    mark.label(),
                    active,
                    theme,
                )
                .icon(mark.icon(active))
                .when(active, |el| el.bg(bg).text_color(fg).border_color(fg)),
                ConnectionAction::SetDraftMark(mark, !active),
                cx,
            )
            .disabled(busy)
        }))
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ordered_sorts_by_pinned_favorite_recent_then_saved_order_without_mutating_store() {
        let make = |id: &str, pinned: bool, favorite: bool, last_connected: &str| Connection {
            id: id.into(),
            marks: ConnectionMarks {
                pinned,
                favorite,
                production: false,
            },
            last_connected: last_connected.into(),
            ..Default::default()
        };
        let mut rows = vec![
            make("empty-first", false, false, ""),
            make("dash", false, false, "-"),
            make("em-dash", false, false, "—"),
            make("normal-old", false, false, "2026-12-20 09:00"),
            make("normal-new", false, false, "2026-12-22 10:30"),
            make("fav-empty", false, true, ""),
            make("fav-old", false, true, "2026-12-19 08:00"),
            make("fav-new", false, true, "2026-12-22 11:00"),
            make("pinned-only", true, false, "-"),
            make("pinned-fav", true, true, "2026-12-18 07:00"),
        ];
        let ids = |rows: &[Connection]| {
            ordered(rows)
                .into_iter()
                .map(|c| c.id.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(
            ids(&rows),
            [
                "pinned-fav",
                "pinned-only",
                "fav-new",
                "fav-old",
                "fav-empty",
                "normal-new",
                "normal-old",
                "empty-first",
                "dash",
                "em-dash",
            ]
        );
        rows[8].marks.pinned = false;
        rows[9].marks.pinned = false;
        rows[5].marks.favorite = false;
        rows[6].marks.favorite = false;
        rows[7].marks.favorite = false;
        rows[9].marks.favorite = false;
        assert_eq!(
            ids(&rows),
            [
                "fav-new",
                "normal-new",
                "normal-old",
                "fav-old",
                "pinned-fav",
                "empty-first",
                "dash",
                "em-dash",
                "fav-empty",
                "pinned-only",
            ]
        );
        assert_eq!(rows[0].id, "empty-first");
    }
}
