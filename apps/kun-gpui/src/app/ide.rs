mod ai;
#[cfg(test)]
mod ai_tests;
mod identity;

pub(crate) use ai::{IdeAiSource, IdeQuestion};

use crate::feedback::Timed;
use std::sync::Arc;

use crate::i18n::tr;
use gpui_kit::component::WindowExt;
use gpui_kit::component::input::{EditorState, InputEvent, InputState, Position};
use gpui_kit::{
    App, AppContext, ClipboardItem, Context, Entity, FocusHandle, ScrollHandle,
    UniformListScrollHandle, Window,
};
use kun_core::CoreError;
use kun_core::ai::SwitchActionInfo;
use kun_core::sftp::{Directory, RemoteFileLookup, RemotePath, SftpConnection};
use kun_proto::{Connection, CustomCommand, SessionInfo};
use kun_terminal::{PtyEvent, TerminalTransport};

use super::connections::ConnectedProfiles;
use super::{Feedback, KunTerminalApp};
use crate::terminal_view::{AfterInject, TerminalSessionStatus, TerminalView};
use identity::FileIdentity;

#[derive(Clone)]
pub(crate) enum IdeAction {
    Connect(String),
    Toggle(RemotePath),
    Open(RemotePath, String),
    Focus(RemotePath),
    Close(RemotePath),
    CloseOthers(RemotePath),
    CloseAll,
    Reload(RemotePath),
    Browse(RemotePath),
    Refresh(RemotePath),
    CopyPath(RemotePath),
    Save,
    SwitchFiles(String, Option<SwitchActionInfo>),
    SwitchTerminal(String, SwitchActionInfo),
    SyncDirectory(String),
    Terminal,
    CloseTerminal,
    ToggleExplorer,
    ResizeExplorer(f32),
    ToggleAi,
    AskAi(IdeAiSource, IdeQuestion),
    ResizeAi(f32),
    ResizeTerminal(f32),
    Prompt(IdePromptKind),
    TogglePreview(RemotePath),
    Apply,
    Cancel,
}

#[derive(Clone)]
pub(crate) enum IdePromptKind {
    NewFile(RemotePath),
    NewFolder(RemotePath),
    Rename(RemotePath, String),
    Delete(RemotePath, String),
    Navigate,
    User,
}

pub(crate) struct IdeFolder {
    pub directory: Directory<RemotePath>,
    pub open: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum IdeDocumentKind {
    Text,
    Markdown,
    Image,
}

enum Opened {
    Text(String),
    Image(Option<crate::views::ide::IdeImage>),
}

pub(crate) struct IdeDocument {
    pub path: RemotePath,
    pub name: String,
    pub kind: IdeDocumentKind,
    /// Text documents only; image previews carry no editor.
    pub editor: Option<Entity<EditorState>>,
    saved: String,
    pub saving: bool,
    /// Markdown documents start in rendered preview; toggle switches to source.
    pub preview: bool,
    pub image: Option<Arc<crate::views::ide::IdeImage>>,
    /// Rendered preview read-only state (for selection/copy/context menu).
    pub preview_text: Option<Entity<gpui_kit::component::text::TextViewState>>,
}

impl IdeDocument {
    pub fn dirty(&self, cx: &App) -> bool {
        self.editor
            .as_ref()
            .is_some_and(|editor| editor.read(cx).value().as_ref() != self.saved)
    }
}

pub(crate) struct IdePrompt {
    pub kind: IdePromptKind,
    pub input: Option<Entity<InputState>>,
    pub password: Option<Entity<InputState>>,
    pub focus: FocusHandle,
    return_focus: Option<FocusHandle>,
}

#[derive(Default)]
pub(crate) struct IdeState {
    pub profile: Option<Connection>,
    client: Option<Arc<SftpConnection>>,
    pub user: String,
    pub file_switch: Option<SwitchActionInfo>,
    pub root: Option<RemotePath>,
    pub folders: Vec<IdeFolder>,
    pub documents: Vec<IdeDocument>,
    pub active: Option<RemotePath>,
    pub tab_scroll: ScrollHandle,
    pub tree_scroll: UniformListScrollHandle,
    pub terminal: Option<Entity<TerminalView>>,
    pub busy: bool,
    pub loading: Vec<RemotePath>,
    pub message: Option<Timed<Feedback>>,
    pub prompt: Option<IdePrompt>,
    pub host_search: Option<Entity<InputState>>,
    pub layout: IdeLayout,
    home: Option<String>,
    pub(super) pending_open: Option<PendingIdeOpen>,
    pub(super) pending_terminal_open: Option<PendingIdeOpen>,
    pending_directory: Option<RemotePath>,
    pending_ai_writes: Vec<RemotePath>,
    ai_refresh_observer: Option<gpui_kit::Subscription>,
}

pub(super) struct PendingIdeOpen {
    connection_id: String,
    path: String,
    cwd: Option<String>,
    line: Option<u32>,
    column: Option<u32>,
    terminal_user: String,
}

enum TerminalPathFail {
    Missing,
    Denied(RemotePath),
    Unavailable,
}

#[derive(Clone, Copy)]
pub(crate) struct IdeLayout {
    pub explorer_collapsed: bool,
    pub terminal_collapsed: bool,
    pub explorer_width: f32,
    pub terminal_height: f32,
    pub ai_collapsed: bool,
    pub ai_width: f32,
}

impl Default for IdeLayout {
    fn default() -> Self {
        Self {
            explorer_collapsed: false,
            terminal_collapsed: true,
            explorer_width: 260.0,
            terminal_height: 250.0,
            ai_collapsed: true,
            ai_width: 400.,
        }
    }
}

impl IdeState {
    pub fn new(
        panels: crate::persistence::PanelWidths,
        window: &mut Window,
        cx: &mut Context<KunTerminalApp>,
    ) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx));
        crate::i18n::placeholder(&search, "搜索服务器…", window, cx);
        cx.subscribe(&search, |_, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        })
        .detach();
        Self {
            host_search: Some(search),
            layout: IdeLayout {
                ai_collapsed: panels.ide_ai_collapsed,
                ai_width: panels.ide_ai_width,
                ..Default::default()
            },
            ..Self::default()
        }
    }

    pub(super) fn feedback(
        &mut self,
        success: bool,
        message: impl Into<crate::i18n::Message>,
        cx: &mut Context<KunTerminalApp>,
    ) {
        let result = Feedback {
            success,
            message: message.into(),
        };
        self.message = Some(Timed::new(result, cx, |app| app.ide.message = None));
    }

    fn reveal_active_tab(&self) {
        if let Some(index) = self
            .documents
            .iter()
            .position(|doc| Some(&doc.path) == self.active.as_ref())
        {
            self.tab_scroll.scroll_to_item(index);
        }
    }
}

impl KunTerminalApp {
    pub(crate) fn handle_ide_action(
        &mut self,
        action: IdeAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match action {
            IdeAction::Connect(id) if !self.ide.busy => {
                if self
                    .ide
                    .profile
                    .as_ref()
                    .is_some_and(|profile| profile.id == id)
                {
                    return;
                }
                if self.ide.documents.iter().any(|doc| doc.dirty(cx)) {
                    let target = self.saved_connection(&id);
                    let answer = crate::views::confirm::Confirm::new(
                        gpui_kit::assets::IconName::Server,
                        tr("切换主机？"),
                        tr("切换后会关闭当前文件，未保存的修改将丢弃。"),
                        tr("切换"),
                    )
                    .panel(target.map_or_else(|| id.clone(), |c| format!("{} · {}", c.name, c.host)))
                    .production(target.is_some_and(|c| c.marks.production))
                    .danger()
                    .open(window, cx);
                    cx.spawn_in(window, async move |this, cx| {
                        if answer.await.ok() == Some(true) {
                            let _ = this.update_in(cx, |app, window, cx| {
                                app.begin_ide_request(&id, false, window, cx)
                            });
                        }
                    })
                    .detach();
                } else {
                    self.begin_ide_request(&id, false, window, cx);
                }
            }
            IdeAction::Toggle(path) if !self.ide.busy => {
                if let Some(folder) = self
                    .ide
                    .folders
                    .iter_mut()
                    .find(|folder| folder.directory.path == path)
                {
                    folder.open = !folder.open;
                } else {
                    self.read_ide_folder(path, false, window, cx);
                }
            }
            IdeAction::Open(path, name) if !self.ide.busy => {
                self.open_ide_document(path, name, None, None, window, cx)
            }
            IdeAction::Focus(path) => {
                if let Some(doc) = self.ide.documents.iter().find(|doc| doc.path == path) {
                    if !(doc.kind == IdeDocumentKind::Markdown && doc.preview)
                        && let Some(editor) = doc.editor.as_ref()
                    {
                        cx.focus_view(editor, window);
                    }
                    self.ide.active = Some(path);
                    self.ide.reveal_active_tab();
                }
            }
            IdeAction::Close(path) => self.close_ide_documents(vec![path], window, cx),
            IdeAction::CloseOthers(path) => {
                let paths = self
                    .ide
                    .documents
                    .iter()
                    .filter(|doc| doc.path != path)
                    .map(|doc| doc.path.clone())
                    .collect();
                self.close_ide_documents(paths, window, cx);
            }
            IdeAction::CloseAll => {
                let paths = self
                    .ide
                    .documents
                    .iter()
                    .map(|doc| doc.path.clone())
                    .collect();
                self.close_ide_documents(paths, window, cx);
            }
            IdeAction::Reload(path) if !self.ide.busy => {
                self.confirm_reload_ide_document(path, window, cx)
            }
            IdeAction::Browse(path) if !self.ide.busy => {
                self.read_ide_folder(path, true, window, cx)
            }
            IdeAction::Refresh(path) if !self.ide.busy => {
                self.read_ide_folder(path, false, window, cx)
            }
            IdeAction::CopyPath(path) => {
                cx.write_to_clipboard(ClipboardItem::new_string(path.to_string()))
            }
            IdeAction::Save if !self.ide.busy && self.ide.prompt.is_none() => {
                self.save_ide_document(window, cx)
            }
            IdeAction::ToggleExplorer => {
                self.ide.layout.explorer_collapsed = !self.ide.layout.explorer_collapsed;
                self.ide.reveal_active_tab();
            }
            IdeAction::AskAi(source, question) if !self.ide.busy && self.ide.prompt.is_none() => {
                self.ask_ide_ai(source, question, window, cx);
            }
            IdeAction::ToggleAi => {
                self.ide.layout.ai_collapsed = !self.ide.layout.ai_collapsed;
                if self.ide.layout.ai_collapsed {
                    if let Some(doc) = self
                        .ide
                        .documents
                        .iter()
                        .find(|doc| self.ide.active.as_ref() == Some(&doc.path))
                    {
                        if let Some(editor) = doc.editor.as_ref() {
                            cx.focus_view(editor, window);
                        }
                    } else {
                        window.focus(&self.root_focus, cx);
                    }
                } else {
                    let panel = self.terminal_workspace.read(cx).ai_panel.clone();
                    panel.update(cx, |panel, cx| panel.open_ai_panel(window, cx));
                }
                self.ide.reveal_active_tab();
                self.record_layout(cx);
            }
            IdeAction::ResizeAi(width) => {
                self.ide.layout.ai_width = width;
                self.ide.reveal_active_tab();
                self.record_layout(cx);
            }
            IdeAction::ResizeExplorer(width) => {
                self.ide.layout.explorer_width = width;
                self.ide.reveal_active_tab();
            }
            IdeAction::ResizeTerminal(height) => self.ide.layout.terminal_height = height,
            IdeAction::Terminal => {
                if let Some(terminal) = &self.ide.terminal
                    && terminal.read(cx).status == TerminalSessionStatus::Active
                {
                    self.ide.layout.terminal_collapsed = !self.ide.layout.terminal_collapsed;
                    if !self.ide.layout.terminal_collapsed {
                        let focus = terminal.read(cx).focus_handle.clone();
                        window.focus(&focus, cx);
                    }
                } else if !self.ide.busy
                    && let Some(id) = self.ide.profile.as_ref().map(|profile| profile.id.clone())
                {
                    self.begin_ide_request(&id, true, window, cx);
                }
            }
            IdeAction::SwitchFiles(host, action) if !self.ide.busy => {
                if self.ide.profile.as_ref().is_some_and(|p| p.id == host) {
                    self.switch_file_identity(
                        action.map_or(FileIdentity::Login, FileIdentity::Saved),
                        window,
                        cx,
                    );
                }
            }
            IdeAction::SwitchTerminal(session, action) if !self.ide.busy => {
                self.sync_ide_terminal(&session, Some(action), window, cx);
            }
            IdeAction::SyncDirectory(session) if !self.ide.busy => {
                self.sync_ide_terminal(&session, None, window, cx);
            }
            IdeAction::CloseTerminal => {
                if let Some(terminal) = self.ide.terminal.take() {
                    let _ = self.backend.close_session(&terminal.read(cx).session_id);
                    ConnectedProfiles::refresh(cx);
                }
                self.ide.layout.terminal_collapsed = true;
            }
            IdeAction::Prompt(kind) if !self.ide.busy && self.ide.client.is_some() => {
                self.ide_prompt(kind, window, cx)
            }
            IdeAction::TogglePreview(path) => {
                if let Some(doc) = self.ide.documents.iter_mut().find(|doc| doc.path == path) {
                    if doc.kind == IdeDocumentKind::Markdown {
                        doc.preview = !doc.preview;
                        if !doc.preview {
                            if let Some(editor) = doc.editor.as_ref() {
                                cx.focus_view(editor, window);
                            }
                        }
                    }
                }
            }
            IdeAction::Apply if !self.ide.busy => self.apply_ide_prompt(window, cx),
            IdeAction::Cancel if !self.ide.busy => {
                self.ide.pending_terminal_open = None;
                self.dismiss_ide_prompt(window, cx);
            }
            _ => return,
        }
        cx.notify();
    }

    pub(super) fn set_ide_connection(
        &mut self,
        profile: Connection,
        client: SftpConnection,
        directory: Directory<RemotePath>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let pending_open = self
            .ide
            .pending_open
            .take()
            .filter(|pending| pending.connection_id == profile.id);
        for doc in &self.ide.documents {
            if let Some(image) = doc.image.as_ref() {
                cx.drop_image(image.image.clone(), Some(window));
            }
        }
        let home = directory.path.to_str().ok().map(str::to_owned);
        if let Some(terminal) = self.ide.terminal.take() {
            let _ = self.backend.close_session(&terminal.read(cx).session_id);
            ConnectedProfiles::refresh(cx);
        }
        self.ide = IdeState {
            user: profile.username.clone(),
            profile: Some(profile),
            client: Some(Arc::new(client)),
            root: Some(directory.path.clone()),
            folders: vec![IdeFolder {
                directory,
                open: true,
            }],
            host_search: self.ide.host_search.take(),
            layout: IdeLayout {
                terminal_collapsed: true,
                ..self.ide.layout
            },
            home,
            ..IdeState::default()
        };
        if let Some(pending) = pending_open {
            self.open_resolved_terminal_path(pending, window, cx);
        }
        cx.notify();
    }

    pub(crate) fn ide_terminal(&self) -> Option<Entity<TerminalView>> {
        self.ide.terminal.clone()
    }

    pub(crate) fn open_terminal_path(
        &mut self,
        conn: Connection,
        path: String,
        cwd: Option<String>,
        line: Option<u32>,
        column: Option<u32>,
        term_user: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.connection_ui.progress.is_some() || self.connection_ui.confirmation.is_some() {
            return;
        }
        let terminal_user = term_user.unwrap_or_else(|| conn.username.clone());
        let pending = PendingIdeOpen {
            connection_id: conn.id.clone(),
            path,
            cwd,
            line,
            column,
            terminal_user,
        };
        if self.ide.matches_host(&conn) && self.ide.client.is_some() {
            if self.ide.busy {
                return;
            }
            self.open_resolved_terminal_path(pending, window, cx);
            return;
        }
        if self.ide.profile.is_some()
            && !self.ide.matches_host(&conn)
            && self.ide.documents.iter().any(|doc| doc.dirty(cx))
        {
            let answer = crate::views::confirm::Confirm::new(
                gpui_kit::assets::IconName::Server,
                tr("切换主机？"),
                tr("切换后会关闭当前文件，未保存的修改将丢弃。"),
                tr("切换"),
            )
            .panel(format!("{} · {}", conn.name, conn.host))
            .production(conn.marks.production)
            .danger()
            .open(window, cx);
            let id = conn.id.clone();
            cx.spawn_in(window, async move |this, cx| {
                if answer.await.ok() == Some(true) {
                    let _ = this.update_in(cx, |app, window, cx| {
                        app.switch_tab(super::MainTab::Ide, window, cx);
                        app.begin_ide_request(&id, false, window, cx);
                        if app.connection_ui.progress.is_some() {
                            app.ide.pending_open = Some(pending);
                        }
                    });
                }
            })
            .detach();
            return;
        }
        self.switch_tab(super::MainTab::Ide, window, cx);
        self.begin_ide_request(&conn.id.clone(), false, window, cx);
        if self.connection_ui.progress.is_some() {
            self.ide.pending_open = Some(pending);
        }
    }

    fn open_resolved_terminal_path(
        &mut self,
        pending: PendingIdeOpen,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.connection_ui.progress.is_some() || self.connection_ui.confirmation.is_some() {
            return;
        }
        let Some(client) = self.ide.client.clone() else {
            return;
        };
        let cwd = pending.cwd.clone();
        let home = self.ide.home.clone();
        let term_home = remote_home_for_user(&pending.terminal_user);
        let root = self
            .ide
            .root
            .as_ref()
            .and_then(|path| path.to_str().ok().map(str::to_owned));
        let raw = pending.path.clone();
        let (line, column) = (pending.line, pending.column);
        let worker_client = client.clone();
        let work = cx.background_spawn(async move {
            let home = home.or_else(|| {
                worker_client
                    .list(&RemotePath::from("."))
                    .ok()
                    .and_then(|dir| dir.path.to_str().ok().map(str::to_owned))
            });
            let candidates = terminal_path_candidates(
                cwd.as_deref(),
                term_home.as_deref(),
                home.as_deref(),
                root.as_deref(),
                &raw,
            );
            for candidate in candidates {
                match worker_client.lookup_file(&candidate) {
                    RemoteFileLookup::Found(path) => return Ok(path),
                    RemoteFileLookup::Missing => continue,
                    // Stop at the first denied candidate instead of opening a same-named file elsewhere.
                    RemoteFileLookup::Denied => return Err(TerminalPathFail::Denied(candidate)),
                    RemoteFileLookup::Unavailable => return Err(TerminalPathFail::Unavailable),
                }
            }
            let relative_search = !raw.starts_with('/')
                && raw != "~"
                && !raw.starts_with("~/")
                && !is_windows_terminal_path(&raw);
            if relative_search {
                let mut bases: Vec<RemotePath> = Vec::new();
                if let Some(r) = root {
                    bases.push(RemotePath::from(r));
                }
                if let Some(h) = home {
                    bases.push(RemotePath::from(h));
                }
                if let Some(found) = search_relative_via_sftp(&worker_client, bases, &raw)? {
                    return Ok(found);
                }
            }
            Err(TerminalPathFail::Missing)
        });
        cx.spawn_in(window, async move |this, cx| {
            let found = work.await;
            let _ = this.update_in(cx, |app, window, cx| {
                if !app
                    .ide
                    .client
                    .as_ref()
                    .is_some_and(|current| Arc::ptr_eq(current, &client))
                {
                    return;
                }
                match found {
                    Ok(path) => {
                        let name = path
                            .to_str()
                            .ok()
                            .and_then(|s| s.rsplit('/').next())
                            .unwrap_or_default()
                            .to_owned();
                        app.switch_tab(super::MainTab::Ide, window, cx);
                        app.open_ide_document(path, name, line, column, window, cx);
                    }
                    Err(TerminalPathFail::Missing) => {
                        window.push_notification(
                            crate::views::controls::warning_notification(
                                format!(
                                    "未找到文件：{}（当前文件树身份「{}」）",
                                    pending.path, app.ide.user
                                ),
                                cx,
                            ),
                            cx,
                        );
                    }
                    Err(TerminalPathFail::Unavailable) => {
                        window.push_notification(
                            crate::views::controls::warning_notification(
                                format!(
                                    "检查远端路径失败（SFTP 连接异常），请稍后重试：{}",
                                    pending.path
                                ),
                                cx,
                            ),
                            cx,
                        );
                    }
                    Err(TerminalPathFail::Denied(path)) => {
                        let shown = path
                            .to_str()
                            .map(str::to_owned)
                            .unwrap_or_else(|_| path.to_string_lossy().into_owned());
                        let detail = if crate::i18n::english() {
                            format!("“{}” cannot read this file. Switch to “{}” and retry?", app.ide.user, pending.terminal_user)
                        } else {
                            format!("当前用户「{}」无权读取此文件。切换到「{}」后重试？", app.ide.user, pending.terminal_user)
                        };
                        let answer = crate::views::confirm::Confirm::new(
                            gpui_kit::assets::IconName::KeyRound,
                            tr("当前文件身份无权限读取"),
                            &detail,
                            tr("切换身份并重试"),
                        )
                        .panel(shown)
                        .open(window, cx);
                        cx.spawn_in(window, async move |this, cx| {
                            if answer.await.ok() == Some(true) {
                                let _ = this.update_in(cx, |app, window, cx| {
                                    app.retry_terminal_open_with_identity(pending, window, cx);
                                });
                            }
                        })
                        .detach();
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn retry_terminal_open_with_identity(
        &mut self,
        pending: PendingIdeOpen,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.ide_prompt(IdePromptKind::User, window, cx);
        let Some(prompt) = self.ide.prompt.as_ref() else {
            return;
        };
        if let Some(input) = prompt.input.as_ref() {
            let suggested = pending.terminal_user.clone();
            input.update(cx, |input, cx| input.set_value(suggested, window, cx));
        }
        self.ide.pending_terminal_open = Some(pending);
        cx.notify();
    }

    pub(super) fn set_ide_terminal(
        &mut self,
        info: SessionInfo,
        transport: Arc<dyn TerminalTransport>,
        rx: async_channel::Receiver<PtyEvent>,
        login: Result<Option<CustomCommand>, CoreError>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(profile) = self
            .ide
            .profile
            .as_ref()
            .filter(|p| p.id == info.connection_id)
        else {
            let _ = self.backend.close_session(&info.id);
            self.ide
                .feedback(false, "SSH 连接配置已移除或目标已更改，请重新连接。", cx);
            return;
        };
        let backend = self.backend.clone();
        let size = self.config_info.state.settings.terminal_font_size as f32;
        let font = self.config_info.state.settings.terminal_font_family.clone();
        let theme = self.active_skin;
        // Read the live alias list so aliases created in this session apply to
        // a newly opened IDE terminal on the server too.
        let config = self.config_store.load_readonly().state;
        let group = config
            .connections
            .iter()
            .find(|p| self.ide.matches_host(p))
            .map(|p| p.group.as_str());
        let aliases =
            kun_proto::effective_aliases(&config.commands.aliases, Some(&profile.id), group);
        let terminal = cx.new(|cx| {
            let pane = format!("ide-terminal-{}", info.id);
            let mut terminal = TerminalView::new(
                info.id,
                pane,
                info.name,
                Some(profile.id.clone()),
                transport,
                theme,
                size,
                cx,
            );
            terminal.shell_os = info.os_type;
            terminal.shell = info.shell;
            terminal.start_output(rx, false, cx);
            terminal.set_font_family(&font, cx);
            let after = match login {
                Ok(command) => command.map(AfterInject::Login),
                Err(err) => {
                    terminal.notice(&crate::i18n::error(&err), cx);
                    None
                }
            };
            terminal.start_session_aliases(&aliases, after, cx);
            if !backend.is_daemon() {
                terminal.set_close_on_drop(Arc::clone(&backend));
            }
            terminal.set_on_state_change(move |session, cx| {
                let _ = backend.close_session(session);
                ConnectedProfiles::refresh(cx);
            });
            terminal
        });
        let focus = terminal.read(cx).focus_handle.clone();
        window.focus(&focus, cx);
        let mut last_user = None;
        let mut last_status = terminal.read(cx).status;
        cx.observe(&terminal, move |_, terminal, cx| {
            let view = terminal.read(cx);
            if last_status != view.status || last_user.as_deref() != view.reported_user() {
                last_status = view.status;
                last_user = view.reported_user().map(str::to_owned);
                cx.notify();
            }
        })
        .detach();
        cx.subscribe_in(
            &terminal,
            window,
            |app, source, event: &crate::terminal_view::AskAiSelection, window, cx| {
                if app.current_tab != super::MainTab::Ide
                    || app.ide.terminal.as_ref() != Some(source)
                    || app.ide.layout.terminal_collapsed
                    || app.ide.prompt.is_some()
                {
                    return;
                }
                let host = crate::terminal_workspace::ai::AiHost::for_ide(&app.ide, cx);
                let panel = app.terminal_workspace.read(cx).ai_panel.clone();
                if panel.update(cx, |panel, cx| {
                    panel.ask_with_selection(host, event, window, cx)
                }) && app.ide.layout.ai_collapsed
                {
                    app.handle_ide_action(IdeAction::ToggleAi, window, cx);
                }
            },
        )
        .detach();
        cx.subscribe_in(
            &terminal,
            window,
            |app, source, event: &crate::terminal_view::OpenTerminalPath, window, cx| {
                if app.ide.terminal.as_ref() != Some(source) {
                    return;
                }
                let Some(profile) = app.ide.profile.clone() else {
                    return;
                };
                let cwd = source
                    .read(cx)
                    .reported_directory()
                    .and_then(|path| path.to_str().ok().map(str::to_owned));
                let term_user = source.read(cx).reported_user().map(str::to_owned);
                app.open_terminal_path(
                    profile,
                    event.path.clone(),
                    cwd,
                    event.line,
                    event.column,
                    term_user,
                    window,
                    cx,
                );
            },
        )
        .detach();
        self.ide.terminal = Some(terminal);
        self.ide.layout.terminal_collapsed = false;
        cx.notify();
    }

    fn read_ide_folder(
        &mut self,
        path: RemotePath,
        navigate: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(client) = self.ide.client.clone() else {
            return;
        };
        if navigate {
            self.ide.pending_directory = Some(path.clone());
        }
        if self.ide.loading.contains(&path) {
            return;
        }
        self.ide.loading.push(path.clone());
        let worker = client.clone();
        let input = path.clone();
        let work = cx.background_spawn(async move { worker.list(&input) });
        cx.spawn_in(window, async move |this, cx| {
            let result = work.await;
            let _ = this.update_in(cx, |app, _, cx| {
                if !app
                    .ide
                    .client
                    .as_ref()
                    .is_some_and(|current| Arc::ptr_eq(current, &client))
                {
                    return;
                }
                app.ide.loading.retain(|pending| pending != &path);
                let navigate = app.ide.pending_directory.as_ref() == Some(&path);
                if navigate {
                    app.ide.pending_directory = None;
                }
                match result {
                    Ok(directory) => {
                        if navigate {
                            app.ide.root = Some(directory.path.clone());
                        }
                        if let Some(node) = app
                            .ide
                            .folders
                            .iter_mut()
                            .find(|node| node.directory.path == directory.path)
                        {
                            node.directory = directory;
                            node.open |= navigate;
                        } else {
                            app.ide.folders.push(IdeFolder {
                                directory,
                                open: true,
                            });
                        }
                    }
                    Err(err) => app.ide.feedback(false, err.to_string(), cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn open_ide_document(
        &mut self,
        path: RemotePath,
        name: String,
        line: Option<u32>,
        column: Option<u32>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let existing = self
            .ide
            .documents
            .iter()
            .find(|doc| doc.path == path)
            .map(|doc| {
                (
                    doc.editor.clone(),
                    doc.kind == IdeDocumentKind::Markdown && doc.preview,
                )
            });
        if let Some((editor, markdown_preview)) = existing {
            if let Some(editor) = editor {
                if markdown_preview && (line.is_some() || column.is_some()) {
                    if let Some(doc) = self.ide.documents.iter_mut().find(|doc| doc.path == path) {
                        doc.preview = false;
                    }
                }
                let position = cursor_position(&editor.read(cx).value(), line, column);
                self.handle_ide_action(IdeAction::Focus(path), window, cx);
                if let Some(position) = position {
                    editor.update(cx, |editor, cx| {
                        editor.set_cursor_position(position, window, cx)
                    });
                }
                return;
            }
            self.handle_ide_action(IdeAction::Focus(path), window, cx);
            return;
        }
        let Some(client) = self.ide.client.clone() else {
            return;
        };
        self.ide.busy = true;
        self.ide.message = None;
        let input = path.clone();
        let image = crate::views::ide::is_image_name(&name);
        let work = cx.background_spawn(async move {
            if image {
                client
                    .read_bytes_file(&input)
                    .map(|bytes| Opened::Image(crate::views::ide::IdeImage::new(&bytes)))
            } else {
                client.read_text_file(&input).map(Opened::Text)
            }
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = work.await;
            let _ = this.update_in(cx, |app, window, cx| {
                app.ide.busy = false;
                match result {
                    Ok(Opened::Text(saved)) => {
                        let language = language_for(&name);
                        let markdown = crate::views::ide::is_markdown_name(&name);
                        let preview = markdown && line.is_none() && column.is_none();
                        let editor = cx.new(|cx| {
                            EditorState::new(window, cx)
                                .language(language)
                                .default_value(saved.clone())
                        });
                        cx.observe(&editor, |_, _, cx| cx.notify()).detach();
                        if let Some(position) = cursor_position(&saved, line, column) {
                            editor.update(cx, |editor, cx| {
                                editor.set_cursor_position(position, window, cx)
                            });
                        } else if !preview {
                            cx.focus_view(&editor, window);
                        }
                        app.ide.active = Some(path.clone());
                        let preview_text = markdown.then(|| {
                            let source = saved.clone();
                            cx.new(|cx| {
                                gpui_kit::component::text::TextViewState::markdown(&source, cx)
                            })
                        });
                        app.ide.documents.push(IdeDocument {
                            path,
                            name,
                            kind: if markdown {
                                IdeDocumentKind::Markdown
                            } else {
                                IdeDocumentKind::Text
                            },
                            editor: Some(editor),
                            saved,
                            saving: false,
                            preview,
                            image: None,
                            preview_text,
                        });
                        app.ide.reveal_active_tab();
                    }
                    Ok(Opened::Image(Some(image))) => {
                        app.ide.active = Some(path.clone());
                        app.ide.documents.push(IdeDocument {
                            path,
                            name,
                            kind: IdeDocumentKind::Image,
                            editor: None,
                            saved: String::new(),
                            saving: false,
                            preview: false,
                            image: Some(Arc::new(image)),
                            preview_text: None,
                        });
                        app.ide.reveal_active_tab();
                    }
                    Ok(Opened::Image(None)) => app.ide.feedback(
                        false,
                        "无法显示该图片，仅支持 PNG、JPEG、GIF、WebP、BMP、TIFF 或 ICO。",
                        cx,
                    ),
                    Err(err) => app.ide.feedback(false, err.to_string(), cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn close_ide_documents(
        &mut self,
        paths: Vec<RemotePath>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if paths.is_empty()
            || self
                .ide
                .documents
                .iter()
                .any(|doc| paths.contains(&doc.path) && doc.saving)
        {
            return;
        }
        let dirty: Vec<_> = self.ide.documents.iter()
            .filter(|doc| paths.contains(&doc.path) && doc.dirty(cx))
            .map(|doc| doc.name.as_str()).collect();
        if !dirty.is_empty() {
            let answer = crate::views::confirm::Confirm::new(
                gpui_kit::assets::IconName::Files,
                tr("关闭所选标签？"),
                tr("以下文件的未保存修改将丢弃。"),
                tr("关闭"),
            )
            .panel(dirty.join("\n"))
            .danger()
            .open(window, cx);
            cx.spawn_in(window, async move |this, cx| {
                if answer.await.ok() == Some(true) {
                    let _ = this.update_in(cx, |app, window, cx| {
                        app.remove_ide_documents(&paths, window, cx)
                    });
                }
            })
            .detach();
        } else {
            self.remove_ide_documents(&paths, window, cx);
        }
    }

    fn remove_ide_documents(
        &mut self,
        paths: &[RemotePath],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let active_index = self
            .ide
            .active
            .as_ref()
            .and_then(|active| {
                self.ide
                    .documents
                    .iter()
                    .position(|doc| &doc.path == active)
            })
            .unwrap_or(0);
        self.ide.documents.retain(|doc| {
            if paths.contains(&doc.path) {
                if let Some(image) = doc.image.as_ref() {
                    cx.drop_image(image.image.clone(), Some(window));
                }
                false
            } else {
                true
            }
        });
        if self
            .ide
            .active
            .as_ref()
            .is_some_and(|path| paths.contains(path))
        {
            let next = active_index.min(self.ide.documents.len().saturating_sub(1));
            self.ide.active = self.ide.documents.get(next).map(|doc| {
                if let Some(editor) = doc.editor.as_ref() {
                    cx.focus_view(editor, window);
                }
                doc.path.clone()
            });
        }
        self.ide.reveal_active_tab();
        cx.notify();
    }

    fn confirm_reload_ide_document(
        &mut self,
        path: RemotePath,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(doc) = self.ide.documents.iter().find(|doc| doc.path == path) else {
            return;
        };
        if doc.dirty(cx) {
            let answer = crate::views::confirm::Confirm::new(
                gpui_kit::assets::IconName::RefreshCw,
                tr("重新读取远端文件？"),
                tr("重新读取会丢弃此文件未保存的修改。"),
                tr("重新读取"),
            )
            .panel(doc.name.clone())
            .danger()
            .open(window, cx);
            cx.spawn_in(window, async move |this, cx| {
                if answer.await.ok() == Some(true) {
                    let _ = this.update_in(cx, |app, window, cx| {
                        app.reload_ide_document(path, window, cx)
                    });
                }
            })
            .detach();
        } else {
            self.reload_ide_document(path, window, cx);
        }
    }

    fn reload_ide_document(
        &mut self,
        path: RemotePath,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(client) = self.ide.client.clone() else {
            return;
        };
        let Some(doc) = self.ide.documents.iter().find(|doc| doc.path == path) else {
            return;
        };
        let Some(editor_ref) = doc.editor.as_ref() else {
            // Image previews have no editor; re-read the bytes in place.
            let name = doc.name.clone();
            self.ide.busy = true;
            let input = path.clone();
            let work = cx.background_spawn(async move {
                client
                    .read_bytes_file(&input)
                    .map(|bytes| crate::views::ide::IdeImage::new(&bytes))
            });
            cx.spawn_in(window, async move |this, cx| {
                let result = work.await;
                let _ = this.update_in(cx, |app, window, cx| {
                    app.ide.busy = false;
                    match result {
                        Ok(Some(image)) => {
                            if let Some(doc) = app
                                .ide
                                .documents
                                .iter_mut()
                                .find(|doc| doc.path == path && doc.name == name)
                            {
                                if let Some(old) = doc.image.replace(Arc::new(image)) {
                                    cx.drop_image(old.image.clone(), Some(window));
                                }
                                app.ide.feedback(true, "已重新读取远端文件。", cx);
                            }
                        }
                        Ok(None) => app.ide.feedback(false, "无法显示该图片。", cx),
                        Err(err) => app.ide.feedback(false, err.to_string(), cx),
                    }
                    cx.notify();
                });
            })
            .detach();
            return;
        };
        let original = editor_ref.read(cx).value();
        let editor = editor_ref.entity_id();
        self.ide.busy = true;
        let input = path.clone();
        let work = cx.background_spawn(async move { client.read_text_file(&input) });
        cx.spawn_in(window, async move |this, cx| {
            let result = work.await;
            let _ = this.update_in(cx, |app, window, cx| {
                app.ide.busy = false;
                match result {
                    Ok(text) => {
                        if let Some(doc) = app.ide.documents.iter_mut().find(|doc| {
                            doc.path == path
                                && doc.editor.as_ref().is_some_and(|e| e.entity_id() == editor)
                        }) {
                            if doc.apply_reload(&original, text, window, cx) {
                                app.ide.feedback(true, "已重新读取远端文件。", cx);
                            } else {
                                app.ide.feedback(false, "文件在读取期间又被修改。", cx);
                            }
                        }
                    }
                    Err(err) => app.ide.feedback(false, err.to_string(), cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn save_ide_document(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(path) = self.ide.active.clone() else {
            return;
        };
        let Some(client) = self.ide.client.clone() else {
            return;
        };
        let Some(doc) = self
            .ide
            .documents
            .iter_mut()
            .find(|doc| doc.path == path && !doc.saving)
        else {
            return;
        };
        if !doc.dirty(cx) {
            return;
        }
        let Some(editor) = doc.editor.as_ref() else {
            return;
        };
        let value = editor.read(cx).value().to_string();
        let expected = doc.saved.clone();
        let input = path.clone();
        doc.saving = true;
        self.ide.busy = true;
        let work = cx.background_spawn(async move {
            client
                .write_text_file(&input, &value, Some(&expected))
                .map(|()| value)
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = work.await;
            let _ = this.update_in(cx, |app, _, cx| {
                app.ide.busy = false;
                if let Some(doc) = app.ide.documents.iter_mut().find(|doc| doc.path == path) {
                    doc.saving = false;
                    match result {
                        Ok(value) => {
                            doc.saved = value;
                            app.ide.feedback(true, "文件已保存。", cx);
                        }
                        Err(err) => app.ide.feedback(false, err.to_string(), cx),
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn ide_prompt(&mut self, kind: IdePromptKind, window: &mut Window, cx: &mut Context<Self>) {
        self.ide.pending_terminal_open = None;
        let return_focus = window.focused(cx);
        let focus = cx.focus_handle();
        let input = (!matches!(kind, IdePromptKind::Delete(..))).then(|| {
            let value = match &kind {
                IdePromptKind::User => self.ide.user.clone(),
                IdePromptKind::Rename(_, title) => title.clone(),
                IdePromptKind::Navigate => self
                    .ide
                    .root
                    .as_ref()
                    .map(ToString::to_string)
                    .unwrap_or_default(),
                _ => String::new(),
            };
            let input = cx.new(|cx| InputState::new(window, cx).default_value(value));
            cx.focus_view(&input, window);
            input
        });
        let password = matches!(kind, IdePromptKind::User).then(|| {
            let input = cx.new(|cx| InputState::new(window, cx).masked(true));
            crate::i18n::placeholder(&input, "sudo 口令（可选）", window, cx);
            input
        });
        for field in input.iter().chain(password.iter()) {
            cx.subscribe_in(
                field,
                window,
                |app, _, event: &InputEvent, window, cx| match event {
                    InputEvent::PressEnter { .. } => {
                        app.handle_ide_action(IdeAction::Apply, window, cx)
                    }
                    InputEvent::Change => cx.notify(),
                    _ => {}
                },
            )
            .detach();
        }
        if input.is_none() {
            window.focus(&focus, cx);
        }
        self.ide.prompt = Some(IdePrompt {
            kind,
            input,
            password,
            focus,
            return_focus,
        });
    }

    fn dismiss_ide_prompt(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<IdePrompt> {
        let prompt = self.ide.prompt.take()?;
        if let Some(focus) = &prompt.return_focus {
            window.focus(focus, cx);
        }
        Some(prompt)
    }

    fn apply_ide_prompt(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(prompt) = self.dismiss_ide_prompt(window, cx) else {
            return;
        };
        let Some(client) = self.ide.client.clone() else {
            self.ide.pending_terminal_open = None;
            return;
        };
        let Some(profile) = self.ide.profile.clone() else {
            self.ide.pending_terminal_open = None;
            return;
        };
        let name = prompt
            .input
            .as_ref()
            .map(|input| input.read(cx).value().trim().to_owned())
            .unwrap_or_default();
        if matches!(prompt.kind, IdePromptKind::Navigate) {
            if !name.is_empty() {
                let path = if name.starts_with('/') {
                    RemotePath::from(name)
                } else {
                    self.ide
                        .root
                        .as_ref()
                        .map(|path| path.join(&name))
                        .unwrap_or_else(|| RemotePath::from(name))
                };
                self.read_ide_folder(path, true, window, cx);
            }
            return;
        }
        if matches!(prompt.kind, IdePromptKind::User) {
            let identity = if profile.username == name {
                FileIdentity::Login
            } else {
                let password = prompt
                    .password
                    .as_ref()
                    .map(|input| input.read(cx).value().to_string())
                    .unwrap_or_default();
                FileIdentity::Temporary { name, password }
            };
            self.switch_file_identity(identity, window, cx);
            return;
        }
        self.ide.busy = true;
        let work = cx.background_spawn(async move {
            match prompt.kind {
                IdePromptKind::Navigate | IdePromptKind::User => unreachable!("handled above"),
                IdePromptKind::NewFile(parent) => {
                    if name.is_empty()
                        || name == "."
                        || name == ".."
                        || name.contains(['/', '\\', '\n', '\r', '\0'])
                    {
                        return Err(CoreError::Validation("请输入有效的文件名。".into()));
                    }
                    client.write_text_file(&parent.join(name), "", None)?;
                    Ok(parent)
                }
                IdePromptKind::NewFolder(parent) => {
                    client.create_remote_dir(&parent, &name)?;
                    Ok(parent)
                }
                IdePromptKind::Rename(path, _) => {
                    client.rename(&path, &name)?;
                    Ok(remote_parent(&path))
                }
                IdePromptKind::Delete(path, _) => {
                    client.delete(client.preview_delete(std::slice::from_ref(&path))?)?;
                    Ok(remote_parent(&path))
                }
            }
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = work.await;
            let _ = this.update_in(cx, |app, window, cx| {
                app.ide.busy = false;
                match result {
                    Ok(parent) => app.read_ide_folder(parent, false, window, cx),
                    Err(err) => app.ide.feedback(false, err.to_string(), cx),
                }
                cx.notify();
            });
        })
        .detach();
    }
}

fn remote_parent(path: &RemotePath) -> RemotePath {
    let split = path
        .as_bytes()
        .iter()
        .rposition(|&c| c == b'/')
        .unwrap_or_default();
    RemotePath::from(&path.as_bytes()[..split.max(1).min(path.len())])
}

fn resolve_terminal_path(cwd: Option<&str>, home: Option<&str>, raw: &str) -> Option<RemotePath> {
    if raw.is_empty() || raw.len() > 4096 || raw.chars().any(char::is_control) {
        return None;
    }
    let path = if raw == "~" {
        home?.trim_end_matches('/').to_owned()
    } else if let Some(rest) = raw.strip_prefix("~/") {
        format!("{}/{}", home?.trim_end_matches('/'), rest)
    } else if raw.starts_with('/') {
        raw.to_owned()
    } else if is_windows_terminal_path(raw) {
        format!("/{}", raw.replace('\\', "/"))
    } else {
        format!("{}/{}", cwd?.trim_end_matches('/'), raw.replace('\\', "/"))
    };
    Some(normalize_remote_path(&path))
}

fn should_descend_search_dir(name: &str) -> bool {
    !name.starts_with('.')
        && !matches!(
            name,
            "node_modules"
                | "target"
                | "vendor"
                | "dist"
                | "build"
                | "__pycache__"
                | "proc"
                | "sys"
                | "dev"
        )
}

/// Bounded shallow BFS under known directories when the shell does not report
/// OSC 7 cwd, so a bare filename like `go.mod` can still be located in `~/App/...`.
fn search_relative_via_sftp(
    client: &SftpConnection,
    bases: Vec<RemotePath>,
    rel: &str,
) -> Result<Option<RemotePath>, TerminalPathFail> {
    use std::collections::{HashSet, VecDeque};
    let rel = rel.trim_matches('/').replace('\\', "/");
    if rel.is_empty() || rel.split('/').any(|seg| seg == "..") {
        return Err(TerminalPathFail::Missing);
    }
    let single_name = !rel.contains('/');
    let deadline = std::time::Instant::now() + std::time::Duration::from_millis(1500);
    let mut queue: VecDeque<(RemotePath, usize)> = VecDeque::new();
    let mut seen: HashSet<RemotePath> = HashSet::new();
    for base in bases {
        if seen.insert(base.clone()) {
            queue.push_back((base, 0));
        }
    }
    let mut visited = 0usize;
    let mut denied: Option<RemotePath> = None;
    while let Some((dir, depth)) = queue.pop_front() {
        if visited >= 80 || std::time::Instant::now() >= deadline {
            break;
        }
        visited += 1;
        if !single_name {
            let probe = dir.join(&rel);
            match client.lookup_file(&probe) {
                RemoteFileLookup::Found(path) => return Ok(Some(path)),
                RemoteFileLookup::Denied => {
                    if denied.is_none() {
                        denied = Some(probe);
                    }
                }
                RemoteFileLookup::Unavailable => return Err(TerminalPathFail::Unavailable),
                RemoteFileLookup::Missing => {}
            }
        }
        let Ok(listing) = client.list(&dir) else {
            continue;
        };
        if single_name {
            for entry in &listing.entries {
                if entry.kind == kun_core::sftp::EntryKind::File && entry.name == rel {
                    if let RemoteFileLookup::Found(path) = client.lookup_file(&entry.path) {
                        return Ok(Some(path));
                    }
                }
            }
        }
        if depth >= 4 {
            continue;
        }
        for entry in &listing.entries {
            if entry.kind == kun_core::sftp::EntryKind::Directory
                && should_descend_search_dir(&entry.name)
                && seen.insert(entry.path.clone())
            {
                queue.push_back((entry.path.clone(), depth + 1));
            }
        }
    }
    match denied {
        Some(path) => Err(TerminalPathFail::Denied(path)),
        None => Ok(None),
    }
}

fn remote_home_for_user(user: &str) -> Option<String> {
    if user.is_empty()
        || user == "."
        || user == ".."
        || user.contains(['/', '\\', '\n', '\r', '\0', ' '])
        || !user.is_ascii()
    {
        return None;
    }
    if user == "root" {
        Some("/root".into())
    } else {
        Some(format!("/home/{user}"))
    }
}

fn terminal_path_candidates(
    cwd: Option<&str>,
    term_home: Option<&str>,
    home: Option<&str>,
    root: Option<&str>,
    raw: &str,
) -> Vec<RemotePath> {
    let trimmed = raw.trim();
    let raw = trimmed.strip_prefix("file://").unwrap_or(trimmed);
    if raw.starts_with('/') || is_windows_terminal_path(raw) {
        return resolve_terminal_path(None, home, raw).into_iter().collect();
    }
    let bases: Vec<Option<&str>> = if raw == "~" || raw.starts_with("~/") {
        // For `~` prefer the terminal shell user's home over SFTP home.
        vec![term_home, home]
    } else {
        [cwd, root, home, term_home].to_vec()
    };
    let mut out: Vec<RemotePath> = Vec::new();
    for base in bases.into_iter().flatten() {
        let candidate = if raw == "~" || raw.starts_with("~/") {
            resolve_terminal_path(None, Some(base), raw)
        } else {
            resolve_terminal_path(Some(base), home, raw)
        };
        if let Some(path) = candidate
            && !out.contains(&path)
        {
            out.push(path);
        }
    }
    out
}

fn is_windows_terminal_path(raw: &str) -> bool {
    let bytes = raw.as_bytes();
    bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && matches!(bytes[2], b'\\' | b'/')
}

fn normalize_remote_path(path: &str) -> RemotePath {
    let mut parts = Vec::new();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            part => parts.push(part),
        }
    }
    format!("/{}", parts.join("/")).into()
}

fn cursor_position(value: &str, line: Option<u32>, column: Option<u32>) -> Option<Position> {
    let line = line?;
    let last_line = value.split('\n').count().saturating_sub(1) as u32;
    Some(Position::new(
        line.saturating_sub(1).min(last_line),
        column.map_or(0, |column| column.saturating_sub(1)),
    ))
}

fn language_for(name: &str) -> &'static str {
    match name
        .rsplit('.')
        .next()
        .unwrap_or("")
        .to_ascii_lowercase()
        .as_str()
    {
        "rs" => "rust",
        "go" => "go",
        "js" | "jsx" | "mjs" | "cjs" => "javascript",
        "ts" | "tsx" => "typescript",
        "py" | "pyi" => "python",
        "sh" | "bash" | "zsh" => "bash",
        "json" => "json",
        "yaml" | "yml" => "yaml",
        "toml" => "toml",
        "html" | "htm" => "html",
        "css" | "scss" | "less" => "css",
        "sql" => "sql",
        "md" | "markdown" => "markdown",
        "c" | "h" => "c",
        "cpp" | "cc" | "cxx" | "hpp" | "hh" | "hxx" => "cpp",
        "java" => "java",
        "kt" | "kts" => "kotlin",
        "swift" => "swift",
        "rb" => "ruby",
        "php" => "php",
        "lua" => "lua",
        "zig" => "zig",
        "cs" => "csharp",
        "scala" => "scala",
        "dart" => "dart",
        "r" => "r",
        "pl" => "perl",
        "diff" | "patch" => "diff",
        "xml" | "svg" | "plist" => "xml",
        "ini" | "cfg" | "conf" => "ini",
        "dockerfile" => "dockerfile",
        "makefile" | "mk" => "makefile",
        "proto" => "proto",
        "graphql" | "gql" => "graphql",
        "vue" => "vue",
        "svelte" => "svelte",
        "txt" | "log" => "plaintext",
        _ => "plaintext",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relative_search_skips_hidden_and_heavy_directories() {
        assert!(should_descend_search_dir("App"));
        assert!(should_descend_search_dir("KunTerminal"));
        assert!(!should_descend_search_dir(".cache"));
        assert!(!should_descend_search_dir("node_modules"));
        assert!(!should_descend_search_dir("target"));
    }

    #[test]
    fn terminal_candidates_cover_missing_osc7_and_dedupe_bases() {
        assert_eq!(
            terminal_path_candidates(None, Some("/root"), Some("/home/ops"), None, "src/a.rs"),
            vec![
                RemotePath::from("/home/ops/src/a.rs"),
                RemotePath::from("/root/src/a.rs"),
            ],
        );
        assert_eq!(
            terminal_path_candidates(
                Some("/srv/app"),
                Some("/root"),
                Some("/home/ops"),
                Some("/srv/app/"),
                "a.rs",
            ),
            vec![
                RemotePath::from("/srv/app/a.rs"),
                RemotePath::from("/home/ops/a.rs"),
                RemotePath::from("/root/a.rs"),
            ],
        );
        assert_eq!(
            terminal_path_candidates(None, Some("/root"), Some("/home/ops"), None, "~/a.rs"),
            vec![
                RemotePath::from("/root/a.rs"),
                RemotePath::from("/home/ops/a.rs")
            ],
        );
        assert_eq!(
            terminal_path_candidates(None, None, None, None, "file:///etc/a.conf"),
            vec![RemotePath::from("/etc/a.conf")],
        );
        assert_eq!(remote_home_for_user("root").as_deref(), Some("/root"),);
        assert!(remote_home_for_user("../root").is_none());
        assert_eq!(
            terminal_path_candidates(Some("/srv"), None, None, None, "bad\npath"),
            Vec::<RemotePath>::new(),
        );
    }

    fn resolved(cwd: Option<&str>, home: Option<&str>, raw: &str) -> Option<String> {
        resolve_terminal_path(cwd, home, raw).and_then(|path| path.into_string().ok())
    }

    #[test]
    fn resolves_terminal_file_paths() {
        assert_eq!(
            resolved(Some("/home/me/app"), Some("/home/me"), "src/main.rs"),
            Some("/home/me/app/src/main.rs".into())
        );
        assert_eq!(
            resolved(Some("/home/me/app"), Some("/home/me"), "../lib.rs"),
            Some("/home/me/lib.rs".into())
        );
        assert_eq!(
            resolved(None, Some("/home/me"), "~/x.rs"),
            Some("/home/me/x.rs".into())
        );
        assert_eq!(
            resolved(None, Some("/home/me"), "~"),
            Some("/home/me".into())
        );
        assert_eq!(
            resolved(None, Some("/home/me"), "C:\\src\\main.rs"),
            Some("/C:/src/main.rs".into())
        );
        assert_eq!(resolved(None, None, "relative.rs"), None);
        assert_eq!(resolved(Some("/home/me"), None, "bad\npath"), None);
    }

    #[test]
    fn clamps_cursor_position_from_terminal_line_numbers() {
        assert_eq!(
            cursor_position("a\nb\nc", Some(2), Some(5)),
            Some(Position::new(1, 4))
        );
        assert_eq!(
            cursor_position("a\nb", Some(99), None),
            Some(Position::new(1, 0))
        );
        assert_eq!(cursor_position("a", None, Some(2)), None);
    }
}
