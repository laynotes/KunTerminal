use std::path::PathBuf;
use std::time::Duration;

use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::{AppContext, Context, Entity, FocusHandle, Window};
use kun_core::sftp::{RemotePath, local_home};
use kun_proto::Connection;
use uuid::Uuid;

use super::{
    BrowsePath, BrowserPane, KunTerminalApp, SftpUi, Side, display_local_path, endpoint_name,
};
use crate::i18n::{Message, tr};
use crate::persistence::{DesktopRuntime, SavedSftpRecent, SavedSftpShortcut, SftpScope};

const MAX_RECENT_PER_CONTEXT: usize = 10;
const MAX_RECENT_TOTAL: usize = 60;

pub(crate) struct ShortcutEditor {
    pub id: Option<String>,
    pub name: Entity<InputState>,
    pub local_path: Entity<InputState>,
    pub remote_path: Entity<InputState>,
    pub scope: SftpScope,
    pub server_id: String,
    pub server_name: String,
    pub group: String,
    pub pinned: bool,
    pub default_on_connect: bool,
    pub focus: FocusHandle,
    return_focus: Option<FocusHandle>,
    pub error: Option<&'static str>,
}

struct RemoteContext {
    id: String,
    name: String,
    group: String,
}

impl SftpUi {
    pub(crate) fn shortcuts_for_pane(&self, side: Side) -> Vec<&SavedSftpShortcut> {
        let pane = self.pane(side);
        self.shortcuts
            .iter()
            .filter(|shortcut| shortcut_matches_pane(shortcut, pane))
            .collect()
    }

    pub(crate) fn pinned_shortcuts_for_pane(&self, side: Side) -> Vec<&SavedSftpShortcut> {
        self.shortcuts_for_pane(side)
            .into_iter()
            .filter(|shortcut| shortcut.pinned)
            .collect()
    }

    pub(crate) fn recent_for_pane(&self, side: Side) -> Vec<&SavedSftpRecent> {
        let pane = self.pane(side);
        self.recent
            .iter()
            .filter(|item| {
                if pane.is_local {
                    item.local
                } else {
                    !item.local
                        && pane
                            .remote
                            .as_ref()
                            .is_some_and(|remote| remote.id == item.scope_id)
                }
            })
            .take(MAX_RECENT_PER_CONTEXT)
            .collect()
    }

    pub(crate) fn current_shortcut(&self, side: Side) -> Option<&SavedSftpShortcut> {
        let pane = self.pane(side);
        let current = pane.files.directory.as_ref()?.path.clone();
        match current {
            BrowsePath::Local(path) => self.shortcuts.iter().find(|shortcut| {
                !shortcut.local_path.trim().is_empty()
                    && local_shortcut_path(&shortcut.local_path).is_some_and(|saved| {
                        saved == path || display_local_path(&saved) == display_local_path(&path)
                    })
            }),
            BrowsePath::Remote(path) => {
                let remote = pane.remote.as_ref()?;
                self.shortcuts.iter().find(|shortcut| {
                    !shortcut.remote_path.trim().is_empty()
                        && scope_matches(
                            shortcut.scope,
                            &shortcut.scope_id,
                            &remote.id,
                            &remote.group,
                        )
                        && resolve_remote_shortcut_path(&shortcut.remote_path, &remote.home) == path
                })
            }
        }
    }
}

impl KunTerminalApp {
    pub(super) fn favorite_sftp_directory(
        &mut self,
        side: Side,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(id) = self
            .sftp
            .current_shortcut(side)
            .map(|shortcut| shortcut.id.clone())
        {
            self.edit_sftp_shortcut(side, &id, window, cx);
        } else {
            self.new_sftp_shortcut(side, window, cx);
        }
    }

    pub(super) fn new_sftp_shortcut(
        &mut self,
        side: Side,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.sftp.can_browse(side) {
            return;
        }
        let path = self.sftp.pane(side).path();
        let (local_path, remote_path) = match path {
            BrowsePath::Local(path) => (display_local_path(&path), String::new()),
            BrowsePath::Remote(path) => (String::new(), BrowsePath::Remote(path).label()),
        };
        let context = self.active_remote_context(side);
        let (scope, server_id, server_name, group) = match context {
            Some(context) => (SftpScope::Server, context.id, context.name, context.group),
            None => (
                SftpScope::Global,
                String::new(),
                String::new(),
                String::new(),
            ),
        };
        self.open_shortcut_editor(
            ShortcutDraft {
                id: None,
                name: default_shortcut_name(&local_path, &remote_path),
                local_path,
                remote_path,
                scope,
                server_id,
                server_name,
                group,
                pinned: false,
                default_on_connect: false,
            },
            window,
            cx,
        );
    }

    pub(super) fn edit_sftp_shortcut(
        &mut self,
        side: Side,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(shortcut) = self
            .sftp
            .shortcuts
            .iter()
            .find(|shortcut| shortcut.id == id)
            .cloned()
        else {
            return;
        };
        let active = self.active_remote_context(side);
        let server_id = if shortcut.scope == SftpScope::Server {
            shortcut.scope_id.clone()
        } else {
            active
                .as_ref()
                .map(|context| context.id.clone())
                .unwrap_or_default()
        };
        let server_name = self
            .saved_connection(&server_id)
            .map(|profile| endpoint_name(profile).to_owned())
            .or_else(|| {
                active
                    .as_ref()
                    .filter(|context| context.id == server_id)
                    .map(|context| context.name.clone())
            })
            .unwrap_or_else(|| server_id.clone());
        let group = if shortcut.scope == SftpScope::Group {
            shortcut.scope_id.clone()
        } else {
            active
                .as_ref()
                .map(|context| context.group.clone())
                .unwrap_or_default()
        };
        self.open_shortcut_editor(
            ShortcutDraft {
                id: Some(shortcut.id),
                name: shortcut.name,
                local_path: shortcut.local_path,
                remote_path: shortcut.remote_path,
                scope: shortcut.scope,
                server_id,
                server_name,
                group,
                pinned: shortcut.pinned,
                default_on_connect: shortcut.default_on_connect,
            },
            window,
            cx,
        );
    }

    fn open_shortcut_editor(
        &mut self,
        draft: ShortcutDraft,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.sftp.end_address_edit(window, cx);
        let return_focus = window.focused(cx);
        let focus = cx.focus_handle();
        let name = shortcut_input(window, cx, "快捷目录名称", &draft.name);
        let local_path = shortcut_input(window, cx, "本地目录路径", &draft.local_path);
        let remote_path = shortcut_input(window, cx, "远程目录路径", &draft.remote_path);
        for input in [&name, &local_path, &remote_path] {
            cx.subscribe_in(
                input,
                window,
                |app, _, event: &InputEvent, window, cx| match event {
                    InputEvent::Change => {
                        if let Some(editor) = app.sftp.shortcut_editor.as_mut() {
                            editor.error = None;
                        }
                        cx.notify();
                    }
                    InputEvent::PressEnter { .. } => app.save_sftp_shortcut(window, cx),
                    _ => {}
                },
            )
            .detach();
        }
        cx.focus_view(&name, window);
        self.sftp.shortcut_editor = Some(ShortcutEditor {
            id: draft.id,
            name,
            local_path,
            remote_path,
            scope: draft.scope,
            server_id: draft.server_id,
            server_name: draft.server_name,
            group: draft.group,
            pinned: draft.pinned,
            default_on_connect: draft.default_on_connect,
            focus,
            return_focus,
            error: None,
        });
        cx.notify();
    }

    pub(super) fn use_pane_path_for_shortcut(
        &mut self,
        side: Side,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let path = self.sftp.pane(side).path();
        let label = path.label();
        let Some(editor) = self.sftp.shortcut_editor.as_mut() else {
            return;
        };
        editor.error = None;
        match path {
            BrowsePath::Local(_) => editor
                .local_path
                .update(cx, |input, cx| input.set_value(label, window, cx)),
            BrowsePath::Remote(_) => editor
                .remote_path
                .update(cx, |input, cx| input.set_value(label, window, cx)),
        }
        cx.notify();
    }

    pub(super) fn set_shortcut_scope(&mut self, scope: SftpScope, cx: &mut Context<Self>) {
        let Some(editor) = self.sftp.shortcut_editor.as_mut() else {
            return;
        };
        let available = match scope {
            SftpScope::Server => !editor.server_id.trim().is_empty(),
            SftpScope::Group => !editor.group.trim().is_empty(),
            SftpScope::Global => true,
        };
        if available {
            editor.scope = scope;
            editor.error = None;
            cx.notify();
        }
    }

    pub(super) fn toggle_shortcut_pinned(&mut self, cx: &mut Context<Self>) {
        if let Some(editor) = self.sftp.shortcut_editor.as_mut() {
            editor.pinned = !editor.pinned;
            cx.notify();
        }
    }

    pub(super) fn toggle_shortcut_default(&mut self, cx: &mut Context<Self>) {
        let Some(editor) = self.sftp.shortcut_editor.as_mut() else {
            return;
        };
        if editor.remote_path.read(cx).value().trim().is_empty() {
            editor.default_on_connect = false;
            return;
        }
        editor.default_on_connect = !editor.default_on_connect;
        cx.notify();
    }

    pub(super) fn cancel_sftp_shortcut(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(editor) = self.sftp.shortcut_editor.take()
            && let Some(focus) = editor.return_focus
        {
            window.focus(&focus, cx);
        }
        cx.notify();
    }

    pub(super) fn save_sftp_shortcut(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = self.sftp.shortcut_editor.as_ref() else {
            return;
        };
        let raw_name = editor.name.read(cx).value().trim().to_owned();
        let raw_local = editor.local_path.read(cx).value().trim().to_owned();
        let raw_remote = editor.remote_path.read(cx).value().trim().to_owned();
        let scope = editor.scope;
        let scope_id = match scope {
            SftpScope::Server if !editor.server_id.trim().is_empty() => {
                editor.server_id.trim().to_owned()
            }
            SftpScope::Server => {
                self.set_shortcut_error(tr("当前没有可用的远程服务器。"), cx);
                return;
            }
            SftpScope::Group if !editor.group.trim().is_empty() => editor.group.trim().to_owned(),
            SftpScope::Group => {
                self.set_shortcut_error(tr("当前没有可用的分组。"), cx);
                return;
            }
            SftpScope::Global => String::new(),
        };
        let local_path = match normalize_local_shortcut_path(&raw_local) {
            Ok(path) => path,
            Err(error) => {
                self.set_shortcut_error(error, cx);
                return;
            }
        };
        let remote_path = match normalize_remote_shortcut_path(&raw_remote) {
            Ok(path) => path,
            Err(error) => {
                self.set_shortcut_error(error, cx);
                return;
            }
        };
        if local_path.is_empty() && remote_path.is_empty() {
            self.set_shortcut_error(tr("请输入本地或远程目录。"), cx);
            return;
        }
        let id = editor.id.clone();
        if self.sftp.shortcuts.iter().any(|shortcut| {
            Some(&shortcut.id) != id.as_ref()
                && shortcut.scope == scope
                && shortcut.scope_id == scope_id
                && shortcut.local_path == local_path
                && shortcut.remote_path == remote_path
        }) {
            self.set_shortcut_error(tr("已存在相同路径的快捷目录。"), cx);
            return;
        }
        let name = if raw_name.is_empty() {
            default_shortcut_name(&local_path, &remote_path)
        } else {
            raw_name
        };
        let pinned = editor.pinned;
        let default_on_connect = editor.default_on_connect && !remote_path.is_empty();
        let id = id.unwrap_or_else(|| Uuid::new_v4().to_string());
        if default_on_connect {
            for shortcut in &mut self.sftp.shortcuts {
                if shortcut.id != id && shortcut.scope == scope && shortcut.scope_id == scope_id {
                    shortcut.default_on_connect = false;
                }
            }
        }
        let saved = SavedSftpShortcut {
            id: id.clone(),
            name: name.clone(),
            local_path,
            remote_path,
            scope,
            scope_id,
            pinned,
            default_on_connect,
        };
        if let Some(existing) = self
            .sftp
            .shortcuts
            .iter_mut()
            .find(|shortcut| shortcut.id == id)
        {
            *existing = saved;
        } else {
            self.sftp.shortcuts.push(saved);
        }
        self.persist_sftp_shortcuts(cx);
        self.close_shortcut_editor(window, cx);
        use gpui_kit::component::WindowExt;
        window.push_notification(
            crate::views::controls::notice_notification(Message::Named("已保存", name).text(), cx),
            cx,
        );
        cx.notify();
    }

    fn set_shortcut_error(&mut self, error: &'static str, cx: &mut Context<Self>) {
        if let Some(editor) = self.sftp.shortcut_editor.as_mut() {
            editor.error = Some(error);
        }
        cx.notify();
    }

    fn close_shortcut_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(editor) = self.sftp.shortcut_editor.take()
            && let Some(focus) = editor.return_focus
        {
            window.focus(&focus, cx);
        }
    }

    pub(super) fn delete_sftp_shortcut(
        &mut self,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let before = self.sftp.shortcuts.len();
        self.sftp.shortcuts.retain(|shortcut| shortcut.id != id);
        if self.sftp.shortcuts.len() == before {
            return;
        }
        self.persist_sftp_shortcuts(cx);
        if self
            .sftp
            .shortcut_editor
            .as_ref()
            .is_some_and(|editor| editor.id.as_deref() == Some(id))
        {
            self.close_shortcut_editor(window, cx);
        }
        cx.notify();
    }

    pub(super) fn open_sftp_shortcut(
        &mut self,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(shortcut) = self
            .sftp
            .shortcuts
            .iter()
            .find(|shortcut| shortcut.id == id)
            .cloned()
        else {
            return;
        };
        self.sftp.end_address_edit(window, cx);
        let mut targets = Vec::new();
        for side in [Side::Left, Side::Right] {
            if !self.sftp.can_browse(side) {
                continue;
            }
            let pane = self.sftp.pane(side);
            if pane.is_local {
                if !shortcut.local_path.trim().is_empty()
                    && let Some(path) = local_shortcut_path(&shortcut.local_path)
                {
                    targets.push((side, BrowsePath::Local(path)));
                }
            } else if !shortcut.remote_path.trim().is_empty()
                && let Some(remote) = pane.remote.as_ref()
                && scope_matches(
                    shortcut.scope,
                    &shortcut.scope_id,
                    &remote.id,
                    &remote.group,
                )
            {
                let path = resolve_remote_shortcut_path(&shortcut.remote_path, &remote.home);
                targets.push((side, BrowsePath::Remote(path)));
            }
        }
        for (side, path) in targets {
            self.read_file_directory(side, path, window, cx);
        }
    }

    pub(super) fn default_shortcut_for_connection(&self, profile: &Connection) -> Option<String> {
        default_shortcut(&self.sftp.shortcuts, &profile.id, profile.group.trim())
    }

    pub(super) fn remember_sftp_recent(
        &mut self,
        local: bool,
        scope_id: String,
        path: String,
        cx: &mut Context<Self>,
    ) {
        let mut recent = self.sftp.recent.clone();
        if !remember_recent(
            &mut recent,
            SavedSftpRecent {
                path,
                local,
                scope_id,
            },
        ) {
            return;
        }
        self.sftp.recent = recent;
        if cx
            .global_mut::<DesktopRuntime>()
            .record_sftp_recent(self.sftp.recent.clone())
        {
            self.schedule_sftp_flush(cx);
        }
    }

    fn persist_sftp_shortcuts(&mut self, cx: &mut Context<Self>) {
        if cx
            .global_mut::<DesktopRuntime>()
            .record_sftp_shortcuts(self.sftp.shortcuts.clone())
        {
            self.schedule_sftp_flush(cx);
        }
    }

    fn schedule_sftp_flush(&mut self, cx: &mut Context<Self>) {
        self.sftp.pending_save = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(350))
                .await;
            let _ = this.update(cx, |app, cx| {
                if let Err(err) = cx.global_mut::<DesktopRuntime>().flush() {
                    app.notify_warning(
                        Message::Failure("保存窗口布局失败。", err.to_string()).text(),
                        cx,
                    );
                }
            });
        }));
    }

    fn active_remote_context(&self, side: Side) -> Option<RemoteContext> {
        for candidate in [side, side.other()] {
            let pane = self.sftp.pane(candidate);
            if let Some(remote) = pane.remote.as_ref() {
                return Some(RemoteContext {
                    id: remote.id.clone(),
                    name: remote.name.clone(),
                    group: remote.group.clone(),
                });
            }
        }
        None
    }
}

struct ShortcutDraft {
    id: Option<String>,
    name: String,
    local_path: String,
    remote_path: String,
    scope: SftpScope,
    server_id: String,
    server_name: String,
    group: String,
    pinned: bool,
    default_on_connect: bool,
}

fn shortcut_input(
    window: &mut Window,
    cx: &mut Context<KunTerminalApp>,
    placeholder: &'static str,
    value: &str,
) -> Entity<InputState> {
    let input = cx.new(|cx| InputState::new(window, cx));
    crate::i18n::placeholder(&input, placeholder, window, cx);
    input.update(cx, |input, cx| input.set_value(value, window, cx));
    input
}

pub(crate) fn shortcut_matches_pane(shortcut: &SavedSftpShortcut, pane: &BrowserPane) -> bool {
    if pane.is_local {
        return !shortcut.local_path.trim().is_empty();
    }
    if shortcut.remote_path.trim().is_empty() {
        return false;
    }
    let Some(remote) = pane.remote.as_ref() else {
        return false;
    };
    scope_matches(
        shortcut.scope,
        &shortcut.scope_id,
        &remote.id,
        &remote.group,
    )
}

pub(crate) fn scope_matches(
    scope: SftpScope,
    scope_id: &str,
    profile_id: &str,
    group: &str,
) -> bool {
    match scope {
        SftpScope::Server => !scope_id.trim().is_empty() && scope_id == profile_id,
        SftpScope::Group => {
            let scope_id = scope_id.trim();
            let group = group.trim();
            !scope_id.is_empty() && !group.is_empty() && scope_id == group
        }
        SftpScope::Global => true,
    }
}

pub(crate) fn default_shortcut(
    shortcuts: &[SavedSftpShortcut],
    profile_id: &str,
    group: &str,
) -> Option<String> {
    shortcuts
        .iter()
        .filter(|shortcut| {
            shortcut.default_on_connect
                && !shortcut.remote_path.trim().is_empty()
                && scope_matches(shortcut.scope, &shortcut.scope_id, profile_id, group)
        })
        .max_by_key(|shortcut| match shortcut.scope {
            SftpScope::Server => 3,
            SftpScope::Group => 2,
            SftpScope::Global => 1,
        })
        .map(|shortcut| shortcut.remote_path.clone())
}

pub(crate) fn remember_recent(recent: &mut Vec<SavedSftpRecent>, item: SavedSftpRecent) -> bool {
    let already_first = recent.first() == Some(&item);
    if already_first {
        return false;
    }
    recent.retain(|entry| {
        !(entry.local == item.local && entry.scope_id == item.scope_id && entry.path == item.path)
    });
    recent.insert(0, item.clone());
    let mut seen_in_context = 0;
    recent.retain(|entry| {
        if entry.local == item.local && entry.scope_id == item.scope_id {
            seen_in_context += 1;
            seen_in_context <= MAX_RECENT_PER_CONTEXT
        } else {
            true
        }
    });
    recent.truncate(MAX_RECENT_TOTAL);
    true
}

pub(crate) fn local_shortcut_path(raw: &str) -> Option<PathBuf> {
    let raw = raw.trim();
    if raw.is_empty() {
        return None;
    }
    if raw == "~" {
        return Some(local_home());
    }
    if let Some(rest) = raw.strip_prefix("~/").or_else(|| raw.strip_prefix("~\\")) {
        return Some(local_home().join(rest));
    }
    Some(PathBuf::from(raw))
}

pub(crate) fn resolve_remote_shortcut_path(raw: &str, home: &RemotePath) -> RemotePath {
    let raw = raw.trim();
    if raw.is_empty() {
        return home.clone();
    }
    if raw.starts_with('/') {
        return RemotePath::from(raw);
    }
    if raw == "~" {
        return home.clone();
    }
    if let Some(rest) = raw.strip_prefix("~/") {
        return home.join(rest);
    }
    home.join(raw)
}

fn normalize_local_shortcut_path(raw: &str) -> Result<String, &'static str> {
    let raw = raw.trim();
    if raw.is_empty() {
        return Ok(String::new());
    }
    if raw.chars().any(char::is_control) {
        return Err(tr("路径不能包含控制字符。"));
    }
    if raw == "~" || raw.starts_with("~/") || raw.starts_with("~\\") {
        return Ok(display_local_path(
            &local_shortcut_path(raw).expect("non-empty local path"),
        ));
    }
    let path = PathBuf::from(raw);
    if !path.is_absolute() {
        return Err(tr("请输入绝对路径或 ~ 开头的路径。"));
    }
    Ok(display_local_path(&path))
}

fn normalize_remote_shortcut_path(raw: &str) -> Result<String, &'static str> {
    let raw = raw.trim();
    if raw.is_empty() {
        return Ok(String::new());
    }
    if raw.chars().any(char::is_control) {
        return Err(tr("路径不能包含控制字符。"));
    }
    let trimmed = raw.trim_end_matches('/');
    if trimmed.is_empty() {
        return Ok("/".into());
    }
    Ok(trimmed.into())
}

fn default_shortcut_name(local_path: &str, remote_path: &str) -> String {
    let source = if !remote_path.trim().is_empty() {
        remote_path.trim()
    } else {
        local_path.trim()
    };
    let name = source
        .trim_end_matches(['/', '\\'])
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or_default();
    if name.is_empty() || name == "~" || name == "." {
        tr("快捷目录").to_owned()
    } else {
        name.to_owned()
    }
}

pub(crate) fn shortcut_scope_description(editor: &ShortcutEditor) -> String {
    if crate::i18n::english() {
        match editor.scope {
            SftpScope::Server => format!("Applies only to server “{}”.", editor.server_name),
            SftpScope::Group => format!("Applies to every server in group “{}”.", editor.group),
            SftpScope::Global => "Applies to all remote servers.".into(),
        }
    } else {
        match editor.scope {
            SftpScope::Server => format!("仅对服务器「{}」生效。", editor.server_name),
            SftpScope::Group => format!("对分组「{}」内的所有服务器生效。", editor.group),
            SftpScope::Global => "对所有远程服务器生效。".into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shortcut(name: &str, scope: SftpScope, scope_id: &str, path: &str) -> SavedSftpShortcut {
        SavedSftpShortcut {
            id: name.into(),
            name: name.into(),
            remote_path: path.into(),
            scope,
            scope_id: scope_id.into(),
            ..Default::default()
        }
    }

    fn recent(path: &str, local: bool, scope_id: &str) -> SavedSftpRecent {
        SavedSftpRecent {
            path: path.into(),
            local,
            scope_id: scope_id.into(),
        }
    }

    #[test]
    fn shortcut_scopes_match_server_group_and_all_remote_servers() {
        assert!(scope_matches(
            SftpScope::Server,
            "server-a",
            "server-a",
            "prod"
        ));
        assert!(!scope_matches(
            SftpScope::Server,
            "server-a",
            "server-b",
            "prod"
        ));
        assert!(scope_matches(
            SftpScope::Group,
            "prod",
            "server-b",
            " prod "
        ));
        assert!(!scope_matches(SftpScope::Group, "prod", "server-b", "test"));
        assert!(scope_matches(SftpScope::Global, "", "server-a", "prod"));
        assert!(scope_matches(SftpScope::Global, "ignored", "server-b", ""));
        assert!(!scope_matches(SftpScope::Group, "", "server-a", ""));
    }

    #[test]
    fn default_directory_prefers_server_over_group_over_global() {
        let mut server = shortcut("server", SftpScope::Server, "srv-1", "/srv/server");
        server.default_on_connect = true;
        let mut group = shortcut("group", SftpScope::Group, "prod", "/srv/group");
        group.default_on_connect = true;
        let mut global = shortcut("global", SftpScope::Global, "", "/srv/global");
        global.default_on_connect = true;
        let shortcuts = vec![global.clone(), group.clone(), server.clone()];
        assert_eq!(
            default_shortcut(&shortcuts, "srv-1", "prod").as_deref(),
            Some("/srv/server")
        );
        assert_eq!(
            default_shortcut(&shortcuts, "srv-2", "prod").as_deref(),
            Some("/srv/group")
        );
        assert_eq!(
            default_shortcut(&shortcuts, "srv-2", "test").as_deref(),
            Some("/srv/global")
        );
        let mut disabled = server;
        disabled.default_on_connect = false;
        assert_eq!(
            default_shortcut(&[disabled, global], "srv-1", "test").as_deref(),
            Some("/srv/global")
        );
    }

    #[test]
    fn recent_folders_dedupe_and_keep_ten_per_context() {
        let mut history = Vec::new();
        for index in 0..12 {
            assert!(remember_recent(
                &mut history,
                recent(&format!("/remote/{index}"), false, "srv-1")
            ));
        }
        assert_eq!(history.len(), 10);
        assert_eq!(history[0].path, "/remote/11");
        assert_eq!(history[9].path, "/remote/2");

        assert!(remember_recent(
            &mut history,
            recent("/remote/5", false, "srv-1")
        ));
        assert_eq!(history.len(), 10);
        assert_eq!(history[0].path, "/remote/5");
        assert_eq!(
            history
                .iter()
                .filter(|entry| entry.path == "/remote/5")
                .count(),
            1
        );

        assert!(!remember_recent(
            &mut history,
            recent("/remote/5", false, "srv-1")
        ));
        assert!(remember_recent(
            &mut history,
            recent("/remote/5", false, "srv-2")
        ));
        assert!(remember_recent(&mut history, recent("/local", true, "")));
        assert_eq!(history[0].path, "/local");
        assert_eq!(history[1].path, "/remote/5");
        assert_eq!(
            history
                .iter()
                .filter(|entry| !entry.local && entry.scope_id == "srv-1")
                .count(),
            10
        );
    }

    #[test]
    fn shortcut_paths_expand_home_and_validate_inputs() {
        assert_eq!(local_shortcut_path("~"), Some(local_home()));
        assert_eq!(
            local_shortcut_path("~/deploy"),
            Some(local_home().join("deploy"))
        );
        assert_eq!(
            normalize_local_shortcut_path("~/deploy").unwrap(),
            display_local_path(&local_home().join("deploy"))
        );
        assert!(normalize_local_shortcut_path("relative/path").is_err());
        assert_eq!(
            normalize_remote_shortcut_path(" /opt/capaa/logs/ ").unwrap(),
            "/opt/capaa/logs"
        );
        assert_eq!(normalize_remote_shortcut_path("/").unwrap(), "/");
        assert!(normalize_remote_shortcut_path("/opt/bad\npath").is_err());

        let home = RemotePath::from("/home/clog");
        assert_eq!(
            resolve_remote_shortcut_path("/opt/capaa", &home).to_string(),
            "/opt/capaa"
        );
        assert_eq!(
            resolve_remote_shortcut_path("~/logs", &home).to_string(),
            "/home/clog/logs"
        );
        assert_eq!(
            resolve_remote_shortcut_path("logs", &home).to_string(),
            "/home/clog/logs"
        );
    }

    #[test]
    fn shortcut_name_falls_back_to_the_folder_name() {
        assert_eq!(
            default_shortcut_name("/work/target", "/opt/capaa/logs/"),
            "logs"
        );
        assert_eq!(default_shortcut_name("/work/target", ""), "target");
        assert_eq!(default_shortcut_name("", "/"), tr("快捷目录"));
    }
}
