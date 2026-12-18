use super::*;
use crate::{i18n::tr, terminal_view::directory_command, views::controls::warning_notification};
use gpui_kit::component::WindowExt;

impl BrowserPane {
    pub(crate) fn terminal_profile(&self) -> Option<&str> {
        let remote = self.remote.as_ref()?;
        matches!(remote.client.as_ref(), RemoteClient::Sftp(_)).then_some(&remote.id)
    }
}

impl KunTerminalApp {
    pub(crate) fn open_terminal_files(
        &mut self,
        conn: Connection,
        directory: Option<RemotePath>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let address = endpoint_address(&conn.username, &conn.host, conn.port);
        let attached = [Side::Right, Side::Left].into_iter().find(|&side| {
            let pane = self.sftp.pane(side);
            pane.terminal_profile() == Some(conn.id.as_str())
                && pane
                    .remote
                    .as_ref()
                    .is_some_and(|remote| remote.address == address && !remote.client.is_closed())
        });
        let side = attached.unwrap_or(Side::Right);
        if !self.sftp.can_choose_server(side)
            || self.connection_ui.progress.is_some()
            || self.connection_ui.confirmation.is_some()
        {
            window.push_notification(
                warning_notification(tr("请先完成正在进行的连接或文件操作。"), cx),
                cx,
            );
            return;
        }
        self.sftp.end_address_edit(window, cx);
        self.switch_tab(MainTab::Sftp, window, cx);
        if attached.is_some() {
            if let Some(path) = directory {
                self.browse_terminal_directory(side, path, window, cx);
            }
        } else {
            self.connect_terminal_sftp(conn, side, directory, window, cx);
        }
    }

    pub(in crate::app) fn browse_terminal_directory(
        &mut self,
        side: Side,
        path: RemotePath,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let pane = self.sftp.pane_mut(side);
        let path = BrowsePath::Remote(path);
        if pane
            .files
            .directory
            .as_ref()
            .is_some_and(|d| d.path == path)
            && !pane.files.loading
        {
            return;
        }
        // Invalidate an older asynchronous refresh, not any running transfer.
        pane.revision += 1;
        self.read_file_directory(side, path, window, cx);
    }

    pub(super) fn open_sftp_terminal(
        &mut self,
        side: Side,
        id: &str,
        path: RemotePath,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let pane = self.sftp.pane(side);
        if pane.terminal_profile() != Some(id) {
            return;
        }
        let Some(conn) = self.saved_ssh_connection(id).filter(|profile| {
            pane.remote.as_ref().is_some_and(|remote| {
                remote.address == endpoint_address(&profile.username, &profile.host, profile.port)
            })
        }) else {
            self.report_endpoint_result(
                side,
                false,
                tr("SSH 连接配置已移除或目标已更改，请重新连接。").into(),
                cx,
            );
            return;
        };
        if self.connection_ui.progress.is_some() || self.connection_ui.confirmation.is_some() {
            self.report_endpoint_result(
                side,
                false,
                tr("请先完成正在进行的连接或文件操作。").into(),
                cx,
            );
            return;
        }
        let Some(path) = path.to_str().ok().filter(|path| {
            !conn.os_type.eq_ignore_ascii_case("windows") && directory_command(path).is_some()
        }) else {
            self.report_endpoint_result(
                side,
                false,
                tr("仅支持无控制字符的 UTF-8 绝对目录和 Unix Shell。").into(),
                cx,
            );
            return;
        };
        self.sftp.end_address_edit(window, cx);
        self.current_tab = MainTab::Terminal;
        let jump_notice = self.resolved_jump_connecting_notice(&conn);
        self.terminal_workspace.update(cx, |ws, cx| {
            ws.open_ssh_directory(conn, path.to_owned(), jump_notice, window, cx)
        });
        self.present_ssh_confirmation(window, cx);
        cx.notify();
    }
}
