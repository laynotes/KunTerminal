//! File identities open a separate SFTP channel. The IDE shell only changes
//! user in response to an explicit terminal action or its own login command.
use super::*;
use gpui_kit::SharedString;
use kun_core::ai::available_switch_actions;
use kun_core::switch_user::{SwitchPlan, resolve_switch, switch_password};

#[cfg(test)]
mod tests;

pub(super) enum FileIdentity {
    Login,
    Temporary { name: String, password: String },
    Saved(SwitchActionInfo),
}

impl IdeState {
    pub(in crate::app) fn matches_host(&self, saved: &Connection) -> bool {
        self.profile.as_ref().is_some_and(|profile| {
            !profile.id.is_empty()
                && profile.id == saved.id
                && profile.host == saved.host
                && profile.port == saved.port
                && profile.username == saved.username
                && !crate::app::connections::is_ftp(saved)
        })
    }

    fn dirty_files(&self, cx: &App) -> Vec<(RemotePath, SharedString)> {
        self.documents
            .iter()
            .filter_map(|doc| {
                let editor = doc.editor.as_ref()?;
                let text = editor.read(cx).value();
                (text.as_ref() != doc.saved).then(|| (doc.path.clone(), text))
            })
            .collect()
    }

    fn has_unconfirmed_edits(&self, confirmed: &[(RemotePath, SharedString)], cx: &App) -> bool {
        self.dirty_files(cx)
            .iter()
            .any(|file| !confirmed.contains(file))
    }
}

// Resolve the actual decrypted command again. A menu can remain open while
// the user edits a resource, its scope, or the saved profile in another window.
fn checked_plan(
    host: &Connection,
    action: &SwitchActionInfo,
    command: &CustomCommand,
) -> Result<SwitchPlan, CoreError> {
    resolve_switch(command)
        .filter(|plan| {
            command.id == action.id
                && command.matches_context(Some(&host.id), Some(&host.group))
                && plan.target == action.target_user
                && plan.display() == action.strategy_display
        })
        .ok_or_else(|| CoreError::Validation("切换用户命令已修改，请重新选择".into()))
}

impl KunTerminalApp {
    pub(crate) fn ide_switch_actions(&self, host: &str) -> Vec<SwitchActionInfo> {
        let config = self.config_store.load_readonly();
        if config
            .state
            .connections
            .iter()
            .any(|p| p.id == host && self.ide.matches_host(p))
        {
            available_switch_actions(&config, host)
        } else {
            Vec::new()
        }
    }

    pub(super) fn switch_file_identity(
        &mut self,
        identity: FileIdentity,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (Some(client), Some(profile)) = (self.ide.client.clone(), self.ide.profile.clone())
        else {
            return;
        };
        let dirty = self.ide.dirty_files(cx);
        let answer = (!dirty.is_empty()).then(|| {
            let target = match &identity {
                FileIdentity::Login => &profile.username,
                FileIdentity::Temporary { name, .. } => name,
                FileIdentity::Saved(action) => &action.target_user,
            };
            crate::views::confirm::Confirm::new(
                gpui_kit::assets::IconName::UserCheck,
                tr("切换远端文件用户？"),
                tr("切换后会关闭当前文件，未保存的修改将丢弃。"),
                tr("切换"),
            )
            .panel(format!("{} → {target}", self.ide.user))
            .danger()
            .open(window, cx)
        });
        let store = self.config_store.clone();
        let backend = self.backend.clone();
        let root = self.ide.root.clone();
        self.ide.busy = true;
        self.ide.message = None;
        cx.spawn_in(window, async move |this, cx| {
            if let Some(answer) = answer
                && answer.await.ok() != Some(true)
            {
                let _ = this.update(cx, |app, cx| {
                    app.ide.busy = false;
                    app.ide.pending_terminal_open = None;
                    cx.notify();
                });
                return;
            }
            let result = cx
                .background_executor()
                .spawn(async move {
                    let route = store.saved_ssh_route(&profile, false)?;
                    let known_hosts = store.config_dir().join("known_hosts");
                    let target = &route.target;
                    let (next, user, action) = match identity {
                        FileIdentity::Login => (
                            backend.open_sftp_with_hops(target, &route.hops, route.keepalive)?,
                            target.username.clone(),
                            None,
                        ),
                        FileIdentity::Temporary { name, password } => (
                            SftpConnection::connect_as_with_hops(
                                target,
                                &route.hops,
                                route.keepalive,
                                &known_hosts,
                                &name,
                                &password,
                            )?,
                            name,
                            None,
                        ),
                        FileIdentity::Saved(action) => {
                            let command = store.read_command_with_secrets(&action.id)?;
                            let plan = checked_plan(target, &action, &command)?;
                            let password = switch_password(&command).map_err(|_| {
                                CoreError::Validation("请重新设置快捷命令密码".into())
                            })?;
                            let next = SftpConnection::connect_with_switch_plan(
                                target,
                                &route.hops,
                                route.keepalive,
                                &known_hosts,
                                &plan,
                                password.as_deref(),
                            )?;
                            (next, plan.target, Some(action))
                        }
                    };
                    // A less privileged account may have no access to the old root.
                    let home = RemotePath::from(".");
                    let directory = match root {
                        Some(old) if old != home => {
                            next.list(&old).or_else(|_| next.list(&home))?
                        }
                        _ => next.list(&home)?,
                    };
                    Ok::<_, CoreError>((next, user, action, directory))
                })
                .await;
            let retry = this
                .update(cx, |app, cx| {
                    let ide = &mut app.ide;
                    if !ide
                        .client
                        .as_ref()
                        .is_some_and(|previous| Arc::ptr_eq(previous, &client))
                    {
                        ide.pending_terminal_open = None;
                        return None;
                    }
                    ide.busy = false;
                    match result {
                        Err(err) => {
                            ide.pending_terminal_open = None;
                            ide.feedback(false, err.to_string(), cx);
                        }
                        // The editor remains live while establishing SSH. Discard only
                        // edits that were included in the user's original confirmation.
                        Ok(_) if ide.has_unconfirmed_edits(&dirty, cx) => {
                            ide.pending_terminal_open = None;
                            ide.feedback(false, "切换期间文件又被修改，已保留原用户和文件。", cx);
                        }
                        Ok((next, user, action, directory)) => {
                            ide.client = Some(Arc::new(next));
                            ide.user = user;
                            ide.file_switch = action;
                            ide.root = Some(directory.path.clone());
                            ide.folders = vec![IdeFolder {
                                directory,
                                open: true,
                            }];
                            ide.loading.clear();
                            ide.pending_directory = None;
                            ide.pending_ai_writes.clear();
                            ide.ai_refresh_observer = None;
                            ide.documents.clear();
                            ide.active = None;
                        }
                    }
                    let retry = ide.pending_terminal_open.take();
                    cx.notify();
                    retry
                })
                .ok()
                .flatten();
            if let Some(pending) = retry {
                let _ = this.update_in(cx, |app, window, cx| {
                    app.switch_tab(crate::app::MainTab::Ide, window, cx);
                    app.open_resolved_terminal_path(pending, window, cx);
                });
            }
        })
        .detach();
    }

    pub(super) fn sync_ide_terminal(
        &mut self,
        session: &str,
        action: Option<SwitchActionInfo>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (Some(terminal), Some(profile)) = (self.ide.terminal.clone(), &self.ide.profile) else {
            return;
        };
        let view = terminal.read(cx);
        if session.is_empty()
            || session != view.session_id
            || view.connection_id.as_deref() != Some(&profile.id)
            || view.status != TerminalSessionStatus::Active
        {
            return;
        }
        self.ide.layout.terminal_collapsed = false;
        let focus = view.focus_handle.clone();
        window.focus(&focus, cx);
        if let Some(action) = action {
            if !self.ide_switch_actions(&profile.id).contains(&action) {
                self.ide
                    .feedback(false, "切换用户命令已修改，请重新选择", cx);
                return;
            }
            terminal.update(cx, |view, cx| {
                view.run_switch_command(&action.id, &action.target_user, cx)
            });
        } else {
            let view = terminal.read(cx);
            let Some(command) = self
                .ide
                .root
                .as_ref()
                .and_then(|path| path.to_str().ok())
                .filter(|_| view.shell_os != "windows")
                .and_then(crate::terminal_view::directory_command)
            else {
                self.ide.feedback(
                    false,
                    "仅支持无控制字符的 UTF-8 绝对目录和 Unix Shell。",
                    cx,
                );
                return;
            };
            if !view.can_sync_ide_directory() {
                self.ide.feedback(false, "请先回到空闲的命令提示符", cx);
                return;
            }
            terminal.update(cx, |view, cx| view.run_command_snippet(&command, cx));
        }
    }
}
