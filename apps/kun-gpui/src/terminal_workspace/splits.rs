use std::collections::HashMap;

use gpui_kit::assets::IconName;
use gpui_kit::base::{Button, Popover, TestSupportExt};
use gpui_kit::component::input::Input;
use gpui_kit::component::menu::{ContextMenuExt, PopupMenu, PopupMenuItem};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Icon, Sizable, WindowExt};
use gpui_kit::{
    Anchor, AnyElement, App, Bounds, ClickEvent, Context, CursorStyle, DragMoveEvent, Entity,
    Focusable, FontWeight, Pixels, Point, SharedString, WeakEntity, Window, div, prelude::*, px,
    relative,
};
use kun_layout::{LayoutNode, SplitDirection, SplitEdge, SplitPreset};
use kun_proto::{Connection, SessionInfo};
use uuid::Uuid;

use super::tabs::TabDrag;
use super::{
    SplitDrag, SplitDragPreview, TabIndicator, TerminalTab, TerminalWorkspace, header_icon_btn,
    pane_layout,
};
use crate::app::SIDEBAR_WIDTH;
use crate::i18n::tr;
use crate::persistence::{DesktopRuntime, SavedWorkspaceSnapshot, TabOptions};
use crate::terminal_view::{
    TerminalSessionStatus, TerminalView, directory_command, terminal_title,
};
use crate::theme::{KunTheme, hsla_from_terminal_rgb};
use crate::views::controls::{enter_popover, small_icon_button, warning_notification};

pub(crate) struct DetachedPane {
    pub(crate) pane_id: String,
    pub(crate) title: String,
    pub(crate) node: LayoutNode,
    pub(crate) entity: Entity<TerminalView>,
    pub(crate) recovery: Option<SessionInfo>,
}

fn collect_pane_nodes(node: &LayoutNode, out: &mut Vec<LayoutNode>) {
    match node {
        LayoutNode::Pane { .. } => out.push(node.clone()),
        LayoutNode::Split { first, second, .. } => {
            collect_pane_nodes(first, out);
            collect_pane_nodes(second, out);
        }
        LayoutNode::Tabs { children, .. } => {
            for child in children {
                collect_pane_nodes(child, out);
            }
        }
    }
}

fn refresh_snapshot_titles(
    node: &mut LayoutNode,
    panes: &HashMap<String, Entity<TerminalView>>,
    cx: &App,
) {
    match node {
        LayoutNode::Pane { id, title, .. } => {
            if let Some(pane) = panes.get(id) {
                *title = Some(pane.read(cx).title.to_string());
            }
        }
        LayoutNode::Split { first, second, .. } => {
            refresh_snapshot_titles(first, panes, cx);
            refresh_snapshot_titles(second, panes, cx);
        }
        LayoutNode::Tabs { children, .. } => {
            for child in children {
                refresh_snapshot_titles(child, panes, cx);
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct SplitDropTarget {
    pub(super) pane_id: String,
    pub(super) edge: SplitEdge,
}

/// Choose the closest edge of `bounds` for a drag point. Dead-center ties
/// resolve to `Right`, matching the default side-by-side split habit.
pub(super) fn drop_edge_for_point(pos: Point<Pixels>, bounds: Bounds<Pixels>) -> SplitEdge {
    let width = f32::from(bounds.size.width).max(1.0);
    let height = f32::from(bounds.size.height).max(1.0);
    let rx = ((f32::from(pos.x) - f32::from(bounds.origin.x)) / width).clamp(0.0, 1.0);
    let ry = ((f32::from(pos.y) - f32::from(bounds.origin.y)) / height).clamp(0.0, 1.0);
    let distances = [
        (SplitEdge::Right, 1.0 - rx),
        (SplitEdge::Left, rx),
        (SplitEdge::Bottom, 1.0 - ry),
        (SplitEdge::Top, ry),
    ];
    let mut best = distances[0];
    for candidate in &distances[1..] {
        if candidate.1 < best.1 - 1e-4 {
            best = *candidate;
        }
    }
    best.0
}

pub(super) fn find_pane_node<'a>(node: &'a LayoutNode, target: &str) -> Option<&'a LayoutNode> {
    match node {
        LayoutNode::Pane { id, .. } if id == target => Some(node),
        LayoutNode::Pane { .. } => None,
        LayoutNode::Split { first, second, .. } => {
            find_pane_node(first, target).or_else(|| find_pane_node(second, target))
        }
        LayoutNode::Tabs { children, .. } => {
            children.iter().find_map(|child| find_pane_node(child, target))
        }
    }
}

fn directory_segment(path: &str) -> Option<String> {
    let trimmed = path.trim();
    if trimmed.is_empty() {
        return None;
    }
    let without_trailing = trimmed.trim_end_matches('/');
    if without_trailing.is_empty() {
        return Some("/".to_owned());
    }
    without_trailing
        .rsplit(['/', '\\'])
        .find(|seg| !seg.is_empty())
        .map(str::to_owned)
}

fn edge_hint(edge: SplitEdge) -> &'static str {
    match edge {
        SplitEdge::Left => tr("在左侧分屏"),
        SplitEdge::Right => tr("在右侧分屏"),
        SplitEdge::Top => tr("在上方分屏"),
        SplitEdge::Bottom => tr("在下方分屏"),
    }
}

impl TerminalWorkspace {
    pub(crate) fn has_split_panes(&self) -> bool {
        let Some(active_id) = self.active_tab_id.as_deref() else {
            return false;
        };
        self.tabs
            .iter()
            .find(|tab| tab.id == active_id)
            .is_some_and(|tab| tab.layout.pane_ids().len() > 1)
    }

    pub(crate) fn active_zoomed_pane(&self) -> Option<&str> {
        let active_id = self.active_tab_id.as_deref()?;
        let zoomed = self.zoomed_panes.get(active_id)?.as_str();
        let tab = self.tabs.iter().find(|tab| tab.id == active_id)?;
        let ids = tab.layout.pane_ids();
        (ids.len() > 1 && ids.iter().any(|id| id == zoomed)).then_some(zoomed)
    }

    pub(crate) fn is_active_pane_zoomed(&self) -> bool {
        self.active_zoomed_pane().is_some()
    }

    pub(crate) fn split_pane_like_source(
        &mut self,
        target_pane_id: Option<&str>,
        direction: SplitDirection,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(index) = self
            .tabs
            .iter()
            .position(|tab| Some(&tab.id) == self.active_tab_id.as_ref())
        else {
            return;
        };
        let source_id = target_pane_id
            .filter(|id| self.tabs[index].layout.pane_ids().iter().any(|p| p == *id))
            .unwrap_or(&self.tabs[index].focused_pane_id)
            .to_owned();
        let Some(source) = self.panes.get(&source_id) else {
            return;
        };

        // Older layouts may contain local and remote panes in the same tab.
        let connection = match source.read(cx).connection_id.as_deref() {
            Some(id) => {
                let Ok(Some(connection)) = self.app.read_with(cx, |app, _| {
                    let conn = app.saved_ssh_connection(id)?;
                    let jump_notice = app.resolved_jump_connecting_notice(&conn);
                    Some((conn, jump_notice))
                }) else {
                    window.push_notification(
                        warning_notification(
                            tr("找不到当前窗格的 SSH 连接配置，无法分屏。"),
                            cx,
                        ),
                        cx,
                    );
                    return;
                };
                Some(connection)
            }
            None => None,
        };
        self.split_pane_with_connection(Some(&source_id), direction, connection, window, cx);
    }

    pub(crate) fn split_inherit_cwd(&self, cx: &App) -> bool {
        cx.try_global::<DesktopRuntime>()
            .is_none_or(DesktopRuntime::split_inherit_cwd)
    }

    pub(crate) fn set_split_inherit_cwd(&mut self, enabled: bool, cx: &mut Context<Self>) {
        if cx.has_global::<DesktopRuntime>() {
            let rt = cx.global_mut::<DesktopRuntime>();
            rt.set_split_inherit_cwd(enabled);
            let _ = rt.flush();
        }
        cx.notify();
    }

    fn inherited_directory_for_pane(
        &self,
        source_pane_id: &str,
        target_conn_id: Option<&str>,
        cx: &App,
    ) -> Option<String> {
        if !self.split_inherit_cwd(cx) {
            return None;
        }
        let view = self.panes.get(source_pane_id)?.read(cx);
        if view.connection_id.as_deref() != target_conn_id {
            return None;
        }
        let cwd = view.reported_directory()?.to_string();
        directory_command(&cwd).map(|_| cwd)
    }

    pub(crate) fn split_pane_with_connection(
        &mut self,
        target_pane_id: Option<&str>,
        direction: SplitDirection,
        connection: Option<(Connection, Option<String>)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(index) = self
            .tabs
            .iter()
            .position(|tab| Some(&tab.id) == self.active_tab_id.as_ref())
        else {
            match connection {
                Some((conn, jump_notice)) => {
                    self.open_connecting_ssh(conn, jump_notice, window, cx);
                }
                None => self.open_new_local_tab(window, cx),
            }
            return;
        };
        let target_id = target_pane_id
            .filter(|id| self.tabs[index].layout.pane_ids().iter().any(|p| p == *id))
            .unwrap_or(&self.tabs[index].focused_pane_id)
            .to_owned();
        let target_conn_id = connection.as_ref().map(|(conn, _)| conn.id.as_str());
        let inherited_cwd = self.inherited_directory_for_pane(&target_id, target_conn_id, cx);
        let (pane_id, entity) = match connection {
            Some((conn, jump_notice)) => self.spawn_connecting_ssh(conn, jump_notice, cx),
            None => self.spawn_local_pane(cx),
        };
        if let Some(cwd) = inherited_cwd {
            entity.update(cx, |view, _| view.pending_directory = Some(cwd));
        }
        let pane = entity.read(cx);
        let node = pane_layout(
            &pane_id,
            &pane.session_id,
            pane.connection_id.as_deref(),
            &pane.title,
        );
        let tab_id = self.tabs[index].id.clone();
        let tab = &mut self.tabs[index];
        if !tab.layout.split_pane(&target_id, direction, node) {
            if !pane.session_id.is_empty() {
                let _ = self.backend.close_session(&pane.session_id);
            }
            return;
        }
        tab.focused_pane_id = pane_id.clone();
        self.zoomed_panes.remove(&tab_id);
        let focus = pane.focus_handle.clone();
        self.register_pane(pane_id, entity, window, cx);
        window.focus(&focus, cx);

        self.emit_log(
            "info",
            match direction {
                SplitDirection::Horizontal => "已水平分屏终端",
                SplitDirection::Vertical => "已垂直分屏终端",
            },
            cx,
        );
        cx.notify();
    }

    pub(crate) fn merge_tab_into_active_split(
        &mut self,
        source_tab_id: &str,
        target_pane_id: Option<&str>,
        edge: SplitEdge,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(active_id) = self.active_tab_id.clone() else {
            return false;
        };
        if active_id == source_tab_id {
            return false;
        }
        let Some(source_idx) = self.tabs.iter().position(|tab| tab.id == source_tab_id) else {
            return false;
        };
        let Some(mut active_idx) = self.tabs.iter().position(|tab| tab.id == active_id) else {
            return false;
        };
        let source_tab = self.tabs.remove(source_idx);
        self.zoomed_panes.remove(&source_tab.id);
        if source_idx < active_idx {
            active_idx -= 1;
        }
        let moved_pane_ids = source_tab.layout.pane_ids();
        let target_id = target_pane_id
            .filter(|id| {
                self.tabs[active_idx]
                    .layout
                    .pane_ids()
                    .iter()
                    .any(|p| p == *id)
            })
            .unwrap_or(&self.tabs[active_idx].focused_pane_id)
            .to_owned();
        let merged = self.tabs[active_idx].layout.split_pane_edge(
            &target_id,
            edge,
            source_tab.layout.clone(),
        );
        if !merged {
            self.tabs.insert(source_idx, source_tab);
            return false;
        }
        self.tabs[active_idx].focused_pane_id = source_tab.focused_pane_id;
        self.zoomed_panes.remove(&active_id);
        for id in moved_pane_ids {
            if let Some(pane) = self.panes.get(&id) {
                pane.update(cx, |view, _| view.set_tab_visible(true));
            }
        }
        self.split_drop_target = None;
        self.focus_active_terminal(window, cx);
        self.emit_log("info", "已将标签并入分屏", cx);
        cx.notify();
        true
    }

    pub(crate) fn detach_pane_to_tab(
        &mut self,
        pane_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(source_idx) = self
            .tabs
            .iter()
            .position(|tab| tab.layout.pane_ids().iter().any(|id| id == pane_id))
        else {
            return false;
        };
        if self.tabs[source_idx].layout.pane_ids().len() <= 1 {
            return false;
        }
        let sibling = self.tabs[source_idx].layout.sibling_pane(pane_id);
        let (Some(node), false) = self.tabs[source_idx].layout.take_pane(pane_id) else {
            return false;
        };
        let source_tab_id = self.tabs[source_idx].id.clone();
        let remaining = self.tabs[source_idx].layout.pane_ids();
        if self.tabs[source_idx].focused_pane_id == pane_id {
            if let Some(next_id) = sibling.or_else(|| remaining.first().cloned()) {
                self.tabs[source_idx].focused_pane_id = next_id;
            }
        }
        if remaining.len() <= 1
            || self.zoomed_panes.get(&source_tab_id).map(String::as_str) == Some(pane_id)
        {
            self.zoomed_panes.remove(&source_tab_id);
        }
        let title = self
            .panes
            .get(pane_id)
            .map(|pane| pane.read(cx).title.to_string())
            .or_else(|| match &node {
                LayoutNode::Pane { title, .. } => title.clone(),
                _ => None,
            })
            .unwrap_or_else(|| "Local Terminal".to_owned());
        let new_tab_id = format!("tab-{}", Uuid::new_v4());
        let pinned_boundary = self.tabs.partition_point(|tab| tab.options.pinned);
        let insert_idx = (source_idx + 1).max(pinned_boundary);
        self.tabs.insert(
            insert_idx,
            TerminalTab {
                id: new_tab_id.clone(),
                title,
                options: TabOptions::default(),
                layout: node,
                focused_pane_id: pane_id.to_owned(),
            },
        );
        self.split_drop_target = None;
        self.select_tab(Some(new_tab_id), cx);
        self.tab_scroll.scroll_to_item(insert_idx);
        self.focus_active_terminal(window, cx);
        self.emit_log("info", "已将窗格拆分为独立标签", cx);
        cx.notify();
        true
    }

    pub(crate) fn close_other_panes(
        &mut self,
        keep_pane_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(tab) = self
            .tabs
            .iter()
            .find(|tab| tab.layout.pane_ids().iter().any(|id| id == keep_pane_id))
        else {
            return;
        };
        let to_close: Vec<String> = tab
            .layout
            .pane_ids()
            .into_iter()
            .filter(|id| id != keep_pane_id)
            .collect();
        for id in to_close {
            self.close_pane(&id, window, cx);
        }
    }

    pub(crate) fn toggle_zoom_focused_pane(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(tab_id) = self.active_tab_id.clone() else {
            return;
        };
        let Some(tab) = self.tabs.iter().find(|tab| tab.id == tab_id) else {
            return;
        };
        if tab.layout.pane_ids().len() <= 1 {
            self.zoomed_panes.remove(&tab_id);
            return;
        }
        if self.zoomed_panes.remove(&tab_id).is_none() {
            let focused = tab.focused_pane_id.clone();
            self.zoomed_panes.insert(tab_id, focused);
        }
        self.focus_active_terminal(window, cx);
        cx.notify();
    }

    pub(crate) fn toggle_zoom_pane(
        &mut self,
        pane_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(tab) = self
            .tabs
            .iter_mut()
            .find(|tab| tab.layout.pane_ids().iter().any(|id| id == pane_id))
        else {
            return;
        };
        if tab.layout.pane_ids().len() <= 1 {
            self.zoomed_panes.remove(&tab.id);
            return;
        }
        let tab_id = tab.id.clone();
        if self.zoomed_panes.get(&tab_id).map(String::as_str) == Some(pane_id) {
            self.zoomed_panes.remove(&tab_id);
        } else {
            tab.focused_pane_id = pane_id.to_owned();
            self.zoomed_panes.insert(tab_id, pane_id.to_owned());
        }
        self.focus_active_terminal(window, cx);
        cx.notify();
    }

    pub(crate) fn focus_cycle_pane(
        &mut self,
        step: isize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(tab_id) = self.active_tab_id.clone() else {
            return;
        };
        let Some(next) = self
            .tabs
            .iter()
            .find(|tab| tab.id == tab_id)
            .and_then(|tab| tab.layout.cycle_pane(&tab.focused_pane_id, step))
        else {
            return;
        };
        if let Some(tab) = self.tabs.iter_mut().find(|tab| tab.id == tab_id) {
            tab.focused_pane_id = next;
        }
        self.zoomed_panes.remove(&tab_id);
        if self.has_active_ssh_pane(cx) {
            self.port_forwards.clear_selected_connection();
        }
        self.focus_active_terminal(window, cx);
        cx.notify();
    }

    pub(crate) fn equalize_active_splits(&mut self, cx: &mut Context<Self>) {
        let Some(tab_id) = self.active_tab_id.clone() else {
            return;
        };
        if let Some(tab) = self.tabs.iter_mut().find(|tab| tab.id == tab_id) {
            tab.layout.equalize_splits();
            self.zoomed_panes.remove(&tab_id);
            cx.notify();
        }
    }

    pub(crate) fn reset_split_ratio(&mut self, split_id: &str, cx: &mut Context<Self>) {
        let Some(tab_id) = self.active_tab_id.clone() else {
            return;
        };
        if let Some(tab) = self.tabs.iter_mut().find(|tab| tab.id == tab_id)
            && tab.layout.reset_split(split_id)
        {
            cx.notify();
        }
    }

    pub(super) fn focus_pane_selection_only(&mut self, pane_id: &str, cx: &mut Context<Self>) {
        let Some(tab) = self
            .tabs
            .iter_mut()
            .find(|tab| tab.layout.pane_ids().iter().any(|id| id == pane_id))
        else {
            return;
        };
        if tab.focused_pane_id != pane_id {
            tab.focused_pane_id = pane_id.to_owned();
        }
        if self.has_active_ssh_pane(cx) {
            self.port_forwards.clear_selected_connection();
        }
        cx.notify();
    }

    pub(crate) fn switch_pane_connection(
        &mut self,
        pane_id: &str,
        connection: Option<(Connection, Option<String>)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(tab_idx) = self
            .tabs
            .iter()
            .position(|tab| tab.layout.pane_ids().iter().any(|id| id == pane_id))
        else {
            return false;
        };
        let (old_conn_id, old_status, old_title) = self
            .panes
            .get(pane_id)
            .map(|pane| {
                let view = pane.read(cx);
                (
                    view.connection_id.clone(),
                    view.status,
                    view.title.to_string(),
                )
            })
            .unwrap_or((None, TerminalSessionStatus::Closed, String::new()));
        let target_conn_id = connection.as_ref().map(|(conn, _)| conn.id.as_str());
        if old_conn_id.as_deref() == target_conn_id {
            if old_status != TerminalSessionStatus::Closed {
                self.tabs[tab_idx].focused_pane_id = pane_id.to_owned();
                self.focus_active_terminal(window, cx);
                cx.notify();
                return false;
            }
            if target_conn_id.is_some() {
                self.reconnect_pane(pane_id, window, cx);
                return true;
            }
        }
        let was_first = self.tabs[tab_idx]
            .layout
            .pane_ids()
            .first()
            .map(String::as_str)
            == Some(pane_id);
        let is_ssh = connection.is_some();
        let (new_pane_id, entity) = match connection {
            Some((conn, jump_notice)) => self.spawn_connecting_ssh(conn, jump_notice, cx),
            None => self.spawn_local_pane(cx),
        };
        let (new_session_id, new_conn_id, new_title, focus) = {
            let pane = entity.read(cx);
            (
                pane.session_id.clone(),
                pane.connection_id.clone(),
                pane.title.to_string(),
                pane.focus_handle.clone(),
            )
        };
        let new_node = pane_layout(
            &new_pane_id,
            &new_session_id,
            new_conn_id.as_deref(),
            &new_title,
        );
        let Some(slot) = self.tabs[tab_idx].layout.pane_mut(pane_id) else {
            if !new_session_id.is_empty() {
                let _ = self.backend.close_session(&new_session_id);
            }
            return false;
        };
        *slot = new_node;
        let tab_id = self.tabs[tab_idx].id.clone();
        self.tabs[tab_idx].focused_pane_id = new_pane_id.clone();
        if was_first || self.tabs[tab_idx].title == old_title {
            self.tabs[tab_idx].title = new_title;
        }
        if self.zoomed_panes.get(&tab_id).map(String::as_str) == Some(pane_id) {
            self.zoomed_panes.insert(tab_id, new_pane_id.clone());
        }
        self.remove_pane(pane_id, cx);
        self.register_pane(new_pane_id, entity, window, cx);
        self.split_drop_target = None;
        if self.has_active_ssh_pane(cx) {
            self.port_forwards.clear_selected_connection();
        }
        window.focus(&focus, cx);
        self.emit_log(
            "info",
            if is_ssh {
                "已切换窗格服务器"
            } else {
                "已切换为本地终端"
            },
            cx,
        );
        cx.notify();
        true
    }

    pub(crate) fn reconnect_pane(
        &mut self,
        pane_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(view) = self.panes.get(pane_id).map(|pane| pane.read(cx)) else {
            return;
        };
        if view.status != TerminalSessionStatus::Closed {
            return;
        }
        let Some(connection) = view.connection_id.clone() else {
            return;
        };
        if let Some(tab) = self
            .tabs
            .iter_mut()
            .find(|tab| tab.layout.pane_ids().iter().any(|id| id == pane_id))
        {
            let tab_id = tab.id.clone();
            tab.focused_pane_id = pane_id.to_owned();
            self.select_tab(Some(tab_id), cx);
        }
        self.focus_active_terminal(window, cx);
        let pane_id = pane_id.to_owned();
        let app = self.app.clone();
        window.defer(cx, move |window, cx| {
            let _ = app.update(cx, |this, cx| {
                this.reconnect_terminal(pane_id, &connection, window, cx);
            });
        });
        cx.notify();
    }

    fn pane_subtitle(
        &self,
        pane_id: &str,
        base_title: &str,
        tab_pane_ids: &[String],
        title_map: &HashMap<String, String>,
        cx: &App,
    ) -> Option<String> {
        if let Some(view) = self.panes.get(pane_id).map(|pane| pane.read(cx))
            && let Some(cwd) = view.reported_directory()
            && let Some(seg) = directory_segment(&cwd.to_string())
        {
            return Some(seg);
        }
        let mut matches = 0usize;
        let mut ordinal = 0usize;
        for id in tab_pane_ids {
            if title_map.get(id).map(String::as_str) == Some(base_title) {
                matches += 1;
                if id == pane_id {
                    ordinal = matches;
                }
            }
        }
        (matches > 1 && ordinal > 0).then(|| format!("#{ordinal}"))
    }

    pub(crate) fn apply_split_preset(
        &mut self,
        preset: SplitPreset,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(index) = self
            .tabs
            .iter()
            .position(|tab| Some(&tab.id) == self.active_tab_id.as_ref())
        else {
            return false;
        };
        let tab_id = self.tabs[index].id.clone();
        let focused_id = self.tabs[index].focused_pane_id.clone();
        let mut nodes = Vec::new();
        collect_pane_nodes(&self.tabs[index].layout, &mut nodes);
        let source_conn = self
            .panes
            .get(&focused_id)
            .and_then(|pane| pane.read(cx).connection_id.clone());
        let connection = match source_conn.as_deref() {
            Some(id) => self
                .app
                .read_with(cx, |app, _| {
                    let conn = app.saved_ssh_connection(id)?;
                    let jump_notice = app.resolved_jump_connecting_notice(&conn);
                    Some((conn, jump_notice))
                })
                .ok()
                .flatten(),
            None => None,
        };
        let target_conn_id = connection.as_ref().map(|(conn, _)| conn.id.as_str());
        let inherited_cwd = self.inherited_directory_for_pane(&focused_id, target_conn_id, cx);

        while nodes.len() < preset.pane_count() {
            let (pane_id, entity) = match &connection {
                Some((conn, jump_notice)) => {
                    self.spawn_connecting_ssh(conn.clone(), jump_notice.clone(), cx)
                }
                None => self.spawn_local_pane(cx),
            };
            if let Some(cwd) = &inherited_cwd {
                entity.update(cx, |view, _| view.pending_directory = Some(cwd.clone()));
            }
            let (session_id, conn_id, title) = {
                let view = entity.read(cx);
                (
                    view.session_id.clone(),
                    view.connection_id.clone(),
                    view.title.to_string(),
                )
            };
            nodes.push(pane_layout(
                &pane_id,
                &session_id,
                conn_id.as_deref(),
                &title,
            ));
            self.register_pane(pane_id, entity, window, cx);
        }

        let Some(new_layout) = LayoutNode::from_preset(preset, nodes) else {
            return false;
        };
        self.tabs[index].layout = new_layout;
        self.zoomed_panes.remove(&tab_id);
        self.focus_active_terminal(window, cx);
        self.emit_log("info", "已套用预设布局", cx);
        cx.notify();
        true
    }

    pub(crate) fn save_active_layout_snapshot(
        &mut self,
        raw_name: &str,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(active_id) = self.active_tab_id.as_deref() else {
            return false;
        };
        let Some(tab) = self.tabs.iter().find(|tab| tab.id == active_id) else {
            return false;
        };
        let pane_count = tab.layout.pane_ids().len();
        let mut layout = tab.layout.without_sessions();
        refresh_snapshot_titles(&mut layout, &self.panes, cx);
        let trimmed = raw_name.trim();
        let name = if trimmed.is_empty() {
            format!("{} ({pane_count})", tab.title)
        } else {
            trimmed.to_owned()
        };
        let saved = if cx.has_global::<DesktopRuntime>() {
            let rt = cx.global_mut::<DesktopRuntime>();
            let ok = rt.save_workspace_snapshot(SavedWorkspaceSnapshot {
                id: format!("snap-{}", Uuid::new_v4()),
                name,
                layout,
            });
            let _ = rt.flush();
            ok
        } else {
            false
        };
        if saved {
            self.emit_log("info", "已保存分屏快照", cx);
            cx.notify();
        }
        saved
    }

    pub(super) fn save_snapshot_from_input(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let raw = self.snapshot_name.read(cx).value().to_string();
        let saved = self.save_active_layout_snapshot(&raw, cx);
        if saved {
            self.snapshot_name
                .update(cx, |input, cx| input.set_value("", window, cx));
        }
        saved
    }

    fn instantiate_snapshot_node(
        &mut self,
        node: &LayoutNode,
        had_missing: &mut bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<LayoutNode> {
        match node {
            LayoutNode::Pane {
                connection_id, ..
            } => {
                let ssh = match connection_id.as_deref() {
                    Some(id) => {
                        let found = self
                            .app
                            .read_with(cx, |app, _| {
                                let conn = app.saved_ssh_connection(id)?;
                                let jump_notice = app.resolved_jump_connecting_notice(&conn);
                                Some((conn, jump_notice))
                            })
                            .ok()
                            .flatten();
                        if found.is_none() {
                            *had_missing = true;
                        }
                        found
                    }
                    None => None,
                };
                let (pane_id, entity) = match ssh {
                    Some((conn, jump_notice)) => self.spawn_connecting_ssh(conn, jump_notice, cx),
                    None => self.spawn_local_pane(cx),
                };
                let (session_id, conn_id, title) = {
                    let view = entity.read(cx);
                    (
                        view.session_id.clone(),
                        view.connection_id.clone(),
                        view.title.to_string(),
                    )
                };
                let leaf = pane_layout(&pane_id, &session_id, conn_id.as_deref(), &title);
                self.register_pane(pane_id, entity, window, cx);
                Some(leaf)
            }
            LayoutNode::Split {
                direction,
                ratio,
                first,
                second,
                ..
            } => {
                let first = self.instantiate_snapshot_node(first, had_missing, window, cx)?;
                let second = self.instantiate_snapshot_node(second, had_missing, window, cx)?;
                Some(LayoutNode::Split {
                    id: format!("split-{}", Uuid::new_v4()),
                    direction: *direction,
                    ratio: *ratio,
                    first: Box::new(first),
                    second: Box::new(second),
                })
            }
            LayoutNode::Tabs {
                children, active, ..
            } => {
                let child = children.get(*active).or_else(|| children.first())?;
                self.instantiate_snapshot_node(child, had_missing, window, cx)
            }
        }
    }

    pub(crate) fn restore_workspace_snapshot(
        &mut self,
        snapshot_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(snapshot) = cx.try_global::<DesktopRuntime>().and_then(|rt| {
            rt.workspace_snapshots()
                .iter()
                .find(|s| s.id == snapshot_id)
                .cloned()
        }) else {
            return false;
        };
        let mut had_missing = false;
        let Some(layout) =
            self.instantiate_snapshot_node(&snapshot.layout, &mut had_missing, window, cx)
        else {
            return false;
        };
        let Some(first_pane_id) = layout.pane_ids().into_iter().next() else {
            return false;
        };
        let tab_id = format!("tab-{}", Uuid::new_v4());
        let insert_idx = self.tabs.len();
        self.tabs.push(TerminalTab {
            id: tab_id.clone(),
            title: snapshot.name,
            options: TabOptions::default(),
            layout,
            focused_pane_id: first_pane_id,
        });
        self.select_tab(Some(tab_id), cx);
        self.tab_scroll.scroll_to_item(insert_idx);
        self.focus_active_terminal(window, cx);
        if had_missing {
            window.push_notification(
                warning_notification(tr("部分连接配置已移除，已改为本地终端打开。"), cx),
                cx,
            );
        }
        self.emit_log("info", "已恢复分屏快照", cx);
        cx.notify();
        true
    }

    pub(crate) fn delete_workspace_snapshot(
        &mut self,
        snapshot_id: &str,
        cx: &mut Context<Self>,
    ) -> bool {
        let deleted = if cx.has_global::<DesktopRuntime>() {
            let rt = cx.global_mut::<DesktopRuntime>();
            let ok = rt.delete_workspace_snapshot(snapshot_id);
            let _ = rt.flush();
            ok
        } else {
            false
        };
        if deleted {
            self.emit_log("info", "已删除分屏快照", cx);
            cx.notify();
        }
        deleted
    }

    pub(super) fn extract_pane_for_window(
        &mut self,
        pane_id: &str,
        cx: &mut Context<Self>,
    ) -> Option<DetachedPane> {
        let source_idx = self
            .tabs
            .iter()
            .position(|tab| tab.layout.pane_ids().iter().any(|id| id == pane_id))?;
        let entity = self.panes.remove(pane_id)?;
        let recovery = self.recovery.take(pane_id);
        let source_tab_id = self.tabs[source_idx].id.clone();
        let tab_title = self.tabs[source_idx].title.clone();
        let single_pane = self.tabs[source_idx].layout.pane_ids().len() <= 1;

        let node = if single_pane {
            let removed_tab = self.tabs.remove(source_idx);
            self.zoomed_panes.remove(&source_tab_id);
            if self.active_tab_id.as_deref() == Some(removed_tab.id.as_str()) {
                let next_idx = source_idx.min(self.tabs.len().saturating_sub(1));
                let next_id = self.tabs.get(next_idx).map(|t| t.id.clone());
                self.select_tab(next_id, cx);
            }
            removed_tab.layout
        } else {
            let sibling = self.tabs[source_idx].layout.sibling_pane(pane_id);
            let (Some(taken), _) = self.tabs[source_idx].layout.take_pane(pane_id) else {
                self.panes.insert(pane_id.to_owned(), entity);
                if let Some(info) = recovery {
                    self.recovery.attached(pane_id, &info);
                }
                return None;
            };
            let remaining = self.tabs[source_idx].layout.pane_ids();
            if self.tabs[source_idx].focused_pane_id == pane_id
                && let Some(next_id) = sibling.or_else(|| remaining.first().cloned())
            {
                self.tabs[source_idx].focused_pane_id = next_id;
            }
            if remaining.len() <= 1
                || self.zoomed_panes.get(&source_tab_id).map(String::as_str) == Some(pane_id)
            {
                self.zoomed_panes.remove(&source_tab_id);
            }
            taken
        };

        let title = {
            let raw = entity.read(cx).title.to_string();
            if raw.trim().is_empty() {
                tab_title
            } else {
                raw
            }
        };
        self.split_drop_target = None;
        cx.notify();
        Some(DetachedPane {
            pane_id: pane_id.to_owned(),
            title,
            node,
            entity,
            recovery,
        })
    }

    pub(crate) fn adopt_detached_pane(
        &mut self,
        detached: DetachedPane,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let pane_id = detached.pane_id.clone();
        if let Some(info) = detached.recovery {
            self.recovery.attached(&pane_id, &info);
        }
        let tab_id = format!("tab-{}", Uuid::new_v4());
        let insert_idx = self.tabs.len();
        self.tabs.push(TerminalTab {
            id: tab_id.clone(),
            title: detached.title,
            options: TabOptions::default(),
            layout: detached.node,
            focused_pane_id: pane_id.clone(),
        });
        detached.entity.update(cx, |view, _| view.set_tab_visible(true));
        self.bind_pane_to_workspace(pane_id, detached.entity, window, cx);
        self.select_tab(Some(tab_id), cx);
        self.tab_scroll.scroll_to_item(insert_idx);
        self.focus_active_terminal(window, cx);
        cx.notify();
    }

    pub(crate) fn adopt_detached_pane_into_split(
        &mut self,
        detached: DetachedPane,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(active_idx) = self
            .tabs
            .iter()
            .position(|tab| Some(&tab.id) == self.active_tab_id.as_ref())
        else {
            self.adopt_detached_pane(detached, window, cx);
            return;
        };
        let pane_id = detached.pane_id.clone();
        let target_id = self.tabs[active_idx].focused_pane_id.clone();
        let tab_id = self.tabs[active_idx].id.clone();
        if !self.tabs[active_idx].layout.split_pane_edge(
            &target_id,
            SplitEdge::Right,
            detached.node.clone(),
        ) {
            self.adopt_detached_pane(detached, window, cx);
            return;
        }
        if let Some(info) = detached.recovery {
            self.recovery.attached(&pane_id, &info);
        }
        self.tabs[active_idx].focused_pane_id = pane_id.clone();
        self.zoomed_panes.remove(&tab_id);
        detached.entity.update(cx, |view, _| view.set_tab_visible(true));
        self.bind_pane_to_workspace(pane_id, detached.entity, window, cx);
        self.split_drop_target = None;
        self.focus_active_terminal(window, cx);
        self.emit_log("info", "已将窗格并入其他窗口分屏", cx);
        cx.notify();
    }

    pub(crate) fn detach_pane_to_window(
        &mut self,
        pane_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let tab_multi = self
            .tabs
            .iter()
            .find(|tab| tab.layout.pane_ids().iter().any(|id| id == pane_id))
            .is_some_and(|tab| tab.layout.pane_ids().len() > 1);
        if !tab_multi && self.tabs.len() <= 1 {
            return false;
        }
        let Some(detached) = self.extract_pane_for_window(pane_id, cx) else {
            return false;
        };
        self.emit_log("info", "已将窗格移出到独立窗口", cx);
        cx.defer(move |cx| crate::open_detached_pane_window(detached, None, cx));
        if self.tabs.is_empty() {
            window.remove_window();
        } else {
            self.focus_active_terminal(window, cx);
        }
        true
    }

    pub(crate) fn dock_pane_to_other_window(
        &mut self,
        pane_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some((target_handle, target_ws)) = cx
            .try_global::<DesktopRuntime>()
            .and_then(|rt| rt.other_workspace(window.window_handle().window_id(), cx))
        else {
            return false;
        };
        if target_ws.upgrade().is_none() {
            return false;
        }
        let Some(detached) = self.extract_pane_for_window(pane_id, cx) else {
            return false;
        };
        let empty = self.tabs.is_empty();
        if !empty {
            self.focus_active_terminal(window, cx);
        }
        cx.defer(move |cx| {
            let _ = target_handle.update(cx, |_, target_window, cx| {
                let _ = target_ws.update(cx, |ws, cx| {
                    ws.adopt_detached_pane_into_split(detached, target_window, cx);
                });
                target_window.activate_window();
            });
        });
        if empty {
            window.remove_window();
        }
        true
    }

    pub(crate) fn dock_tab_to_other_window(
        &mut self,
        tab_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(pane_id) = self
            .tabs
            .iter()
            .find(|tab| tab.id == tab_id)
            .map(|tab| tab.focused_pane_id.clone())
        else {
            return false;
        };
        self.dock_pane_to_other_window(&pane_id, window, cx)
    }

    pub(super) fn render_layout_popover(
        &self,
        theme: &KunTheme,
        window: &Window,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let viewport = window.viewport_size();
        let left = px(SIDEBAR_WIDTH + 8.0);
        let available = (viewport.width - left - px(8.0)).max(px(1.0));
        let max_height = (viewport.height - px(92.0)).max(px(120.0));
        let theme = theme.clone();
        let trigger_theme = theme.clone();
        let ws_weak = cx.weak_entity();
        let snapshot_name = self.snapshot_name.clone();
        let focus = snapshot_name.read(cx).focus_handle(cx);

        Popover::new("split-layout-popover")
            .anchor(Anchor::TopRight)
            .offset(px(4.0))
            .track_focus(&focus)
            .trigger_with(move |open, _, _| {
                header_icon_btn(
                    "split-layout-btn",
                    IconName::PanelsTopLeft,
                    tr("分屏布局与快照"),
                    open,
                    &trigger_theme,
                )
                .into_any_element()
            })
            .content(move |_, _, cx| {
                let pop = cx.weak_entity();
                let (inherit_cwd, snapshots) = cx
                    .try_global::<DesktopRuntime>()
                    .map(|rt| (rt.split_inherit_cwd(), rt.workspace_snapshots().to_vec()))
                    .unwrap_or((true, Vec::new()));

                let preset_tile =
                    |id: &'static str,
                     label: &'static str,
                     preset: SplitPreset,
                     preview: AnyElement| {
                        let pop = pop.clone();
                        let ws = ws_weak.clone();
                        Button::new(id)
                            .accessibility_label(tr(label))
                            .flex_1()
                            .min_w_0()
                            .p(px(6.0))
                            .rounded(px(6.0))
                            .border_1()
                            .border_color(theme.line)
                            .bg(theme.canvas)
                            .cursor_pointer()
                            .flex()
                            .flex_col()
                            .items_center()
                            .gap(px(4.0))
                            .hover(|style| {
                                style
                                    .border_color(theme.primary)
                                    .bg(theme.primary_soft)
                                    .text_color(theme.accent_text())
                            })
                            .child(preview)
                            .child(
                                div()
                                    .text_size(px(10.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.text)
                                    .child(tr(label)),
                            )
                            .on_click(move |_, window, cx| {
                                let _ = pop.update(cx, |p, cx| p.dismiss(window, cx));
                                let _ = ws.update(cx, |ws, cx| {
                                    ws.apply_split_preset(preset, window, cx);
                                });
                            })
                    };

                let cell = |opacity: f32| {
                    div()
                        .flex_1()
                        .size_full()
                        .rounded(px(2.0))
                        .bg(theme.primary.opacity(opacity))
                };

                let p_cols2 = div()
                    .w(px(36.0))
                    .h(px(22.0))
                    .flex()
                    .gap(px(2.0))
                    .child(cell(0.28))
                    .child(cell(0.45))
                    .into_any_element();
                let p_rows2 = div()
                    .w(px(36.0))
                    .h(px(22.0))
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .child(cell(0.28))
                    .child(cell(0.45))
                    .into_any_element();
                let p_main2 = div()
                    .w(px(36.0))
                    .h(px(22.0))
                    .flex()
                    .gap(px(2.0))
                    .child(
                        div()
                            .flex_grow(1.2)
                            .flex_basis(px(0.0))
                            .h_full()
                            .rounded(px(2.0))
                            .bg(theme.primary.opacity(0.45)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .flex_basis(px(0.0))
                            .h_full()
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .child(cell(0.28))
                            .child(cell(0.28)),
                    )
                    .into_any_element();
                let p_grid4 = div()
                    .w(px(36.0))
                    .h(px(22.0))
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .child(
                        div()
                            .flex_1()
                            .flex()
                            .gap(px(2.0))
                            .child(cell(0.45))
                            .child(cell(0.28)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .flex()
                            .gap(px(2.0))
                            .child(cell(0.28))
                            .child(cell(0.45)),
                    )
                    .into_any_element();

                let ws_toggle = ws_weak.clone();
                let ws_save = ws_weak.clone();

                enter_popover(
                    div()
                        .id("split-layout-panel")
                        .test_support()
                        .w(available.min(px(312.0)))
                        .max_h(max_height)
                        .p(px(10.0))
                        .flex()
                        .flex_col()
                        .gap(px(10.0))
                        .overflow_y_scroll()
                        .rounded(px(8.0))
                        .bg(theme.surface)
                        .text_color(theme.text)
                        .border_1()
                        .border_color(theme.line)
                        .shadow_lg()
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(6.0))
                                .child(
                                    div()
                                        .text_xs()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme.secondary_text())
                                        .child(tr("预设布局")),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .gap(px(6.0))
                                        .child(preset_tile(
                                            "split-preset-cols2",
                                            "左右双栏",
                                            SplitPreset::TwoColumns,
                                            p_cols2,
                                        ))
                                        .child(preset_tile(
                                            "split-preset-rows2",
                                            "上下双栏",
                                            SplitPreset::TwoRows,
                                            p_rows2,
                                        ))
                                        .child(preset_tile(
                                            "split-preset-master2",
                                            "主从 1+2",
                                            SplitPreset::MainAndTwo,
                                            p_main2,
                                        ))
                                        .child(preset_tile(
                                            "split-preset-grid4",
                                            "四宫格",
                                            SplitPreset::Grid2x2,
                                            p_grid4,
                                        )),
                                ),
                        )
                        .child(
                            Button::new("split-inherit-cwd-toggle")
                                .accessibility_label(tr("同主机分屏继承当前目录"))
                                .w_full()
                                .px(px(8.0))
                                .py(px(7.0))
                                .rounded(px(6.0))
                                .border_1()
                                .border_color(theme.line_soft)
                                .bg(theme.canvas)
                                .cursor_pointer()
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap(px(8.0))
                                .hover(|style| style.bg(theme.surface_hover))
                                .child(
                                    div()
                                        .min_w_0()
                                        .flex()
                                        .flex_col()
                                        .gap(px(1.0))
                                        .child(
                                            div()
                                                .text_xs()
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(theme.text)
                                                .child(tr("同主机分屏继承当前目录")),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(10.0))
                                                .text_color(theme.secondary_text())
                                                .child(tr("基于 OSC 7 自动切换目录")),
                                        ),
                                )
                                .child(
                                    div()
                                        .w(px(30.0))
                                        .h(px(17.0))
                                        .flex_shrink_0()
                                        .p(px(2.0))
                                        .rounded_full()
                                        .bg(if inherit_cwd {
                                            theme.primary
                                        } else {
                                            theme.line
                                        })
                                        .flex()
                                        .items_center()
                                        .when(inherit_cwd, |el| el.justify_end())
                                        .child(
                                            div()
                                                .size(px(13.0))
                                                .rounded_full()
                                                .bg(theme.surface),
                                        ),
                                )
                                .on_click(move |_, _, cx| {
                                    let _ = ws_toggle.update(cx, |ws, cx| {
                                        ws.set_split_inherit_cwd(!inherit_cwd, cx);
                                    });
                                }),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(6.0))
                                .child(
                                    div()
                                        .text_xs()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme.secondary_text())
                                        .child(tr("命名工作区快照")),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(6.0))
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .h(px(28.0))
                                                .px(px(6.0))
                                                .flex()
                                                .items_center()
                                                .rounded(px(6.0))
                                                .border_1()
                                                .border_color(theme.line)
                                                .bg(theme.canvas)
                                                .child(
                                                    Input::new(&snapshot_name)
                                                        .small()
                                                        .appearance(false)
                                                        .aria_label(tr("输入快照名称…"))
                                                        .text_size(px(12.0))
                                                        .text_color(theme.text),
                                                ),
                                        )
                                        .child(
                                            Button::new("split-snapshot-save-btn")
                                                .accessibility_label(tr("保存当前"))
                                                .h(px(28.0))
                                                .px(px(10.0))
                                                .flex_shrink_0()
                                                .rounded(px(6.0))
                                                .bg(theme.primary)
                                                .text_color(theme.surface)
                                                .text_xs()
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .cursor_pointer()
                                                .flex()
                                                .items_center()
                                                .child(tr("保存当前"))
                                                .on_click(move |_, window, cx| {
                                                    let _ = ws_save.update(cx, |ws, cx| {
                                                        ws.save_snapshot_from_input(window, cx);
                                                    });
                                                }),
                                        ),
                                )
                                .when(snapshots.is_empty(), |el| {
                                    el.child(
                                        div()
                                            .py(px(8.0))
                                            .text_center()
                                            .text_size(px(11.0))
                                            .text_color(theme.secondary_text())
                                            .child(tr("保存当前分屏组合，后续可一键恢复")),
                                    )
                                })
                                .children(snapshots.into_iter().map(|snap| {
                                    let restore_id = snap.id.clone();
                                    let delete_id = snap.id.clone();
                                    let count = snap.layout.pane_ids().len();
                                    let pop = pop.clone();
                                    let ws_restore = ws_weak.clone();
                                    let ws_delete = ws_weak.clone();
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(4.0))
                                        .child(
                                            Button::new(SharedString::from(format!(
                                                "split-snapshot-restore-{}",
                                                snap.id
                                            )))
                                            .accessibility_label(snap.name.clone())
                                            .flex_1()
                                            .min_w_0()
                                            .px(px(8.0))
                                            .py(px(5.0))
                                            .rounded(px(6.0))
                                            .cursor_pointer()
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .gap(px(6.0))
                                            .hover(|style| style.bg(theme.surface_hover))
                                            .child(
                                                div()
                                                    .min_w_0()
                                                    .flex()
                                                    .items_center()
                                                    .gap(px(4.0))
                                                    .child(
                                                        div()
                                                            .min_w_0()
                                                            .truncate()
                                                            .text_xs()
                                                            .text_color(theme.text)
                                                            .child(snap.name),
                                                    )
                                                    .child(
                                                        div()
                                                            .flex_shrink_0()
                                                            .text_size(px(10.0))
                                                            .text_color(theme.secondary_text())
                                                            .child(format!("[{count}]")),
                                                    ),
                                            )
                                            .child(
                                                div()
                                                    .flex_shrink_0()
                                                    .px(px(6.0))
                                                    .py(px(2.0))
                                                    .rounded(px(4.0))
                                                    .bg(theme.primary_soft)
                                                    .text_size(px(10.0))
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(theme.accent_text())
                                                    .child(tr("恢复")),
                                            )
                                            .on_click(move |_, window, cx| {
                                                let _ =
                                                    pop.update(cx, |p, cx| p.dismiss(window, cx));
                                                let _ = ws_restore.update(cx, |ws, cx| {
                                                    ws.restore_workspace_snapshot(
                                                        &restore_id,
                                                        window,
                                                        cx,
                                                    );
                                                });
                                            }),
                                        )
                                        .child(
                                            small_icon_button(
                                                SharedString::from(format!(
                                                    "split-snapshot-delete-{}",
                                                    snap.id
                                                )),
                                                IconName::Trash,
                                                tr("删除快照"),
                                            )
                                            .text_color(theme.secondary_text())
                                            .on_click(move |_, _, cx| {
                                                let _ = ws_delete.update(cx, |ws, cx| {
                                                    ws.delete_workspace_snapshot(&delete_id, cx);
                                                });
                                            }),
                                        )
                                })),
                        ),
                    "split-layout-enter",
                    cx,
                )
            })
    }

    fn pane_menu(
        pane_id: &str,
        zoomed: bool,
        is_closed_ssh: bool,
        multi_pane: bool,
        menu: PopupMenu,
        window: &Window,
        cx: &mut Context<PopupMenu>,
        ws: WeakEntity<Self>,
    ) -> PopupMenu {
        let Some(workspace) = ws.upgrade() else {
            return menu;
        };
        let can_detach_window = multi_pane || workspace.read(cx).tabs.len() > 1;
        let has_other_window = cx
            .try_global::<DesktopRuntime>()
            .is_some_and(|rt| rt.has_other_workspace(window.window_handle().window_id(), cx));
        let pane = pane_id.to_owned();
        let make_item = |label: &'static str,
                         icon: IconName,
                         enabled: bool,
                         f: fn(&mut TerminalWorkspace, String, &mut Window, &mut Context<TerminalWorkspace>)| {
            let id = pane.clone();
            let ws = ws.clone();
            PopupMenuItem::new(label)
                .icon(Icon::new(icon))
                .disabled(!enabled)
                .on_click(move |_, window, cx| {
                    let id = id.clone();
                    let _ = ws.update(cx, |this, cx| f(this, id, window, cx));
                })
        };
        menu.item(make_item(
            tr("左右分屏"),
            IconName::Columns2,
            true,
            |ws, id, window, cx| {
                ws.split_pane_like_source(Some(&id), SplitDirection::Horizontal, window, cx);
            },
        ))
        .item(make_item(
            tr("上下分屏"),
            IconName::Rows2,
            true,
            |ws, id, window, cx| {
                ws.split_pane_like_source(Some(&id), SplitDirection::Vertical, window, cx);
            },
        ))
        .separator()
        .item(make_item(
            if zoomed {
                tr("还原分屏")
            } else {
                tr("放大窗格")
            },
            if zoomed {
                IconName::Minimize2
            } else {
                IconName::Maximize2
            },
            multi_pane,
            |ws, id, window, cx| ws.toggle_zoom_pane(&id, window, cx),
        ))
        .item(make_item(
            tr("均分窗格"),
            IconName::LayoutGrid,
            multi_pane,
            |ws, _, _, cx| ws.equalize_active_splits(cx),
        ))
        .item(make_item(
            tr("拆分为独立标签"),
            IconName::ExternalLink,
            multi_pane,
            |ws, id, window, cx| {
                ws.detach_pane_to_tab(&id, window, cx);
            },
        ))
        .item(make_item(
            tr("移出到独立窗口"),
            IconName::PanelsTopLeft,
            can_detach_window,
            |ws, id, window, cx| {
                ws.detach_pane_to_window(&id, window, cx);
            },
        ))
        .when(has_other_window, |menu| {
            menu.item(make_item(
                tr("移入其他窗口分屏"),
                IconName::PanelLeft,
                true,
                |ws, id, window, cx| {
                    ws.dock_pane_to_other_window(&id, window, cx);
                },
            ))
        })
        .when(is_closed_ssh, |menu| {
            menu.separator().item(make_item(
                tr("重新连接"),
                IconName::RotateCw,
                true,
                |ws, id, window, cx| ws.reconnect_pane(&id, window, cx),
            ))
        })
        .separator()
        .item(make_item(
            tr("关闭窗格"),
            IconName::X,
            true,
            |ws, id, window, cx| ws.close_pane(&id, window, cx),
        ))
        .item(make_item(
            tr("关闭其他窗格"),
            IconName::CircleX,
            multi_pane,
            |ws, id, window, cx| ws.close_other_panes(&id, window, cx),
        ))
    }

    pub(super) fn pane_title_map(
        &self,
        node: &LayoutNode,
        out: &mut HashMap<String, String>,
    ) {
        match node {
            LayoutNode::Pane {
                id,
                title,
                connection_id,
                ..
            } => {
                let label = title
                    .as_deref()
                    .map(|title| terminal_title(title, connection_id.is_none()))
                    .unwrap_or_else(|| tr("终端").into());
                out.insert(id.clone(), label);
            }
            LayoutNode::Split { first, second, .. } => {
                self.pane_title_map(first, out);
                self.pane_title_map(second, out);
            }
            LayoutNode::Tabs { children, .. } => {
                for child in children {
                    self.pane_title_map(child, out);
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn render_layout_node(
        &self,
        node: &LayoutNode,
        focused_pane_id: &str,
        multi_pane: bool,
        zoomed: bool,
        tab_pane_ids: &[String],
        title_map: &HashMap<String, String>,
        theme: &KunTheme,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        match node {
            LayoutNode::Pane {
                id,
                title,
                connection_id,
                ..
            } => {
                let is_focused = id == focused_pane_id;
                let Some(pane_entity) = self.panes.get(id).cloned() else {
                    return div().flex_1().bg(theme.canvas).into_any_element();
                };
                let pane_id_focus = id.clone();
                let pane_id_close = id.clone();
                let pane_id_zoom = id.clone();
                let pane_id_zoom_dbl = id.clone();
                let pane_id_detach = id.clone();
                let pane_id_reconnect = id.clone();
                let pane_id_menu = id.clone();
                let pane_id_drag_move = id.clone();
                let pane_id_drop = id.clone();
                let pane_title = title
                    .as_deref()
                    .map(|title| terminal_title(title, connection_id.is_none()))
                    .unwrap_or_else(|| tr("终端").into());
                let subtitle =
                    self.pane_subtitle(id, &pane_title, tab_pane_ids, title_map, cx);
                let (indicator, is_closed, is_closed_ssh) = {
                    let view = pane_entity.read(cx);
                    let closed = view.status == TerminalSessionStatus::Closed;
                    (
                        TabIndicator::for_pane(view),
                        closed,
                        closed && view.connection_id.is_some(),
                    )
                };
                let owner = cx.weak_entity().entity_id();
                let active_tab_for_drop = self.active_tab_id.clone();
                let drop_edge = cx
                    .has_active_drag()
                    .then(|| {
                        self.split_drop_target
                            .as_ref()
                            .filter(|target| target.pane_id == *id)
                            .map(|target| target.edge)
                    })
                    .flatten();
                let ws_weak = cx.weak_entity();
                let production = self.production_profile(connection_id.as_deref(), cx);

                div()
                    .id(SharedString::from(format!("terminal-pane-{id}")))
                    .test_support()
                    .group("terminal-pane")
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .overflow_hidden()
                    .can_drop(move |payload, _, _| {
                        payload.downcast_ref::<TabDrag>().is_some_and(|drag| {
                            drag.owner == owner
                                && active_tab_for_drop.as_deref() != Some(drag.id.as_str())
                        })
                    })
                    .on_drag_move(cx.listener(
                        move |this, event: &DragMoveEvent<TabDrag>, _, cx| {
                            let drag = event.drag(cx);
                            if drag.owner != owner
                                || this.active_tab_id.as_deref() == Some(drag.id.as_str())
                            {
                                return;
                            }
                            if event.bounds.contains(&event.event.position) {
                                let edge =
                                    drop_edge_for_point(event.event.position, event.bounds);
                                let next = Some(SplitDropTarget {
                                    pane_id: pane_id_drag_move.clone(),
                                    edge,
                                });
                                if this.split_drop_target != next {
                                    this.split_drop_target = next;
                                    cx.notify();
                                }
                            } else if this
                                .split_drop_target
                                .as_ref()
                                .is_some_and(|target| target.pane_id == pane_id_drag_move)
                            {
                                this.split_drop_target = None;
                                cx.notify();
                            }
                        },
                    ))
                    .on_drop(cx.listener(move |this, drag: &TabDrag, window, cx| {
                        let edge = this
                            .split_drop_target
                            .take()
                            .filter(|target| target.pane_id == pane_id_drop)
                            .map_or(SplitEdge::Right, |target| target.edge);
                        this.merge_tab_into_active_split(
                            &drag.id,
                            Some(&pane_id_drop),
                            edge,
                            window,
                            cx,
                        );
                    }))
                    .on_any_mouse_down(cx.listener(
                        move |this, event: &gpui_kit::MouseDownEvent, window, cx| {
                            if matches!(
                                event.button,
                                gpui_kit::MouseButton::Left | gpui_kit::MouseButton::Right
                            ) && let Some(active_id) = this.active_tab_id.as_deref()
                                && let Some(tab) = this.tabs.iter_mut().find(|t| t.id == active_id)
                            {
                                tab.focused_pane_id = pane_id_focus.clone();
                                if this.has_active_ssh_pane(cx) {
                                    this.port_forwards.clear_selected_connection();
                                }
                                this.focus_active_terminal(window, cx);
                                cx.notify();
                            }
                        },
                    ))
                    .when(multi_pane || zoomed, |el| {
                        el.child(
                            div()
                                .id(SharedString::from(format!("pane-header-{id}")))
                                .relative()
                                .h(px(28.0))
                                .flex_shrink_0()
                                .px(px(8.0))
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .bg(if is_focused {
                                    theme.surface.blend(theme.primary.opacity(0.08))
                                } else {
                                    theme.surface
                                })
                                .border_b_1()
                                .border_color(theme.line_soft)
                                .on_click(cx.listener(
                                    move |this, ev: &ClickEvent, window, cx| {
                                        if ev.click_count() == 2 {
                                            this.toggle_zoom_pane(&pane_id_zoom_dbl, window, cx);
                                        }
                                    },
                                ))
                                .context_menu(move |menu, window, cx| {
                                    Self::pane_menu(
                                        &pane_id_menu,
                                        zoomed,
                                        is_closed_ssh,
                                        multi_pane,
                                        menu,
                                        window,
                                        cx,
                                        ws_weak.clone(),
                                    )
                                })
                                .when(is_focused, |el| {
                                    el.child(
                                        div()
                                            .absolute()
                                            .top_0()
                                            .left_0()
                                            .right_0()
                                            .h(px(2.0))
                                            .bg(if production {
                                                theme.danger
                                            } else {
                                                theme.primary
                                            }),
                                    )
                                    .child(
                                        div()
                                            .absolute()
                                            .left(px(2.0))
                                            .top(px(7.0))
                                            .w(px(2.0))
                                            .h(px(14.0))
                                            .rounded_full()
                                            .bg(if production {
                                                theme.danger
                                            } else {
                                                theme.primary
                                            }),
                                    )
                                })
                                .child(
                                    div()
                                        .id(SharedString::from(format!(
                                            "pane-switcher-wrap-{id}"
                                        )))
                                        .min_w_0()
                                        .max_w_full()
                                        .on_any_mouse_down(|_, _, cx| cx.stop_propagation())
                                        .on_click(|_, _, cx| cx.stop_propagation())
                                        .child(self.picker.render_pane_switcher(
                                            id,
                                            pane_title,
                                            subtitle,
                                            connection_id.as_deref(),
                                            is_focused,
                                            is_closed,
                                            production,
                                            indicator,
                                            theme,
                                            window,
                                            cx,
                                        )),
                                )
                                .child(div().flex_1().min_w(px(8.0)).h_full())
                                .when(zoomed, |el| {
                                    el.child(
                                        div()
                                            .flex_shrink_0()
                                            .px(px(5.0))
                                            .py(px(1.0))
                                            .rounded(px(4.0))
                                            .bg(theme.primary_soft)
                                            .text_size(px(10.0))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(theme.accent_text())
                                            .child(tr("已放大")),
                                    )
                                })
                                .child(
                                    div()
                                        .flex_shrink_0()
                                        .flex()
                                        .items_center()
                                        .gap(px(2.0))
                                        .when(is_closed_ssh, |el| {
                                            el.child(
                                                small_icon_button(
                                                    SharedString::from(format!(
                                                        "reconnect-pane-{id}"
                                                    )),
                                                    IconName::RotateCw,
                                                    tr("重新连接"),
                                                )
                                                .text_color(theme.warning_text())
                                                .on_any_mouse_down(|_, _, cx| cx.stop_propagation())
                                                .on_click(cx.listener(
                                                    move |this, _, window, cx| {
                                                        cx.stop_propagation();
                                                        this.reconnect_pane(
                                                            &pane_id_reconnect,
                                                            window,
                                                            cx,
                                                        );
                                                    },
                                                )),
                                            )
                                        })
                                        .child(
                                            small_icon_button(
                                                SharedString::from(format!("zoom-pane-{id}")),
                                                if zoomed {
                                                    IconName::Minimize2
                                                } else {
                                                    IconName::Maximize2
                                                },
                                                if zoomed {
                                                    tr("还原分屏")
                                                } else {
                                                    tr("放大窗格")
                                                },
                                            )
                                            .text_color(if zoomed {
                                                theme.accent_text()
                                            } else {
                                                theme.secondary_text()
                                            })
                                            .opacity(if zoomed { 1.0 } else { 0.0 })
                                            .group_hover("terminal-pane", |el| el.opacity(1.0))
                                            .focus_visible(|el| el.opacity(1.0))
                                            .on_any_mouse_down(|_, _, cx| cx.stop_propagation())
                                            .on_click(cx.listener(
                                                move |this, _, window, cx| {
                                                    cx.stop_propagation();
                                                    this.toggle_zoom_pane(
                                                        &pane_id_zoom,
                                                        window,
                                                        cx,
                                                    );
                                                },
                                            )),
                                        )
                                        .child(
                                            small_icon_button(
                                                SharedString::from(format!("detach-pane-{id}")),
                                                IconName::ExternalLink,
                                                tr("拆分为独立标签"),
                                            )
                                            .text_color(theme.secondary_text())
                                            .opacity(0.0)
                                            .group_hover("terminal-pane", |el| el.opacity(1.0))
                                            .focus_visible(|el| el.opacity(1.0))
                                            .on_any_mouse_down(|_, _, cx| cx.stop_propagation())
                                            .on_click(cx.listener(
                                                move |this, _, window, cx| {
                                                    cx.stop_propagation();
                                                    this.detach_pane_to_tab(
                                                        &pane_id_detach,
                                                        window,
                                                        cx,
                                                    );
                                                },
                                            )),
                                        )
                                        .child(
                                            small_icon_button(
                                                SharedString::from(format!("close-pane-{id}")),
                                                IconName::X,
                                                tr("关闭窗格"),
                                            )
                                            .text_color(theme.secondary_text())
                                            .opacity(if is_focused { 0.65 } else { 0.0 })
                                            .group_hover("terminal-pane", |el| el.opacity(1.0))
                                            .focus_visible(|el| el.opacity(1.0))
                                            .on_any_mouse_down(|_, _, cx| cx.stop_propagation())
                                            .on_click(cx.listener(
                                                move |this, _, window, cx| {
                                                    cx.stop_propagation();
                                                    this.close_pane(&pane_id_close, window, cx);
                                                },
                                            )),
                                        ),
                                ),
                        )
                    })
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .min_h_0()
                            .when(multi_pane && !zoomed && !is_focused, |el| el.opacity(0.86))
                            .child(pane_entity),
                    )
                    .children(self.retry_bar(id, theme, cx))
                    .when_some(drop_edge, |el, edge| {
                        let preview = match edge {
                            SplitEdge::Left => div().top_0().bottom_0().left_0().w(relative(0.5)),
                            SplitEdge::Right => {
                                div().top_0().bottom_0().right_0().w(relative(0.5))
                            }
                            SplitEdge::Top => div().top_0().left_0().right_0().h(relative(0.5)),
                            SplitEdge::Bottom => {
                                div().bottom_0().left_0().right_0().h(relative(0.5))
                            }
                        };
                        el.child(
                            preview
                                .id(SharedString::from(format!("split-drop-preview-{id}")))
                                .absolute()
                                .bg(theme.primary.opacity(0.16))
                                .border_2()
                                .border_color(theme.primary)
                                .rounded(px(6.0))
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(
                                    div()
                                        .px(px(10.0))
                                        .py(px(5.0))
                                        .rounded(px(6.0))
                                        .bg(theme.surface)
                                        .border_1()
                                        .border_color(theme.primary)
                                        .text_xs()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme.accent_text())
                                        .child(edge_hint(edge)),
                                ),
                        )
                    })
                    .into_any_element()
            }
            LayoutNode::Split {
                id,
                direction,
                ratio,
                first,
                second,
            } => {
                let first_el = self.render_layout_node(
                    first,
                    focused_pane_id,
                    multi_pane,
                    zoomed,
                    tab_pane_ids,
                    title_map,
                    theme,
                    window,
                    cx,
                );
                let second_el = self.render_layout_node(
                    second,
                    focused_pane_id,
                    multi_pane,
                    zoomed,
                    tab_pane_ids,
                    title_map,
                    theme,
                    window,
                    cx,
                );

                let axis = *direction;
                let split_id = id.clone();
                let reset_id = id.clone();
                let handle_width = px(7.0);
                div()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .flex()
                    .when(axis == SplitDirection::Vertical, |el| el.flex_col())
                    .on_drag_move(cx.listener(
                        move |this, event: &DragMoveEvent<SplitDrag>, _, cx| {
                            if event.drag(cx).0 != split_id {
                                return;
                            }
                            let delta = event.event.position - event.bounds.origin;
                            let (offset, extent) = if axis == SplitDirection::Horizontal {
                                (delta.x, event.bounds.size.width)
                            } else {
                                (delta.y, event.bounds.size.height)
                            };
                            if extent > handle_width
                                && let Some(tab) = this
                                    .tabs
                                    .iter_mut()
                                    .find(|tab| Some(&tab.id) == this.active_tab_id.as_ref())
                            {
                                tab.layout.resize_split(
                                    &split_id,
                                    (offset - handle_width / 2.0) / (extent - handle_width),
                                );
                                cx.notify();
                            }
                        },
                    ))
                    .child(
                        div()
                            .min_w_0()
                            .min_h_0()
                            .flex()
                            .flex_basis(px(0.0))
                            .flex_grow(*ratio)
                            .child(first_el),
                    )
                    .child(
                        div()
                            .id(SharedString::from(format!("divider-{id}")))
                            .test_support()
                            .group("split-handle")
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .justify_center()
                            .bg(hsla_from_terminal_rgb(theme.terminal.background))
                            .hover(|el| el.bg(theme.primary.opacity(0.10)))
                            .tooltip(|window, cx| {
                                Tooltip::new(tr("拖动调整比例，双击均分")).build(window, cx)
                            })
                            .when(axis == SplitDirection::Horizontal, |el| {
                                el.w(handle_width).cursor(CursorStyle::ResizeLeftRight)
                            })
                            .when(axis == SplitDirection::Vertical, |el| {
                                el.h(handle_width).cursor(CursorStyle::ResizeUpDown)
                            })
                            .child(
                                div()
                                    .bg(theme.line)
                                    .group_hover("split-handle", |el| el.bg(theme.primary))
                                    .when(axis == SplitDirection::Horizontal, |el| {
                                        el.w(px(1.0)).h_full()
                                    })
                                    .when(axis == SplitDirection::Vertical, |el| {
                                        el.h(px(1.0)).w_full()
                                    }),
                            )
                            .on_click(cx.listener(move |this, ev: &ClickEvent, _, cx| {
                                if ev.click_count() == 2 {
                                    this.reset_split_ratio(&reset_id, cx);
                                }
                            }))
                            .on_drag(SplitDrag(id.clone()), |_, _, _, cx| {
                                cx.new(|_| SplitDragPreview)
                            }),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .min_h_0()
                            .flex()
                            .flex_basis(px(0.0))
                            .flex_grow(1.0 - ratio)
                            .child(second_el),
                    )
                    .into_any_element()
            }
            LayoutNode::Tabs {
                children, active, ..
            } => {
                if let Some(child) = children.get(*active).or_else(|| children.first()) {
                    self.render_layout_node(
                        child,
                        focused_pane_id,
                        multi_pane,
                        zoomed,
                        tab_pane_ids,
                        title_map,
                        theme,
                        window,
                        cx,
                    )
                } else {
                    div().flex_1().bg(theme.canvas).into_any_element()
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use gpui_kit::base::Root;
    use gpui_kit::test::TestWindowExt;
    use gpui_kit::{AppContext, Bounds, Entity, TestAppContext, point, size};

    use super::*;
    use crate::app::KunTerminalApp;
    use crate::app::ai_settings::AiProviders;
    use crate::persistence::DesktopRuntime;
    use crate::terminal_view::TerminalView;
    use crate::terminal_workspace::DetachedTerminal;

    fn split_fixture(
        window: &mut Window,
        cx: &mut App,
        tabs: &[&str],
    ) -> Entity<TerminalWorkspace> {
        cx.new(|cx| {
            let mut ws = TerminalWorkspace::new(
                Arc::new(kun_core::InProcessBackend::new()),
                crate::theme::ThemeMode::Light,
                14.,
                Default::default(),
                WeakEntity::new_invalid(),
                window,
                cx,
            );
            for id in tabs {
                let session = format!("session-{id}");
                let pane = cx.new(|cx| {
                    TerminalView::new(
                        session.clone(),
                        (*id).into(),
                        *id,
                        None,
                        Arc::new(DetachedTerminal),
                        crate::theme::ThemeMode::Light,
                        14.,
                        cx,
                    )
                });
                ws.tabs.push(TerminalTab {
                    id: (*id).into(),
                    title: (*id).into(),
                    options: TabOptions::default(),
                    layout: pane_layout(id, &session, None, id),
                    focused_pane_id: (*id).into(),
                });
                ws.panes.insert((*id).into(), pane);
            }
            if let Some(first) = tabs.first() {
                ws.select_tab(Some((*first).into()), cx);
            }
            ws.focus_active_terminal(window, cx);
            ws
        })
    }

    #[test]
    fn drop_edge_picks_closest_side_and_center_defaults_right() {
        let bounds = Bounds::new(point(px(100.), px(50.)), size(px(400.), px(200.)));
        assert_eq!(
            drop_edge_for_point(point(px(120.), px(150.)), bounds),
            SplitEdge::Left
        );
        assert_eq!(
            drop_edge_for_point(point(px(480.), px(150.)), bounds),
            SplitEdge::Right
        );
        assert_eq!(
            drop_edge_for_point(point(px(300.), px(60.)), bounds),
            SplitEdge::Top
        );
        assert_eq!(
            drop_edge_for_point(point(px(300.), px(240.)), bounds),
            SplitEdge::Bottom
        );
        assert_eq!(
            drop_edge_for_point(point(px(300.), px(150.)), bounds),
            SplitEdge::Right
        );
    }

    #[gpui_kit::test]
    fn drag_tab_onto_pane_merges_without_closing_session_and_detach_restores_tab(
        cx: &mut TestAppContext,
    ) {
        cx.update(gpui_kit::init);
        let mut workspace = None;
        let (_, cx) = cx.add_window_view(|window, cx| {
            let ws = split_fixture(window, cx, &["Alpha", "Bravo"]);
            workspace = Some(ws.clone());
            Root::new(ws, window, cx)
        });
        let ws = workspace.unwrap();
        cx.simulate_resize(size(px(1200.), px(800.)));
        cx.update(|window, cx| {
            window.render_frame(cx);
            window.drag_to("term-tab-Bravo", "terminal-pane-Alpha", cx);
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            let state = ws.read(cx);
            assert_eq!(state.tabs.len(), 1);
            assert_eq!(state.active_tab_id.as_deref(), Some("Alpha"));
            assert_eq!(state.tabs[0].layout.pane_ids(), vec!["Alpha", "Bravo"]);
            assert_eq!(state.tabs[0].focused_pane_id, "Bravo");
            assert_eq!(state.panes["Bravo"].read(cx).session_id, "session-Bravo");
            assert_eq!(state.panes["Alpha"].read(cx).session_id, "session-Alpha");
            assert!(state.split_drop_target.is_none());

            window.render_frame(cx);
            assert!(window.try_find("zoom-active-pane-btn").is_some());
            assert!(window.try_find("equalize-splits-btn").is_some());
            window.hover("terminal-pane-Bravo", cx);
            window.render_frame(cx);
            window.click("detach-pane-Bravo", cx);
        });
        cx.run_until_parked();
        cx.update(|_, cx| {
            let state = ws.read(cx);
            assert_eq!(state.tabs.len(), 2);
            assert_eq!(state.tabs[0].layout.pane_ids(), vec!["Alpha"]);
            let detached = &state.tabs[1];
            assert_eq!(detached.layout.pane_ids(), vec!["Bravo"]);
            assert_eq!(state.active_tab_id.as_deref(), Some(detached.id.as_str()));
            assert_eq!(state.panes["Bravo"].read(cx).session_id, "session-Bravo");
        });
    }

    #[gpui_kit::test]
    fn zoom_restore_cycle_and_sibling_focus_on_close(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let mut workspace = None;
        let (_, cx) = cx.add_window_view(|window, cx| {
            let ws = split_fixture(window, cx, &["p1", "p2", "p3"]);
            ws.update(cx, |ws, cx| {
                assert!(ws.merge_tab_into_active_split("p2", Some("p1"), SplitEdge::Right, window, cx));
                assert!(ws.merge_tab_into_active_split("p3", Some("p2"), SplitEdge::Bottom, window, cx));
            });
            workspace = Some(ws.clone());
            Root::new(ws, window, cx)
        });
        let ws = workspace.unwrap();
        cx.simulate_resize(size(px(1200.), px(800.)));
        cx.update(|window, cx| {
            window.render_frame(cx);
            assert!(window.try_find("terminal-pane-p1").is_some());
            assert!(window.try_find("terminal-pane-p2").is_some());
            assert!(window.try_find("terminal-pane-p3").is_some());

            // Zoom focused pane (p3): siblings stay in layout & panes map, hidden from render.
            window.click("zoom-active-pane-btn", cx);
            window.render_frame(cx);
            assert!(ws.read(cx).is_active_pane_zoomed());
            assert!(window.try_find("terminal-pane-p3").is_some());
            assert!(window.try_find("terminal-pane-p1").is_none());
            assert!(window.try_find("terminal-pane-p2").is_none());
            assert_eq!(ws.read(cx).tabs[0].layout.pane_ids().len(), 3);

            // Cycling focus exits zoom and moves to next pane.
            ws.update(cx, |ws, cx| ws.focus_cycle_pane(1, window, cx));
            window.render_frame(cx);
            assert!(!ws.read(cx).is_active_pane_zoomed());
            assert_eq!(ws.read(cx).tabs[0].focused_pane_id, "p1");
            assert!(window.try_find("terminal-pane-p2").is_some());

            // Zoom p3 via pane header button, then restore via clicking again.
            window.hover("terminal-pane-p3", cx);
            window.render_frame(cx);
            window.click("zoom-pane-p3", cx);
            window.render_frame(cx);
            assert_eq!(ws.read(cx).active_zoomed_pane(), Some("p3"));
            window.click("zoom-pane-p3", cx);
            window.render_frame(cx);
            assert!(!ws.read(cx).is_active_pane_zoomed());

            // Closing p3 prefers sibling p2 instead of root-first p1.
            ws.update(cx, |ws, cx| {
                ws.tabs[0].focused_pane_id = "p3".into();
                ws.close_pane("p3", window, cx);
            });
            assert_eq!(ws.read(cx).tabs[0].focused_pane_id, "p2");
            assert_eq!(ws.read(cx).tabs[0].layout.pane_ids(), vec!["p1", "p2"]);
        });
    }

    #[gpui_kit::test]
    fn divider_double_click_resets_ratio_and_equalize_balances_three_panes(
        cx: &mut TestAppContext,
    ) {
        cx.update(gpui_kit::init);
        let mut workspace = None;
        let (_, cx) = cx.add_window_view(|window, cx| {
            let ws = split_fixture(window, cx, &["p1", "p2", "p3"]);
            ws.update(cx, |ws, cx| {
                assert!(ws.merge_tab_into_active_split("p2", Some("p1"), SplitEdge::Right, window, cx));
                let outer_id = match &ws.tabs[0].layout {
                    LayoutNode::Split { id, .. } => id.clone(),
                    _ => panic!("expected split"),
                };
                assert!(ws.tabs[0].layout.resize_split(&outer_id, 0.25));
            });
            workspace = Some(ws.clone());
            Root::new(ws, window, cx)
        });
        let ws = workspace.unwrap();
        cx.simulate_resize(size(px(1200.), px(800.)));
        cx.update(|window, cx| {
            let outer_id = match &ws.read(cx).tabs[0].layout {
                LayoutNode::Split { id, .. } => id.clone(),
                _ => panic!("expected split"),
            };
            window.render_frame(cx);
            window.double_click(SharedString::from(format!("divider-{outer_id}")), cx);
            match &ws.read(cx).tabs[0].layout {
                LayoutNode::Split { ratio, .. } => assert!((*ratio - 0.5).abs() < 1e-4),
                _ => panic!("expected split"),
            }

            // Merge third pane horizontally and equalize to 1/3 : 2/3.
            ws.update(cx, |ws, cx| {
                assert!(ws.merge_tab_into_active_split("p3", Some("p2"), SplitEdge::Right, window, cx));
            });
            window.render_frame(cx);
            window.click("equalize-splits-btn", cx);
            match &ws.read(cx).tabs[0].layout {
                LayoutNode::Split { ratio, second, .. } => {
                    assert!((*ratio - (1.0 / 3.0)).abs() < 1e-4, "outer ratio {ratio}");
                    match second.as_ref() {
                        LayoutNode::Split { ratio: inner, .. } => {
                            assert!((*inner - 0.5).abs() < 1e-4, "inner ratio {inner}");
                        }
                        _ => panic!("expected inner split"),
                    }
                }
                _ => panic!("expected outer split"),
            }
        });
    }

    #[gpui_kit::test]
    fn picker_split_buttons_open_profile_in_active_split(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let store = kun_core::ConfigStore::at(dir.path().join("config.json"));
        store
            .save_connection(Connection {
                id: "beta".into(),
                name: "Beta Server".into(),
                username: "ops".into(),
                host: "beta.invalid".into(),
                ..Default::default()
            })
            .unwrap();
        cx.update(|cx| {
            cx.set_global(DesktopRuntime::with_config(store));
            cx.set_global(AiProviders::default());
            gpui_kit::init(cx);
            cx.set_reduce_motion(true);
        });
        let mut owner = None;
        let (_, cx) = cx.add_window_view(|window, cx| {
            let app = cx.new(|cx| {
                let mut app = KunTerminalApp::new(None, None, window, cx);
                app.open_terminal_from_picker(Some("beta"), window, cx);
                app
            });
            owner = Some(app.clone());
            Root::new(app, window, cx)
        });
        let _ = owner.unwrap();
        cx.simulate_resize(size(px(1200.), px(800.)));
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.render_frame(cx);
            assert!(window.try_find("zoom-active-pane-btn").is_none());
            window.click("new-terminal-tab-btn", cx);
            window.render_frame(cx);
            window.simulate_next_frame(cx);
            window.render_frame(cx);
            assert!(window.try_find("terminal-picker-split-h-beta").is_some());
            assert!(window.try_find("terminal-picker-split-v-beta").is_some());
            window.click("terminal-picker-split-h-beta", cx);
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.render_frame(cx);
            assert!(window.try_find("terminal-picker-panel").is_none());
            assert!(window.try_find("zoom-active-pane-btn").is_some());
            assert!(window.try_find("equalize-splits-btn").is_some());
        });
    }

    #[gpui_kit::test]
    fn detach_from_pinned_tab_keeps_pinned_tabs_at_front(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let mut workspace = None;
        let (_, cx) = cx.add_window_view(|window, cx| {
            let ws = split_fixture(window, cx, &["PinA", "PinB", "Other"]);
            ws.update(cx, |ws, cx| {
                ws.tabs[0].options.pinned = true;
                ws.tabs[1].options.pinned = true;
                let extra = pane_layout("extra", "session-extra", None, "Extra");
                let pane = cx.new(|cx| {
                    TerminalView::new(
                        "session-extra".into(),
                        "extra".into(),
                        "Extra",
                        None,
                        Arc::new(DetachedTerminal),
                        crate::theme::ThemeMode::Light,
                        14.,
                        cx,
                    )
                });
                ws.panes.insert("extra".into(), pane);
                assert!(ws.tabs[0].layout.split_pane("PinA", SplitDirection::Horizontal, extra));
                assert!(ws.detach_pane_to_tab("extra", window, cx));
            });
            workspace = Some(ws.clone());
            Root::new(ws, window, cx)
        });
        let ws = workspace.unwrap();
        cx.update(|_, cx| {
            let state = ws.read(cx);
            assert_eq!(state.tabs.len(), 4);
            assert!(state.tabs[0].options.pinned);
            assert!(state.tabs[1].options.pinned);
            assert!(!state.tabs[2].options.pinned);
            assert_eq!(state.tabs[2].layout.pane_ids(), vec!["extra"]);
            assert!(!state.tabs[3].options.pinned);
        });
    }

    #[gpui_kit::test]
    fn pane_title_switcher_replaces_connection_in_place_keeping_split_layout(
        cx: &mut TestAppContext,
    ) {
        let dir = tempfile::tempdir().unwrap();
        let store = kun_core::ConfigStore::at(dir.path().join("config.json"));
        for (id, name, host) in [
            ("alpha", "Alpha Server", "alpha.invalid"),
            ("beta", "Beta Server", "beta.invalid"),
            ("gamma", "Gamma Server", "gamma.invalid"),
        ] {
            store
                .save_connection(Connection {
                    id: id.into(),
                    name: name.into(),
                    username: "ops".into(),
                    host: host.into(),
                    ..Default::default()
                })
                .unwrap();
        }
        cx.update(|cx| {
            cx.set_global(DesktopRuntime::with_config(store));
            cx.set_global(AiProviders::default());
            gpui_kit::init(cx);
            cx.set_reduce_motion(true);
        });
        let mut owner = None;
        let (_, cx) = cx.add_window_view(|window, cx| {
            let app = cx.new(|cx| {
                let mut app = KunTerminalApp::new(None, None, window, cx);
                app.open_terminal_from_picker(Some("alpha"), window, cx);
                app.split_terminal_from_picker(
                    Some("beta"),
                    SplitDirection::Horizontal,
                    window,
                    cx,
                );
                app
            });
            owner = Some(app.clone());
            Root::new(app, window, cx)
        });
        let app = owner.unwrap();
        cx.simulate_resize(size(px(1200.), px(800.)));
        cx.run_until_parked();

        let (alpha_id, beta_id) = cx.update(|_, cx| {
            let ws_entity = app.read(cx).terminal_workspace_entity();
            let ws = ws_entity.read(cx);
            assert_eq!(ws.tabs.len(), 1);
            let ids = ws.tabs[0].layout.pane_ids();
            assert_eq!(ids.len(), 2);
            let alpha_id = ids
                .iter()
                .find(|id| ws.panes[*id].read(cx).connection_id.as_deref() == Some("alpha"))
                .unwrap()
                .clone();
            let beta_id = ids
                .iter()
                .find(|id| ws.panes[*id].read(cx).connection_id.as_deref() == Some("beta"))
                .unwrap()
                .clone();
            (alpha_id, beta_id)
        });

        cx.update(|window, cx| {
            window.render_frame(cx);
            window.click(SharedString::from(format!("pane-switcher-btn-{beta_id}")), cx);
            window.render_frame(cx);
            window.simulate_next_frame(cx);
            window.render_frame(cx);
            assert!(window.try_find("pane-switcher-panel").is_some());
            window.click("pane-switcher-profile-gamma", cx);
        });
        cx.run_until_parked();

        let gamma_id = cx.update(|window, cx| {
            window.render_frame(cx);
            assert!(window.try_find("pane-switcher-panel").is_none());
            let ws_entity = app.read(cx).terminal_workspace_entity();
            let ws = ws_entity.read(cx);
            assert_eq!(ws.tabs.len(), 1);
            let ids = ws.tabs[0].layout.pane_ids();
            assert_eq!(ids.len(), 2);
            assert!(ids.contains(&alpha_id));
            assert!(!ids.contains(&beta_id));
            let gamma_id = ids.iter().find(|id| **id != alpha_id).unwrap().clone();
            assert_eq!(
                ws.panes[&gamma_id].read(cx).connection_id.as_deref(),
                Some("gamma")
            );
            assert_eq!(ws.tabs[0].focused_pane_id, gamma_id);
            gamma_id
        });

        // This test covers pane replacement and focus, not local PTY I/O.
        // Keep the newly mounted pane on its detached transport. A real PTY
        // reader can otherwise wake GPUI's test scheduler from another thread.
        let _detached = cx.update(|_, cx| {
            cx.observe_new::<TerminalView>(|view, _, _| {
                // The deferred first-layout callback spawns a session only
                // for a pane that is still connecting.
                view.status = TerminalSessionStatus::Active;
            })
        });
        cx.update(|window, cx| {
            window.click(SharedString::from(format!("pane-switcher-btn-{gamma_id}")), cx);
            window.render_frame(cx);
            window.simulate_next_frame(cx);
            window.render_frame(cx);
            assert!(window.try_find("pane-switcher-panel").is_some());
            window.click("pane-switcher-local", cx);
        });
        cx.run_until_parked();

        cx.update(|_, cx| {
            let ws_entity = app.read(cx).terminal_workspace_entity();
            let ws = ws_entity.read(cx);
            assert_eq!(ws.tabs.len(), 1);
            let ids = ws.tabs[0].layout.pane_ids();
            assert_eq!(ids.len(), 2);
            assert!(ids.contains(&alpha_id));
            assert!(!ids.contains(&gamma_id));
            let new_local_id = ids.iter().find(|id| **id != alpha_id).unwrap();
            assert!(ws.panes[new_local_id].read(cx).connection_id.is_none());
            assert!(ws.panes[new_local_id].read(cx).session_id.is_empty());
            assert_eq!(ws.tabs[0].focused_pane_id, *new_local_id);
        });
    }

    #[gpui_kit::test]
    fn same_host_split_inherits_osc7_directory_when_enabled_and_respects_toggle(
        cx: &mut TestAppContext,
    ) {
        let dir = tempfile::tempdir().unwrap();
        let store = kun_core::ConfigStore::at(dir.path().join("config.json"));
        store
            .save_connection(Connection {
                id: "alpha".into(),
                name: "Alpha Server".into(),
                username: "ops".into(),
                host: "alpha.invalid".into(),
                ..Default::default()
            })
            .unwrap();
        cx.update(|cx| {
            cx.set_global(DesktopRuntime::with_config(store));
            cx.set_global(AiProviders::default());
            gpui_kit::init(cx);
        });
        let (tx, rx) = async_channel::unbounded();
        let mut ws_holder = None;
        let mut app_holder = None;
        let (_, cx) = cx.add_window_view(|window, cx| {
            let app = cx.new(|cx| KunTerminalApp::new(None, None, window, cx));
            let ws = app.read(cx).terminal_workspace_entity();
            ws.update(cx, |ws, cx| {
                let pane = cx.new(|cx| {
                    let mut view = TerminalView::new(
                        "sess-a".into(),
                        "p-a".into(),
                        "Alpha",
                        Some("alpha".into()),
                        Arc::new(DetachedTerminal),
                        crate::theme::ThemeMode::Light,
                        14.,
                        cx,
                    );
                    view.start_output(rx, false, cx);
                    view
                });
                ws.panes.insert("p-a".into(), pane);
                ws.tabs.push(TerminalTab {
                    id: "t-a".into(),
                    title: "Alpha".into(),
                    options: TabOptions::default(),
                    layout: pane_layout("p-a", "sess-a", Some("alpha"), "Alpha"),
                    focused_pane_id: "p-a".into(),
                });
                ws.select_tab(Some("t-a".into()), cx);
            });
            ws_holder = Some(ws);
            app_holder = Some(app.clone());
            Root::new(app, window, cx)
        });
        let _ = app_holder.unwrap();
        let ws = ws_holder.unwrap();
        tx.try_send(kun_terminal::PtyEvent::Data(
            b"\x1b]7;file://alpha/opt/capaa/v3.20\x07".to_vec(),
        ))
        .unwrap();
        cx.run_until_parked();

        cx.update(|window, cx| {
            ws.update(cx, |ws, cx| {
                assert!(ws.split_inherit_cwd(cx));
                ws.split_pane_like_source(Some("p-a"), SplitDirection::Horizontal, window, cx);
                let new_id = ws.tabs[0].focused_pane_id.clone();
                assert_ne!(new_id, "p-a");
                assert_eq!(
                    ws.panes[&new_id].read(cx).pending_directory.as_deref(),
                    Some("/opt/capaa/v3.20")
                );

                ws.set_split_inherit_cwd(false, cx);
                assert!(!ws.split_inherit_cwd(cx));
                ws.split_pane_like_source(Some("p-a"), SplitDirection::Vertical, window, cx);
                let third_id = ws.tabs[0].focused_pane_id.clone();
                assert!(ws.panes[&third_id].read(cx).pending_directory.is_none());
            });
        });
    }

    #[gpui_kit::test]
    fn apply_split_preset_rearranges_and_expands_without_dropping_panes(
        cx: &mut TestAppContext,
    ) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            cx.observe_new::<TerminalView>(|view, _, _| {
                view.status = TerminalSessionStatus::Active;
            })
            .detach();
        });
        let mut ws_holder = None;
        let (_, cx) = cx.add_window_view(|window, cx| {
            let ws = split_fixture(window, cx, &["One"]);
            ws_holder = Some(ws.clone());
            Root::new(ws, window, cx)
        });
        let ws = ws_holder.unwrap();
        cx.update(|window, cx| {
            ws.update(cx, |ws, cx| {
                assert!(ws.apply_split_preset(SplitPreset::Grid2x2, window, cx));
                assert_eq!(ws.tabs[0].layout.pane_ids().len(), 4);
                assert!(ws.apply_split_preset(SplitPreset::TwoColumns, window, cx));
                assert_eq!(ws.tabs[0].layout.pane_ids().len(), 4);
            });
        });
    }

    #[gpui_kit::test]
    fn workspace_snapshots_save_restore_and_delete(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let store = kun_core::ConfigStore::at(dir.path().join("config.json"));
        store
            .save_connection(Connection {
                id: "alpha".into(),
                name: "Alpha Server".into(),
                username: "ops".into(),
                host: "alpha.invalid".into(),
                ..Default::default()
            })
            .unwrap();
        cx.update(|cx| {
            cx.set_global(DesktopRuntime::with_config(store));
            cx.set_global(AiProviders::default());
            gpui_kit::init(cx);
            cx.observe_new::<TerminalView>(|view, _, _| {
                view.status = TerminalSessionStatus::Active;
            })
            .detach();
        });
        let mut ws_holder = None;
        let mut app_holder = None;
        let (_, cx) = cx.add_window_view(|window, cx| {
            let app = cx.new(|cx| {
                let mut app = KunTerminalApp::new(None, None, window, cx);
                app.open_terminal_from_picker(Some("alpha"), window, cx);
                app.split_terminal_from_picker(None, SplitDirection::Horizontal, window, cx);
                app
            });
            ws_holder = Some(app.read(cx).terminal_workspace_entity());
            app_holder = Some(app.clone());
            Root::new(app, window, cx)
        });
        let _ = app_holder.unwrap();
        let ws = ws_holder.unwrap();
        cx.update(|window, cx| {
            ws.update(cx, |ws, cx| {
                assert!(ws.save_active_layout_snapshot("巡检双栏", cx));
            });
            let snap_id = cx.global::<DesktopRuntime>().workspace_snapshots()[0]
                .id
                .clone();
            ws.update(cx, |ws, cx| {
                assert!(ws.restore_workspace_snapshot(&snap_id, window, cx));
                assert_eq!(ws.tabs.len(), 2);
                assert_eq!(ws.tabs[1].title, "巡检双栏");
                assert_eq!(ws.tabs[1].layout.pane_ids().len(), 2);
                assert!(ws.delete_workspace_snapshot(&snap_id, cx));
            });
            assert!(cx.global::<DesktopRuntime>().workspace_snapshots().is_empty());
        });
    }

    #[gpui_kit::test]
    fn detach_and_adopt_pane_across_workspaces_preserves_live_session(
        cx: &mut TestAppContext,
    ) {
        cx.update(gpui_kit::init);
        let mut ws_a_holder = None;
        let (_, cx_a) = cx.add_window_view(|window, cx| {
            let ws = split_fixture(window, cx, &["Alpha", "Bravo"]);
            ws.update(cx, |ws, cx| {
                assert!(ws.merge_tab_into_active_split("Bravo", Some("Alpha"), SplitEdge::Right, window, cx));
            });
            ws_a_holder = Some(ws.clone());
            Root::new(ws, window, cx)
        });
        let ws_a = ws_a_holder.unwrap();
        let detached = cx_a.update(|_, cx| {
            ws_a.update(cx, |ws, cx| ws.extract_pane_for_window("Bravo", cx))
                .expect("extract Bravo")
        });
        assert_eq!(detached.pane_id, "Bravo");

        let mut ws_b_holder = None;
        let (_, cx_b) = cx.add_window_view(|window, cx| {
            let ws = split_fixture(window, cx, &["Charlie"]);
            ws_b_holder = Some(ws.clone());
            Root::new(ws, window, cx)
        });
        let ws_b = ws_b_holder.unwrap();
        cx_b.update(|window, cx| {
            assert_eq!(ws_a.read(cx).tabs[0].layout.pane_ids(), vec!["Alpha"]);
            assert!(!ws_a.read(cx).panes.contains_key("Bravo"));
            ws_b.update(cx, |ws, cx| ws.adopt_detached_pane_into_split(detached, window, cx));
            let state = ws_b.read(cx);
            assert_eq!(state.tabs[0].layout.pane_ids(), vec!["Charlie", "Bravo"]);
            assert_eq!(state.panes["Bravo"].read(cx).session_id, "session-Bravo");
        });
    }
}
