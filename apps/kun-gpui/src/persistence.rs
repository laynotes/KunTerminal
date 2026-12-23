use std::collections::HashMap;
use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::sync::Arc;

use crate::views::connections::columns::Columns;
use gpui_kit::{App, Global, WindowId};
use kun_core::{ConfigStore, InProcessBackend, SessionBackend, daemon::DaemonBackend};
use kun_layout::LayoutNode;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct SavedBounds {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct SavedTab {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub options: TabOptions,
    pub layout: LayoutNode,
    pub focused_pane_id: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct TabOptions {
    pub alias: String,
    pub pinned: bool,
    pub color: TabColor,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum TabColor {
    Blue,
    Teal,
    Amber,
    Pink,
    Purple,
    #[default]
    #[serde(other)]
    Default,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct SavedWindow {
    pub id: String,
    pub bounds: Option<SavedBounds>,
    pub tabs: Vec<SavedTab>,
    pub active: Option<String>,
    #[serde(flatten)]
    pub panels: PanelWidths,
}

// Flattened so existing layout.json files retain their ai_width preference.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct PanelWidths {
    pub ai_width: f32,
    pub ide_ai_width: f32,
    pub ide_ai_collapsed: bool,
    pub commands_width: f32,
    pub history_width: f32,
    pub forwards_width: f32,
}

impl Default for PanelWidths {
    fn default() -> Self {
        Self {
            ai_width: 380.,
            ide_ai_width: 400.,
            ide_ai_collapsed: true,
            commands_width: 360.,
            history_width: 370.,
            forwards_width: 360.,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum SftpScope {
    #[default]
    Server,
    Group,
    Global,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(crate) struct SavedSftpShortcut {
    pub id: String,
    pub name: String,
    pub local_path: String,
    pub remote_path: String,
    pub scope: SftpScope,
    /// Connection id for `Server`, group name for `Group`, unused for `Global`.
    pub scope_id: String,
    pub pinned: bool,
    pub default_on_connect: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(crate) struct SavedSftpRecent {
    pub path: String,
    pub local: bool,
    /// Connection id for remote folders, empty for local folders.
    pub scope_id: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SavedWorkspaceSnapshot {
    pub id: String,
    pub name: String,
    pub layout: LayoutNode,
}

fn default_true() -> bool {
    true
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct SavedLayout {
    version: u32,
    windows: Vec<SavedWindow>,
    #[serde(default, deserialize_with = "read_columns")]
    columns: Columns,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    group_colors: HashMap<String, TabColor>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    sftp_shortcuts: Vec<SavedSftpShortcut>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    sftp_recent: Vec<SavedSftpRecent>,
    #[serde(default = "default_true")]
    split_inherit_cwd: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    workspace_snapshots: Vec<SavedWorkspaceSnapshot>,
}

// An unfamiliar column from a newer release should not discard saved sessions.
fn read_columns<'de, D: serde::Deserializer<'de>>(de: D) -> Result<Columns, D::Error> {
    let value = serde_json::Value::deserialize(de)?;
    Ok(serde_json::from_value(value).unwrap_or_default())
}

pub(crate) struct DesktopRuntime {
    pub config: ConfigStore,
    pub backend: Arc<dyn SessionBackend>,
    pub port_forwards: Arc<kun_core::forward::PortForwardManager>,
    pub startup_error: Option<String>,
    pub quitting: bool,
    path: PathBuf,
    layout: SavedLayout,
    window_ids: HashMap<WindowId, String>,
    workspaces: HashMap<
        WindowId,
        (
            gpui_kit::AnyWindowHandle,
            gpui_kit::WeakEntity<crate::terminal_workspace::TerminalWorkspace>,
        ),
    >,
    dirty: bool,
}

impl Global for DesktopRuntime {}

pub(crate) struct AutoApplyAliases(pub bool);
impl Global for AutoApplyAliases {}

pub(crate) fn auto_apply_aliases(cx: &App) -> bool {
    cx.try_global::<AutoApplyAliases>()
        .is_none_or(|setting| setting.0)
}

impl DesktopRuntime {
    pub fn new() -> Self {
        Self::with_config(ConfigStore::default_store())
    }

    pub fn with_config(config: ConfigStore) -> Self {
        let use_daemon = config
            .load_readonly()
            .state
            .settings
            .background_session_service;
        let (backend, startup_error): (Arc<dyn SessionBackend>, _) = if use_daemon {
            match DaemonBackend::connect_or_start(&config.config_dir().join("run")) {
                Ok(daemon) => (Arc::new(daemon), None),
                Err(err) => (Arc::new(InProcessBackend::new()), Some(err.to_string())),
            }
        } else {
            (Arc::new(InProcessBackend::new()), None)
        };
        let path = config.config_dir().join("layout.json");
        let layout = fs::read(&path)
            .ok()
            .and_then(|contents| serde_json::from_slice::<SavedLayout>(&contents).ok())
            .filter(|layout| layout.version == 1)
            .unwrap_or_else(|| SavedLayout {
                version: 1,
                windows: Vec::new(),
                columns: Columns::default(),
                group_colors: HashMap::new(),
                sftp_shortcuts: Vec::new(),
                sftp_recent: Vec::new(),
                split_inherit_cwd: true,
                workspace_snapshots: Vec::new(),
            });
        Self {
            config,
            backend,
            port_forwards: Arc::new(kun_core::forward::PortForwardManager::new()),
            startup_error,
            path,
            layout,
            window_ids: HashMap::new(),
            workspaces: HashMap::new(),
            quitting: false,
            dirty: false,
        }
    }

    pub(crate) fn group_color(&self, key: &str) -> TabColor {
        self.layout
            .group_colors
            .get(key)
            .copied()
            .unwrap_or_default()
    }

    /// Keep user-chosen colors independent of production flags and SSH settings.
    /// A merge keeps the destination's color unless the editor set one explicitly.
    pub(crate) fn record_group_color(
        &mut self,
        previous: Option<&str>,
        key: &str,
        choice: Option<TabColor>,
    ) -> bool {
        let colors = &mut self.layout.group_colors;
        let moved = previous
            .filter(|&old| old != key)
            .and_then(|old| colors.remove(old));
        let next = choice
            .or_else(|| colors.get(key).copied())
            .or(moved)
            .unwrap_or_default();
        let changed = moved.is_some() || colors.get(key).copied().unwrap_or_default() != next;
        if changed {
            if next == TabColor::Default {
                colors.remove(key);
            } else {
                colors.insert(key.to_owned(), next);
            }
            self.dirty = true;
        }
        changed
    }

    pub(crate) fn columns(&self) -> Columns {
        self.layout.columns.clone()
    }

    pub(crate) fn record_columns(&mut self, columns: Columns) -> bool {
        if self.layout.columns == columns {
            return false;
        }
        self.layout.columns = columns;
        self.dirty = true;
        true
    }

    pub(crate) fn sftp_shortcuts(&self) -> &[SavedSftpShortcut] {
        &self.layout.sftp_shortcuts
    }

    pub(crate) fn record_sftp_shortcuts(&mut self, shortcuts: Vec<SavedSftpShortcut>) -> bool {
        if self.layout.sftp_shortcuts == shortcuts {
            return false;
        }
        self.layout.sftp_shortcuts = shortcuts;
        self.dirty = true;
        true
    }

    pub(crate) fn sftp_recent(&self) -> &[SavedSftpRecent] {
        &self.layout.sftp_recent
    }

    pub(crate) fn record_sftp_recent(&mut self, recent: Vec<SavedSftpRecent>) -> bool {
        if self.layout.sftp_recent == recent {
            return false;
        }
        self.layout.sftp_recent = recent;
        self.dirty = true;
        true
    }

    pub(crate) fn split_inherit_cwd(&self) -> bool {
        self.layout.split_inherit_cwd
    }

    pub(crate) fn set_split_inherit_cwd(&mut self, enabled: bool) -> bool {
        if self.layout.split_inherit_cwd == enabled {
            return false;
        }
        self.layout.split_inherit_cwd = enabled;
        self.dirty = true;
        true
    }

    pub(crate) fn workspace_snapshots(&self) -> &[SavedWorkspaceSnapshot] {
        &self.layout.workspace_snapshots
    }

    pub(crate) fn save_workspace_snapshot(&mut self, mut snapshot: SavedWorkspaceSnapshot) -> bool {
        snapshot.name = snapshot.name.trim().to_owned();
        if snapshot.name.is_empty() {
            return false;
        }
        self.layout
            .workspace_snapshots
            .retain(|item| item.id != snapshot.id && item.name != snapshot.name);
        self.layout.workspace_snapshots.insert(0, snapshot);
        self.layout.workspace_snapshots.truncate(30);
        self.dirty = true;
        true
    }

    pub(crate) fn delete_workspace_snapshot(&mut self, id: &str) -> bool {
        let before = self.layout.workspace_snapshots.len();
        self.layout.workspace_snapshots.retain(|item| item.id != id);
        if self.layout.workspace_snapshots.len() == before {
            return false;
        }
        self.dirty = true;
        true
    }

    pub(crate) fn register_workspace(
        &mut self,
        handle: gpui_kit::AnyWindowHandle,
        workspace: gpui_kit::WeakEntity<crate::terminal_workspace::TerminalWorkspace>,
    ) {
        self.workspaces
            .insert(handle.window_id(), (handle, workspace));
    }

    pub(crate) fn has_other_workspace(&self, current: WindowId, cx: &App) -> bool {
        self.other_workspace(current, cx).is_some()
    }

    pub(crate) fn other_workspace(
        &self,
        current: WindowId,
        _cx: &App,
    ) -> Option<(
        gpui_kit::AnyWindowHandle,
        gpui_kit::WeakEntity<crate::terminal_workspace::TerminalWorkspace>,
    )> {
        self.workspaces
            .iter()
            .find(|(id, (_, ws))| **id != current && ws.upgrade().is_some())
            .map(|(_, entry)| entry.clone())
    }

    pub fn windows(&self) -> Vec<SavedWindow> {
        if self.backend.is_daemon() {
            self.layout.windows.clone()
        } else {
            self.layout
                .windows
                .first()
                .map(|saved| SavedWindow {
                    id: saved.id.clone(),
                    bounds: saved.bounds,
                    tabs: Vec::new(),
                    active: None,
                    panels: saved.panels,
                })
                .into_iter()
                .collect()
        }
    }

    pub fn record(&mut self, window: WindowId, state: SavedWindow) -> bool {
        self.window_ids.insert(window, state.id.clone());
        if let Some(old) = self
            .layout
            .windows
            .iter_mut()
            .find(|old| old.id == state.id)
        {
            if *old == state {
                return false;
            }
            *old = state;
        } else {
            self.layout.windows.push(state);
        }
        self.dirty = true;
        true
    }

    pub fn closed(&mut self, window: WindowId, keep: bool) {
        self.workspaces.remove(&window);
        if let Some(id) = self.window_ids.remove(&window)
            && !keep
            && !self.quitting
        {
            self.layout.windows.retain(|window| window.id != id);
            self.dirty = true;
        }
        let _ = self.flush();
    }

    pub fn flush(&mut self) -> Result<(), std::io::Error> {
        if !self.dirty {
            return Ok(());
        }
        let directory = self
            .path
            .parent()
            .unwrap_or_else(|| std::path::Path::new("."));
        fs::create_dir_all(directory)?;
        let mut file = tempfile::NamedTempFile::new_in(directory)?;
        serde_json::to_writer(&mut file, &self.layout)?;
        file.flush()?;
        file.persist(&self.path)?;
        self.dirty = false;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kun_layout::SplitDirection;

    #[test]
    fn old_tabs_load_with_plain_titles_and_unknown_colors_are_ignored() {
        let old = r#"{"id":"t","title":"Shell","focused_pane_id":"p","layout":{"type":"pane","id":"p","kind":"terminal"}}"#;
        let tab: SavedTab = serde_json::from_str(old).unwrap();
        assert_eq!(tab.options, TabOptions::default());
        let options: TabOptions =
            serde_json::from_str(r#"{"color":"missing","pinned":true}"#).unwrap();
        assert_eq!(options.color, TabColor::Default);
        assert!(options.pinned);
    }

    #[test]
    fn unknown_columns_do_not_invalidate_the_window_layout() {
        let layout: SavedLayout = serde_json::from_str(
            r#"{"version":1,"windows":[{"id":"w","bounds":null,"tabs":[],"active":null}],"columns":{"hidden":["future"]}}"#
        ).unwrap();
        assert_eq!(layout.windows[0].id, "w");
        assert_eq!(layout.columns, Columns::default());
        let dir = tempfile::tempdir().unwrap();
        let config = ConfigStore::at(dir.path().join("config.json"));
        let mut runtime = DesktopRuntime::with_config(config.clone());
        let compact: Columns =
            serde_json::from_str(r#"{"compact":true,"hidden":["port"]}"#).unwrap();
        assert!(runtime.record_columns(compact.clone()));
        runtime.flush().unwrap();
        assert_eq!(DesktopRuntime::with_config(config).columns(), compact);
    }

    #[test]
    fn existing_layout_uses_the_original_copilot_width() {
        let existing = r#"{"id":"window","bounds":null,"tabs":[],"active":null}"#;
        let saved: SavedWindow = serde_json::from_str(existing).unwrap();
        assert_eq!(saved.panels, PanelWidths::default());
        let legacy: SavedWindow = serde_json::from_str(
            r#"{"id":"w","bounds":null,"tabs":[],"active":null,"ai_width":432}"#,
        )
        .unwrap();
        assert_eq!(legacy.panels.ai_width, 432.);
        assert_eq!(legacy.panels.ide_ai_width, 400.);
        assert!(legacy.panels.ide_ai_collapsed);
        assert_eq!(legacy.panels.history_width, 370.);
    }

    #[test]
    fn closing_the_last_window_flushes_the_latest_layout() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("layout.json");
        let window_id = WindowId::from(1);
        let mut runtime =
            DesktopRuntime::with_config(ConfigStore::at(directory.path().join("config.json")));
        let mut node = LayoutNode::terminal_pane("local-pane", "local-session", "Shell");
        let mut ssh = LayoutNode::terminal_pane("ssh-pane", "ssh-session", "Remote");
        if let LayoutNode::Pane { connection_id, .. } = &mut ssh {
            *connection_id = Some("server-profile".into());
        }
        assert!(node.split_pane("local-pane", SplitDirection::Horizontal, ssh));
        let state = SavedWindow {
            id: "window".into(),
            bounds: Some(SavedBounds {
                x: 12.0,
                y: 20.0,
                width: 1220.0,
                height: 820.0,
            }),
            tabs: vec![SavedTab {
                id: "tab".into(),
                title: "Shell".into(),
                options: TabOptions {
                    alias: "Build".into(),
                    pinned: true,
                    color: TabColor::Teal,
                },
                layout: node,
                focused_pane_id: "ssh-pane".into(),
            }],
            active: Some("tab".into()),
            panels: PanelWidths {
                ai_width: 465.,
                ide_ai_width: 432.,
                ide_ai_collapsed: false,
                commands_width: 410.,
                history_width: 350.,
                forwards_width: 505.,
            },
        };
        assert!(runtime.record(window_id, state.clone()));
        assert!(!path.exists());
        runtime.closed(window_id, true);
        let restored: SavedLayout = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
        assert_eq!(restored.windows, vec![state]);
    }

    #[test]
    fn in_process_windows_keep_bounds_without_restoring_tabs() {
        let window = SavedWindow {
            id: "w1".into(),
            bounds: Some(SavedBounds {
                x: 24.0,
                y: 36.0,
                width: 1180.0,
                height: 760.0,
            }),
            tabs: vec![SavedTab {
                id: "t1".into(),
                title: "Shell".into(),
                options: TabOptions::default(),
                layout: LayoutNode::terminal_pane("p1", "s1", "Shell"),
                focused_pane_id: "p1".into(),
            }],
            active: Some("t1".into()),
            panels: PanelWidths {
                ai_width: 440.,
                commands_width: 401.,
                ..Default::default()
            },
        };
        let mut second = window.clone();
        second.id = "w2".into();
        let directory = tempfile::tempdir().unwrap();
        let mut runtime =
            DesktopRuntime::with_config(ConfigStore::at(directory.path().join("config.json")));
        runtime.layout.windows = vec![window, second];

        let restored = runtime.windows();
        assert_eq!(restored.len(), 1);
        assert_eq!(restored[0].id, "w1");
        assert_eq!(
            restored[0].bounds,
            Some(SavedBounds {
                x: 24.0,
                y: 36.0,
                width: 1180.0,
                height: 760.0,
            })
        );
        assert!(restored[0].tabs.is_empty());
        assert!(restored[0].active.is_none());
        assert_eq!(restored[0].panels.ai_width, 440.0);
    }

    #[test]
    fn sftp_shortcuts_and_recent_folders_persist_without_breaking_old_layouts() {
        let legacy = r#"{"version":1,"windows":[],"columns":{},"groupColors":{"Prod":"teal"}}"#;
        let parsed: SavedLayout = serde_json::from_str(legacy).unwrap();
        assert!(parsed.sftp_shortcuts.is_empty());
        assert!(parsed.sftp_recent.is_empty());

        let directory = tempfile::tempdir().unwrap();
        let config = ConfigStore::at(directory.path().join("config.json"));
        let shortcuts = vec![SavedSftpShortcut {
            id: "deploy".into(),
            name: "Deploy".into(),
            local_path: "/work/target".into(),
            remote_path: "/opt/capaa".into(),
            scope: SftpScope::Group,
            scope_id: "生产环境".into(),
            pinned: true,
            default_on_connect: true,
        }];
        let recent = vec![SavedSftpRecent {
            path: "/opt/capaa/logs".into(),
            local: false,
            scope_id: "server-1".into(),
        }];
        let mut runtime = DesktopRuntime::with_config(config.clone());
        assert!(runtime.record_sftp_shortcuts(shortcuts.clone()));
        assert!(runtime.record_sftp_recent(recent.clone()));
        runtime.flush().unwrap();

        let restored = DesktopRuntime::with_config(config);
        assert_eq!(restored.sftp_shortcuts(), shortcuts.as_slice());
        assert_eq!(restored.sftp_recent(), recent.as_slice());
    }

    #[test]
    fn workspace_snapshots_and_split_inherit_cwd_persist_with_legacy_defaults() {
        let legacy = r#"{"version":1,"windows":[],"columns":{}}"#;
        let parsed: SavedLayout = serde_json::from_str(legacy).unwrap();
        assert!(parsed.split_inherit_cwd);
        assert!(parsed.workspace_snapshots.is_empty());

        let directory = tempfile::tempdir().unwrap();
        let config = ConfigStore::at(directory.path().join("config.json"));
        let mut runtime = DesktopRuntime::with_config(config.clone());
        assert!(runtime.split_inherit_cwd());
        assert!(runtime.set_split_inherit_cwd(false));
        let mut layout = LayoutNode::terminal_pane("p1", "", "Alpha");
        layout.split_pane(
            "p1",
            SplitDirection::Horizontal,
            LayoutNode::terminal_pane("p2", "", "Beta"),
        );
        let snap = SavedWorkspaceSnapshot {
            id: "snap-1".into(),
            name: "发布巡检".into(),
            layout: layout.without_sessions(),
        };
        assert!(runtime.save_workspace_snapshot(snap.clone()));
        runtime.flush().unwrap();

        let mut restored = DesktopRuntime::with_config(config);
        assert!(!restored.split_inherit_cwd());
        assert_eq!(restored.workspace_snapshots(), &[snap]);
        assert!(restored.delete_workspace_snapshot("snap-1"));
        assert!(restored.workspace_snapshots().is_empty());
    }
}
