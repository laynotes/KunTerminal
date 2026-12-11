mod transfer_queue;

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::{
    App, AppContext, Context, Entity, FocusHandle, ScrollStrategy, UniformListScrollHandle, Window,
};
use kun_core::CoreError;
use kun_core::sftp::{
    ConflictPolicy, Directory, EntryKind, RemotePath, SftpConnection, TransferConflict,
    TransferOptions, TransferProgress, list_local, local_home,
};
use kun_proto::Connection;

use super::connections::{ConnectionAction, SshOperation};
use super::{Feedback, KunTerminalApp, MainTab};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Side {
    Local,
    Remote,
}

#[derive(Clone)]
pub(crate) enum TransferSource {
    Local(PathBuf),
    Remote(RemotePath),
}

impl TransferSource {
    pub fn side(&self) -> Side {
        match self {
            Self::Local(_) => Side::Local,
            Self::Remote(_) => Side::Remote,
        }
    }

    fn verb(&self) -> &'static str {
        match self {
            Self::Local(_) => "上传",
            Self::Remote(_) => "下载",
        }
    }
}

#[derive(Clone)]
pub(crate) struct TransferFile {
    pub source: TransferSource,
    pub name: String,
    pub bytes: Option<u64>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum SortColumn {
    Size,
    Modified,
}

#[derive(Clone)]
pub(crate) enum SftpAction {
    Connect(String),
    Disconnect,
    DismissEndpointFeedback,
    LocalHome,
    Address(Side),
    EditAddress(Side),
    CancelAddress(Side),
    Parent(Side),
    Refresh(Side),
    OpenLocal(PathBuf),
    OpenRemote(RemotePath),
    ToggleHidden,
    Sort(Side, SortColumn),
    Select(TransferSource, bool),
    TransferSelected(Side),
    TransferFiles(Arc<[TransferFile]>),
    ResolveConflict(Option<ConflictPolicy>),
    RetryTransfer(usize),
    CancelTransfer,
    CancelQueued(usize),
    ClearTransfers,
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
                bytes: entry.bytes,
            })
            .collect()
    }
}

pub(crate) struct RemoteConnection {
    identity: RemoteIdentity,
    pub name: String,
    client: Arc<SftpConnection>,
    home: RemotePath,
}

impl RemoteConnection {
    pub fn id(&self) -> &str {
        &self.identity.id
    }

    pub fn address(&self) -> String {
        let identity = &self.identity;
        endpoint_address(&identity.username, &identity.host, identity.port)
    }
}

#[derive(Clone, PartialEq, Eq)]
struct RemoteIdentity {
    id: String,
    host: String,
    port: i32,
    username: String,
}

#[derive(Clone)]
enum TransferTarget {
    Local(PathBuf),
    Remote(RemotePath),
}

#[derive(Clone)]
pub(crate) struct TransferJob {
    pub file: TransferFile,
    target: TransferTarget,
    endpoint: RemoteIdentity,
    options: TransferOptions,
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
    Done { name: String },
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
    pub local: FilePane<PathBuf>,
    pub remote: FilePane<RemotePath>,
    pub connection: Option<RemoteConnection>,
    pub connecting: bool,
    pub endpoint_search: Entity<InputState>,
    pub editing_address: Option<Side>,
    pub show_hidden: bool,
    pub transfer: Option<ActiveTransfer>,
    pub queued: VecDeque<TransferJob>,
    pub finished: VecDeque<FinishedTransfer>,
    pub conflict: Option<PendingConflict>,
    pub conflict_focus: FocusHandle,
    return_focus: Option<FocusHandle>,
    pub feedback: Option<Feedback>,
}

impl SftpUi {
    pub(super) fn new(window: &mut Window, cx: &mut Context<KunTerminalApp>) -> Self {
        let local = cx.new(|cx| InputState::new(window, cx).placeholder("本地路径"));
        let remote = cx.new(|cx| InputState::new(window, cx).placeholder("远端路径"));
        let endpoint_search =
            cx.new(|cx| InputState::new(window, cx).placeholder("搜索 IP、别名、用户名..."));
        cx.subscribe(&endpoint_search, |_, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        })
        .detach();
        for (input, side) in [(&local, Side::Local), (&remote, Side::Remote)] {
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

        Self {
            local: FilePane::new(local),
            remote: FilePane::new(remote),
            connection: None,
            connecting: false,
            endpoint_search,
            editing_address: None,
            show_hidden: false,
            transfer: None,
            queued: VecDeque::new(),
            finished: VecDeque::new(),
            conflict: None,
            conflict_focus: cx.focus_handle(),
            return_focus: None,
            feedback: None,
        }
    }

    pub fn can_choose_server(&self) -> bool {
        !self.connecting
            && !self.remote.loading
            && self.transfer.is_none()
            && self.conflict.is_none()
            && self.queued.is_empty()
    }

    pub fn can_browse(&self, side: Side) -> bool {
        match side {
            Side::Local => !self.local.loading,
            Side::Remote => self.connection.is_some() && !self.remote.loading && !self.connecting,
        }
    }

    pub fn can_transfer(&self) -> bool {
        self.can_browse(Side::Local)
            && self.can_browse(Side::Remote)
            && self.local.directory.is_some()
            && self.remote.directory.is_some()
            && self.conflict.is_none()
    }

    pub fn can_retry(&self, transfer: &FinishedTransfer) -> bool {
        self.conflict.is_none()
            && !self.connecting
            && self
                .connection
                .as_ref()
                .is_some_and(|remote| remote.identity == transfer.job.endpoint)
    }

    pub fn has_parent(&self, side: Side) -> bool {
        match side {
            Side::Local => self
                .local
                .directory
                .as_ref()
                .is_some_and(|dir| dir.path.parent().is_some()),
            Side::Remote => self
                .remote
                .directory
                .as_ref()
                .is_some_and(|dir| dir.path != "/"),
        }
    }

    fn address(&self, side: Side) -> &Entity<InputState> {
        match side {
            Side::Local => &self.local.address,
            Side::Remote => &self.remote.address,
        }
    }

    fn address_text(&self, side: Side) -> String {
        match side {
            Side::Local => display_local_path(&self.local_path()),
            Side::Remote => self.remote_path().to_string(),
        }
    }

    pub fn local_path(&self) -> PathBuf {
        self.local
            .directory
            .as_ref()
            .map(|dir| dir.path.clone())
            .unwrap_or_else(local_home)
    }

    pub fn remote_path(&self) -> RemotePath {
        self.remote
            .directory
            .as_ref()
            .map(|dir| dir.path.clone())
            .or_else(|| self.connection.as_ref().map(|conn| conn.home.clone()))
            .unwrap_or_else(|| RemotePath::from("/"))
    }

    fn cancel_transfer(&self) {
        if let Some(transfer) = &self.transfer {
            transfer.progress.cancel();
        }
    }
}

impl Drop for SftpUi {
    fn drop(&mut self) {
        self.cancel_transfer();
    }
}

impl KunTerminalApp {
    pub(super) fn open_sftp_page(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.sftp.local.directory.is_none() && self.sftp.can_browse(Side::Local) {
            self.read_local_directory(local_home(), window, cx);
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
            SftpAction::Connect(id) if self.sftp.can_choose_server() => {
                self.handle_connection_action(
                    ConnectionAction::Run(id, SshOperation::Sftp),
                    window,
                    cx,
                );
            }
            SftpAction::Disconnect if !self.sftp.connecting => {
                if let Some(connection) = &self.sftp.connection {
                    let name = connection.name.clone();
                    self.close_sftp(cx);
                    self.report_sftp_result(true, format!("已断开「{name}」的 SFTP 连接"), cx);
                }
            }
            SftpAction::DismissEndpointFeedback => self.sftp.feedback = None,
            SftpAction::LocalHome if self.sftp.can_browse(Side::Local) => {
                self.read_local_directory(local_home(), window, cx);
            }
            SftpAction::EditAddress(side) if self.sftp.can_browse(side) => {
                let address = self.sftp.address(side).clone();
                let value = self.sftp.address_text(side);
                self.sftp.editing_address = Some(side);
                cx.focus_view(&address, window);
                address.update(cx, |input, cx| {
                    input.set_value(value, window, cx);
                    input.select_all(window, cx);
                });
            }
            SftpAction::CancelAddress(side) if self.sftp.editing_address == Some(side) => {
                self.sftp.editing_address = None;
            }
            SftpAction::Address(side)
                if self.sftp.editing_address == Some(side) && self.sftp.can_browse(side) =>
            {
                let value = self.sftp.address(side).read(cx).value();
                match side {
                    Side::Local => {
                        let base = self.sftp.local_path();
                        let text: &str = value.as_ref();
                        let input = PathBuf::from(text);
                        let path = if text == display_local_path(&base) {
                            base
                        } else if let Ok(suffix) = input.strip_prefix("~") {
                            local_home().join(suffix)
                        } else {
                            base.join(input)
                        };
                        self.read_local_directory(path, window, cx);
                    }
                    Side::Remote => {
                        let input: &str = value.as_ref();
                        let base = self.sftp.remote_path();
                        if let Some(connection) = &self.sftp.connection {
                            let path =
                                if input.is_empty() || input == base.to_string_lossy().as_ref() {
                                    base
                                } else if input.starts_with('/') {
                                    RemotePath::from(input)
                                } else if input == "~" {
                                    connection.home.clone()
                                } else if let Some(suffix) = input.strip_prefix("~/") {
                                    connection.home.join(suffix)
                                } else {
                                    base.join(input)
                                };
                            self.read_remote_directory(path, window, cx);
                        }
                    }
                }
            }
            SftpAction::Parent(side)
                if self.sftp.can_browse(side) && self.sftp.has_parent(side) =>
            {
                match side {
                    Side::Local => {
                        if let Some(parent) = self.sftp.local_path().parent() {
                            self.read_local_directory(parent.to_path_buf(), window, cx);
                        }
                    }
                    Side::Remote => {
                        self.read_remote_directory(self.sftp.remote_path().join(".."), window, cx)
                    }
                }
            }
            SftpAction::Refresh(side) if self.sftp.can_browse(side) => match side {
                Side::Local => self.read_local_directory(self.sftp.local_path(), window, cx),
                Side::Remote => self.read_remote_directory(self.sftp.remote_path(), window, cx),
            },
            SftpAction::OpenLocal(path) if self.sftp.can_browse(Side::Local) => {
                self.read_local_directory(path, window, cx);
            }
            SftpAction::OpenRemote(path) if self.sftp.can_browse(Side::Remote) => {
                self.read_remote_directory(path, window, cx);
            }
            SftpAction::ToggleHidden => {
                self.sftp.show_hidden = !self.sftp.show_hidden;
                self.sftp.local.update_rows(self.sftp.show_hidden);
                self.sftp.remote.update_rows(self.sftp.show_hidden);
            }
            SftpAction::Sort(side, column) => match side {
                Side::Local => self.sftp.local.toggle_sort(column, self.sftp.show_hidden),
                Side::Remote => self.sftp.remote.toggle_sort(column, self.sftp.show_hidden),
            },
            SftpAction::Select(source, checked) if self.sftp.can_browse(source.side()) => {
                match source {
                    TransferSource::Local(path) => self.sftp.local.select(path, checked),
                    TransferSource::Remote(path) => self.sftp.remote.select(path, checked),
                }
            }
            SftpAction::TransferSelected(side) if self.sftp.can_transfer() => {
                let files = match side {
                    Side::Local => self
                        .sftp
                        .local
                        .selected_files(|path| TransferSource::Local(path.clone())),
                    Side::Remote => self
                        .sftp
                        .remote
                        .selected_files(|path| TransferSource::Remote(path.clone())),
                };
                self.enqueue_sftp_files(files, window, cx);
            }
            SftpAction::TransferFiles(files) if self.sftp.can_transfer() => {
                self.enqueue_sftp_files(files.iter().cloned(), window, cx);
            }
            SftpAction::ResolveConflict(policy) => self.resolve_sftp_conflict(policy, window, cx),
            SftpAction::RetryTransfer(index) => self.retry_sftp_transfer(index, window, cx),
            SftpAction::CancelTransfer => self.sftp.cancel_transfer(),
            SftpAction::CancelQueued(index) => {
                if let Some(job) = self.sftp.queued.remove(index) {
                    self.sftp.finished.push_back(FinishedTransfer {
                        total: job.file.bytes,
                        job,
                        bytes: 0,
                        status: TransferStatus::Cancelled,
                    });
                }
            }
            SftpAction::ClearTransfers => self.sftp.finished.clear(),
            _ => return,
        }
        cx.notify();
    }

    pub(super) fn set_sftp_connection(
        &mut self,
        profile: Connection,
        client: SftpConnection,
        directory: Result<Directory<RemotePath>, CoreError>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let home = directory
            .as_ref()
            .map(|dir| dir.path.clone())
            .unwrap_or_else(|_| RemotePath::from("."));
        let name = endpoint_name(&profile).to_owned();
        self.sftp.connection = Some(RemoteConnection {
            identity: RemoteIdentity {
                id: profile.id,
                host: profile.host,
                port: profile.port,
                username: profile.username,
            },
            name: name.clone(),
            client: Arc::new(client),
            home,
        });
        self.sftp.remote.directory = None;
        self.sftp.remote.update_rows(self.sftp.show_hidden);
        self.sftp.remote.finish(
            directory,
            self.sftp.show_hidden,
            |path| path.to_string(),
            window,
            cx,
        );
        self.report_sftp_result(true, format!("SFTP 已连接到「{name}」"), cx);
    }

    pub(super) fn close_sftp_profile(&mut self, id: &str, cx: &mut Context<Self>) {
        if self
            .sftp
            .connection
            .as_ref()
            .is_some_and(|conn| conn.id() == id)
        {
            self.close_sftp(cx);
        }
    }

    fn close_sftp(&mut self, cx: &mut Context<Self>) {
        self.sftp.cancel_transfer();
        if let Some(conflict) = self.sftp.conflict.take() {
            self.sftp.queued.push_front(conflict.job);
        }
        self.sftp.return_focus = None;
        self.sftp
            .finished
            .extend(self.sftp.queued.drain(..).map(|job| FinishedTransfer {
                total: job.file.bytes,
                job,
                bytes: 0,
                status: TransferStatus::Cancelled,
            }));
        self.sftp.connection = None;
        self.sftp.feedback = None;
        self.sftp.remote.directory = None;
        self.sftp.remote.update_rows(self.sftp.show_hidden);
        self.sftp.remote.loading = false;
        self.sftp.remote.error = None;
        if self.sftp.editing_address == Some(Side::Remote) {
            self.sftp.editing_address = None;
        }
        cx.notify();
    }

    fn read_local_directory(&mut self, path: PathBuf, window: &Window, cx: &mut Context<Self>) {
        if self.sftp.editing_address == Some(Side::Local) {
            self.sftp.editing_address = None;
        }
        self.sftp.local.loading = true;
        self.sftp.local.error = None;
        let work = cx.background_spawn(async move { list_local(&path) });
        cx.spawn_in(window, async move |this, cx| {
            let result = work.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.sftp.local.finish(
                    result,
                    this.sftp.show_hidden,
                    |path| display_local_path(path),
                    window,
                    cx,
                );
                cx.notify();
            });
        })
        .detach();
    }

    fn read_remote_directory(&mut self, path: RemotePath, window: &Window, cx: &mut Context<Self>) {
        let Some(connection) = &self.sftp.connection else {
            return;
        };
        let client = connection.client.clone();
        let worker = client.clone();
        if self.sftp.editing_address == Some(Side::Remote) {
            self.sftp.editing_address = None;
        }
        self.sftp.remote.loading = true;
        self.sftp.remote.error = None;
        let work = cx.background_spawn(async move { worker.list(&path) });
        cx.spawn_in(window, async move |this, cx| {
            let result = work.await;
            let _ = this.update_in(cx, |this, window, cx| {
                if !this.has_sftp_client(&client) {
                    return;
                }
                if client.is_closed() {
                    this.close_sftp(cx);
                    this.sftp.remote.error = Some(
                        result
                            .err()
                            .map_or_else(|| "SFTP 连接已关闭".into(), |err| err.to_string()),
                    );
                } else {
                    this.sftp.remote.finish(
                        result,
                        this.sftp.show_hidden,
                        |path| path.to_string(),
                        window,
                        cx,
                    );
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn has_sftp_client(&self, client: &Arc<SftpConnection>) -> bool {
        self.sftp
            .connection
            .as_ref()
            .is_some_and(|conn| Arc::ptr_eq(&conn.client, client))
    }

    pub(super) fn report_sftp_result(
        &mut self,
        success: bool,
        message: String,
        cx: &mut Context<Self>,
    ) {
        self.push_log(if success { "success" } else { "danger" }, &message, cx);
        self.sftp.feedback = Some(Feedback { success, message });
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
