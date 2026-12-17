use super::*;
use crate::theme::ThemeSkin;
use gpui_kit::{Entity, TestAppContext, VisualTestContext, test::TestWindowExt};
use kun_core::ConfigStore;
use kun_terminal::{PtyError, PtyEvent, ReplayChunk, TerminalTransport};
use std::sync::{Arc, Mutex};

fn switch_template() -> CustomCommand {
    CustomCommand {
        id: "switch".into(),
        steps: [
            ("", "su - root", false),
            ("Password:", " demo 密码 ", true),
            ("#", "su - capaa", false),
        ]
        .into_iter()
        .enumerate()
        .map(|(i, (wait, send, secret))| CommandStep {
            id: format!("step-{i}"),
            wait_for: wait.into(),
            send: send.into(),
            secret,
        })
        .collect(),
        ..Default::default()
    }
}

fn custom_sequence() -> CustomCommand {
    let mut command = switch_template();
    command.steps[2].send = "whoami".into();
    command
}

#[test]
fn recognizes_legacy_switches_but_keeps_custom_commands_intact() {
    for wait in ["#", "出现#", "出现 #"] {
        let mut command = switch_template();
        command.steps[2].wait_for = wait.into();
        command.steps[1].send.clear();
        assert_eq!(su_target(&command), Some("capaa"));
    }
    assert!(su_target(&custom_sequence()).is_none());
    let mut cmd = switch_template();
    cmd.steps[2].wait_for = "[root@host ~]#".into();
    assert!(su_target(&cmd).is_none());
    for invalid in [
        "", "-c", "user $x", "a;id", "name\n", "bob'foo", "foo/bar", "$(id)", "a`id`",
    ] {
        assert!(!valid_su_user(invalid));
    }
    assert!(valid_su_user("svc-test_1.dev"));
}

#[test]
fn validates_all_steps_before_the_first_write() {
    let mut step = switch_template().steps.remove(1);
    assert!(validate_step(&step, 0, false).is_err());
    for wait in ["", " ", ":", "#", "Enter password:", "Password:\n"] {
        step.wait_for = wait.into();
        assert!(validate_step(&step, 1, false).is_err());
    }
    step.secret = false;
    for wait in [
        "",
        " ",
        "密码：",
        "Password:",
        "hello\nthere",
        &"#".repeat(MAX_WAIT_LEN + 1),
    ] {
        step.wait_for = wait.into();
        assert!(validate_step(&step, 1, false).is_err());
    }
    for text in ["", "whoami\rsudo", "bad\x03", "\x1b[31m"] {
        let mut command = switch_template();
        command.steps.last_mut().unwrap().send = text.into();
        assert!(CommandRun::new(command, false).is_err());
    }
}

#[test]
fn matches_split_ansi_and_utf8_but_not_a_title_echo_or_previous_line() {
    let secret = &switch_template().steps[1];
    for text in [
        "PaSSword: ",
        "密码：",
        "口令: ",
        "\x1b[31mPass\x1b[0mword: ",
    ] {
        let mut prompt = Prompt::default();
        let mut outcome = Match::Waiting;
        for byte in text.as_bytes() {
            outcome = prompt.observe(&[*byte], secret);
        }
        assert_eq!(outcome, Match::Ready);
    }
    for text in [
        "\x1b]2;Password:\x07",
        "echo Password:",
        "Password:\r\nuser$ ",
        "Password: expired",
        "New password:",
        "Password:\x1b[2K",
    ] {
        assert_ne!(
            Prompt::default().observe(text.as_bytes(), secret),
            Match::Ready
        );
    }
}

#[test]
fn errors_take_precedence_over_a_matching_prompt() {
    for text in [
        "su: Authentication failure",
        "Sorry, try again.",
        "认证失败",
        "鉴定故障",
        "Permission denied",
    ] {
        let mut prompt = Prompt::default();
        let target = &switch_template().steps[2];
        for chunk in text.as_bytes().chunks(2) {
            prompt.observe(chunk, target);
        }
        assert!(matches!(
            prompt.observe(b"\r\n[root@host ~]# ", target),
            Match::Stop(_)
        ));
    }
}

#[derive(Default)]
struct Writes(Mutex<Vec<Vec<u8>>>);

impl TerminalTransport for Writes {
    fn write(&self, bytes: &[u8]) -> Result<(), PtyError> {
        self.0.lock().unwrap().push(bytes.into());
        Ok(())
    }
    fn resize(&self, _: u16, _: u16) -> Result<(), PtyError> {
        Ok(())
    }
    fn close(&self) {}
}

struct Session {
    pane: Entity<TerminalView>,
    tx: async_channel::Sender<PtyEvent>,
    writes: Arc<Writes>,
}

impl Session {
    fn new(cx: &mut TestAppContext, restored: bool) -> (Self, &mut VisualTestContext) {
        cx.update(gpui_kit::init);
        let (tx, rx) = async_channel::unbounded();
        let writes = Arc::new(Writes::default());
        let (pane, cx) = cx.add_window_view(|_, cx| {
            let mut view = TerminalView::new(
                "session".into(),
                "pane".into(),
                "host",
                Some("profile".into()),
                writes.clone(),
                ThemeSkin::Paper,
                14.,
                cx,
            );
            view.start_output(rx, restored, cx);
            view
        });
        cx.update(|window, cx| {
            window.focus(&pane.read(cx).focus_handle.clone(), cx);
            window.render_frame(cx);
        });
        (Self { pane, tx, writes }, cx)
    }

    fn output(&self, text: &str, cx: &mut VisualTestContext) {
        self.tx
            .try_send(PtyEvent::Data(text.as_bytes().into()))
            .unwrap();
        cx.run_until_parked();
    }

    fn assert_input(&self, expected: &[&str]) {
        let writes = self.writes.0.lock().unwrap();
        assert_eq!(
            *writes,
            expected.iter().map(|s| s.as_bytes()).collect::<Vec<_>>()
        );
    }

    fn replay(&self, text: &str, cx: &mut VisualTestContext) {
        self.tx
            .try_send(PtyEvent::Replay(vec![ReplayChunk {
                cols: 80,
                rows: 24,
                data: text.as_bytes().into(),
            }]))
            .unwrap();
        cx.run_until_parked();
    }
}

#[gpui_kit::test]
fn generic_daemon_login_waits_for_each_prompt_and_never_reuses_password(cx: &mut TestAppContext) {
    let (s, cx) = Session::new(cx, false);
    let dir = tempfile::tempdir().unwrap();
    let store = ConfigStore::at(dir.path().join("config.json"));
    store
        .update_commands(|state| state.commands.push(custom_sequence()))
        .unwrap();
    let conn = store
        .save_connection(kun_proto::Connection {
            name: "test".into(),
            host: "test.invalid".into(),
            port: 22,
            username: "user".into(),
            protocol: "ssh".into(),
            login_command_id: "switch".into(),
            ..Default::default()
        })
        .unwrap();
    let command = store
        .read_login_command_with_secrets(&conn)
        .unwrap()
        .unwrap();
    s.pane
        .update(cx, |view, cx| view.start_login_command(command, cx));
    s.replay("Last login: today\r\n[user@host ~]$ \x1b[?2004h", cx);
    s.assert_input(&[]);
    cx.executor().advance_clock(SETTLE);
    s.assert_input(&["su - root\r"]);
    s.output("su - root\r\n\x1b[33m密", cx);
    cx.executor().advance_clock(SETTLE);
    s.assert_input(&["su - root\r"]);
    s.output("码：\x1b[0m ", cx);
    cx.executor().advance_clock(SETTLE);
    s.assert_input(&["su - root\r", " demo 密码 \r"]);
    s.output("\r\n[root@host ~]# ", cx);
    cx.executor().advance_clock(SETTLE);
    s.output("\r\n[capaa@host ~]$ \r\nPassword: ", cx);
    cx.executor().advance_clock(STEP_TIMEOUT);
    s.assert_input(&["su - root\r", " demo 密码 \r", "whoami\r"]);
    s.pane.read_with(cx, |view, _| {
        assert!(view.command_run.is_none());
        assert!(!view.ai_context().contains("demo"));
    });
}

#[gpui_kit::test]
fn ordinary_login_uses_bracketed_paste_once_only_after_shell_prompt(cx: &mut TestAppContext) {
    let (s, cx) = Session::new(cx, false);
    s.pane.update(cx, |view, cx| {
        view.start_login_command(
            CustomCommand {
                command: "pwd".into(),
                ..Default::default()
            },
            cx,
        )
    });
    s.output("Last login: today\r\n", cx);
    cx.executor().advance_clock(SETTLE);
    s.assert_input(&[]);
    s.output("user@host ~ % \x1b[?2004h", cx);
    cx.executor().advance_clock(SETTLE);
    s.output("\r\nuser@host ~ % ", cx);
    cx.executor().advance_clock(SETTLE);
    s.assert_input(&["\x1b[200~pwd\x1b[201~", "\r"]);
}

#[gpui_kit::test]
fn replay_and_delayed_output_after_timeout_are_ignored(cx: &mut TestAppContext) {
    let (s, cx) = Session::new(cx, true);
    s.pane.update(cx, |view, cx| {
        view.start_command(custom_sequence(), false, cx)
    });
    s.replay("old data\r\nPassword: ", cx);
    cx.executor().advance_clock(STEP_TIMEOUT);
    s.pane
        .read_with(cx, |view, _| assert!(view.command_run.is_none()));
    s.output("Password: ", cx);
    cx.executor().advance_clock(SETTLE);
    s.assert_input(&["su - root\r"]);
}

#[gpui_kit::test]
fn no_reply_to_a_transient_prompt_or_auth_failure(cx: &mut TestAppContext) {
    let (s, cx) = Session::new(cx, false);
    s.pane.update(cx, |view, cx| {
        view.start_command(custom_sequence(), false, cx)
    });
    s.output("Password:", cx);
    s.output(" expired\r\nsu: Authentication failure\r\nPassword: ", cx);
    cx.executor().advance_clock(SETTLE);
    s.assert_input(&["su - root\r"]);
    s.pane
        .read_with(cx, |view, _| assert!(view.command_run.is_none()));
}

#[gpui_kit::test]
fn cancel_disconnect_or_manual_input_disarm_pending_secret_writes(cx: &mut TestAppContext) {
    let (s, cx) = Session::new(cx, false);
    for key in ["escape", "ctrl-c", "enter", "disconnect"] {
        s.pane.update(cx, |view, cx| {
            view.start_command(custom_sequence(), false, cx);
            assert!(view.run_confirmed_command("pwd", cx).is_err());
            view.run_command_snippet("pwd", cx);
        });
        s.output("Password: ", cx);
        if key == "disconnect" {
            s.tx.try_send(PtyEvent::Exit("closed".into())).unwrap();
            cx.run_until_parked();
        } else {
            cx.update(|window, app| {
                window.render_frame(app);
                window.press(key, app);
            });
        }
        cx.executor().advance_clock(SETTLE);
        s.pane
            .read_with(cx, |view, _| assert!(view.command_run.is_none()));
    }
    s.assert_input(&[
        "su - root\r",
        "su - root\r",
        "\x03",
        "su - root\r",
        "\r",
        "su - root\r",
    ]);
}

impl Session {
    fn start_switch(&self, login: bool, cx: &mut VisualTestContext) -> (String, String) {
        let mut command = switch_template();
        command.steps[2].wait_for = "出现#".into();
        self.pane.update(cx, |view, cx| {
            if login {
                view.start_login_command(command, cx);
            } else {
                view.start_command(command, false, cx);
            }
        });
        let mut writes = self.writes.0.lock().unwrap();
        assert_eq!(writes.len(), 1);
        let command = String::from_utf8(writes.pop().unwrap()).unwrap();
        assert!(!command.contains("demo"));
        assert!(command.contains("exec /bin/su - capaa </dev/tty"));
        let nonce = &command.split_once("KunSu;").unwrap().1[..32];
        let signal = format!("\x1b]777;KunSu;{nonce};R\x07");
        assert!(!command.contains(&signal));
        (command, signal)
    }
}

#[gpui_kit::test]
fn switch_uses_one_live_control_frame_and_no_shell_prompt(cx: &mut TestAppContext) {
    let (s, cx) = Session::new(cx, false);
    for login in [false, true] {
        let (bootstrap, signal) = s.start_switch(login, cx);
        s.replay(&signal, cx);
        s.output(&bootstrap, cx);
        s.output("\r\nPassword: ", cx);
        cx.executor().advance_clock(SETTLE);
        s.output("\r\n[root@host ~]# ", cx);
        s.output("\x1b]777;KunSu;other;R\x07", cx);
        s.assert_input(&[]);
        for chunk in signal.as_bytes().chunks(3) {
            s.output(std::str::from_utf8(chunk).unwrap(), cx);
        }
        s.assert_input(&[" demo 密码 \r"]);
        s.output(&signal, cx);
        s.output("\r\nsu: Authentication failure\r\nPassword: ", cx);
        cx.executor().advance_clock(STEP_TIMEOUT);
        s.assert_input(&[" demo 密码 \r"]);
        s.pane.read_with(cx, |view, _| {
            assert!(view.command_run.is_none());
            let screen = view.ai_context();
            assert!(!screen.contains("demo"));
            assert!(!screen.contains("等待提示超时"));
        });
        s.writes.0.lock().unwrap().clear();
    }
}

#[gpui_kit::test]
fn switch_skips_password_on_root_unsupported_or_stale_receiver(cx: &mut TestAppContext) {
    let (s, cx) = Session::new(cx, false);
    for suffix in ["D\x07", "N\x07", "R\x07\r\nuser$ "] {
        let (_, ready) = s.start_switch(false, cx);
        s.output(&ready.replace("R\x07", suffix), cx);
        s.output(&ready, cx);
        s.pane
            .read_with(cx, |view, _| assert!(view.command_run.is_none()));
        if suffix.starts_with('R') {
            s.assert_input(&["\x03"]);
        } else {
            s.assert_input(&[]);
        }
    }
}

#[gpui_kit::test]
fn switch_timeout_escape_and_interrupt_disarm_old_nonces(cx: &mut TestAppContext) {
    let (s, cx) = Session::new(cx, false);
    let mut stale = String::new();
    for event in ["timeout", "escape", "ctrl-c", "closed"] {
        let (_, ready) = s.start_switch(true, cx);
        if !stale.is_empty() {
            assert_ne!(stale, ready);
            s.output(&stale, cx);
            s.assert_input(&[]);
        }
        if event == "closed" {
            s.tx.try_send(PtyEvent::Exit("closed".into())).unwrap();
            cx.run_until_parked();
            s.assert_input(&[]);
        } else {
            if event == "timeout" {
                cx.executor().advance_clock(STEP_TIMEOUT);
            } else {
                cx.update(|window, app| {
                    window.render_frame(app);
                    window.press(event, app);
                });
            }
            s.output(&ready, cx);
            s.assert_input(&["\x03"]);
        }
        s.pane
            .read_with(cx, |view, _| assert!(view.command_run.is_none()));
        s.writes.0.lock().unwrap().clear();
        stale = ready;
    }
}

// Run the actual Bash handshake with a pseudo-terminal. Both su invocations
// are stand-ins so this test never needs privileges or touches real accounts.
#[cfg(unix)]
#[test]
fn bash_bridge_keeps_password_out_of_echo_and_restores_interactive_stdin() {
    use portable_pty::{CommandBuilder, native_pty_system};
    use std::io::{Read, Write};
    use std::os::unix::fs::PermissionsExt;

    if !std::path::Path::new("/bin/bash").exists() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let stub = dir.path().join("mock-su");
    std::fs::write(
        &stub,
        r#"#!/bin/bash
[[ -z ${p+x} ]] || exit 2
if [[ $1 = -l && $2 = -c && $4 = root && ! -t 0 ]]; then
  IFS= read -r pw && [[ $pw = ' demo $a \ 密码 ' ]] || { echo REJECTED; exit 1; }
  exec /bin/bash -c "$3"
fi
[[ $1 = - && $2 = capaa && -t 0 ]] && echo ENTERED
"#,
    )
    .unwrap();
    std::fs::set_permissions(&stub, std::fs::Permissions::from_mode(0o700)).unwrap();
    for (reply, expected) in [
        (" demo $a \\ 密码 \r", "ENTERED"),
        ("wrong-password\r", "REJECTED"),
        ("\x03", ""),
    ] {
        let (line, mut handshake) = Handshake::new("capaa");
        let script = line
            .replace("/bin/su", "./mock-su")
            .replace("EUID == 0", "0 == 1");
        assert!(!script.contains("/bin/su"));
        let pair = native_pty_system().openpty(Default::default()).unwrap();
        let mut cmd = CommandBuilder::new("/bin/bash");
        cmd.env_clear();
        cmd.env("p", "exported");
        cmd.cwd(dir.path());
        cmd.args(["-pc", &script]);
        let mut child = pair.slave.spawn_command(cmd).unwrap();
        drop(pair.slave);
        let mut reader = pair.master.try_clone_reader().unwrap();
        let mut writer = pair.master.take_writer().unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut buf = [0; 1024];
            while let Ok(n) = reader.read(&mut buf) {
                if n == 0 || tx.send(buf[..n].to_vec()).is_err() {
                    break;
                }
            }
        });
        let mut bytes = Vec::new();
        let mut sent = false;
        let mut parser = Parser::default();
        loop {
            match rx.recv_timeout(Duration::from_secs(4)) {
                Ok(chunk) => {
                    if !sent && handshake.observe(&mut parser, &chunk) == Signal::Ready {
                        writer.write_all(reply.as_bytes()).unwrap();
                        sent = true;
                    }
                    bytes.extend(chunk);
                }
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
                Err(_) => {
                    let _ = child.kill();
                    panic!("timeout in test PTY");
                }
            }
        }
        let status = child.wait().unwrap();
        let output = String::from_utf8_lossy(&bytes);
        assert!(sent && output.contains(expected), "{output:?}");
        assert_eq!(status.success(), expected == "ENTERED", "{output:?}");
        assert!(!output.contains("demo") && !output.contains("wrong-password"));
    }
}
