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
                *self = Self::Split {
                    id: format!("split-{}", Uuid::new_v4()),
                    direction,
                    ratio: 0.5,
                    first: Box::new(existing),
                    second: Box::new(new_pane),
                };
                true
            }
            Self::Pane { .. } => false,
            Self::Split { first, second, .. } => {
                if first.split_pane(target_pane_id, direction, new_pane.clone()) {
                    return true;
                }
                second.split_pane(target_pane_id, direction, new_pane)
            }
            Self::Tabs { children, .. } => {
                for child in children {
                    if child.split_pane(target_pane_id, direction, new_pane.clone()) {
                        return true;
                    }
                }
                false
            }
        }
    }

    /// Close `target_pane_id`. Automatically collapses parent `Split` nodes by lifting the sibling.
    /// Returns `(removed, is_self_now_empty)`.
    pub fn close_pane(&mut self, target_pane_id: &str) -> (bool, bool) {
        match self {
            Self::Pane { id, .. } => {
                if id == target_pane_id {
                    (true, true)
                } else {
                    (false, false)
                }
            }
            Self::Split { first, second, .. } => {
                let (removed_first, empty_first) = first.close_pane(target_pane_id);
                if removed_first {
                    if empty_first {
                        let survivor = (**second).clone();
                        *self = survivor;
                    }
                    return (true, false);
                }

                let (removed_second, empty_second) = second.close_pane(target_pane_id);
                if removed_second {
                    if empty_second {
                        let survivor = (**first).clone();
                        *self = survivor;
                    }
                    return (true, false);
                }

                (false, false)
            }
            Self::Tabs {
                active, children, ..
            } => {
                for idx in 0..children.len() {
                    let (removed, empty) = children[idx].close_pane(target_pane_id);
                    if removed {
                        if empty {
                            children.remove(idx);
                            if !children.is_empty() && *active >= children.len() {
                                *active = children.len() - 1;
                            }
                        }
                        return (true, children.is_empty());
                    }
                }
                (false, false)
            }
        }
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
}
