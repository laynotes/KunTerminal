mod ai;
#[cfg(test)]
mod ai_tests;
mod identity;

pub(crate) use ai::{IdeAiSource, IdeQuestion};

use crate::feedback::Timed;
use std::sync::Arc;

use crate::i18n::tr;
use gpui_kit::component::input::{EditorState, InputEvent, InputState};
use gpui_kit::{
    App, AppContext, ClipboardItem, Context, Entity, FocusHandle, PromptLevel, ScrollHandle, Window,
};
use kun_core::CoreError;
use kun_core::ai::SwitchActionInfo;
use kun_core::sftp::{Directory, RemotePath, SftpConnection};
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

pub(crate) struct IdeDocument {
    pub path: RemotePath,
    pub name: String,
    pub editor: Entity<EditorState>,
    saved: String,
    pub saving: bool,
}

impl IdeDocument {
    pub fn dirty(&self, cx: &App) -> bool {
        self.editor.read(cx).value().as_ref() != self.saved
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
    pub terminal: Option<Entity<TerminalView>>,
    pub busy: bool,
    pub loading: Vec<RemotePath>,
    pub message: Option<Timed<Feedback>>,
    pub prompt: Option<IdePrompt>,
    pub host_search: Option<Entity<InputState>>,
    pub layout: IdeLayout,
    pending_directory: Option<RemotePath>,
    pending_ai_writes: Vec<RemotePath>,
    ai_refresh_observer: Option<gpui_kit::Subscription>,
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
                    let answer = window.prompt(
                        PromptLevel::Warning,
                        tr("切换主机？"),
                        Some(tr("切换后会关闭当前文件，未保存的修改将丢弃。")),
                        &[tr("取消"), tr("切换")],
                        cx,
                    );
                    cx.spawn_in(window, async move |this, cx| {
                        if answer.await.ok() == Some(1) {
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
                self.open_ide_document(path, name, window, cx)
            }
            IdeAction::Focus(path) => {
                if let Some(doc) = self.ide.documents.iter().find(|doc| doc.path == path) {
                    cx.focus_view(&doc.editor, window);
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
                        cx.focus_view(&doc.editor, window);
                    } else {
                        window.focus(&self.root_focus, cx);
                    }
                } else {
                    let panel = self.terminal_workspace.read(cx).ai_panel.clone();
                    panel.update(cx, |panel, cx| panel.focus_ai_input(window, cx));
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
            IdeAction::Apply if !self.ide.busy => self.apply_ide_prompt(window, cx),
            IdeAction::Cancel if !self.ide.busy => {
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
        cx: &mut Context<Self>,
    ) {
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
            ..IdeState::default()
        };
        cx.notify();
    }

    pub(crate) fn ide_terminal(&self) -> Option<Entity<TerminalView>> {
        self.ide.terminal.clone()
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
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.ide.documents.iter().any(|doc| doc.path == path) {
            self.handle_ide_action(IdeAction::Focus(path), window, cx);
            return;
        }
        let Some(client) = self.ide.client.clone() else {
            return;
        };
        self.ide.busy = true;
        self.ide.message = None;
        let input = path.clone();
        let work = cx.background_spawn(async move { client.read_text_file(&input) });
        cx.spawn_in(window, async move |this, cx| {
            let result = work.await;
            let _ = this.update_in(cx, |app, window, cx| {
                app.ide.busy = false;
                match result {
                    Ok(saved) => {
                        let language = language_for(&name);
                        let editor = cx.new(|cx| {
                            EditorState::new(window, cx)
                                .language(language)
                                .default_value(saved.clone())
                        });
                        cx.observe(&editor, |_, _, cx| cx.notify()).detach();
                        cx.focus_view(&editor, window);
                        app.ide.active = Some(path.clone());
                        app.ide.documents.push(IdeDocument {
                            path,
                            name,
                            editor,
                            saved,
                            saving: false,
                        });
                        app.ide.reveal_active_tab();
                    }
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
        if self
            .ide
            .documents
            .iter()
            .any(|doc| paths.contains(&doc.path) && doc.dirty(cx))
        {
            let answer = window.prompt(
                PromptLevel::Warning,
                tr("关闭所选标签？"),
                Some(tr("未保存的修改将丢弃。")),
                &[tr("取消"), tr("关闭")],
                cx,
            );
            cx.spawn_in(window, async move |this, cx| {
                if answer.await.ok() == Some(1) {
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
        self.ide.documents.retain(|doc| !paths.contains(&doc.path));
        if self
            .ide
            .active
            .as_ref()
            .is_some_and(|path| paths.contains(path))
        {
            let next = active_index.min(self.ide.documents.len().saturating_sub(1));
            self.ide.active = self.ide.documents.get(next).map(|doc| {
                cx.focus_view(&doc.editor, window);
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
            let answer = window.prompt(
                PromptLevel::Warning,
                tr("重新读取远端文件？"),
                Some(&doc.name),
                &[tr("取消"), tr("重新读取")],
                cx,
            );
            cx.spawn_in(window, async move |this, cx| {
                if answer.await.ok() == Some(1) {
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
        let original = doc.editor.read(cx).value();
        let editor = doc.editor.entity_id();
        self.ide.busy = true;
        let input = path.clone();
        let work = cx.background_spawn(async move { client.read_text_file(&input) });
        cx.spawn_in(window, async move |this, cx| {
            let result = work.await;
            let _ = this.update_in(cx, |app, window, cx| {
                app.ide.busy = false;
                match result {
                    Ok(text) => {
                        if let Some(doc) = app
                            .ide
                            .documents
                            .iter_mut()
                            .find(|doc| doc.path == path && doc.editor.entity_id() == editor)
                        {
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
        let value = doc.editor.read(cx).value().to_string();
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
            return;
        };
        let Some(profile) = self.ide.profile.clone() else {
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
        "js" | "jsx" => "javascript",
        "ts" | "tsx" => "typescript",
        "py" => "python",
        "sh" | "bash" | "zsh" => "bash",
        "json" => "json",
        "yaml" | "yml" => "yaml",
        "toml" => "toml",
        "html" => "html",
        "css" => "css",
        "sql" => "sql",
        "md" => "markdown",
        "c" | "h" => "c",
        "cpp" | "hpp" => "cpp",
        "java" => "java",
        _ => "plaintext",
    }
}
