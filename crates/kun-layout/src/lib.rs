use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub type PaneId = String;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PaneKind {
    Terminal,
    Files,
    Editor,
    Ai,
    Settings,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SplitDirection {
    /// Side-by-side left/right split.
    Horizontal,
    /// Stacked top/bottom split.
    Vertical,
}

/// Which edge of a target pane a new or moved pane should attach to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SplitEdge {
    Left,
    Right,
    Top,
    Bottom,
}

impl SplitEdge {
    pub fn direction(self) -> SplitDirection {
        match self {
            Self::Left | Self::Right => SplitDirection::Horizontal,
            Self::Top | Self::Bottom => SplitDirection::Vertical,
        }
    }

    pub fn insert_first(self) -> bool {
        matches!(self, Self::Left | Self::Top)
    }
}

/// Spatial navigation direction between panes in a split layout.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaneDirection {
    Left,
    Right,
    Up,
    Down,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum LayoutNode {
    Pane {
        id: PaneId,
        kind: PaneKind,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        session_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        connection_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
    },
    Split {
        id: String,
        direction: SplitDirection,
        ratio: f32,
        first: Box<LayoutNode>,
        second: Box<LayoutNode>,
    },
    Tabs {
        id: String,
        active: usize,
        children: Vec<LayoutNode>,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WindowBounds {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WindowLayout {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bounds: Option<WindowBounds>,
    pub root: LayoutNode,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceLayout {
    pub version: u32,
    pub windows: Vec<WindowLayout>,
}

impl Default for WorkspaceLayout {
    fn default() -> Self {
        Self {
            version: 1,
            windows: Vec::new(),
        }
    }
}

pub const MIN_SPLIT_RATIO: f32 = 0.15;
pub const MAX_SPLIT_RATIO: f32 = 0.85;

pub fn clamp_ratio(ratio: f32) -> f32 {
    if ratio.is_nan() {
        return 0.5;
    }
    ratio.clamp(MIN_SPLIT_RATIO, MAX_SPLIT_RATIO)
}

impl LayoutNode {
    pub fn terminal_pane(
        pane_id: impl Into<String>,
        session_id: impl Into<String>,
        title: impl Into<String>,
    ) -> Self {
        Self::Pane {
            id: pane_id.into(),
            kind: PaneKind::Terminal,
            session_id: Some(session_id.into()),
            connection_id: None,
            title: Some(title.into()),
        }
    }

    pub fn pane_ids(&self) -> Vec<PaneId> {
        let mut out = Vec::new();
        self.collect_pane_ids(&mut out);
        out
    }

    pub fn pane_mut(&mut self, target: &str) -> Option<&mut Self> {
        match self {
            Self::Pane { id, .. } if id == target => Some(self),
            Self::Pane { .. } => None,
            Self::Split { first, second, .. } => {
                first.pane_mut(target).or_else(|| second.pane_mut(target))
            }
            Self::Tabs { children, .. } => {
                children.iter_mut().find_map(|node| node.pane_mut(target))
            }
        }
    }

    fn collect_pane_ids(&self, out: &mut Vec<PaneId>) {
        match self {
            Self::Pane { id, .. } => out.push(id.clone()),
            Self::Split { first, second, .. } => {
                first.collect_pane_ids(out);
                second.collect_pane_ids(out);
            }
            Self::Tabs { children, .. } => {
                for child in children {
                    child.collect_pane_ids(out);
                }
            }
        }
    }

    /// Split `target_pane_id` into a binary `Split` node with `new_pane` as the second child.
    /// Returns `true` if `target_pane_id` was found and split.
    pub fn split_pane(
        &mut self,
        target_pane_id: &str,
        direction: SplitDirection,
        new_pane: LayoutNode,
    ) -> bool {
        let edge = match direction {
            SplitDirection::Horizontal => SplitEdge::Right,
            SplitDirection::Vertical => SplitEdge::Bottom,
        };
        self.split_pane_edge(target_pane_id, edge, new_pane)
    }

    /// Split `target_pane_id` by inserting `new_node` on the specified `edge`.
    /// `Left` / `Top` place `new_node` as `first`; `Right` / `Bottom` place it as `second`.
    pub fn split_pane_edge(
        &mut self,
        target_pane_id: &str,
        edge: SplitEdge,
        new_node: LayoutNode,
    ) -> bool {
        match self {
            Self::Pane { id, .. } if id == target_pane_id => {
                let existing = std::mem::replace(
                    self,
                    Self::Tabs {
                        id: String::new(),
                        active: 0,
                        children: Vec::new(),
                    },
                );
                let (first, second) = if edge.insert_first() {
                    (new_node, existing)
                } else {
                    (existing, new_node)
                };
                *self = Self::Split {
                    id: format!("split-{}", Uuid::new_v4()),
                    direction: edge.direction(),
                    ratio: 0.5,
                    first: Box::new(first),
                    second: Box::new(second),
                };
                true
            }
            Self::Pane { .. } => false,
            Self::Split { first, second, .. } => {
                if first.split_pane_edge(target_pane_id, edge, new_node.clone()) {
                    return true;
                }
                second.split_pane_edge(target_pane_id, edge, new_node)
            }
            Self::Tabs { children, .. } => {
                for child in children {
                    if child.split_pane_edge(target_pane_id, edge, new_node.clone()) {
                        return true;
                    }
                }
                false
            }
        }
    }

    /// Find the nearest surviving sibling pane to focus when `target_pane_id` is removed.
    pub fn sibling_pane(&self, target_pane_id: &str) -> Option<PaneId> {
        match self {
            Self::Pane { .. } => None,
            Self::Split { first, second, .. } => {
                if let Some(found) = first.sibling_pane(target_pane_id) {
                    return Some(found);
                }
                if let Some(found) = second.sibling_pane(target_pane_id) {
                    return Some(found);
                }
                if first.contains_pane(target_pane_id) {
                    return second.pane_ids().into_iter().next();
                }
                if second.contains_pane(target_pane_id) {
                    return first.pane_ids().into_iter().last();
                }
                None
            }
            Self::Tabs { children, .. } => {
                for child in children {
                    if let Some(found) = child.sibling_pane(target_pane_id) {
                        return Some(found);
                    }
                }
                None
            }
        }
    }

    fn contains_pane(&self, target_pane_id: &str) -> bool {
        match self {
            Self::Pane { id, .. } => id == target_pane_id,
            Self::Split { first, second, .. } => {
                first.contains_pane(target_pane_id) || second.contains_pane(target_pane_id)
            }
            Self::Tabs { children, .. } => children.iter().any(|c| c.contains_pane(target_pane_id)),
        }
    }

    /// Remove and return `target_pane_id` while collapsing its parent `Split` node.
    /// Returns `(taken_node, is_self_now_empty)`.
    pub fn take_pane(&mut self, target_pane_id: &str) -> (Option<LayoutNode>, bool) {
        match self {
            Self::Pane { id, .. } => {
                if id == target_pane_id {
                    let taken = self.clone();
                    (Some(taken), true)
                } else {
                    (None, false)
                }
            }
            Self::Split { first, second, .. } => {
                let (taken_first, empty_first) = first.take_pane(target_pane_id);
                if taken_first.is_some() {
                    if empty_first {
                        let survivor = (**second).clone();
                        *self = survivor;
                    }
                    return (taken_first, false);
                }

                let (taken_second, empty_second) = second.take_pane(target_pane_id);
                if taken_second.is_some() {
                    if empty_second {
                        let survivor = (**first).clone();
                        *self = survivor;
                    }
                    return (taken_second, false);
                }

                (None, false)
            }
            Self::Tabs {
                active, children, ..
            } => {
                for idx in 0..children.len() {
                    let (taken, empty) = children[idx].take_pane(target_pane_id);
                    if taken.is_some() {
                        if empty {
                            children.remove(idx);
                            if !children.is_empty() && *active >= children.len() {
                                *active = children.len() - 1;
                            }
                        }
                        return (taken, children.is_empty());
                    }
                }
                (None, false)
            }
        }
    }

    /// Close `target_pane_id`. Automatically collapses parent `Split` nodes by lifting the sibling.
    /// Returns `(removed, is_self_now_empty)`.
    pub fn close_pane(&mut self, target_pane_id: &str) -> (bool, bool) {
        let (taken, empty) = self.take_pane(target_pane_id);
        (taken.is_some(), empty)
    }

    /// Resize a `Split` node by id, clamping ratio to `MIN_SPLIT_RATIO..=MAX_SPLIT_RATIO`.
    pub fn resize_split(&mut self, split_id: &str, ratio: f32) -> bool {
        match self {
            Self::Pane { .. } => false,
            Self::Split {
                id,
                ratio: current,
                first,
                second,
                ..
            } => {
                if id == split_id {
                    *current = clamp_ratio(ratio);
                    return true;
                }
                first.resize_split(split_id, ratio) || second.resize_split(split_id, ratio)
            }
            Self::Tabs { children, .. } => {
                for child in children {
                    if child.resize_split(split_id, ratio) {
                        return true;
                    }
                }
                false
            }
        }
    }

    /// Reset a single `Split` node back to 50/50.
    pub fn reset_split(&mut self, split_id: &str) -> bool {
        self.resize_split(split_id, 0.5)
    }

    /// Rebalance all splits so sibling panes along the same axis share equal space.
    pub fn equalize_splits(&mut self) {
        match self {
            Self::Pane { .. } => {}
            Self::Split {
                direction,
                ratio,
                first,
                second,
                ..
            } => {
                first.equalize_splits();
                second.equalize_splits();
                let w1 = first.axis_weight(*direction) as f32;
                let w2 = second.axis_weight(*direction) as f32;
                *ratio = clamp_ratio(w1 / (w1 + w2));
            }
            Self::Tabs { children, .. } => {
                for child in children {
                    child.equalize_splits();
                }
            }
        }
    }

    fn axis_weight(&self, axis: SplitDirection) -> usize {
        match self {
            Self::Pane { .. } => 1,
            Self::Split {
                direction,
                first,
                second,
                ..
            } => {
                if *direction == axis {
                    first.axis_weight(axis) + second.axis_weight(axis)
                } else {
                    1
                }
            }
            Self::Tabs {
                children, active, ..
            } => children
                .get(*active)
                .or_else(|| children.first())
                .map_or(1, |c| c.axis_weight(axis)),
        }
    }

    /// Cycle through panes in tree order (`step` may be positive or negative).
    pub fn cycle_pane(&self, current_pane_id: &str, step: isize) -> Option<PaneId> {
        let ids = self.pane_ids();
        if ids.len() <= 1 {
            return None;
        }
        let pos = ids.iter().position(|id| id == current_pane_id)?;
        let next = (pos as isize + step).rem_euclid(ids.len() as isize) as usize;
        Some(ids[next].clone())
    }

    /// Find the closest pane spatially in `dir` from `current_pane_id`.
    pub fn neighbor_pane(&self, current_pane_id: &str, dir: PaneDirection) -> Option<PaneId> {
        let mut rects = Vec::new();
        self.collect_pane_rects(0.0, 0.0, 1.0, 1.0, &mut rects);
        let (_, cur) = rects.iter().find(|(id, _)| id == current_pane_id)?;
        let eps = 1e-4_f32;
        let cur_cx = cur[0] + cur[2] * 0.5;
        let cur_cy = cur[1] + cur[3] * 0.5;

        let mut best: Option<(&str, f32, f32)> = None;
        for (id, r) in &rects {
            if id == current_pane_id {
                continue;
            }
            let (primary_gap, overlap, secondary_dist) = match dir {
                PaneDirection::Right => {
                    let gap = r[0] - (cur[0] + cur[2]);
                    let ov = (cur[1] + cur[3]).min(r[1] + r[3]) - cur[1].max(r[1]);
                    let dist = ((r[1] + r[3] * 0.5) - cur_cy).abs();
                    (gap, ov, dist)
                }
                PaneDirection::Left => {
                    let gap = cur[0] - (r[0] + r[2]);
                    let ov = (cur[1] + cur[3]).min(r[1] + r[3]) - cur[1].max(r[1]);
                    let dist = ((r[1] + r[3] * 0.5) - cur_cy).abs();
                    (gap, ov, dist)
                }
                PaneDirection::Down => {
                    let gap = r[1] - (cur[1] + cur[3]);
                    let ov = (cur[0] + cur[2]).min(r[0] + r[2]) - cur[0].max(r[0]);
                    let dist = ((r[0] + r[2] * 0.5) - cur_cx).abs();
                    (gap, ov, dist)
                }
                PaneDirection::Up => {
                    let gap = cur[1] - (r[1] + r[3]);
                    let ov = (cur[0] + cur[2]).min(r[0] + r[2]) - cur[0].max(r[0]);
                    let dist = ((r[0] + r[2] * 0.5) - cur_cx).abs();
                    (gap, ov, dist)
                }
            };
            if primary_gap < -eps || overlap <= eps {
                continue;
            }
            let gap = primary_gap.max(0.0);
            let better = match best {
                None => true,
                Some((_, best_gap, best_dist)) => {
                    gap < best_gap - eps || ((gap - best_gap).abs() <= eps && secondary_dist < best_dist)
                }
            };
            if better {
                best = Some((id.as_str(), gap, secondary_dist));
            }
        }
        best.map(|(id, _, _)| id.to_owned())
    }

    fn collect_pane_rects(&self, x: f32, y: f32, w: f32, h: f32, out: &mut Vec<(PaneId, [f32; 4])>) {
        match self {
            Self::Pane { id, .. } => out.push((id.clone(), [x, y, w, h])),
            Self::Split {
                direction,
                ratio,
                first,
                second,
                ..
            } => {
                let r = clamp_ratio(*ratio);
                match direction {
                    SplitDirection::Horizontal => {
                        let w1 = w * r;
                        first.collect_pane_rects(x, y, w1, h, out);
                        second.collect_pane_rects(x + w1, y, w - w1, h, out);
                    }
                    SplitDirection::Vertical => {
                        let h1 = h * r;
                        first.collect_pane_rects(x, y, w, h1, out);
                        second.collect_pane_rects(x, y + h1, w, h - h1, out);
                    }
                }
            }
            Self::Tabs {
                children, active, ..
            } => {
                if let Some(child) = children.get(*active).or_else(|| children.first()) {
                    child.collect_pane_rects(x, y, w, h, out);
                }
            }
        }
    }
}

/// Named split-screen layout presets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SplitPreset {
    /// Side-by-side two-column layout.
    TwoColumns,
    /// Stacked two-row layout.
    TwoRows,
    /// Main pane on the left with two stacked panes on the right.
    MainAndTwo,
    /// Balanced 2x2 grid.
    Grid2x2,
}

impl SplitPreset {
    pub fn pane_count(self) -> usize {
        match self {
            Self::TwoColumns | Self::TwoRows => 2,
            Self::MainAndTwo => 3,
            Self::Grid2x2 => 4,
        }
    }
}

fn new_split(
    direction: SplitDirection,
    ratio: f32,
    first: LayoutNode,
    second: LayoutNode,
) -> LayoutNode {
    LayoutNode::Split {
        id: format!("split-{}", Uuid::new_v4()),
        direction,
        ratio: clamp_ratio(ratio),
        first: Box::new(first),
        second: Box::new(second),
    }
}

fn stack_nodes(mut nodes: Vec<LayoutNode>, direction: SplitDirection) -> LayoutNode {
    debug_assert!(!nodes.is_empty());
    if nodes.len() == 1 {
        return nodes.pop().unwrap();
    }
    let first = nodes.remove(0);
    let rest_len = nodes.len();
    let ratio = 1.0 / (rest_len + 1) as f32;
    let second = stack_nodes(nodes, direction);
    new_split(direction, ratio, first, second)
}

impl LayoutNode {
    /// Arrange `panes` into `preset` without discarding extra panes.
    pub fn from_preset(preset: SplitPreset, mut panes: Vec<LayoutNode>) -> Option<Self> {
        if panes.is_empty() {
            return None;
        }
        if panes.len() == 1 {
            return panes.pop();
        }
        Some(match preset {
            SplitPreset::TwoColumns => {
                let first = panes.remove(0);
                let right = stack_nodes(panes, SplitDirection::Vertical);
                new_split(SplitDirection::Horizontal, 0.5, first, right)
            }
            SplitPreset::TwoRows => {
                let first = panes.remove(0);
                let bottom = stack_nodes(panes, SplitDirection::Horizontal);
                new_split(SplitDirection::Vertical, 0.5, first, bottom)
            }
            SplitPreset::MainAndTwo => {
                let first = panes.remove(0);
                if panes.len() == 1 {
                    let second = panes.pop().unwrap();
                    new_split(SplitDirection::Horizontal, 0.55, first, second)
                } else {
                    let second = panes.remove(0);
                    let rest = stack_nodes(panes, SplitDirection::Vertical);
                    let right = new_split(SplitDirection::Vertical, 0.5, second, rest);
                    new_split(SplitDirection::Horizontal, 0.55, first, right)
                }
            }
            SplitPreset::Grid2x2 => {
                let p0 = panes.remove(0);
                let p1 = panes.remove(0);
                let top = new_split(SplitDirection::Horizontal, 0.5, p0, p1);
                if panes.is_empty() {
                    top
                } else {
                    let p2 = panes.remove(0);
                    let bottom = if panes.is_empty() {
                        p2
                    } else {
                        let rest = stack_nodes(panes, SplitDirection::Horizontal);
                        new_split(SplitDirection::Horizontal, 0.5, p2, rest)
                    };
                    new_split(SplitDirection::Vertical, 0.5, top, bottom)
                }
            }
        })
    }

    /// Return a structural copy suitable for saved snapshots (no live session IDs).
    pub fn without_sessions(&self) -> Self {
        match self {
            Self::Pane {
                id,
                kind,
                connection_id,
                title,
                ..
            } => Self::Pane {
                id: id.clone(),
                kind: *kind,
                session_id: None,
                connection_id: connection_id.clone(),
                title: title.clone(),
            },
            Self::Split {
                id,
                direction,
                ratio,
                first,
                second,
            } => Self::Split {
                id: id.clone(),
                direction: *direction,
                ratio: clamp_ratio(*ratio),
                first: Box::new(first.without_sessions()),
                second: Box::new(second.without_sessions()),
            },
            Self::Tabs {
                id,
                active,
                children,
            } => Self::Tabs {
                id: id.clone(),
                active: *active,
                children: children.iter().map(Self::without_sessions).collect(),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_and_close_collapses_binary_tree_cleanly() {
        let mut root = LayoutNode::terminal_pane("p1", "s1", "Local 1");
        assert!(root.split_pane(
            "p1",
            SplitDirection::Horizontal,
            LayoutNode::terminal_pane("p2", "s2", "Local 2")
        ));
        assert!(root.split_pane(
            "p2",
            SplitDirection::Vertical,
            LayoutNode::terminal_pane("p3", "s3", "Local 3")
        ));

        assert_eq!(root.pane_ids(), vec!["p1", "p2", "p3"]);

        // Closing p2 should lift p3 directly as second child of the horizontal split.
        let (removed, empty) = root.close_pane("p2");
        assert!(removed);
        assert!(!empty);
        assert_eq!(root.pane_ids(), vec!["p1", "p3"]);

        // Closing p1 should collapse the root split back to single pane p3.
        let (removed, empty) = root.close_pane("p1");
        assert!(removed);
        assert!(!empty);
        assert!(matches!(root, LayoutNode::Pane { ref id, .. } if id == "p3"));

        // Closing final pane marks tree empty.
        let (removed, empty) = root.close_pane("p3");
        assert!(removed);
        assert!(empty);
    }

    #[test]
    fn clamps_split_ratio_and_roundtrips_json() {
        let mut root = LayoutNode::Split {
            id: "split-root".to_string(),
            direction: SplitDirection::Horizontal,
            ratio: 0.5,
            first: Box::new(LayoutNode::terminal_pane("p1", "s1", "One")),
            second: Box::new(LayoutNode::terminal_pane("p2", "s2", "Two")),
        };

        assert!(root.resize_split("split-root", 0.01));
        if let LayoutNode::Split { ratio, .. } = &root {
            assert!((*ratio - MIN_SPLIT_RATIO).abs() < f32::EPSILON);
        } else {
            panic!("expected split");
        }

        assert!(root.resize_split("split-root", 0.99));
        if let LayoutNode::Split { ratio, .. } = &root {
            assert!((*ratio - MAX_SPLIT_RATIO).abs() < f32::EPSILON);
        } else {
            panic!("expected split");
        }

        let workspace = WorkspaceLayout {
            version: 1,
            windows: vec![WindowLayout {
                id: "win-1".to_string(),
                bounds: Some(WindowBounds {
                    x: 100.0,
                    y: 100.0,
                    width: 1280.0,
                    height: 820.0,
                }),
                root,
            }],
        };

        let json = serde_json::to_string(&workspace).unwrap();
        let decoded: WorkspaceLayout = serde_json::from_str(&json).unwrap();
        assert_eq!(decoded, workspace);
    }

    #[test]
    fn split_pane_edge_places_node_on_requested_side() {
        let mut root = LayoutNode::terminal_pane("p1", "s1", "One");
        assert!(root.split_pane_edge(
            "p1",
            SplitEdge::Left,
            LayoutNode::terminal_pane("p0", "s0", "Zero"),
        ));
        assert_eq!(root.pane_ids(), vec!["p0", "p1"]);

        assert!(root.split_pane_edge(
            "p1",
            SplitEdge::Top,
            LayoutNode::terminal_pane("p2", "s2", "Top"),
        ));
        assert_eq!(root.pane_ids(), vec!["p0", "p2", "p1"]);
    }

    #[test]
    fn sibling_pane_and_take_pane_preserve_neighbor_focus() {
        let mut root = LayoutNode::terminal_pane("p1", "s1", "One");
        assert!(root.split_pane(
            "p1",
            SplitDirection::Horizontal,
            LayoutNode::terminal_pane("p2", "s2", "Two"),
        ));
        assert!(root.split_pane(
            "p2",
            SplitDirection::Vertical,
            LayoutNode::terminal_pane("p3", "s3", "Three"),
        ));

        // Closing p3 should prefer its immediate sibling p2, not root-first p1.
        assert_eq!(root.sibling_pane("p3").as_deref(), Some("p2"));
        assert_eq!(root.sibling_pane("p2").as_deref(), Some("p3"));
        assert_eq!(root.sibling_pane("p1").as_deref(), Some("p2"));

        let (taken, empty) = root.take_pane("p3");
        assert!(!empty);
        assert!(matches!(taken, Some(LayoutNode::Pane { ref id, .. }) if id == "p3"));
        assert_eq!(root.pane_ids(), vec!["p1", "p2"]);
    }

    #[test]
    fn equalize_splits_balances_three_horizontal_panes() {
        let mut root = LayoutNode::terminal_pane("p1", "s1", "One");
        assert!(root.split_pane(
            "p1",
            SplitDirection::Horizontal,
            LayoutNode::terminal_pane("p2", "s2", "Two"),
        ));
        assert!(root.split_pane(
            "p2",
            SplitDirection::Horizontal,
            LayoutNode::terminal_pane("p3", "s3", "Three"),
        ));
        root.equalize_splits();
        if let LayoutNode::Split { ratio, second, .. } = &root {
            assert!((*ratio - (1.0 / 3.0)).abs() < 1e-4, "outer ratio: {ratio}");
            if let LayoutNode::Split { ratio: inner, .. } = second.as_ref() {
                assert!((*inner - 0.5).abs() < 1e-4, "inner ratio: {inner}");
            } else {
                panic!("expected inner split");
            }
        } else {
            panic!("expected outer split");
        }
    }

    #[test]
    fn cycle_and_neighbor_pane_navigate_grid() {
        let mut root = LayoutNode::terminal_pane("tl", "s1", "TL");
        assert!(root.split_pane(
            "tl",
            SplitDirection::Horizontal,
            LayoutNode::terminal_pane("tr", "s2", "TR"),
        ));
        assert!(root.split_pane(
            "tl",
            SplitDirection::Vertical,
            LayoutNode::terminal_pane("bl", "s3", "BL"),
        ));
        assert!(root.split_pane(
            "tr",
            SplitDirection::Vertical,
            LayoutNode::terminal_pane("br", "s4", "BR"),
        ));

        assert_eq!(root.cycle_pane("tl", 1).as_deref(), Some("bl"));
        assert_eq!(root.cycle_pane("tl", -1).as_deref(), Some("br"));
        assert_eq!(
            root.neighbor_pane("tl", PaneDirection::Right).as_deref(),
            Some("tr")
        );
        assert_eq!(
            root.neighbor_pane("tl", PaneDirection::Down).as_deref(),
            Some("bl")
        );
        assert_eq!(
            root.neighbor_pane("br", PaneDirection::Left).as_deref(),
            Some("bl")
        );
        assert_eq!(
            root.neighbor_pane("br", PaneDirection::Up).as_deref(),
            Some("tr")
        );
        assert_eq!(root.neighbor_pane("tl", PaneDirection::Left), None);
    }

    #[test]
    fn from_preset_builds_topologies_and_preserves_extra_panes() {
        let panes = |n: usize| {
            (0..n)
                .map(|i| LayoutNode::terminal_pane(format!("p{i}"), format!("s{i}"), format!("P{i}")))
                .collect::<Vec<_>>()
        };

        let cols = LayoutNode::from_preset(SplitPreset::TwoColumns, panes(2)).unwrap();
        assert!(matches!(cols, LayoutNode::Split { direction: SplitDirection::Horizontal, .. }));
        assert_eq!(cols.pane_ids(), vec!["p0", "p1"]);

        let rows = LayoutNode::from_preset(SplitPreset::TwoRows, panes(2)).unwrap();
        assert!(matches!(rows, LayoutNode::Split { direction: SplitDirection::Vertical, .. }));
        assert_eq!(rows.pane_ids(), vec!["p0", "p1"]);

        let main2 = LayoutNode::from_preset(SplitPreset::MainAndTwo, panes(3)).unwrap();
        assert!(matches!(
            main2,
            LayoutNode::Split {
                direction: SplitDirection::Horizontal,
                ratio,
                ref second,
                ..
            } if (ratio - 0.55).abs() < 1e-4
                && matches!(second.as_ref(), LayoutNode::Split { direction: SplitDirection::Vertical, .. })
        ));
        assert_eq!(main2.pane_ids(), vec!["p0", "p1", "p2"]);

        let grid = LayoutNode::from_preset(SplitPreset::Grid2x2, panes(4)).unwrap();
        assert_eq!(grid.pane_ids(), vec!["p0", "p1", "p2", "p3"]);
        assert!(matches!(grid, LayoutNode::Split { direction: SplitDirection::Vertical, .. }));

        // Extra panes beyond preset pane_count must never be dropped.
        let extra = LayoutNode::from_preset(SplitPreset::TwoColumns, panes(5)).unwrap();
        assert_eq!(extra.pane_ids(), vec!["p0", "p1", "p2", "p3", "p4"]);

        let stripped = grid.without_sessions();
        assert_eq!(stripped.pane_ids(), vec!["p0", "p1", "p2", "p3"]);
        for id in stripped.pane_ids() {
            let mut copy = stripped.clone();
            assert!(matches!(
                copy.pane_mut(&id),
                Some(LayoutNode::Pane { session_id: None, .. })
            ));
        }
    }
}
