mod operations;
mod shortcuts;
mod terminal;
mod transfer_queue;

use crate::feedback::Timed;
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::{
    App, AppContext, Context, Entity, FocusHandle, Focusable, Modifiers, ScrollStrategy,
    UniformListScrollHandle, Window,
};
use kun_core::CoreError;
use kun_core::sftp::{
    ConflictPolicy, Directory, DirectoryEntry, EntryKind, FileEndpoint, FtpConnection, RemotePath,
    SftpConnection, TransferConflict, TransferOptions, TransferProgress, list_local, local_home,
};
use kun_proto::Connection;
use uuid::Uuid;

use crate::persistence::{DesktopRuntime, SavedSftpRecent, SavedSftpShortcut, SftpScope};

use super::connections::{ConnectionAction, SshOperation};
use super::{Feedback, KunTerminalApp, MainTab};

pub(crate) use operations::{FileOperation, FileOperationDialog};
pub(crate) use shortcuts::{ShortcutEditor, shortcut_scope_description};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Side {
    Left,
    Right,
}

impl Side {
    pub fn other(self) -> Self {
        match self {
            Self::Left => Self::Right,
            Self::Right => Self::Left,
        }
    }
    pub fn id(self) -> &'static str {
        match self {
            Self::Left => "left",
            Self::Right => "right",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum BrowsePath {
    Local(PathBuf),
    Remote(RemotePath),
}

impl BrowsePath {
    pub fn label(&self) -> String {
        match self {
            Self::Local(path) => display_local_path(path),
            Self::Remote(path) => path.to_string(),
        }
    }
}

#[derive(Clone)]
pub(crate) struct TransferSource {
    pub path: BrowsePath,
    pub side: Side,
}

impl TransferSource {
    pub fn new(side: Side, path: BrowsePath) -> Self {
        Self { path, side }
    }
    pub fn side(&self) -> Side {
        self.side
    }
}

#[derive(Clone)]
pub(crate) struct TransferFile {
    pub source: TransferSource,
    pub name: String,
    pub kind: EntryKind,
    pub bytes: Option<u64>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum SortColumn {
    Size,
    Modified,
}

#[derive(Clone)]
pub(crate) enum SftpAction {
    OpenTerminal(Side, String, RemotePath),
    Connect(Side, String),
    Disconnect(Side),
    DismissEndpointFeedback(Side),
    LocalHome(Side),
    Address(Side),
    EditAddress(Side),
    CancelAddress(Side),
    Parent(Side),
    Refresh(Side),
    Open(Side, BrowsePath),
    ToggleHidden,
    Sort(Side, SortColumn),
    Select(TransferSource, bool),
    SelectForMenu(TransferSource),
    SelectVisible(Side, bool),
    TransferSelected(Side),
    TransferFiles(Side, Arc<[TransferFile]>),
    FileOperation(FileOperation),
    DeleteSelected(Side),
    ConfirmFileOperation,
    CancelFileOperation,
    ResolveConflict(Option<ConflictPolicy>),
    RetryTransfer(Uuid),
    CancelTransfer(Uuid),
    CancelQueued(Uuid),
    ClearTransfers,
    ActivatePane(Side),
    FavoriteCurrent(Side),
    NewShortcut(Side),
    EditShortcut(Side, String),
    OpenShortcut(String),
    UseShortcutPanePath(Side),
    SetShortcutScope(SftpScope),
    ToggleShortcutPinned,
    ToggleShortcutDefault,
    SaveShortcut,
    CancelShortcut,
    DeleteShortcut(String),
}

pub(crate) struct FilePane<P> {
    pub address: Entity<InputState>,
    pub directory: Option<Arc<Directory<P>>>,
    pub visible_rows: Arc<[usize]>,
    pub selected: Vec<P>,
    pub sort: Option<(SortColumn, bool)>,
    pub scroll: UniformListScrollHandle,
    pub loading: bool,
    pub error: Option<String>,
}

impl<P: PartialEq> FilePane<P> {
    fn new(address: Entity<InputState>) -> Self {
        Self {
            address,
            directory: None,
            visible_rows: Arc::from([]),
            selected: Vec::new(),
            sort: None,
            scroll: UniformListScrollHandle::new(),
            loading: false,
            error: None,
        }
    }

    fn finish(
        &mut self,
        result: Result<Directory<P>, CoreError>,
        show_hidden: bool,
        display_path: impl FnOnce(&P) -> String,
        window: &mut Window,
        cx: &mut App,
    ) {
        self.loading = false;
        match result {
            Ok(directory) => {
                self.address.update(cx, |input, cx| {
                    input.set_value(display_path(&directory.path), window, cx)
                });
                if self
                    .directory
                    .as_ref()
                    .is_none_or(|current| current.path != directory.path)
                {
                    self.scroll.scroll_to_item_strict(0, ScrollStrategy::Top);
                    self.selected.clear();
                }
                self.directory = Some(Arc::new(directory));
                self.update_rows(show_hidden);
                self.error = None;
            }
            Err(err) => {
                if let Some(directory) = &self.directory {
                    self.address.update(cx, |input, cx| {
                        input.set_value(display_path(&directory.path), window, cx)
                    });
                }
                self.error = Some(err.to_string());
            }
        }
    }

    fn update_rows(&mut self, show_hidden: bool) {
        let Some(dir) = &self.directory else {
            self.visible_rows = Arc::from([]);
            self.selected.clear();
            return;
        };
        let mut indices: Vec<_> = dir
            .entries
            .iter()
            .enumerate()
            .filter(|(_, entry)| show_hidden || !entry.name.starts_with('.'))
            .map(|(index, _)| index)
            .collect();
        if let Some((column, descending)) = self.sort {
            indices.sort_by(|a, b| {
                let (a, b) = (&dir.entries[*a], &dir.entries[*b]);
                let directories_first =
                    (b.kind == EntryKind::Directory).cmp(&(a.kind == EntryKind::Directory));
                directories_first.then_with(|| {
                    let order = match column {
                        SortColumn::Size => a.bytes.cmp(&b.bytes),
                        SortColumn::Modified => a.modified.cmp(&b.modified),
                    };
                    if descending { order.reverse() } else { order }
                })
            });
        }
        self.selected.retain(|path| {
            indices
                .iter()
                .any(|&index| &dir.entries[index].path == path)
        });
        self.visible_rows = indices.into();
    }

    fn toggle_sort(&mut self, column: SortColumn, show_hidden: bool) {
        self.sort = Some((column, self.sort == Some((column, false))));
        self.update_rows(show_hidden);
        self.scroll.scroll_to_item_strict(0, ScrollStrategy::Top);
    }

    fn select(&mut self, path: P, selected: bool) {
        if let Some(index) = self.selected.iter().position(|item| item == &path) {
            if !selected {
                self.selected.remove(index);
            }
        } else if selected
            && self.directory.as_ref().is_some_and(|directory| {
                self.visible_rows.iter().any(|&index| {
                    let entry = &directory.entries[index];
                    entry.path == path && entry.kind != EntryKind::Other
                })
            })
        {
            self.selected.push(path);
        }
    }

    pub fn selected_files(&self, source: impl Fn(&P) -> TransferSource) -> Vec<TransferFile> {
        if self.selected.is_empty() {
            return Vec::new();
        }
        let Some(dir) = &self.directory else {
            return Vec::new();
        };
        self.visible_rows
            .iter()
            .map(|&index| &dir.entries[index])
            .filter(|entry| self.selected.contains(&entry.path) && entry.kind != EntryKind::Other)
            .map(|entry| TransferFile {
                source: source(&entry.path),
                name: entry.name.clone(),
                kind: entry.kind,
                bytes: entry.bytes,
            })
            .collect()
    }

    fn select_visible(&mut self, selected: bool)
    where
        P: Clone,
    {
        self.selected.clear();
        if selected && let Some(directory) = self.directory.as_ref() {
            self.selected
                .extend(self.visible_rows.iter().filter_map(|&index| {
                    let entry = &directory.entries[index];
                    (entry.kind != EntryKind::Other).then(|| entry.path.clone())
                }));
        }
    }
}

pub(crate) enum RemoteClient {
    Sftp(SftpConnection),
    Ftp(FtpConnection),
}

impl RemoteClient {
    fn list(&self, path: &RemotePath) -> Result<Directory<RemotePath>, CoreError> {
        match self {
            Self::Sftp(client) => client.list(path),
            Self::Ftp(client) => client.list(path),
        }
    }
    fn is_closed(&self) -> bool {
        matches!(self, Self::Sftp(client) if client.is_closed())
    }
}

pub(crate) struct RemoteConnection {
    pub id: String,
    pub name: String,
    pub address: String,
    pub group: String,
    client: Arc<RemoteClient>,
    home: RemotePath,
}

pub(crate) struct BrowserPane {
    pub files: FilePane<BrowsePath>,
    pub remote: Option<Arc<RemoteConnection>>,
    pub is_local: bool,
    pub connecting: bool,
    pub feedback: Option<Timed<Feedback>>,
    refresh_pending: bool,
    revision: u64,
}

impl BrowserPane {
    fn new(address: Entity<InputState>, is_local: bool) -> Self {
        Self {
            files: FilePane::new(address),
            remote: None,
            is_local,
            connecting: false,
            feedback: None,
            refresh_pending: false,
            revision: 0,
        }
    }

    pub fn path(&self) -> BrowsePath {
        self.files
            .directory
            .as_ref()
            .map(|d| d.path.clone())
            .unwrap_or_else(|| {
                if self.is_local {
                    BrowsePath::Local(local_home())
                } else {
                    BrowsePath::Remote(
                        self.remote
                            .as_ref()
                            .map(|remote| remote.home.clone())
                            .unwrap_or_else(|| RemotePath::from(".")),
                    )
                }
            })
    }

    fn client(&self) -> Option<Arc<RemoteClient>> {
        self.remote.as_ref().map(|remote| remote.client.clone())
    }

    fn reset(&mut self, is_local: bool, remote: Option<Arc<RemoteConnection>>) {
        self.is_local = is_local;
        self.remote = remote;
        self.feedback = None;
        self.connecting = false;
        self.refresh_pending = false;
        self.revision += 1;
        self.files.loading = false;
        self.files.error = None;
        self.files.directory = None;
        self.files.update_rows(false);
    }
}

pub(crate) struct TransferJob {
    pub id: Uuid,
    pub file: TransferFile,
    target: TransferSource,
    source_remote: Option<Arc<RemoteConnection>>,
    target_remote: Option<Arc<RemoteConnection>>,
    pub options: TransferOptions,
}

impl TransferJob {
    #[cfg(test)]
    pub(super) fn dummy(name: &str) -> Self {
        Self {
            id: Uuid::new_v4(),
            file: TransferFile {
                source: TransferSource::new(Side::Left, BrowsePath::Local(PathBuf::from("/tmp/a"))),
                name: name.to_owned(),
                kind: EntryKind::File,
                bytes: Some(12),
            },
            target: TransferSource::new(Side::Right, BrowsePath::Local(PathBuf::from("/tmp/b"))),
            source_remote: None,
            target_remote: None,
            options: TransferOptions::default(),
        }
    }

    pub(crate) fn failure_message(&self, reason: &str) -> crate::i18n::Message {
        crate::i18n::Message::TransferFailed(self.file.name.clone(), reason.to_owned())
    }

    pub fn can_retry(&self) -> bool {
        self.source_remote
            .iter()
            .chain(&self.target_remote)
            .all(|remote| !remote.client.is_closed())
    }
    fn affects(&self, id: &str) -> bool {
        self.source_remote
            .iter()
            .chain(&self.target_remote)
            .any(|remote| remote.id == id)
    }
}

pub(crate) struct PendingConflict {
    pub job: TransferJob,
    pub details: TransferConflict,
}

pub(crate) struct ActiveTransfer {
    pub job: TransferJob,
    pub started_at: Instant,
    pub progress: Arc<TransferProgress>,
}

pub(crate) enum TransferStatus {
    Done {
        name: String,
        _expiry: gpui_kit::Task<()>,
    },
    Failed(String),
    Cancelled,
    Skipped,
}

pub(crate) struct FinishedTransfer {
    pub job: TransferJob,
    pub bytes: u64,
    pub total: Option<u64>,
    pub status: TransferStatus,
}

pub(crate) struct SftpUi {
    left: BrowserPane,
    right: BrowserPane,
    pub endpoint_search: Entity<InputState>,
    shortcut_search: [Entity<InputState>; 2],
    pub editing_address: Option<Side>,
    pub active_side: Side,
    pub show_hidden: bool,
    pub transfers: Vec<ActiveTransfer>,
    pub queued: VecDeque<TransferJob>,
    pub finished: VecDeque<FinishedTransfer>,
    pub conflicts: VecDeque<PendingConflict>,
    pub conflict_focus: FocusHandle,
    return_focus: Option<FocusHandle>,
    pub file_operation: Option<FileOperationDialog>,
    pub shortcuts: Vec<SavedSftpShortcut>,
    pub recent: Vec<SavedSftpRecent>,
    pub shortcut_editor: Option<ShortcutEditor>,
    pending_save: Option<gpui_kit::Task<()>>,
    _shortcut_keys: gpui_kit::Subscription,
}

impl SftpUi {
    pub(super) fn new(window: &mut Window, cx: &mut Context<KunTerminalApp>) -> Self {
        let left = cx.new(|cx| InputState::new(window, cx));
        let right = cx.new(|cx| InputState::new(window, cx));
        let search = cx.new(|cx| InputState::new(window, cx));
        crate::i18n::placeholder(&search, "搜索文件端点", window, cx);
        cx.subscribe(&search, |_, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        })
        .detach();
        let shortcut_search = [
            cx.new(|cx| InputState::new(window, cx)),
            cx.new(|cx| InputState::new(window, cx)),
        ];
        for input in &shortcut_search {
            crate::i18n::placeholder(input, "搜索快捷目录", window, cx);
            cx.subscribe(input, |_, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            })
            .detach();
        }
        for (input, side) in [(&left, Side::Left), (&right, Side::Right)] {
            cx.subscribe_in(
                input,
                window,
                move |app, _, event: &InputEvent, window, cx| match event {
                    InputEvent::PressEnter { .. } => {
                        app.handle_sftp_action(SftpAction::Address(side), window, cx)
                    }
                    InputEvent::Blur => {
                        app.handle_sftp_action(SftpAction::CancelAddress(side), window, cx)
                    }
                    _ => {}
                },
            )
            .detach();
        }
        let (shortcuts, recent) = {
            let runtime = cx.global::<DesktopRuntime>();
            (
                runtime.sftp_shortcuts().to_vec(),
                runtime.sftp_recent().to_vec(),
            )
        };
        let owner = window.window_handle().window_id();
        let app = cx.weak_entity();
        let shortcut_keys = cx.intercept_keystrokes(move |event, window, cx| {
            if window.window_handle().window_id() != owner {
                return;
            }
            let key = event.keystroke.key.as_str();
            let mods = event.keystroke.modifiers;
            let shortcut = key.eq_ignore_ascii_case("l")
                && mods
                    == if cfg!(target_os = "macos") {
                        Modifiers::command()
                    } else {
                        Modifiers::control()
                    };
            if !shortcut {
                return;
            }
            let handled = app
                .update(cx, |app, cx| {
                    if app.current_tab != MainTab::Sftp
                        || app.sftp.shortcut_editor.is_some()
                        || app.sftp.file_operation.is_some()
                        || app.sftp.conflict().is_some()
                    {
                        return false;
                    }
                    let side = if app.sftp.can_browse(app.sftp.active_side) {
                        app.sftp.active_side
                    } else {
                        app.sftp.active_side.other()
                    };
                    if !app.sftp.can_browse(side) {
                        return false;
                    }
                    app.handle_sftp_action(SftpAction::EditAddress(side), window, cx);
                    true
                })
                .unwrap_or(false);
            if handled {
                window.prevent_default();
                cx.stop_propagation();
            }
        });
        Self {
            left: BrowserPane::new(left, true),
            right: BrowserPane::new(right, false),
            endpoint_search: search,
            shortcut_search,
            editing_address: None,
            show_hidden: false,
            transfers: Vec::new(),
            queued: VecDeque::new(),
            finished: VecDeque::new(),
            conflicts: VecDeque::new(),
            conflict_focus: cx.focus_handle(),
            return_focus: None,
            file_operation: None,
            active_side: Side::Right,
            shortcuts,
            recent,
            shortcut_editor: None,
            pending_save: None,
            _shortcut_keys: shortcut_keys,
        }
    }

    pub fn pane(&self, side: Side) -> &BrowserPane {
        match side {
            Side::Left => &self.left,
            Side::Right => &self.right,
        }
    }

    pub(super) fn pane_mut(&mut self, side: Side) -> &mut BrowserPane {
        match side {
            Side::Left => &mut self.left,
            Side::Right => &mut self.right,
        }
    }

    pub(crate) fn shortcut_search(&self, side: Side) -> Entity<InputState> {
        match side {
            Side::Left => self.shortcut_search[0].clone(),
            Side::Right => self.shortcut_search[1].clone(),
        }
    }

    fn end_address_edit(&mut self, window: &mut Window, cx: &mut App) {
        let Some(side) = self.editing_address.take() else {
            return;
        };
        let address = &self.pane(side).files.address;
        if address.read(cx).focus_handle(cx).is_focused(window) {
            window.blur(cx);
        }
    }

    pub fn conflict(&self) -> Option<&PendingConflict> {
        self.conflicts.front()
    }

    pub fn can_choose_server(&self, side: Side) -> bool {
        !self.pane(side).connecting && self.file_operation.is_none() && self.conflicts.is_empty()
    }

    pub fn can_browse(&self, side: Side) -> bool {
        let pane = self.pane(side);
        !pane.files.loading && !pane.connecting && (pane.is_local || pane.remote.is_some())
    }

    pub fn can_manage_files(&self, side: Side) -> bool {
        self.can_send_to(side) && self.file_operation.is_none()
    }

    pub fn can_send_to(&self, side: Side) -> bool {
        self.can_browse(side)
            && self.pane(side).files.directory.is_some()
            && self.conflicts.is_empty()
    }

    pub fn can_transfer(&self) -> bool {
        self.can_send_to(Side::Left) && self.can_send_to(Side::Right)
    }

    pub fn has_parent(&self, side: Side) -> bool {
        self.pane(side)
            .files
            .directory
            .as_ref()
            .is_some_and(|directory| match &directory.path {
                BrowsePath::Local(path) => path.parent().is_some(),
                BrowsePath::Remote(path) => path != "/",
            })
    }
}

impl Drop for SftpUi {
    fn drop(&mut self) {
        self.transfers
            .iter()
            .for_each(|transfer| transfer.progress.cancel());
    }
}

impl KunTerminalApp {
    pub(super) fn open_sftp_page(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for side in [Side::Left, Side::Right] {
            let pane = self.sftp.pane(side);
            if self.sftp.can_browse(side) && pane.files.directory.is_none() {
                self.read_file_directory(side, pane.path(), window, cx);
            }
        }
        self.focus_sftp_conflict(window, cx);
    }

    pub(crate) fn handle_sftp_action(
        &mut self,
        action: SftpAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match action {
            SftpAction::OpenTerminal(side, id, path) if self.sftp.can_manage_files(side) => {
                self.open_sftp_terminal(side, &id, path, window, cx);
            }
            SftpAction::ActivatePane(side) => {
                if self.sftp.active_side == side {
                    return;
                }
                self.sftp.active_side = side;
            }
            SftpAction::FavoriteCurrent(side) => self.favorite_sftp_directory(side, window, cx),
            SftpAction::NewShortcut(side) => self.new_sftp_shortcut(side, window, cx),
            SftpAction::EditShortcut(side, id) => self.edit_sftp_shortcut(side, &id, window, cx),
            SftpAction::OpenShortcut(id) => self.open_sftp_shortcut(&id, window, cx),
            SftpAction::UseShortcutPanePath(side) => {
                self.use_pane_path_for_shortcut(side, window, cx)
            }
            SftpAction::SetShortcutScope(scope) => self.set_shortcut_scope(scope, cx),
            SftpAction::ToggleShortcutPinned => self.toggle_shortcut_pinned(cx),
            SftpAction::ToggleShortcutDefault => self.toggle_shortcut_default(cx),
            SftpAction::SaveShortcut => self.save_sftp_shortcut(window, cx),
            SftpAction::CancelShortcut => self.cancel_sftp_shortcut(window, cx),
            SftpAction::DeleteShortcut(id) => self.delete_sftp_shortcut(&id, window, cx),
            SftpAction::Connect(side, id) if self.sftp.can_choose_server(side) => {
                self.handle_connection_action(
                    ConnectionAction::Run(id, SshOperation::Sftp(side)),
                    window,
                    cx,
                );
            }
            SftpAction::Disconnect(side) if self.sftp.can_choose_server(side) => {
                self.sftp.pane_mut(side).reset(false, None);
                self.sftp.end_address_edit(window, cx);
            }
            SftpAction::DismissEndpointFeedback(side) => self.sftp.pane_mut(side).feedback = None,
            SftpAction::LocalHome(side) if self.sftp.can_choose_server(side) => {
                self.sftp.pane_mut(side).reset(true, None);
                self.read_file_directory(side, BrowsePath::Local(local_home()), window, cx);
            }
            SftpAction::EditAddress(side) if self.sftp.can_browse(side) => {
                self.sftp.active_side = side;
                let pane = self.sftp.pane(side);
                let address = pane.files.address.clone();
                let path = pane.path().label();
                self.sftp.editing_address = Some(side);
                cx.focus_view(&address, window);
                address.update(cx, |input, cx| {
                    input.set_value(path, window, cx);
                    input.select_all(window, cx);
                });
            }
            SftpAction::CancelAddress(side) if self.sftp.editing_address == Some(side) => {
                self.sftp.end_address_edit(window, cx);
            }
            SftpAction::Address(side)
                if self.sftp.editing_address == Some(side) && self.sftp.can_browse(side) =>
            {
                let pane = self.sftp.pane(side);
                let text = pane.files.address.read(cx).value();
                let input: &str = text.as_ref();
                let path = match pane.path() {
                    BrowsePath::Local(base) if input == display_local_path(&base) => {
                        BrowsePath::Local(base)
                    }
                    BrowsePath::Local(base) => {
                        let path = PathBuf::from(input);
                        BrowsePath::Local(if let Some(root) = local_drive_root(input.trim()) {
                            root
                        } else if let Ok(suffix) = path.strip_prefix("~") {
                            local_home().join(suffix)
                        } else {
                            base.join(path)
                        })
                    }
                    BrowsePath::Remote(base) => BrowsePath::Remote(
                        if input.is_empty() || input == base.to_string_lossy().as_ref() {
                            base
                        } else if input.starts_with('/') {
                            RemotePath::from(input)
                        } else if let Some(home) = pane.remote.as_ref().map(|remote| &remote.home) {
                            if input == "~" {
                                home.clone()
                            } else if let Some(suffix) = input.strip_prefix("~/") {
                                home.join(suffix)
                            } else {
                                base.join(input)
                            }
                        } else {
                            base.join(input)
                        },
                    ),
                };
                self.sftp.end_address_edit(window, cx);
                self.read_file_directory(side, path, window, cx);
            }
            SftpAction::Parent(side)
                if self.sftp.can_browse(side) && self.sftp.has_parent(side) =>
            {
                let parent = match self.sftp.pane(side).path() {
                    BrowsePath::Local(path) => {
                        path.parent().map(|p| BrowsePath::Local(p.to_path_buf()))
                    }
                    BrowsePath::Remote(path) => Some(BrowsePath::Remote(path.join(".."))),
                };
                if let Some(path) = parent {
                    self.read_file_directory(side, path, window, cx);
                }
            }
            SftpAction::Refresh(side) => {
                let pane = self.sftp.pane(side);
                if pane.files.loading {
                    self.sftp.pane_mut(side).refresh_pending = true;
                } else if self.sftp.can_browse(side) {
                    self.read_file_directory(side, pane.path(), window, cx);
                }
            }
            SftpAction::Open(side, path) if self.sftp.can_browse(side) => {
                self.read_file_directory(side, path, window, cx)
            }
            SftpAction::ToggleHidden => {
                self.sftp.show_hidden = !self.sftp.show_hidden;
                self.sftp.left.files.update_rows(self.sftp.show_hidden);
                self.sftp.right.files.update_rows(self.sftp.show_hidden);
            }
            SftpAction::Sort(side, column) => {
                let show = self.sftp.show_hidden;
                self.sftp.pane_mut(side).files.toggle_sort(column, show);
            }
            SftpAction::Select(source, checked) if self.sftp.can_browse(source.side) => self
                .sftp
                .pane_mut(source.side)
                .files
                .select(source.path, checked),
            SftpAction::SelectForMenu(source) if self.sftp.can_browse(source.side) => {
                let files = &mut self.sftp.pane_mut(source.side).files;
                if !files.selected.contains(&source.path) {
                    files.selected.clear();
                    files.select(source.path, true);
                }
            }
            SftpAction::SelectVisible(side, checked) if self.sftp.can_browse(side) => {
                self.sftp.pane_mut(side).files.select_visible(checked)
            }
            SftpAction::TransferSelected(side) if self.sftp.can_transfer() => {
                let files = self
                    .sftp
                    .pane(side)
                    .files
                    .selected_files(|path| TransferSource::new(side, path.clone()));
                self.enqueue_sftp_files(side.other(), files, window, cx);
            }
            SftpAction::TransferFiles(target, files) if self.sftp.can_send_to(target) => {
                self.enqueue_sftp_files(target, files.iter().cloned(), window, cx)
            }
            SftpAction::FileOperation(operation) => self.open_file_operation(operation, window, cx),
            SftpAction::DeleteSelected(side) => self.preview_selected_deletion(side, window, cx),
            SftpAction::ConfirmFileOperation => self.confirm_file_operation(window, cx),
            SftpAction::CancelFileOperation => self.cancel_file_operation(window, cx),
            SftpAction::ResolveConflict(policy) => self.resolve_sftp_conflict(policy, window, cx),
            SftpAction::RetryTransfer(id) => self.retry_sftp_transfer(id, window, cx),
            SftpAction::CancelTransfer(id) => {
                if let Some(job) = self.sftp.transfers.iter().find(|job| job.job.id == id) {
                    job.progress.cancel();
                }
            }
            SftpAction::CancelQueued(id) => {
                if let Some(index) = self.sftp.queued.iter().position(|job| job.id == id)
                    && let Some(job) = self.sftp.queued.remove(index)
                {
                    self.sftp.finished.push_back(cancelled_transfer(job));
                }
            }
            SftpAction::ClearTransfers => self.sftp.finished.clear(),
            _ => return,
        }
        cx.notify();
    }

    pub(super) fn set_sftp_connection(
        &mut self,
        side: Side,
        profile: Connection,
        client: RemoteClient,
        home: RemotePath,
        directory: Result<Directory<RemotePath>, CoreError>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let home = directory
            .as_ref()
            .map(|dir| dir.path.clone())
            .unwrap_or(home);
        let name = endpoint_name(&profile).to_owned();
        let address = endpoint_address(&profile.username, &profile.host, profile.port);
        let group = profile.group.trim().to_owned();
        let default_path = self
            .default_shortcut_for_connection(&profile)
            .map(|raw| shortcuts::resolve_remote_shortcut_path(&raw, &home));
        let remote = RemoteConnection {
            id: profile.id,
            address,
            name: name.clone(),
            group,
            client: Arc::new(client),
            home,
        };
        let show = self.sftp.show_hidden;
        {
            let pane = self.sftp.pane_mut(side);
            pane.reset(false, Some(Arc::new(remote)));
            if default_path.is_none() {
                pane.files.finish(
                    directory.map(|d| map_dir(d, BrowsePath::Remote)),
                    show,
                    BrowsePath::label,
                    window,
                    cx,
                );
            }
        }
        if let Some(path) = default_path {
            self.read_file_directory(side, BrowsePath::Remote(path), window, cx);
        }
        self.report_sftp_result(true, crate::i18n::Message::Named("已连接到", name), cx);
    }

    pub(super) fn close_sftp_profile(&mut self, id: &str, cx: &mut Context<Self>) {
        for side in [Side::Left, Side::Right] {
            let pane = self.sftp.pane_mut(side);
            if pane.remote.as_ref().is_some_and(|remote| remote.id == id) {
                pane.reset(false, None);
            }
        }
        self.sftp
            .transfers
            .iter()
            .filter(|transfer| transfer.job.affects(id))
            .for_each(|transfer| transfer.progress.cancel());
        let (jobs, queued): (VecDeque<_>, VecDeque<_>) =
            self.sftp.queued.drain(..).partition(|job| job.affects(id));
        let (conflicts, pending): (VecDeque<_>, VecDeque<_>) = self
            .sftp
            .conflicts
            .drain(..)
            .partition(|pending| pending.job.affects(id));
        self.sftp.queued = queued;
        self.sftp.conflicts = pending;
        self.sftp.finished.extend(
            jobs.into_iter()
                .chain(conflicts.into_iter().map(|pending| pending.job))
                .map(cancelled_transfer),
        );
        cx.notify();
    }

    fn read_file_directory(
        &mut self,
        side: Side,
        path: BrowsePath,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let pane = self.sftp.pane_mut(side);
        let client = pane.client();
        let revision = pane.revision;
        pane.files.loading = true;
        pane.files.error = None;
        let work = cx.background_spawn(async move {
            match path {
                BrowsePath::Local(path) => list_local(&path).map(|d| map_dir(d, BrowsePath::Local)),
                BrowsePath::Remote(path) => client
                    .as_ref()
                    .ok_or_else(no_remote)?
                    .list(&path)
                    .map(|d| map_dir(d, BrowsePath::Remote)),
            }
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = work.await;
            let _ = this.update_in(cx, |app, window, cx| {
                let show = app.sftp.show_hidden;
                let pane = app.sftp.pane_mut(side);
                if pane.revision != revision {
                    return;
                }
                if pane
                    .remote
                    .as_ref()
                    .is_some_and(|remote| remote.client.is_closed())
                {
                    let error = result.err().unwrap_or_else(no_remote);
                    pane.reset(false, None);
                    app.report_endpoint_result(side, false, error.to_string().into(), cx);
                } else {
                    pane.files
                        .finish(result, show, BrowsePath::label, window, cx);
                    let recent = if pane.files.error.is_none() {
                        let path = pane.path();
                        Some((
                            pane.is_local,
                            pane.remote
                                .as_ref()
                                .map(|remote| remote.id.clone())
                                .unwrap_or_default(),
                            path.label(),
                        ))
                    } else {
                        None
                    };
                    let refresh = std::mem::take(&mut pane.refresh_pending).then(|| pane.path());
                    if let Some((local, scope_id, path)) = recent {
                        app.remember_sftp_recent(local, scope_id, path, cx);
                    }
                    if let Some(path) = refresh {
                        app.read_file_directory(side, path, window, cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn report_sftp_result(
        &mut self,
        success: bool,
        message: crate::i18n::Message,
        cx: &mut Context<Self>,
    ) {
        self.push_log(if success { "success" } else { "danger" }, message, cx);
    }

    pub(super) fn report_endpoint_result(
        &mut self,
        side: Side,
        success: bool,
        message: crate::i18n::Message,
        cx: &mut Context<Self>,
    ) {
        self.report_sftp_result(success, message.clone(), cx);
        let result = Feedback { success, message };
        self.sftp.pane_mut(side).feedback = Some(Timed::new(result, cx, move |app| {
            app.sftp.pane_mut(side).feedback = None;
        }));
    }
}

fn no_remote() -> CoreError {
    CoreError::File("文件连接已关闭".into())
}

fn cancelled_transfer(job: TransferJob) -> FinishedTransfer {
    FinishedTransfer {
        total: job.file.bytes,
        job,
        bytes: 0,
        status: TransferStatus::Cancelled,
    }
}

fn map_dir<P>(directory: Directory<P>, convert: impl Fn(P) -> BrowsePath) -> Directory<BrowsePath> {
    Directory {
        path: convert(directory.path),
        entries: directory
            .entries
            .into_iter()
            .map(|entry| DirectoryEntry {
                path: convert(entry.path),
                name: entry.name,
                kind: entry.kind,
                bytes: entry.bytes,
                modified: entry.modified,
            })
            .collect(),
    }
}

fn file_endpoint<'a>(
    path: &'a BrowsePath,
    remote: Option<&'a RemoteConnection>,
) -> Result<FileEndpoint<'a>, CoreError> {
    match path {
        BrowsePath::Local(path) => Ok(FileEndpoint::Local(path)),
        BrowsePath::Remote(path) => match remote.ok_or_else(no_remote)?.client.as_ref() {
            RemoteClient::Sftp(ssh) => Ok(FileEndpoint::Sftp(ssh, path)),
            RemoteClient::Ftp(ftp) => Ok(FileEndpoint::Ftp(ftp, path)),
        },
    }
}

pub(crate) fn endpoint_name(profile: &Connection) -> &str {
    let name = profile.name.trim();
    if name.is_empty() {
        profile.host.trim()
    } else {
        name
    }
}

pub(crate) fn endpoint_address(username: &str, host: &str, port: i32) -> String {
    let user = username.trim();
    let host = host.trim();
    let port = if port > 0 { port } else { 22 };
    if host.contains(':') && !host.starts_with('[') {
        format!("{user}@[{host}]:{port}")
    } else {
        format!("{user}@{host}:{port}")
    }
}

/// Normalize a Windows drive-only input (`D:` / `D:\` / `D:/`) to its root.
pub(crate) fn local_drive_root(input: &str) -> Option<PathBuf> {
    let bytes = input.as_bytes();
    if bytes.len() < 2 || !bytes[0].is_ascii_alphabetic() || bytes[1] != b':' {
        return None;
    }
    let rest = &input[2..];
    if !rest.is_empty() && rest != "\\" && rest != "/" {
        return None;
    }
    Some(PathBuf::from(format!(
        "{}:\\",
        bytes[0].to_ascii_uppercase() as char
    )))
}

pub(crate) fn display_local_path(path: &Path) -> String {
    let path = path.to_string_lossy();
    #[cfg(windows)]
    {
        if let Some(unc) = path.strip_prefix(r"\\?\UNC\") {
            return format!(r"\\{unc}");
        }
        if let Some(drive) = path.strip_prefix(r"\\?\") {
            return drive.to_owned();
        }
    }
    path.into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::ai_settings::AiProviders;
    use crate::persistence::DesktopRuntime;
    use gpui_kit::{
        MouseButton, Pixels, Point, TestAppContext, VisualTestContext,
        base::Root,
        point,
        test::{TestEventExt, TestWindowExt},
    };

    fn file_manager<'a>(
        cx: &'a mut TestAppContext,
        dir: &Path,
    ) -> (Entity<KunTerminalApp>, &'a mut VisualTestContext) {
        let store = kun_core::ConfigStore::at(dir.join("config.json"));
        cx.update(|cx| {
            cx.set_global(DesktopRuntime::with_config(store));
            cx.set_global(AiProviders::default());
            gpui_kit::init(cx);
        });
        let mut app = None;
        let (_, cx) = cx.add_window_view(|window, cx| {
            let view = cx.new(|cx| {
                let mut view = KunTerminalApp::new(None, None, window, cx);
                view.current_tab = MainTab::Sftp;
                for side in [Side::Left, Side::Right] {
                    let pane = view.sftp.pane_mut(side);
                    pane.is_local = true;
                    pane.files.directory = Some(Arc::new(Directory {
                        path: BrowsePath::Local("workspace".into()),
                        entries: vec![],
                    }));
                }
                view
            });
            app = Some(view.clone());
            Root::new(view, window, cx)
        });
        cx.update(|window, cx| window.render_frame(cx));
        (app.unwrap(), cx)
    }

    fn click(window: &mut Window, at: Point<Pixels>, cx: &mut App) {
        window.pointer_down(at, MouseButton::Left, cx);
        window.pointer_up(at, MouseButton::Left, cx);
    }

    #[gpui_kit::test]
    fn successful_transfers_expire_independently_after_ten_seconds(cx: &mut TestAppContext) {
        use std::{fs, time::Duration};

        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("destination");
        fs::create_dir(&target).unwrap();
        fs::write(dir.path().join("first"), "one").unwrap();
        fs::write(dir.path().join("second"), "two").unwrap();
        let (app, cx) = file_manager(cx, dir.path());
        let file = |name: &str| TransferFile {
            source: TransferSource::new(Side::Left, BrowsePath::Local(dir.path().join(name))),
            name: name.into(),
            kind: EntryKind::File,
            bytes: None,
        };
        cx.update(|window, cx| {
            app.update(cx, |app, cx| {
                app.sftp.right.files.directory = Some(Arc::new(Directory {
                    path: BrowsePath::Local(target.clone()),
                    entries: vec![],
                }));
                app.enqueue_sftp_files(Side::Right, [file("first"), file("missing")], window, cx);
            })
        });
        cx.run_until_parked();
        cx.executor().advance_clock(Duration::from_secs(4));
        cx.update(|window, cx| {
            app.update(cx, |app, cx| {
                app.enqueue_sftp_files(Side::Right, [file("second")], window, cx);
            })
        });
        cx.run_until_parked();
        cx.executor().advance_clock(Duration::from_millis(5_999));
        cx.run_until_parked();
        cx.update(|_, cx| assert_eq!(app.read(cx).sftp.finished.len(), 3));
        cx.executor().advance_clock(Duration::from_millis(1));
        cx.run_until_parked();
        cx.update(|_, cx| {
            let rows = &app.read(cx).sftp.finished;
            assert_eq!(rows.len(), 2);
            assert!(matches!(rows[0].status, TransferStatus::Failed(_)));
            assert_eq!(rows[1].job.file.name, "second");
        });
        cx.executor().advance_clock(Duration::from_secs(4));
        cx.run_until_parked();
        cx.update(|_, cx| {
            let rows = &app.read(cx).sftp.finished;
            assert_eq!(rows.len(), 1);
            assert!(matches!(rows[0].status, TransferStatus::Failed(_)));
        });
        assert_eq!(fs::read_to_string(target.join("first")).unwrap(), "one");
        assert_eq!(fs::read_to_string(target.join("second")).unwrap(), "two");
    }

    #[gpui_kit::test]
    fn clicking_outside_the_path_editor_cancels_without_navigating(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (app, cx) = file_manager(cx, dir.path());
        for (index, side) in [Side::Left, Side::Right].into_iter().enumerate() {
            cx.update(|window, cx| {
                window.render_frame(cx);
                let crumb = window.find_all("crumb-0")[index].bounds().center();
                let parent = window.find_all("parent")[index].bounds().center();
                let folder = window.find_all("new-folder")[index].bounds().center();
                let blank = point((parent.x + folder.x) / 2., parent.y);
                click(window, crumb, cx);
                assert_eq!(app.read(cx).sftp.editing_address, Some(side));
                window.input("draft", cx);
                click(window, point(blank.x, crumb.y), cx);
                assert_eq!(app.read(cx).sftp.editing_address, Some(side));
                let address = &app.read(cx).sftp.pane(side).files.address;
                assert_eq!(address.read(cx).value().as_ref(), "draft");
                click(window, blank, cx);
            });
            cx.run_until_parked();
            cx.update(|window, cx| {
                let state = &app.read(cx).sftp;
                assert_eq!(state.editing_address, None);
                let address = &state.pane(side).files.address;
                assert!(!address.read(cx).focus_handle(cx).is_focused(window));
                assert_eq!(state.pane(side).path().label(), "workspace");
                assert!(!state.pane(side).files.loading);
            });
        }
    }

    #[gpui_kit::test]
    fn path_editor_switches_sides_and_respects_escape_and_enter(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (app, cx) = file_manager(cx, dir.path());
        let [left, right] = cx.update(|window, cx| {
            let crumbs = window.find_all("crumb-0");
            let positions = [0, 1].map(|i| crumbs[i].bounds().center());
            click(window, positions[0], cx);
            click(window, positions[1], cx);
            positions
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            let state = &app.read(cx).sftp;
            assert_eq!(state.editing_address, Some(Side::Right));
            let focus = state.right.files.address.read(cx).focus_handle(cx);
            assert!(focus.is_focused(window));
            window.press("escape", cx);
            assert_eq!(app.read(cx).sftp.editing_address, None);
            assert!(!focus.is_focused(window));

            click(window, right, cx);
            let folder = window.find_all("new-folder")[1].bounds().center();
            click(window, folder, cx);
            assert!(app.read(cx).sftp.file_operation.is_some());
            assert_eq!(app.read(cx).sftp.editing_address, None);
            window.press("escape", cx);
            click(window, left, cx);
            let address = app.read(cx).sftp.left.files.address.clone();
            address.update(cx, |input, cx| {
                input.set_value(display_local_path(dir.path()), window, cx);
            });
            window.press("enter", cx);
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            let state = &app.read(cx).sftp;
            assert_eq!(state.editing_address, None);
            let address = &state.left.files.address;
            assert!(!address.read(cx).focus_handle(cx).is_focused(window));
            assert!(state.left.path() == BrowsePath::Local(dir.path().canonicalize().unwrap()));
        });
    }

    #[gpui_kit::test]
    fn saving_a_shortcut_persists_it_and_pins_it(cx: &mut TestAppContext) {
        use crate::persistence::SftpScope;
        use std::fs;

        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("workspace");
        fs::create_dir(&target).unwrap();
        let (app, cx) = file_manager(cx, dir.path());
        cx.update(|window, cx| {
            app.update(cx, |app, cx| {
                app.handle_sftp_action(SftpAction::NewShortcut(Side::Left), window, cx);
                let editor = app.sftp.shortcut_editor.as_ref().unwrap();
                editor.name.update(cx, |input, cx| {
                    input.set_value("Deploy target", window, cx);
                });
                editor.local_path.update(cx, |input, cx| {
                    input.set_value(target.to_string_lossy(), window, cx);
                });
                app.handle_sftp_action(SftpAction::ToggleShortcutPinned, window, cx);
                app.handle_sftp_action(SftpAction::SaveShortcut, window, cx);
            });
        });
        cx.update(|_, cx| {
            let state = &app.read(cx).sftp;
            assert!(state.shortcut_editor.is_none());
            assert_eq!(state.shortcuts.len(), 1);
            let saved = &state.shortcuts[0];
            assert_eq!(saved.name, "Deploy target");
            assert_eq!(saved.local_path, display_local_path(&target));
            assert!(saved.remote_path.is_empty());
            assert_eq!(saved.scope, SftpScope::Global);
            assert!(saved.pinned);
            assert_eq!(
                cx.global::<DesktopRuntime>().sftp_shortcuts(),
                state.shortcuts.as_slice()
            );
        });
        cx.executor()
            .advance_clock(std::time::Duration::from_millis(350));
        cx.run_until_parked();
        let layout: serde_json::Value =
            serde_json::from_slice(&fs::read(dir.path().join("layout.json")).unwrap()).unwrap();
        assert_eq!(layout["sftp_shortcuts"][0]["name"], "Deploy target");
        assert_eq!(layout["sftp_shortcuts"][0]["pinned"], true);
    }

    #[gpui_kit::test]
    fn opening_a_shortcut_navigates_and_records_recent_folders(cx: &mut TestAppContext) {
        use crate::persistence::SftpScope;
        use std::fs;

        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("deploy");
        fs::create_dir(&target).unwrap();
        let (app, cx) = file_manager(cx, dir.path());
        cx.update(|window, cx| {
            app.update(cx, |app, cx| {
                app.sftp.shortcuts.push(SavedSftpShortcut {
                    id: "deploy".into(),
                    name: "Deploy".into(),
                    local_path: target.to_string_lossy().into_owned(),
                    scope: SftpScope::Global,
                    pinned: true,
                    ..Default::default()
                });
                app.handle_sftp_action(SftpAction::OpenShortcut("deploy".into()), window, cx);
            });
        });
        cx.run_until_parked();
        let expected = target.canonicalize().unwrap();
        cx.update(|_, cx| {
            let state = &app.read(cx).sftp;
            assert_eq!(state.left.path(), BrowsePath::Local(expected.clone()));
            assert_eq!(state.recent[0].path, display_local_path(&expected));
            assert!(state.recent[0].local);
        });
    }

    #[gpui_kit::test]
    fn cmd_l_opens_the_active_pane_path_editor(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (app, cx) = file_manager(cx, dir.path());
        cx.update(|window, cx| {
            window.render_frame(cx);
            window.press(
                if cfg!(target_os = "macos") {
                    "cmd-l"
                } else {
                    "ctrl-l"
                },
                cx,
            );
        });
        cx.update(|_, cx| {
            assert_eq!(app.read(cx).sftp.editing_address, Some(Side::Right));
        });
    }

    #[gpui_kit::test]
    fn shortcut_menu_lists_and_opens_saved_folders(cx: &mut TestAppContext) {
        use crate::persistence::SftpScope;
        use std::fs;

        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("deploy");
        fs::create_dir(&target).unwrap();
        let (app, cx) = file_manager(cx, dir.path());
        cx.update(|window, cx| {
            app.update(cx, |app, _| {
                app.sftp.shortcuts.push(SavedSftpShortcut {
                    id: "deploy".into(),
                    name: "Deploy".into(),
                    local_path: target.to_string_lossy().into_owned(),
                    scope: SftpScope::Global,
                    pinned: true,
                    ..Default::default()
                });
            });
            window.render_frame(cx);
            assert!(!window.find_all("pinned-shortcut-deploy").is_empty());
            let trigger = window.find("sftp-shortcut-trigger-left").bounds().center();
            click(window, trigger, cx);
            window.render_frame(cx);
            assert_eq!(window.find_all("shortcut-item-deploy").len(), 1);
            let item = window.find("shortcut-item-deploy").bounds().center();
            click(window, item, cx);
        });
        cx.run_until_parked();
        let expected = target.canonicalize().unwrap();
        cx.update(|_, cx| {
            assert_eq!(app.read(cx).sftp.left.path(), BrowsePath::Local(expected));
        });
    }

    #[gpui_kit::test]
    fn clicking_the_star_opens_the_shortcut_editor(cx: &mut TestAppContext) {
        use std::fs;

        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("workspace");
        fs::create_dir(&target).unwrap();
        let (app, cx) = file_manager(cx, dir.path());
        cx.update(|window, cx| {
            window.render_frame(cx);
            let star = window.find("sftp-favorite-left").bounds().center();
            click(window, star, cx);
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.render_frame(cx);
            assert!(app.read(cx).sftp.shortcut_editor.is_some());
            assert_eq!(window.find_all("shortcut-editor-close").len(), 1);
            assert_eq!(window.find_all("shortcut-save").len(), 1);
        });
    }

    #[test]
    fn drive_only_input_maps_to_root() {
        assert_eq!(local_drive_root("D:"), Some(PathBuf::from(r"D:\")));
        assert_eq!(local_drive_root("d:/"), Some(PathBuf::from(r"D:\")));
        assert_eq!(local_drive_root(r"C:\Users"), None);
        assert_eq!(local_drive_root("notes"), None);
    }
}
