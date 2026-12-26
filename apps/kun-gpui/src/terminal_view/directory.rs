//! File navigation uses paths only. The OSC authority must never select a
//! connection or a local filesystem. The SSH pane determines the peer.
use gpui_kit::component::Disableable;
use gpui_kit::{AnyElement, Context, div, prelude::*, px, relative};
use kun_core::sftp::RemotePath;
use kun_proto::CustomCommand;

use super::{KunTheme, TerminalSessionStatus, TerminalView};
use crate::i18n::tr;
use crate::views::controls::micro_button;

pub(super) fn osc_directory(params: &[&[u8]]) -> Option<RemotePath> {
    let [b"7", parts @ ..] = params else {
        return None;
    };
    // vte splits OSC parameters at semicolons, including those in a path.
    if parts.iter().map(|s| s.len()).sum::<usize>() > 16 * 1024 {
        return None;
    }
    let uri = parts.join(&b';');
    let location = uri.strip_prefix(b"file://")?;
    let path = &location[location.iter().position(|&b| b == b'/')?..];
    let mut bytes = Vec::with_capacity(path.len());
    let mut input = path.iter().copied();
    while let Some(byte) = input.next() {
        let decoded = if byte == b'%' {
            let high = char::from(input.next()?).to_digit(16)?;
            let low = char::from(input.next()?).to_digit(16)?;
            (high * 16 + low) as u8
        } else {
            byte
        };
        if decoded.is_ascii_control() {
            return None;
        }
        bytes.push(decoded);
    }
    Some(RemotePath::from(bytes))
}

// Only shell-generated input is sent. Unrepresentable names must not go
// through a lossy conversion, and a control byte could terminate a PTY line.
pub(crate) fn directory_command(path: &str) -> Option<String> {
    if !path.starts_with('/') || path.chars().any(char::is_control) {
        return None;
    }
    let mut line = String::from("cd -- '");
    for ch in path.chars() {
        match ch {
            '\'' => line.push_str("'\\''"),
            // Quote backslashes outside single quotes too, since some
            // interactive shells allow escaped quotes inside single quotes.
            '\\' => line.push_str("'\\\\'"),
            _ => line.push(ch),
        }
    }
    line.push('\'');
    (line.len() < 4096).then_some(line)
}

impl TerminalView {
    fn available_for_directory_command(&self) -> bool {
        self.status == TerminalSessionStatus::Active
            && self.shell_os != "windows"
            && self.command_run.is_none()
            && self.capture.is_none()
            && !self.engine.is_alt_screen()
            && self.ime_marked_text.is_empty()
    }

    fn available_for_directory(&self) -> bool {
        self.connection_id.is_some() && self.available_for_directory_command()
    }

    pub(crate) fn can_reuse_for_directory(&self) -> bool {
        self.available_for_directory()
            && self.pending_directory.is_none()
            && self.integration_at_prompt()
    }

    // An explicit action in the selected IDE shell may use an idle ordinary
    // prompt. Automatic pane selection above still requires OSC integration.
    pub(crate) fn can_sync_ide_directory(&self) -> bool {
        self.available_for_directory() && self.ready_for_ide_command()
    }

    pub(crate) fn ready_for_ide_command(&self) -> bool {
        self.pending_directory.is_none()
            && self.alias_inject.is_none()
            && !self.history_in_command()
            && self.history_at_prompt()
    }

    // Only used for a newly created, unbound SSH terminal. The existing
    // login runner waits for the first prompt and cancels on manual input.
    pub(crate) fn start_pending_directory(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.pending_directory.take() else {
            return;
        };
        if let Some(command) = directory_command(&path)
            && self.available_for_directory_command()
        {
            self.start_login_command(
                CustomCommand {
                    command,
                    ..Default::default()
                },
                cx,
            );
        } else {
            self.notice(tr("当前终端不支持自动切换目录"), cx);
        }
    }

    // A login command can change user, prompt for a password or start a
    // foreground program. Never append a second command to such a login.
    pub(super) fn render_directory_action(
        &self,
        theme: &KunTheme,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let path = self.pending_directory.as_ref()?;
        if self.status != TerminalSessionStatus::Active || self.command_run.is_some() {
            return None;
        }
        Some(
            div()
                .absolute()
                .right(px(18.))
                .bottom(px(10.))
                .max_w(relative(0.95))
                .occlude()
                .flex()
                .items_center()
                .gap(px(5.))
                .pl(px(9.))
                .pr(px(4.))
                .py(px(4.))
                .rounded(px(7.))
                .bg(theme.surface)
                .border_1()
                .border_color(theme.line)
                .text_xs()
                .text_color(theme.secondary_text())
                .child(div().min_w_0().truncate().child(path.clone()))
                .child(
                    micro_button("sftp-enter-directory", tr("进入目录"))
                        .disabled(
                            !self.available_for_directory_command() || !self.history_at_prompt(),
                        )
                        .on_click(cx.listener(|view, _, window, cx| {
                            if view.available_for_directory_command()
                                && view.history_at_prompt()
                                && let Some(path) = view.pending_directory.take()
                                && let Some(command) = directory_command(&path)
                            {
                                view.run_command_snippet(&command, cx);
                                window.focus(&view.focus_handle, cx);
                                cx.notify();
                            }
                        })),
                )
                .child(
                    micro_button("sftp-dismiss-directory", tr("取消")).on_click(cx.listener(
                        |view, _, window, cx| {
                            view.pending_directory = None;
                            window.focus(&view.focus_handle, cx);
                            cx.notify();
                        },
                    )),
                )
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::{TestAppContext, test::TestWindowExt};
    use kun_terminal::{PtyError, PtyEvent, TerminalTransport};
    use std::{sync::Arc, time::Duration};

    #[gpui_kit::test]
    fn bound_login_command_runs_alone_until_directory_is_confirmed(cx: &mut TestAppContext) {
        struct Sink(async_channel::Sender<Vec<u8>>);
        impl TerminalTransport for Sink {
            fn write(&self, data: &[u8]) -> Result<(), PtyError> {
                self.0.try_send(data.to_vec()).unwrap();
                Ok(())
            }
            fn resize(&self, _: u16, _: u16) -> Result<(), PtyError> {
                Ok(())
            }
            fn close(&self) {}
        }

        cx.update(gpui_kit::init);
        let (output, events) = async_channel::unbounded();
        let (sink, writes) = async_channel::unbounded();
        let (view, cx) = cx.add_window_view(|_, cx| {
            let mut view = TerminalView::new(
                "session".into(),
                "pane".into(),
                "SSH",
                Some("test".into()),
                Arc::new(Sink(sink)),
                crate::theme::ThemeSkin::Paper,
                14.,
                cx,
            );
            view.start_output(events, false, cx);
            view.pending_directory = Some("/from sftp".into());
            view.start_login_command(
                CustomCommand {
                    command: "whoami".into(),
                    ..Default::default()
                },
                cx,
            );
            view
        });
        let send = |line: &str| {
            output
                .try_send(PtyEvent::Data(line.as_bytes().to_vec()))
                .unwrap()
        };
        send("user@host $ ");
        cx.run_until_parked();
        cx.executor().advance_clock(Duration::from_millis(200));
        assert_eq!(writes.try_recv().unwrap(), b"whoami");
        assert_eq!(writes.try_recv().unwrap(), b"\r");
        send("whoami\r\nuser\r\nuser@host $ ");
        cx.run_until_parked();
        cx.executor().advance_clock(Duration::from_millis(200));
        assert!(writes.is_empty());
        cx.update(|window, app| {
            window.render_frame(app);
            window.click("sftp-enter-directory", app);
            assert!(view.read(app).pending_directory.is_none());
        });
        assert_eq!(writes.try_recv().unwrap(), b"cd -- '/from sftp'");
        assert_eq!(writes.try_recv().unwrap(), b"\r");
        assert!(writes.is_empty());
    }

    #[test]
    fn osc_seven_preserves_remote_bytes_and_discards_untrusted_authority() {
        assert_eq!(
            osc_directory(&[b"7", b"file://other.invalid/a%20b/%E4%B8%AD%25", b"next"]).unwrap(),
            "/a b/中%;next"
        );
        assert_eq!(osc_directory(&[b"7", b"file:///"]).unwrap(), "/");
        assert_eq!(
            osc_directory(&[b"7", b"file://localhost/%ff"])
                .unwrap()
                .as_bytes(),
            b"/\xff"
        );
        for invalid in [
            "file://host",
            "file://host/%",
            "file://host/%0A",
            "file://host/%00",
            "ssh://host/path",
            "file:relative",
        ] {
            assert!(osc_directory(&[b"7", invalid.as_bytes()]).is_none());
        }
    }

    #[test]
    fn shell_directories_must_be_absolute_and_control_free() {
        for invalid in ["", "-", "../a", "/x\nwhoami", "/a\rb", "/x\x1b[200~"] {
            assert!(directory_command(invalid).is_none());
        }
        assert!(directory_command(&format!("/{}", "x".repeat(4096))).is_none());
        assert_eq!(directory_command("/etc").unwrap(), "cd -- '/etc'");
    }

    #[cfg(unix)]
    #[test]
    fn literal_directory_is_one_argument_even_with_shell_metacharacters() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp
            .path()
            .join("one \\'two; $HOME $(printf hi) `date` ! 中文\\");
        std::fs::create_dir(&path).unwrap();
        let command = directory_command(path.to_str().unwrap()).unwrap();
        let result = std::process::Command::new("/bin/sh")
            .args(["-c", &format!("{command} && pwd -P")])
            .output()
            .unwrap();
        assert!(result.status.success());
        assert_eq!(
            String::from_utf8(result.stdout).unwrap().trim_end(),
            path.canonicalize().unwrap().to_str().unwrap()
        );
    }
}
