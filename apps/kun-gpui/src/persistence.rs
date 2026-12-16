use std::collections::HashMap;
use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::sync::Arc;

use gpui_kit::{Global, WindowId};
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
    pub layout: LayoutNode,
    pub focused_pane_id: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct SavedWindow {
    pub id: String,
    pub bounds: Option<SavedBounds>,
    pub tabs: Vec<SavedTab>,
    pub active: Option<String>,
    #[serde(default = "default_ai_width")]
    pub ai_width: f32,
}

pub(crate) fn default_ai_width() -> f32 {
    380.0
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct SavedLayout {
    version: u32,
    windows: Vec<SavedWindow>,
}

pub(crate) struct DesktopRuntime {
    pub backend: Arc<dyn SessionBackend>,
    pub port_forwards: Arc<kun_core::forward::PortForwardManager>,
    pub startup_error: Option<String>,
    pub quitting: bool,
    path: PathBuf,
    layout: SavedLayout,
    window_ids: HashMap<WindowId, String>,
    dirty: bool,
}

impl Global for DesktopRuntime {}

impl DesktopRuntime {
    pub fn new() -> Self {
        let config = ConfigStore::default_store();
        let use_daemon = config.load_readonly().state.settings.background_session_service;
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
            });
        Self {
            backend,
            port_forwards: Arc::new(kun_core::forward::PortForwardManager::new()),
            startup_error,
            path,
            layout,
            window_ids: HashMap::new(),
            quitting: false,
            dirty: false,
        }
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
                    ai_width: saved.ai_width,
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
    fn existing_layout_uses_the_original_copilot_width() {
        let existing = r#"{"id":"window","bounds":null,"tabs":[],"active":null}"#;
        let saved: SavedWindow = serde_json::from_str(existing).unwrap();
        assert_eq!(saved.ai_width, 380.0);
    }

    #[test]
    fn closing_the_last_window_flushes_the_latest_layout() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("layout.json");
        let window_id = WindowId::from(1);
        let mut runtime = DesktopRuntime {
            backend: Arc::new(InProcessBackend::new()),
            port_forwards: Arc::new(kun_core::forward::PortForwardManager::new()),
            startup_error: None,
            quitting: false,
            path: path.clone(),
            layout: SavedLayout {
                version: 1,
                windows: Vec::new(),
            },
            window_ids: HashMap::new(),
            dirty: false,
        };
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
                layout: node,
                focused_pane_id: "ssh-pane".into(),
            }],
            active: Some("tab".into()),
            ai_width: 465.0,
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
                layout: LayoutNode::terminal_pane("p1", "s1", "Shell"),
                focused_pane_id: "p1".into(),
            }],
            active: Some("t1".into()),
            ai_width: 440.0,
        };
        let mut second = window.clone();
        second.id = "w2".into();
        let runtime = DesktopRuntime {
            backend: Arc::new(InProcessBackend::new()),
            port_forwards: Arc::new(kun_core::forward::PortForwardManager::new()),
            startup_error: None,
            quitting: false,
            path: PathBuf::new(),
            layout: SavedLayout {
                version: 1,
                windows: vec![window, second],
            },
            window_ids: HashMap::new(),
            dirty: false,
        };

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
        assert_eq!(restored[0].ai_width, 440.0);
    }
}
