use super::*;
use crate::app::sftp::Side;
use crate::update_install;
use gpui_kit::{PromptLevel, Window};
use kun_core::daemon::{DaemonBackend, PROTOCOL_VERSION};

/// Compare exact sessions when returning from the native prompt or staging
/// worker. A new pane must not inherit consent given for an older session.
#[derive(Debug, Default, PartialEq, Eq)]
struct Restart {
    windows: usize,
    sessions: Vec<(String, bool)>,
    forwards: Vec<(String, String)>,
    file_connections: usize,
    daemon: bool,
}

impl Restart {
    fn inspect(cx: &App) -> Result<Self, String> {
        let runtime = cx.global::<DesktopRuntime>();
        if runtime.quitting {
            return Err(t("应用正在退出。", "The app is quitting.").into());
        }
        let mut plan = Self {
            daemon: runtime.backend.is_daemon(),
            forwards: runtime.port_forwards.active_forward_ids(),
            ..Self::default()
        };
        for window in &cx.global::<Center>().windows {
            let Some(entity) = window.upgrade() else {
                continue;
            };
            let app = entity.read(cx);
            plan.windows += 1;
            if !app.sftp.queued.is_empty()
                || !app.sftp.transfers.is_empty()
                || !app.sftp.conflicts.is_empty()
                || app.sftp.file_operation.is_some()
            {
                return Err(t(
                    "请先完成所有窗口中的文件传输和文件操作。",
                    "Finish file transfers and file operations in all windows first.",
                )
                .into());
            }
            if app
                .ide
                .documents
                .iter()
                .any(|file| file.saving || file.dirty(cx))
                || app.ide.busy
                || app.ide.prompt.is_some()
            {
                return Err(t(
                    "请先保存所有窗口中的 Cloud IDE 文件并完成当前操作。",
                    "Finish Cloud IDE operations and save your files in all windows first.",
                )
                .into());
            }
            let ws = app.terminal_workspace.read(cx);
            if app.preferences.daemon_stopping
                || app.connection_ui.editor.is_some()
                || app.connection_ui.group_editor.is_some()
                || app.connection_ui.confirmation.is_some()
                || app.connection_ui.progress.is_some()
                || ws.update_blocked(cx)
            {
                return Err(t(
                    "请先完成连接、编辑或正在进行的终端任务。",
                    "Finish pending connections, edits or terminal tasks first.",
                )
                .into());
            }
            plan.sessions.extend(ws.open_sessions(cx));
            if let Some(terminal) = &app.ide.terminal {
                let pane = terminal.read(cx);
                if pane.status == crate::terminal_view::TerminalSessionStatus::Active {
                    plan.sessions.push((pane.session_id.clone(), true));
                }
            }
            for side in [Side::Left, Side::Right] {
                let pane = app.sftp.pane(side);
                if pane.connecting {
                    return Err(t(
                        "文件连接正在建立，请稍后再试。",
                        "A file connection is opening. Try again later.",
                    )
                    .into());
                }
                plan.file_connections += usize::from(pane.remote.is_some());
            }
        }
        if plan.windows == 0 {
            return Err(t(
                "没有可用于安装更新的窗口。",
                "No application window is available for this update.",
            )
            .into());
        }
        plan.sessions.sort();
        Ok(plan)
    }

    fn warning(&self) -> String {
        let ssh = self.sessions.iter().filter(|(_, ssh)| *ssh).count();
        let local = self.sessions.len() - ssh;
        let (windows, files, forwards) = (self.windows, self.file_connections, self.forwards.len());
        let mut text = if crate::i18n::english() {
            format!(
                "Windows: {windows}  ·  SSH: {ssh}  ·  Local: {local}\nFile connections: {files}  ·  Port forwards: {forwards}\n\nAll windows will close. File connections and forwards will stop."
            )
        } else {
            format!(
                "{windows} 个窗口 · {ssh} 个 SSH 会话 · {local} 个本地终端\n{files} 个文件连接 · {forwards} 条端口转发\n\n安装会关闭所有窗口，断开文件连接并停止转发。"
            )
        };
        if !self.sessions.is_empty() {
            text.push_str(if self.daemon {
                t(
                    "后台会话将尝试恢复，请先保存工作。",
                    " The app will try to reattach background sessions. Save your work first.",
                )
            } else {
                t(
                    "当前终端会话将断开，请先保存工作。",
                    " Active terminals will disconnect. Save your work first.",
                )
            });
        }
        text
    }
}

fn check_service(running: bool, protocol: u16) -> Result<(), String> {
    if running && (cfg!(windows) || protocol != PROTOCOL_VERSION) {
        return Err(t("请先保存工作，并在「基础设置」中停止后台会话服务后重试。","Save your work and stop the background session service in General settings before retrying.").into());
    }
    Ok(())
}

fn check_unchanged(approved: &Restart, cx: &App) -> Result<(), String> {
    if Restart::inspect(cx)? != *approved {
        return Err(t(
            "窗口、会话或端口转发已变化，请重新确认安装。",
            "Windows, sessions or forwards changed. Confirm installation again.",
        )
        .into());
    }
    Ok(())
}

impl Center {
    fn finish_install(result: Result<(), String>, cx: &mut App) {
        let state = cx.global_mut::<Self>();
        match result {
            Ok(()) => {
                state.activity = Activity::Restarting;
                cx.quit();
            }
            Err(problem) => {
                state.activity = Activity::Idle;
                state.problem = Some(problem);
            }
        }
    }

    pub(super) fn request_install(window: &mut Window, cx: &mut App) {
        let state = cx.global::<Self>();
        if state.busy() {
            return;
        }
        let (Some(release), Some(package)) = (state.offer.clone(), state.package.clone()) else {
            return;
        };
        let approved = match Restart::inspect(cx) {
            Ok(risk) => risk,
            Err(message) => {
                cx.global_mut::<Self>().problem = Some(message);
                return;
            }
        };
        let title = if cfg!(windows) {
            t("退出并打开更新安装程序？", "Quit and open the installer?")
        } else {
            t(
                "安装更新并重启 KunTerminal？",
                "Install and restart KunTerminal?",
            )
        };
        let detail = format!("v{VERSION} → v{}\n{}", release.version, approved.warning());
        let answer = window.prompt(
            PromptLevel::Warning,
            title,
            Some(&detail),
            &[t("稍后安装", "Later"), t("继续安装", "Continue")],
            cx,
        );
        let dir = cx
            .global::<DesktopRuntime>()
            .config
            .config_dir()
            .join("run");
        let state = cx.global_mut::<Self>();
        state.problem = None;
        state.activity = Activity::Confirming;
        cx.spawn(async move |cx| {
            if answer.await.ok() != Some(1) {
                cx.update(|cx| cx.global_mut::<Self>().activity = Activity::Idle);
                return;
            }
            if let Err(error) = cx.update(|cx| check_unchanged(&approved, cx)) {
                cx.update(|cx| Self::finish_install(Err(error), cx));
                return;
            }
            cx.update(|cx| cx.global_mut::<Self>().activity = Activity::Preparing);
            let prepared = cx
                .background_executor()
                .spawn(async move {
                    let prepared =
                        update_install::prepare(&package.path, &release.version, &release.sha256)?;
                    // Never stop a daemon on behalf of the user.
                    check_service(DaemonBackend::status(&dir).running, release.daemon_protocol)?;
                    Ok::<_, String>(prepared)
                })
                .await;
            cx.update(|cx| {
                let result = prepared.and_then(|prepared| {
                    check_unchanged(&approved, cx)?;
                    cx.global_mut::<DesktopRuntime>().flush().map_err(|e| {
                        format!(
                            "{} {e}",
                            t("保存布局失败。", "Could not save window layout.")
                        )
                    })?;
                    update_install::launch(prepared)
                });
                Self::finish_install(result, cx);
            });
        })
        .detach();
    }
}

#[test]
fn incompatible_service_cannot_be_replaced_silently() {
    assert!(check_service(true, 0).is_err());
    assert!(check_service(false, 0).is_ok());
    assert_eq!(
        check_service(true, PROTOCOL_VERSION).is_ok(),
        !cfg!(windows)
    );
}
