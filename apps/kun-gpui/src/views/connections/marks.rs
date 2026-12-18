//! The connection list and terminal picker share the same ordering and markings.
use super::*;
use gpui_kit::base::TestSupportExt;
use kun_proto::ConnectionMarks;

fn text(zh: &'static str, en: &'static str) -> &'static str {
    if crate::i18n::english() { en } else { zh }
}

pub(super) fn favorites_label() -> &'static str {
    text("我的收藏", "Favorites")
}

pub(super) fn no_favorites() -> &'static str {
    text(
        "暂无收藏，点击连接旁的星标即可收藏",
        "Click a star next to a connection to add it here",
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

pub(crate) fn ordered(connections: &[Connection]) -> impl Iterator<Item = &Connection> {
    // Keep the saved order within each section, including after unpinning.
    connections
        .iter()
        .filter(|conn| conn.marks.pinned)
        .chain(connections.iter().filter(|conn| !conn.marks.pinned))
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

pub(super) fn row_buttons(
    conn: &Connection,
    busy: bool,
    theme: &KunTheme,
    cx: &Context<KunTerminalApp>,
) -> AnyElement {
    div()
        .w(px(56.))
        .flex_shrink_0()
        .flex()
        .items_center()
        .gap(px(2.))
        .children([Mark::Favorite, Mark::Pinned].into_iter().map(|mark| {
            let active = mark.enabled(conn.marks);
            let (bg, fg) = mark.colors(theme);
            dispatch_button(
                small_icon_button(
                    SharedString::from(format!("connection-{}-{}", mark.key(), conn.id)),
                    mark.icon(active),
                    mark.action(active),
                )
                .text_color(if active { fg } else { theme.secondary_text() })
                .tint(bg, fg)
                .when(active, |el| el.bg(bg)),
                ConnectionAction::SetMark(conn.id.clone(), mark, !active),
                cx,
            )
            .disabled(busy)
        }))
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
    fn pinned_profiles_keep_relative_order_without_reordering_the_store() {
        let mut rows: Vec<_> = ["alpha", "beta", "gamma", "delta"]
            .into_iter()
            .map(|id| Connection {
                id: id.into(),
                ..Default::default()
            })
            .collect();
        rows[1].marks.pinned = true;
        rows[2].marks.favorite = true;
        rows[3].marks.pinned = true;
        let ids = |rows: &[Connection]| ordered(rows).map(|c| c.id.clone()).collect::<Vec<_>>();
        assert_eq!(ids(&rows), ["beta", "delta", "alpha", "gamma"]);
        rows[1].marks.pinned = false;
        rows[3].marks.pinned = false;
        assert_eq!(ids(&rows), ["alpha", "beta", "gamma", "delta"]);
        assert!(rows[2].marks.favorite);
    }
}
