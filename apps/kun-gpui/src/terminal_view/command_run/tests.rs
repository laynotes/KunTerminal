use super::*;
use crate::persistence::AutoApplyAliases;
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
struct Writes(
    Mutex<Vec<Vec<u8>>>,
    std::sync::atomic::AtomicUsize,
    std::sync::atomic::AtomicBool,
    Mutex<Vec<String>>,
);

impl TerminalTransport for Writes {
    fn write(&self, bytes: &[u8]) -> Result<(), PtyError> {
        self.0.lock().unwrap().push(bytes.into());
        Ok(())
    }
    fn write_alias(&self, bytes: &[u8]) -> Result<(), PtyError> {
        if self.2.swap(false, std::sync::atomic::Ordering::Relaxed) {
            return Err(PtyError::Write("test failure".into()));
        }
        self.1.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        // Check the generated prefix separately, then keep all existing
        // byte-for-byte assertions for the actual alias definitions.
        let line = std::str::from_utf8(bytes).unwrap();
        self.3.lock().unwrap().push(line.to_owned());
        if let Some(tagged) = line.strip_prefix(" : __KUN_INTERNAL_") {
            let (id, _) = tagged.split_once(';').unwrap();
            assert_eq!(id.len(), 32);
            assert!(id.bytes().all(|b| b.is_ascii_hexdigit()));
            let prefix = crate::terminal_view::internal_script::tagged("", id);
            return self.write(line.strip_prefix(&prefix).unwrap().as_bytes());
        }
        if let Some(stripped) = line.strip_suffix(&format!(
            "{}\r",
            crate::terminal_view::internal_script::PS_DONE_SUFFIX
        )) {
            let body = if let Some(rest) = stripped.strip_prefix("Clear-Host; ") {
                rest
            } else if let Some((_, rest)) = stripped.split_once("; ") {
                rest
            } else {
                stripped
            };
            let mut restored = String::with_capacity(body.len());
            let mut rest = body;
            let osc_prefix = "[Console]::Write(\"$([char]27)]777;KunAliasExists;";
            let osc_suffix = "$([char]7)\")";
            while let Some(pos) = rest.find(osc_prefix) {
                restored.push_str(&rest[..pos]);
                let after = &rest[pos + osc_prefix.len()..];
                let (name, tail) = after.split_once(osc_suffix).unwrap();
                restored.push_str("Write-Output '__KUN_ALIAS_EXISTS__ ");
                restored.push_str(name);
                restored.push('\'');
                rest = tail;
            }
            restored.push_str(rest);
            restored.push('\r');
            return self.write(restored.as_bytes());
        }
        if let Some(rest) = line.strip_prefix("cls & ") {
            return self.write(rest.as_bytes());
        }
        self.write(bytes)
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

    fn fail_next_alias_write(&self) {
        self.writes
            .2
            .store(true, std::sync::atomic::Ordering::Relaxed);
    }

    fn assert_alias_writes(&self, expected: usize) {
        assert_eq!(
            self.writes.1.load(std::sync::atomic::Ordering::Relaxed),
            expected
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
    use crate::terminal_view::history::History;
    cx.update(History::init);
    let (s, cx) = Session::new(cx, false);
    s.replay("user@host ~ % echo previous\r\nprevious\r\n", cx);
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
    s.output("pwd\r\n/home/user\r\nuser@host ~ % ", cx);
    cx.executor().advance_clock(SETTLE);
    s.assert_input(&["\x1b[200~pwd\x1b[201~", "\r"]);
    cx.update(|_, app| {
        assert!(app.global::<History>().enabled);
        assert!(app.global::<History>().entries.is_empty());
    });
    // A user submitting the same command afterwards is still recorded.
    s.pane.update(cx, |view, cx| {
        view.write_bytes(b"pwd", cx);
        view.write_bytes(b"\r", cx);
    });
    s.output("pwd\r\n/home/user\r\nuser@host ~ % ", cx);
    cx.update(|_, app| {
        let entries = &app.global::<History>().entries;
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].command, "pwd");
    });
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
        assert!(command.contains("exec /bin/su -l --session-command"));
        assert!(command.contains(" capaa </dev/tty"));
        let nonce = &command.split_once("KunSu;").unwrap().1[..32];
        assert!(command.starts_with(&format!(" : __KUN_INTERNAL_{nonce}; ")));
        let signal = format!("\x1b]777;KunSu;{nonce};R\x07");
        assert!(!command.contains(&signal));
        (command, signal)
    }
}

#[gpui_kit::test]
fn switch_menu_rechecks_idle_pane_and_target_before_writing(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let store = ConfigStore::at(dir.path().join("config.json"));
    store
        .update_commands(|state| state.commands.push(custom_sequence()))
        .unwrap();
    cx.update(|cx| cx.set_global(DesktopRuntime::with_config(store.clone())));
    let (s, cx) = Session::new(cx, false);
    s.pane.update(cx, |view, cx| {
        assert!(!view.run_switch_command("switch", "capaa", cx));
    });
    s.output("user@host $ ", cx);
    s.pane.update(cx, |view, cx| {
        assert!(view.history_at_prompt());
        assert!(!view.run_switch_command("switch", "capaa", cx));
    });
    store
        .update_commands(|state| state.commands[0] = switch_template())
        .unwrap();
    s.pane.update(cx, |view, cx| {
        assert!(!view.run_switch_command("switch", "other", cx));
        view.shell_os = "macos".into();
        assert!(!view.run_switch_command("switch", "capaa", cx));
        assert!(!view.switch_feedback.as_ref().unwrap().success);
    });
    s.assert_input(&[]);
    s.pane.update(cx, |view, cx| {
        view.shell_os = "linux".into();
        assert!(view.run_switch_command("switch", "capaa", cx));
        assert!(!view.run_switch_command("switch", "capaa", cx));
    });
    let writes = s.writes.0.lock().unwrap();
    assert_eq!(writes.len(), 1);
    assert!(!String::from_utf8_lossy(&writes[0]).contains("demo"));
}

#[gpui_kit::test]
fn switch_uses_one_live_control_frame_and_no_shell_prompt(cx: &mut TestAppContext) {
    let (s, cx) = Session::new(cx, false);
    for login in [false, true] {
        let (bootstrap, signal) = s.start_switch(login, cx);
        s.replay(&signal, cx);
        s.output(&bootstrap, cx);
        s.pane.read_with(cx, |view, _| {
            let screen = view.ai_context();
            assert!(!screen.contains("KunSu;"));
            assert!(screen.contains("su - capaa"));
        });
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
    for suffix in ["M\x07", "N\x07", "R\x07\r\nuser$ "] {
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
fn switch_waits_for_actual_id_and_live_shell_and_clears_metadata_on_exit(cx: &mut TestAppContext) {
    let (s, cx) = Session::new(cx, false);
    for already_root in [false, true] {
        let (_, ready) = s.start_switch(false, cx);
        let marker = |state: &str| ready.replace(";R\x07", &format!(";{state}\x07"));
        if !already_root {
            s.output(&ready, cx);
        }
        s.output(&marker("A"), cx);
        s.output(&ready, cx);
        s.output("\r\n[root@test ~]# ", cx);
        s.output("\x1b]7;file://localhost/home/capaa\x07", cx);
        for chunk in marker("V;capaa").as_bytes().chunks(3) {
            s.output(std::str::from_utf8(chunk).unwrap(), cx);
        }
        cx.executor().advance_clock(SETTLE);
        s.pane.read_with(cx, |view, _| {
            assert!(view.command_run.is_some());
            assert!(view.reported_user().is_none() && view.switch_feedback.is_none());
        });
        s.output("hello", cx);
        cx.executor().advance_clock(SETTLE);
        s.pane.read_with(cx, |view, _| {
            assert!(view.command_run.is_none());
            assert!(view.switch_feedback.as_ref().unwrap().success);
            assert_eq!(view.reported_user(), Some("capaa"));
            assert_eq!(
                view.reported_directory().unwrap().as_bytes(),
                b"/home/capaa"
            );
        });
        s.output(&marker("X"), cx);
        s.pane.read_with(cx, |view, _| {
            assert!(view.reported_user().is_none());
            assert!(view.reported_directory().is_none());
            assert!(view.switch_feedback.is_none());
        });
        if already_root {
            s.assert_input(&[]);
        } else {
            s.assert_input(&[" demo 密码 \r"]);
        }
        s.writes.0.lock().unwrap().clear();
    }
}

#[gpui_kit::test]
fn switch_reports_denied_mismatched_and_early_exits(cx: &mut TestAppContext) {
    let (s, cx) = Session::new(cx, false);
    for (states, label) in [
        (&["R", "X"][..], "root 认证失败"),
        (&["A", "I"][..], "实际用户与目标用户不符"),
        (&["A", "V;other"][..], "实际用户与目标用户不符"),
        (&["A", "V;capaa", "X"][..], "目标 Shell 未就绪"),
        (&["N"][..], "切换用户需要 Linux"),
        (&["U"][..], "服务器的 su 不支持"),
        (&["M"][..], "找不到目标用户"),
    ] {
        let (_, ready) = s.start_switch(true, cx);
        for state in states {
            s.output(&ready.replace(";R\x07", &format!(";{state}\x07")), cx);
            if *state == "V;capaa" {
                s.output("\x1b]7;file://localhost/home/capaa\x07login failed\r\n", cx);
            }
        }
        cx.executor().advance_clock(SETTLE);
        s.pane.read_with(cx, |view, _| {
            assert!(view.command_run.is_none() && view.reported_user().is_none());
            assert!(view.reported_directory().is_none());
            let result = view.switch_feedback.as_ref().unwrap();
            assert!(!result.success && result.label.starts_with(label));
        });
        s.writes.0.lock().unwrap().clear();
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
// are stand-ins and the final Bash checks its mode without reading host profiles.
#[cfg(unix)]
#[test]
fn bash_bridge_keeps_password_out_of_echo_and_starts_interactive_login_shell() {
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
if [[ $1 = --help ]]; then
  [[ $MODE = unsupported ]] || echo --session-command
  exit 0
fi
if [[ $1 = -l && $2 = -c && $4 = root && ! -t 0 ]]; then
  IFS= read -r pw && [[ $pw = ' demo $a \ 密码 ' ]] || { echo REJECTED; exit 1; }
  exec /bin/bash -c "$3"
fi
[[ $1 = -l && $2 = --session-command && $4 = capaa && -t 0 ]] || exit 1
export HOME=$PWD HISTFILE=/dev/null SHELL=./bash
[[ $MODE = other-shell ]] && SHELL=./mock-shell
exec /bin/bash -c "$3"
"#,
    )
    .unwrap();
    std::fs::set_permissions(&stub, std::fs::Permissions::from_mode(0o700)).unwrap();
    for (name, body) in [
        (
            "mock-id",
            "[[ $1 = -u && $2 = capaa && $MODE != missing ]] || { [[ $1 = -un ]] && echo capaa; }",
        ),
        (
            "bash",
            r#"exec /bin/bash --noprofile --norc "$@" -c '[[ -t 0 && $- = *i* ]] && shopt -q login_shell && echo ENTERED'"#,
        ),
        ("mock-shell", "[[ $1 = -i && -t 0 ]] && echo ENTERED"),
    ] {
        let path = dir.path().join(name);
        std::fs::write(&path, format!("#!/bin/bash\n{body}\n")).unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    for (mode, reply, expected) in [
        ("accepted", " demo $a \\ 密码 \r", "ENTERED"),
        ("other-shell", " demo $a \\ 密码 \r", "ENTERED"),
        ("denied", "wrong-password\r", "REJECTED"),
        ("interrupted", "\x03", ""),
        ("unsupported", "", ";U\x07"),
        ("missing", "", ";M\x07"),
    ] {
        let (line, mut handshake) = Handshake::new(
            SwitchPlan::new(kun_proto::SwitchStrategy::ViaRootSu, "capaa"),
            true,
        );
        let script = line
            .replace("/bin/su", "./mock-su")
            .replace("/usr/bin/id", "./mock-id")
            .replace("EUID == 0", "0 == 1");
        assert!(!script.contains("/bin/su"));
        let pair = native_pty_system().openpty(Default::default()).unwrap();
        let mut cmd = CommandBuilder::new("/bin/bash");
        cmd.env_clear();
        cmd.env("p", "exported");
        cmd.env("MODE", mode);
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
        assert_eq!(sent, !reply.is_empty(), "{output:?}");
        assert!(output.contains(expected), "{output:?}");
        assert_eq!(
            output.contains("ENTERED"),
            expected == "ENTERED",
            "{output:?}"
        );
        assert_eq!(
            output.contains(";V;capaa\x07"),
            expected == "ENTERED",
            "{output:?}"
        );
        assert_eq!(status.success(), expected == "ENTERED", "{output:?}");
        if !expected.is_empty() {
            assert!(output.contains(";X\x07"), "{output:?}");
        }
        assert!(!output.contains("demo") && !output.contains("wrong-password"));
    }
}

fn ll_script(line: impl Into<String>) -> kun_proto::AliasInjection {
    kun_proto::AliasInjection {
        line: line.into(),
        count: 1,
        names: vec!["ll".into()],
    }
}

#[gpui_kit::test]
fn alias_injection_waits_for_prompt_write_once_and_skips_history(cx: &mut TestAppContext) {
    let (s, cx) = Session::new(cx, false);
    let line = " type ll >/dev/null 2>&1 || alias ll='ls -l'".to_string();
    let expected = format!("{line}\r");
    s.pane.update(cx, |view, cx| {
        view.shell = "posix".into();
        view.start_alias_injection(ll_script(line.clone()), None, cx);
    });
    s.output("Last login: today\r\n", cx);
    cx.executor().advance_clock(Duration::from_secs(1));
    s.assert_input(&[]);

    s.output("user@host ~ % ", cx);
    cx.executor().advance_clock(Duration::from_millis(100));
    s.assert_input(&[]);
    cx.executor().advance_clock(Duration::from_millis(200));
    s.assert_input(&[expected.as_str()]);
    s.pane.read_with(cx, |view, _| {
        assert!(view.alias_inject.is_some());
        assert!(!view.history_has_running());
    });

    // The echoed line and the next prompt finish the injection without
    // creating a history block or writing a second time.
    s.output("\r\nuser@host ~ % ", cx);
    s.pane.read_with(cx, |view, _| {
        assert!(view.alias_inject.is_none());
        assert!(view.alias_feedback.is_some());
        assert!(!view.history_has_running());
    });
    cx.executor().advance_clock(Duration::from_secs(4));
    s.pane
        .read_with(cx, |view, _| assert!(view.alias_feedback.is_none()));
    s.assert_input(&[expected.as_str()]);
    s.assert_alias_writes(1);
}

#[gpui_kit::test]
fn alias_injection_is_cancelled_by_manual_input_or_timeout(cx: &mut TestAppContext) {
    let (s, cx) = Session::new(cx, false);
    let line = "alias ll='ls -l'".to_string();
    s.pane.update(cx, |view, cx| {
        view.shell = "posix".into();
        view.start_alias_injection(ll_script(line.clone()), None, cx);
    });
    s.output("user@host ~ % ", cx);
    cx.executor().advance_clock(Duration::from_millis(100));
    s.pane.update(cx, |view, cx| {
        assert!(view.alias_inject.is_some());
        view.write_bytes(b"l", cx);
    });
    cx.executor().advance_clock(Duration::from_secs(1));
    s.pane
        .read_with(cx, |view, _| assert!(view.alias_inject.is_none()));
    s.assert_input(&["l"]);

    // Without any prompt the pending injection gives up after the deadline.
    s.output("\x1b[2J\x1b[H", cx);
    s.pane.update(cx, |view, cx| {
        view.shell = "posix".into();
        view.start_alias_injection(ll_script(line), None, cx);
    });
    cx.executor().advance_clock(Duration::from_secs(9));
    s.pane
        .read_with(cx, |view, _| assert!(view.alias_inject.is_none()));
    s.assert_input(&["l"]);
}

#[gpui_kit::test]
fn alias_injection_respects_alt_screen_and_works_for_cmd_prompts(cx: &mut TestAppContext) {
    let (s, cx) = Session::new(cx, false);
    let line = "alias ll='ls -l'".to_string();
    s.pane.update(cx, |view, cx| {
        view.shell = "posix".into();
        view.start_alias_injection(ll_script(line), None, cx);
    });
    s.output("\x1b[?1049h", cx);
    s.output("user@host ~ % ", cx);
    cx.executor().advance_clock(Duration::from_secs(1));
    s.assert_input(&[]);

    s.output("\x1b[?1049l", cx);
    s.output("user@host ~ % ", cx);
    cx.executor().advance_clock(Duration::from_millis(300));
    let expected = "alias ll='ls -l'\r";
    s.assert_input(&[expected]);
    s.output("\r\nuser@host ~ % ", cx);

    let alias = kun_proto::CommandAlias {
        id: "a1".into(),
        name: "ll".into(),
        expansion: "dir /a".into(),
        shells: vec!["cmd".into()],
        enabled: true,
        ..Default::default()
    };
    let injection = kun_proto::alias_injection(std::slice::from_ref(&alias), "cmd").unwrap();
    let cmd_line = format!("{}\r", injection.line);
    s.pane.update(cx, |view, cx| {
        view.shell = "cmd".into();
        view.start_alias_injection(injection, None, cx);
    });
    s.output("\r\nC:\\Users\\tester> ", cx);
    cx.executor().advance_clock(Duration::from_millis(300));
    s.assert_input(&[expected, cmd_line.as_str()]);
}

#[gpui_kit::test]
fn deferred_login_command_runs_after_alias_injection_completes(cx: &mut TestAppContext) {
    let (s, cx) = Session::new(cx, false);
    let line = "alias ll='ls -l'".to_string();
    let expected = format!("{line}\r");
    let command = CustomCommand {
        command: "pwd".into(),
        ..Default::default()
    };
    s.pane.update(cx, |view, cx| {
        view.shell = "posix".into();
        view.start_alias_injection(
            ll_script(line),
            Some(crate::terminal_view::AfterInject::Login(command)),
            cx,
        );
    });
    s.output("user@host ~ % ", cx);
    cx.executor().advance_clock(Duration::from_millis(300));
    s.assert_input(&[expected.as_str()]);
    s.pane.read_with(cx, |view, _| {
        assert!(view.command_run.is_none());
        assert!(view.alias_inject.is_some());
    });

    // Returning to the prompt finishes injection and only then starts the
    // login command, which waits for the next prompt before sending.
    s.output("\r\nuser@host ~ % ", cx);
    s.pane.read_with(cx, |view, _| {
        assert!(view.alias_inject.is_none());
        assert!(view.command_run.is_some());
    });
    s.assert_input(&[expected.as_str()]);
    cx.executor().advance_clock(Duration::from_millis(300));
    s.assert_input(&[expected.as_str()]);
    s.output("user@host ~ % ", cx);
    cx.executor().advance_clock(Duration::from_millis(300));
    s.assert_input(&[expected.as_str(), "pwd", "\r"]);
}

#[gpui_kit::test]
fn manual_alias_apply_requires_idle_supported_shell_and_reports_feedback(cx: &mut TestAppContext) {
    let (s, cx) = Session::new(cx, false);
    s.pane.update(cx, |view, cx| {
        view.shell = "fish".into();
        assert!(view.alias_ready().is_err());
        assert!(view.apply_alias_script(ll_script("x"), cx).is_err());
        view.shell = "posix".into();
        // Not available while a full-screen program is running.
        view.engine.feed(b"\x1b[?1049h");
        assert!(
            view.apply_alias_script(ll_script("alias ll='ls -l'"), cx)
                .is_err()
        );
        view.engine.feed(b"\x1b[?1049l");
    });
    s.output("user@host ~ % ", cx);
    s.pane.update(cx, |view, cx| {
        assert!(view.alias_ready().is_ok());
        view.apply_alias_script(ll_script("alias ll='ls -l'"), cx)
            .unwrap();
        assert!(view.alias_feedback.is_none());
    });
    s.assert_input(&["alias ll='ls -l'\r"]);
    s.assert_alias_writes(1);
    s.output("\r\nuser@host ~ % ", cx);
    s.pane.update(cx, |view, _| {
        assert!(view.alias_inject.is_none());
        assert!(view.alias_feedback.is_some());
    });
}

#[gpui_kit::test]
fn alias_auto_apply_off_keeps_directory_action_and_manual_apply(cx: &mut TestAppContext) {
    let (s, cx) = Session::new(cx, false);
    cx.update(|_, app| app.set_global(AutoApplyAliases(false)));
    let definition = "alias ll='ls -l'";
    s.pane.update(cx, |view, cx| {
        view.shell = "posix".into();
        view.pending_directory = Some("/srv".into());
        view.start_alias_injection(
            ll_script(definition),
            Some(crate::terminal_view::AfterInject::Directory),
            cx,
        );
        assert!(view.alias_inject.is_none());
        assert!(view.awaiting_login_prompt());
    });
    s.output("user@host ~ % ", cx);
    cx.executor().advance_clock(Duration::from_millis(300));
    s.assert_input(&["cd -- '/srv'", "\r"]);
    s.output("\r\nuser@host /srv % ", cx);
    s.pane.update(cx, |view, cx| {
        view.apply_alias_script(ll_script(definition), cx).unwrap();
    });
    s.output("\r\nuser@host /srv % ", cx);
    s.pane.update(cx, |view, cx| {
        view.sync_aliases(&[], cx);
        assert_eq!(view.applied_alias_names(), &["ll"]);
        assert!(!view.pending_alias_sync);
    });
    s.assert_input(&["cd -- '/srv'", "\r", "alias ll='ls -l'\r"]);
}

#[gpui_kit::test]
fn alias_disable_during_settle_preserves_the_first_login_prompt(cx: &mut TestAppContext) {
    let (s, cx) = Session::new(cx, false);
    s.pane.update(cx, |view, cx| {
        view.shell = "posix".into();
        let command = CustomCommand {
            command: "pwd".into(),
            ..Default::default()
        };
        view.start_alias_injection(
            ll_script("alias ll='ls -l'"),
            Some(crate::terminal_view::AfterInject::Login(command)),
            cx,
        );
    });
    s.output("user@host ~ % ", cx);
    cx.executor().advance_clock(Duration::from_millis(100));
    cx.update(|_, app| app.set_global(AutoApplyAliases(false)));
    cx.run_until_parked();
    s.pane
        .read_with(cx, |view, _| assert!(view.alias_inject.is_none()));
    cx.executor().advance_clock(Duration::from_millis(300));
    s.assert_input(&["pwd", "\r"]);
}

#[gpui_kit::test]
fn alias_reenable_does_not_resume_stale_edits(cx: &mut TestAppContext) {
    let (s, cx) = Session::new(cx, false);
    let aliases = [kun_proto::CommandAlias {
        name: "ll".into(),
        expansion: "ls -l".into(),
        ..Default::default()
    }];
    s.pane.update(cx, |view, cx| {
        view.shell = "posix".into();
        view.sync_aliases(&aliases, cx);
        assert!(view.pending_alias_sync);
    });
    cx.update(|_, app| app.set_global(AutoApplyAliases(false)));
    cx.run_until_parked();
    cx.update(|_, app| app.set_global(AutoApplyAliases(true)));
    s.output("user@host ~ % ", cx);
    s.assert_input(&[]);
    s.pane
        .update(cx, |view, cx| view.sync_aliases(&aliases, cx));
    let sync = kun_proto::alias_injection(&aliases, "posix").unwrap();
    s.assert_input(&[&format!("{}\r", sync.line)]);
    // A sent line must still be reconciled even if automatic application
    // gets disabled while its echo is in flight.
    cx.update(|_, app| app.set_global(AutoApplyAliases(false)));
    s.output("\r\nuser@host ~ % ", cx);
    s.pane.read_with(cx, |view, _| {
        assert_eq!(view.applied_alias_names(), &["ll"]);
        assert!(view.alias_inject.is_none());
    });
}

#[gpui_kit::test]
fn alias_sync_updates_existing_shell_overwrites_edits_and_removes_disabled(
    cx: &mut TestAppContext,
) {
    let (s, cx) = Session::new(cx, false);
    let alias = |name: &str, expansion: &str, enabled: bool| kun_proto::CommandAlias {
        id: "a1".into(),
        name: name.into(),
        expansion: expansion.into(),
        shells: vec!["posix".into()],
        enabled,
        ..Default::default()
    };
    s.output("user@host ~ % ", cx);
    s.pane.update(cx, |view, cx| {
        view.shell = "posix".into();
        view.sync_aliases(&[alias("ll", "ls -l", true)], cx);
    });
    s.assert_input(&[
        " if type ll >/dev/null 2>&1; then echo __KUN_ALIAS_EXISTS__ ll; else alias ll='ls -l'; fi\r"
    ]);
    s.output("\r\nuser@host ~ % ", cx);
    s.pane.read_with(cx, |view, _| {
        assert!(view.alias_inject.is_none());
        assert_eq!(view.applied_alias_names(), &["ll"]);
        assert!(view.alias_feedback.is_some());
    });

    // Editing an injected alias overwrites it directly instead of skipping it.
    s.pane.update(cx, |view, cx| {
        view.sync_aliases(&[alias("ll", "ls -la", true)], cx);
    });
    s.assert_input(&[
        " if type ll >/dev/null 2>&1; then echo __KUN_ALIAS_EXISTS__ ll; else alias ll='ls -l'; fi\r",
        " alias ll='ls -la'\r",
    ]);
    s.output("\r\nuser@host ~ % ", cx);

    // Disabling an injected alias removes it from the existing shell.
    s.pane.update(cx, |view, cx| {
        view.sync_aliases(&[alias("ll", "ls -la", false)], cx);
    });
    s.assert_input(&[
        " if type ll >/dev/null 2>&1; then echo __KUN_ALIAS_EXISTS__ ll; else alias ll='ls -l'; fi\r",
        " alias ll='ls -la'\r",
        " unalias ll 2>/dev/null\r",
    ]);
    s.assert_alias_writes(3);
    s.output("\r\nuser@host ~ % ", cx);
    s.pane.read_with(cx, |view, _| {
        assert!(view.applied_alias_names().is_empty());
        assert!(view.alias_inject.is_none());
    });
}

#[gpui_kit::test]
fn alias_timeout_preserves_conflicts_and_rechecks_unconfirmed_names(cx: &mut TestAppContext) {
    let (s, cx) = Session::new(cx, false);
    let alias = |name: &str| kun_proto::CommandAlias {
        name: name.into(),
        expansion: "ls -l".into(),
        ..Default::default()
    };
    let aliases = [alias("ll"), alias("la")];
    let first = kun_proto::alias_injection(&aliases, "posix").unwrap();
    let first_line = format!("{}\r", first.line);
    s.output("user@host ~ % ", cx);
    s.pane.update(cx, |view, cx| {
        view.shell = "posix".into();
        view.sync_aliases(&aliases, cx);
    });
    s.assert_input(&[&first_line]);
    s.output("\r\n__KUN_ALIAS_EX", cx);
    s.output("ISTS__ ll\r\n", cx);
    cx.executor().advance_clock(Duration::from_secs(2));
    s.pane.read_with(cx, |view, _| {
        assert!(view.alias_inject.is_none());
        assert_eq!(view.alias_conflicts(), &["ll"]);
        assert!(view.applied_alias_names().is_empty());
    });

    // Removing the conflicting name sends no unalias, and the unconfirmed
    // name must go through the guard again even if its expansion changed.
    s.output("\r\nuser@host ~ % ", cx);
    let edited = kun_proto::CommandAlias {
        expansion: "ls -la".into(),
        ..alias("la")
    };
    s.pane
        .update(cx, |view, cx| view.sync_aliases(&[edited], cx));
    s.assert_input(&[
        &first_line,
        " if type la >/dev/null 2>&1; then echo __KUN_ALIAS_EXISTS__ la; else alias la='ls -la'; fi\r",
    ]);
}

#[gpui_kit::test]
fn cmd_alias_echo_ignores_guards_and_handles_split_conflict_lines(cx: &mut TestAppContext) {
    let (s, cx) = Session::new(cx, false);
    let aliases = ["ll", "la"].map(|name| kun_proto::CommandAlias {
        name: name.into(),
        expansion: "dir /a".into(),
        shells: vec!["cmd".into()],
        ..Default::default()
    });
    let script = kun_proto::alias_injection(&aliases, "cmd").unwrap();
    s.output("C:\\Users\\tester> ", cx);
    s.pane.update(cx, |view, cx| {
        view.shell = "cmd".into();
        view.sync_aliases(&aliases, cx);
    });
    s.assert_input(&[&format!("{}\r", script.line)]);
    s.output(&script.line, cx);
    s.output("\r\n\x1b[32m__KUN_A", cx);
    s.output("LIAS_EXISTS__ l", cx);
    s.output("a\x1b[0m \r", cx);
    s.output("\n__KUN_ALIAS_EXISTS__ la\r\nC:\\Users\\tester> ", cx);
    s.pane.read_with(cx, |view, _| {
        assert!(view.alias_inject.is_none());
        assert_eq!(view.alias_conflicts(), &["la"]);
        assert_eq!(view.applied_alias_names(), &["ll"]);
    });
}

#[gpui_kit::test]
fn alias_injection_detects_windows_shell_prompt_after_cursor_sequences(cx: &mut TestAppContext) {
    let (s, cx) = Session::new(cx, false);
    let alias = kun_proto::CommandAlias {
        id: "a1".into(),
        name: "ll".into(),
        expansion: "ls".into(),
        shells: vec!["powershell".into()],
        enabled: true,
        ..Default::default()
    };
    let injection = kun_proto::alias_injection(std::slice::from_ref(&alias), "powershell").unwrap();
    let expected = format!("{}\r", injection.line);
    s.pane.update(cx, |view, cx| {
        view.shell = "powershell".into();
        view.start_alias_injection(injection, None, cx);
    });
    // Clear-screen + cursor-home/visibility sequences make the history line
    // parser mark the line as unreliable, but the terminal grid still shows
    // the prompt at the cursor.
    s.output("\x1b[2J\x1b[H\x1b[?25h", cx);
    s.output("PS C:\\Users\\tester> ", cx);
    s.pane.read_with(cx, |view, _| {
        assert!(!view.history_at_prompt());
    });
    cx.executor().advance_clock(Duration::from_millis(300));
    s.assert_input(&[expected.as_str()]);
    s.output("\r\nPS C:\\Users\\tester> ", cx);
    s.pane.read_with(cx, |view, _| {
        assert!(view.alias_inject.is_none());
        assert!(view.alias_feedback.is_some());
    });
}

#[gpui_kit::test]
fn hidden_alias_echo_leaves_only_the_original_prompt_on_screen(cx: &mut TestAppContext) {
    use kun_terminal::TerminalEngine as _;

    let (s, cx) = Session::new(cx, false);
    let line = "alias ll='ls -l'";
    s.pane.update(cx, |view, cx| {
        view.shell = "posix".into();
        view.start_alias_injection(ll_script(line), None, cx);
    });
    s.output("user@host ~ % ", cx);
    cx.executor().advance_clock(Duration::from_millis(300));
    s.assert_input(&["alias ll='ls -l'\r"]);
    // Colored echo + Enter + next prompt are hidden from the visible grid.
    s.output("\x1b[33malias\x1b[0m ll='ls -l'\r\n", cx);
    s.pane
        .read_with(cx, |view, _| assert!(view.alias_inject.is_some()));
    s.output("user@host ~ % ", cx);
    s.pane.read_with(cx, |view, _| {
        assert!(view.alias_inject.is_none());
        let snap = view.engine.snapshot(&view.palette());
        let mut screen = String::new();
        for row in 0..snap.rows {
            for cell in &snap.cells[row * snap.cols..(row + 1) * snap.cols] {
                if !cell.wide_spacer {
                    screen.push(cell.c);
                }
            }
            screen.push('\n');
        }
        assert!(!screen.contains("alias"), "{screen:?}");
        assert_eq!(screen.matches("user@host ~ %").count(), 1, "{screen:?}");
    });
}

#[gpui_kit::test]
fn powershell_alias_wrapper_chooses_clear_host_or_cursor_erase(cx: &mut TestAppContext) {
    let (s, cx) = Session::new(cx, false);
    let alias = kun_proto::CommandAlias {
        id: "a1".into(),
        name: "ll".into(),
        expansion: "ls".into(),
        shells: vec!["powershell".into()],
        enabled: true,
        ..Default::default()
    };
    s.output("PS C:\\Users\\tester> ", cx);
    s.pane.update(cx, |view, cx| {
        view.shell = "powershell".into();
        view.sync_aliases(std::slice::from_ref(&alias), cx);
    });
    s.output("\x1b]777;KunAliasDone\x07PS C:\\Users\\tester> ", cx);

    // Output above the prompt switches from Clear-Host to targeted cursor erase.
    s.output("\r\nprevious output\r\nPS C:\\Users\\tester> ", cx);
    let updated = kun_proto::CommandAlias {
        expansion: "Get-ChildItem".into(),
        ..alias
    };
    s.pane.update(cx, |view, cx| {
        view.sync_aliases(&[updated], cx);
    });
    let raw = s.writes.3.lock().unwrap().clone();
    assert_eq!(raw.len(), 2);
    assert!(raw[0].starts_with("Clear-Host; "), "{:?}", raw[0]);
    assert!(
        raw[1].starts_with("[Console]::Write(\"$([char]27)["),
        "{:?}",
        raw[1]
    );
    assert!(
        raw[1].contains("A$([char]13)$([char]27)[J\"); "),
        "{:?}",
        raw[1]
    );
}

impl Session {
    fn switch_aliases(&self, cx: &mut VisualTestContext) -> [kun_proto::CommandAlias; 2] {
        let aliases = [("ll", "ls -l"), ("tde", "cd /capaa/svc-tde/")].map(|(name, expansion)| {
            kun_proto::CommandAlias {
                name: name.into(),
                expansion: expansion.into(),
                ..Default::default()
            }
        });
        self.pane.update(cx, |view, _| {
            view.shell_os = "linux".into();
            view.shell = "posix".into();
            view.set_alias_definitions(&aliases);
        });
        aliases
    }

    fn submit_echoed(&self, text: &str, cx: &mut VisualTestContext) {
        self.pane
            .update(cx, |view, cx| view.write_bytes(text.as_bytes(), cx));
        self.output(text, cx);
        self.pane.update(cx, |view, cx| view.write_bytes(b"\r", cx));
    }
}

#[gpui_kit::test]
fn manual_su_rechecks_alias_conflicts_once_and_exit_restores_parent(cx: &mut TestAppContext) {
    // No history recorder is enabled in this window.
    let (s, cx) = Session::new(cx, false);
    let aliases = s.switch_aliases(cx);
    let guarded = kun_proto::alias_injection(&aliases, "posix").unwrap();
    let script = format!("{}\r", guarded.line);
    s.output("[root@MCDCAP ~]# ", cx);
    s.pane
        .update(cx, |view, cx| view.sync_aliases(&aliases, cx));
    s.output("\r\n__KUN_ALIAS_EXISTS__ ll\r\n[root@MCDCAP ~]# ", cx);
    s.pane.read_with(cx, |view, _| {
        assert_eq!(view.applied_alias_names(), &["tde"]);
        assert_eq!(view.alias_conflicts(), &["ll"]);
    });

    s.submit_echoed("su - capaa", cx);
    s.output("\r\nLast login: today on pts/0\r\n[capaa@MCD", cx);
    cx.executor().advance_clock(Duration::from_millis(700));
    s.assert_alias_writes(1);
    s.output("CAP ~]$ ", cx);
    cx.executor().advance_clock(Duration::from_millis(700));
    // Even tde, owned by the parent, must go through the new shell's guard.
    s.assert_input(&[&script, "su - capaa", "\r", &script]);
    s.assert_alias_writes(2);
    s.output(
        &format!("{script}\n__KUN_ALIAS_EXISTS__ tde\r\n[capaa@MCDCAP ~]$ "),
        cx,
    );
    s.output("\r\n[capaa@MCDCAP ~]$ ", cx);
    cx.executor().advance_clock(Duration::from_millis(700));
    s.assert_alias_writes(2);
    s.pane.read_with(cx, |view, _| {
        assert_eq!(view.applied_alias_names(), &["ll"]);
        assert_eq!(view.alias_conflicts(), &["tde"]);
        assert!(!view.ai_context().contains("__KUN_ALIAS_EXISTS__"));
    });

    s.submit_echoed("exit", cx);
    s.output("\r\nlogout\r\n[root@MCDCAP ~]# ", cx);
    cx.executor().advance_clock(Duration::from_millis(700));
    s.pane.read_with(cx, |view, _| {
        assert_eq!(view.applied_alias_names(), &["tde"]);
        assert_eq!(view.alias_conflicts(), &["ll"]);
    });
}

#[gpui_kit::test]
fn switch_aliases_ignore_password_failure_and_unverified_prompts(cx: &mut TestAppContext) {
    let (s, cx) = Session::new(cx, false);
    s.switch_aliases(cx);
    s.output("[capaa@MCDCAP ~]$ ", cx);
    s.submit_echoed("sudo -i", cx);
    s.output("\r\n[sudo] password for capaa: ", cx);
    cx.executor().advance_clock(Duration::from_millis(700));
    s.assert_input(&["sudo -i", "\r"]);
    s.output("\r\nsudo: authentication failure\r\n[capaa@MCDCAP ~]$ ", cx);
    cx.executor().advance_clock(Duration::from_millis(700));
    s.assert_input(&["sudo -i", "\r"]);
    s.submit_echoed("su - root", cx);
    s.output("\r\n# ", cx);
    cx.executor().advance_clock(STEP_TIMEOUT);
    s.assert_input(&["sudo -i", "\r", "su - root", "\r"]);
}

#[gpui_kit::test]
fn switch_aliases_respect_disabled_auto_apply(cx: &mut TestAppContext) {
    let (s, cx) = Session::new(cx, false);
    cx.update(|_, app| app.set_global(AutoApplyAliases(false)));
    let aliases = s.switch_aliases(cx);
    let guarded = kun_proto::alias_injection(&aliases, "posix").unwrap();
    let script = format!("{}\r", guarded.line);
    s.output("[root@MCDCAP ~]# ", cx);
    s.pane.update(cx, |view, cx| {
        view.apply_alias_script(guarded, cx).unwrap();
    });
    s.output("\r\n__KUN_ALIAS_EXISTS__ ll\r\n[root@MCDCAP ~]# ", cx);
    s.pane.read_with(cx, |view, _| {
        assert_eq!(view.applied_alias_names(), &["tde"]);
        assert_eq!(view.alias_conflicts(), &["ll"]);
    });
    s.submit_echoed("su - capaa", cx);
    s.output("\r\n[capaa@MCDCAP ~]$ ", cx);
    cx.executor().advance_clock(Duration::from_millis(700));
    s.assert_input(&[&script, "su - capaa", "\r"]);
    s.pane.read_with(cx, |view, _| {
        assert!(view.alias_ready().is_ok());
        assert!(view.applied_alias_names().is_empty());
        assert!(view.alias_conflicts().is_empty());
    });
}

#[gpui_kit::test]
fn login_switch_waits_for_verified_account_and_idle_prompt_before_aliases(cx: &mut TestAppContext) {
    let (s, cx) = Session::new(cx, false);
    let aliases = s.switch_aliases(cx);
    let (_, ready) = s.start_switch(true, cx);
    let marker = |state: &str| ready.replace(";R\x07", &format!(";{state}\x07"));
    s.output(&marker("A"), cx);
    s.output(&marker("V;capaa"), cx);
    s.output("Last login: today\r\n", cx);
    cx.executor().advance_clock(SETTLE);
    cx.executor().advance_clock(Duration::from_millis(700));
    s.assert_input(&[]);
    s.output("[capaa@MCDCAP ~]$ ", cx);
    cx.executor().advance_clock(Duration::from_millis(700));
    let guarded = kun_proto::alias_injection(&aliases, "posix").unwrap();
    s.assert_input(&[&format!("{}\r", guarded.line)]);
    s.assert_alias_writes(1);
}

#[gpui_kit::test]
fn sudo_login_waits_through_password_and_applies_after_root_prompt(cx: &mut TestAppContext) {
    use crate::terminal_view::history::History;
    cx.update(History::init);
    let (s, cx) = Session::new(cx, false);
    let aliases = s.switch_aliases(cx);
    s.output("[capaa@MCDCAP ~]$ ", cx);
    s.submit_echoed("sudo -i", cx);
    s.output("\r\n[sudo] password for capaa: ", cx);
    cx.executor().advance_clock(Duration::from_millis(700));
    s.assert_alias_writes(0);
    s.pane.update(cx, |view, cx| {
        view.write_bytes(b"test-answer", cx);
        view.write_bytes(b"\r", cx);
    });
    s.output("\r\nLast login: today\r\n", cx);
    cx.executor().advance_clock(Duration::from_millis(700));
    s.assert_alias_writes(0);
    s.output("[root@MCDCAP ~]# ", cx);
    cx.executor().advance_clock(Duration::from_millis(700));
    s.assert_alias_writes(1);
    let guarded = kun_proto::alias_injection(&aliases, "posix").unwrap();
    s.output(&format!("{}\r\n[root@MCDCAP ~]# ", guarded.line), cx);
    cx.update(|_, app| {
        for entry in &app.global::<History>().entries {
            assert!(!entry.command.contains("test-answer"));
            assert!(!entry.command.contains("alias "));
        }
    });
}

#[gpui_kit::test]
fn alias_switch_ignores_replay_and_yields_to_typing_before_echo(cx: &mut TestAppContext) {
    let (s, cx) = Session::new(cx, true);
    s.switch_aliases(cx);
    s.replay("[root@MCDCAP ~]# su - capaa\r\n[capaa@MCDCAP ~]$ ", cx);
    cx.executor().advance_clock(Duration::from_millis(700));
    s.assert_input(&[]);
    s.output("\r\n[capaa@MCDCAP ~]$ ", cx);
    s.submit_echoed("su - root", cx);
    s.output("\r\n[root@MCDCAP ~]# ", cx);
    // The remote prompt still appears idle until the user's text is echoed.
    s.pane.update(cx, |view, cx| view.write_bytes(b"pwd", cx));
    cx.executor().advance_clock(Duration::from_millis(700));
    s.assert_input(&["su - root", "\r", "pwd"]);
    // Once the typed command finishes and the prompt settles, deferred sync runs.
    s.pane.update(cx, |view, cx| view.write_bytes(b"\r", cx));
    s.output("pwd\r\n/root\r\n[root@MCDCAP ~]# ", cx);
    cx.executor().advance_clock(Duration::from_millis(700));
    s.assert_alias_writes(1);
}

#[gpui_kit::test]
fn screenshot_sequence_defers_aliases_across_fast_enter_and_cd(cx: &mut TestAppContext) {
    let (s, cx) = Session::new(cx, false);
    let aliases = s.switch_aliases(cx);
    let guarded = kun_proto::alias_injection(&aliases, "posix").unwrap();
    let script = format!("{}\r", guarded.line);

    // Bastion menu -> 0 -> pipelined Enters before su -  capaa.
    s.output("||Enter your choice:", cx);
    s.pane.update(cx, |view, cx| view.write_bytes(b"0\r", cx));
    s.output("0\r\n[root@MCDCAP ~]#", cx);
    s.pane.update(cx, |view, cx| {
        view.write_bytes(b"\r", cx);
        view.write_bytes(b"\r", cx);
    });
    s.output("\r\n[root@MCDCAP ~]#\r\n[root@MCDCAP ~]#", cx);
    s.pane
        .update(cx, |view, cx| view.write_bytes(b"su -  capaa\r", cx));
    s.output("su -  capaa\r\nLast login: Wed Dec 30 14:23:26 CST 2026 on tty\r\n", cx);
    s.output("[capaa@MCDCAP ~]$", cx);
    // Two quick Enters and immediate cd /data/ within the 250ms settle window.
    cx.executor().advance_clock(Duration::from_millis(100));
    s.pane.update(cx, |view, cx| view.write_bytes(b"\r", cx));
    s.output("\r\n[capaa@MCDCAP ~]$", cx);
    cx.executor().advance_clock(Duration::from_millis(100));
    s.pane
        .update(cx, |view, cx| view.write_bytes(b"cd /data/", cx));
    cx.executor().advance_clock(Duration::from_millis(700));
    s.assert_alias_writes(0);

    s.output("cd /data/\r\n[capaa@MCDCAP data]$", cx);
    s.pane.update(cx, |view, cx| view.write_bytes(b"\r", cx));
    s.output("\r\n[capaa@MCDCAP data]$", cx);
    cx.executor().advance_clock(Duration::from_millis(700));
    s.assert_alias_writes(1);
    assert_eq!(
        s.writes.0.lock().unwrap().last().unwrap(),
        script.as_bytes()
    );
}

#[gpui_kit::test]
fn alias_switch_handles_readline_ctrl_r_ctrl_l_and_ime_preedit(cx: &mut TestAppContext) {
    // 1. Readline history recall (down arrow from longer command).
    let (s, cx) = Session::new(cx, false);
    s.switch_aliases(cx);
    s.output("[root@MCDCAP ~]# echo hello world long command", cx);
    s.pane.update(cx, |view, cx| view.write_bytes(b"\r", cx));
    s.output(
        "\r\x1b[C\x1b[C\x1b[C\x1b[C\x1b[C\x1b[C\x1b[C\x1b[C\x1b[C\x1b[C\x1b[C\x1b[C\x1b[C\x1b[C\x1b[C\x1b[C\x1b[Csu -  capaa\x1b[K\r\n[capaa@MCDCAP ~]$ ",
        cx,
    );
    cx.executor().advance_clock(Duration::from_millis(700));
    s.assert_alias_writes(1);

    // 2. Ctrl+R reverse-i-search submit.
    let (s, cx) = Session::new(cx, false);
    s.switch_aliases(cx);
    s.output("[root@MCDCAP ~]# \r\x1b[5@(reverse-i-search)`capaa': su -  capaa", cx);
    s.pane.update(cx, |view, cx| view.write_bytes(b"\r", cx));
    s.output(
        "\r\x1b[10P[root@MCDCAP ~]#\x1b[C\x1b[C\x1b[C\x1b[C\x1b[C\x1b[C\x1b[C\r\n[capaa@MCDCAP ~]$ ",
        cx,
    );
    cx.executor().advance_clock(Duration::from_millis(700));
    s.assert_alias_writes(1);

    // 3. Ctrl+L screen clear right before su -  capaa.
    let (s, cx) = Session::new(cx, false);
    s.switch_aliases(cx);
    s.output("\x1b[H\x1b[2J[root@MCDCAP ~]# ", cx);
    s.submit_echoed("su -  capaa", cx);
    s.output("\r\n[capaa@MCDCAP ~]$ ", cx);
    cx.executor().advance_clock(Duration::from_millis(700));
    s.assert_alias_writes(1);

    // 4. IME preedit during SETTLE pauses injection and resumes on dismiss.
    let (s, cx) = Session::new(cx, false);
    s.switch_aliases(cx);
    s.output("[root@MCDCAP ~]# ", cx);
    s.submit_echoed("su -  capaa", cx);
    s.output("\r\n[capaa@MCDCAP ~]$ ", cx);
    cx.executor().advance_clock(Duration::from_millis(100));
    s.pane.update(cx, |view, cx| {
        view.ime_marked_text = "cd".into();
        view.alias_ime_changed(cx);
    });
    cx.executor().advance_clock(Duration::from_millis(700));
    s.assert_alias_writes(0);
    s.pane.update(cx, |view, cx| {
        view.ime_marked_text.clear();
        view.alias_ime_changed(cx);
    });
    cx.executor().advance_clock(Duration::from_millis(700));
    s.assert_alias_writes(1);
}

#[gpui_kit::test]
fn plain_login_switch_and_nested_user_reconcile_edits_on_return(cx: &mut TestAppContext) {
    let (s, cx) = Session::new(cx, false);
    let mut aliases = s.switch_aliases(cx);
    let script = kun_proto::alias_injection(&aliases, "posix").unwrap();
    s.pane.update(cx, |view, cx| {
        view.start_alias_injection(
            script,
            Some(crate::terminal_view::AfterInject::Login(CustomCommand {
                command: "su - root".into(),
                ..Default::default()
            })),
            cx,
        );
    });
    s.output("[login@host ~]$ ", cx);
    cx.executor().advance_clock(Duration::from_millis(400));
    s.assert_alias_writes(1);
    s.output("\r\n[login@host ~]$ ", cx);
    cx.executor().advance_clock(Duration::from_millis(400));
    assert_eq!(
        &s.writes.0.lock().unwrap()[1..],
        &[b"su - root".to_vec(), b"\r".to_vec()]
    );
    s.output("su - root\r\n[root@host ~]# ", cx);
    cx.executor().advance_clock(Duration::from_millis(400));
    s.assert_alias_writes(2);
    s.output("\r\n__KUN_ALIAS_EXISTS__ ll\r\n[root@host ~]# ", cx);
    s.submit_echoed("su - capaa", cx);
    s.output("\r\n[capaa@host ~]$ ", cx);
    cx.executor().advance_clock(Duration::from_millis(400));
    s.assert_alias_writes(3);
    s.output("\r\n[capaa@host ~]$ ", cx);

    aliases[1].enabled = false;
    s.pane
        .update(cx, |view, cx| view.sync_aliases(&aliases, cx));
    s.assert_alias_writes(4);
    s.output("\r\n[capaa@host ~]$ ", cx);
    s.submit_echoed("exit", cx);
    s.output("\r\nlogout\r\n[root@host ~]# ", cx);
    cx.executor().advance_clock(Duration::from_millis(400));
    s.assert_alias_writes(5);
    let sync = kun_proto::alias_sync_injection(&aliases, "posix", &["tde".into()]).unwrap();
    assert_eq!(
        s.writes.0.lock().unwrap().last().unwrap(),
        format!("{}\r", sync.line).as_bytes()
    );
    s.output("\r\n__KUN_ALIAS_EXISTS__ ll\r\n[root@host ~]# ", cx);
    s.submit_echoed("logout", cx);
    s.output("\r\n[login@host ~]$ ", cx);
    cx.executor().advance_clock(Duration::from_millis(400));
    s.assert_alias_writes(6);
    let sync =
        kun_proto::alias_sync_injection(&aliases, "posix", &["ll".into(), "tde".into()]).unwrap();
    assert_eq!(
        s.writes.0.lock().unwrap().last().unwrap(),
        format!("{}\r", sync.line).as_bytes()
    );
}

#[gpui_kit::test]
fn unconfirmed_alias_switch_prompts_for_manual_apply_without_cross_account_writes(
    cx: &mut TestAppContext,
) {
    let (s, cx) = Session::new(cx, false);
    let aliases = s.switch_aliases(cx);
    s.output("[root@host ~]# ", cx);
    s.submit_echoed("su - capaa", cx);
    s.output("\r\n$ ", cx);
    cx.executor().advance_clock(Duration::from_millis(400));
    s.pane.update(cx, |view, cx| {
        assert!(view.alias_feedback.is_some());
        assert!(view.alias_ready().is_ok());
        view.sync_aliases(&aliases, cx);
    });
    s.assert_alias_writes(0);
    let script = kun_proto::alias_injection(&aliases, "posix").unwrap();
    s.pane.update(cx, |view, cx| {
        view.apply_alias_script(script, cx).unwrap();
    });
    s.assert_alias_writes(1);
}

#[gpui_kit::test]
fn alias_switch_rejects_unsolicited_echo_and_cancelled_or_replayed_transitions(
    cx: &mut TestAppContext,
) {
    let (s, cx) = Session::new(cx, false);
    s.switch_aliases(cx);
    s.output("[root@host ~]# su - capaa\r\n[capaa@host ~]$ ", cx);
    cx.executor().advance_clock(Duration::from_millis(700));
    s.assert_alias_writes(0);
    s.submit_echoed("sudo -i", cx);
    s.output("\r\nPassword: ", cx);
    s.pane.update(cx, |view, cx| view.write_bytes(b"\x03", cx));
    s.output("\r\n[root@host ~]# ", cx);
    cx.executor().advance_clock(Duration::from_millis(700));
    s.assert_alias_writes(0);
    s.pane.read_with(cx, |view, _| {
        assert!(view.alias_feedback.is_none());
    });
    s.submit_echoed("su - capaa", cx);
    s.output("\r\n[capaa@host ~]$ ", cx);
    cx.update(|_, app| app.set_global(AutoApplyAliases(false)));
    cx.executor().advance_clock(Duration::from_millis(700));
    s.assert_alias_writes(0);
}

#[gpui_kit::test]
fn ctrl_c_during_su_password_stays_silent_and_keeps_original_shell_aliases(
    cx: &mut TestAppContext,
) {
    let (s, cx) = Session::new(cx, false);
    let aliases = s.switch_aliases(cx);
    s.output("[clog@host ~]$ ", cx);
    s.pane
        .update(cx, |view, cx| view.sync_aliases(&aliases, cx));
    s.output("\r\n__KUN_ALIAS_EXISTS__ ll\r\n[clog@host ~]$ ", cx);
    s.assert_alias_writes(1);

    s.submit_echoed("su - root", cx);
    s.output("\r\nPassword: ", cx);
    s.pane.update(cx, |view, cx| view.write_bytes(b"\x03", cx));
    s.output("^C\r\n[clog@host ~]$ ", cx);
    cx.executor().advance_clock(Duration::from_millis(700));

    s.assert_alias_writes(1);
    s.pane.read_with(cx, |view, _| {
        assert!(view.alias_feedback.is_none());
        assert_eq!(view.applied_alias_names(), &["tde"]);
        assert_eq!(view.alias_conflicts(), &["ll"]);
    });
}

#[gpui_kit::test]
fn alias_switch_uses_prompt_integration_and_restores_parent_on_eof(cx: &mut TestAppContext) {
    let (s, cx) = Session::new(cx, false);
    let aliases = s.switch_aliases(cx);
    let root = "\x1b]133;A\x07\x1b]777;KunUser;root\x07# \x1b]133;B\x07";
    s.output(root, cx);
    s.pane
        .update(cx, |view, cx| view.sync_aliases(&aliases, cx));
    s.output(&format!("\r\n__KUN_ALIAS_EXISTS__ ll\r\n{root}"), cx);
    s.submit_echoed("su - capaa", cx);
    s.output("\r\n\x1b]133;C\x07\x1b[32m[capaa@host ~]$ \x1b[0m", cx);
    cx.executor().advance_clock(Duration::from_millis(400));
    s.assert_alias_writes(2);
    s.output("\r\n[capaa@host ~]$ ", cx);
    s.pane.update(cx, |view, cx| view.write_bytes(b"\x04", cx));
    s.output(&format!("logout\r\n{root}"), cx);
    cx.executor().advance_clock(Duration::from_millis(400));
    s.assert_alias_writes(2);
    s.pane.read_with(cx, |view, _| {
        assert_eq!(view.applied_alias_names(), &["tde"]);
        assert_eq!(view.alias_conflicts(), &["ll"]);
    });
}

#[gpui_kit::test]
fn verified_alias_switch_restores_parent_only_for_matching_exit_marker(cx: &mut TestAppContext) {
    let (s, cx) = Session::new(cx, false);
    let aliases = s.switch_aliases(cx);
    s.output("[root@host ~]# ", cx);
    s.pane
        .update(cx, |view, cx| view.sync_aliases(&aliases, cx));
    s.output("\r\n__KUN_ALIAS_EXISTS__ ll\r\n[root@host ~]# ", cx);
    s.writes.0.lock().unwrap().clear();
    let (_, ready) = s.start_switch(false, cx);
    let marker = |phase: &str| ready.replace(";R\x07", &format!(";{phase}\x07"));
    s.output(
        &format!("{}{}\r\n[capaa@host ~]$ ", marker("A"), marker("V;capaa")),
        cx,
    );
    cx.executor().advance_clock(SETTLE);
    cx.executor().advance_clock(Duration::from_millis(400));
    s.assert_alias_writes(2);
    s.output("\r\n__KUN_ALIAS_EXISTS__ tde\r\n[capaa@host ~]$ ", cx);
    s.output("\x1b]777;KunSu;00000000000000000000000000000000;X\x07", cx);
    cx.executor().advance_clock(Duration::from_millis(400));
    s.pane
        .read_with(cx, |view, _| assert_eq!(view.alias_conflicts(), &["tde"]));
    s.output(&format!("\r\n{}[root@host ~]# ", marker("X")), cx);
    cx.executor().advance_clock(Duration::from_millis(400));
    s.pane
        .read_with(cx, |view, _| assert_eq!(view.alias_conflicts(), &["ll"]));
    s.assert_alias_writes(2);
}

#[gpui_kit::test]
fn alias_owner_never_follows_an_unrecognized_switch_or_interrupted_handshake(
    cx: &mut TestAppContext,
) {
    let (s, cx) = Session::new(cx, false);
    let aliases = s.switch_aliases(cx);
    s.output("[root@host ~]# ", cx);
    s.pane
        .update(cx, |view, cx| view.sync_aliases(&aliases, cx));
    s.output("\r\n[root@host ~]# ", cx);
    s.submit_echoed("su - 'capaa'", cx);
    s.output("\r\n[capaa@host ~]$ ", cx);
    cx.executor().advance_clock(Duration::from_millis(500));
    s.assert_alias_writes(1);
    s.pane.update(cx, |view, cx| {
        assert!(view.applied_alias_names().is_empty());
        assert!(view.alias_feedback.is_some());
        let script =
            kun_proto::alias_sync_injection(&aliases, "posix", view.applied_alias_names()).unwrap();
        assert!(script.line.contains("if type tde"));
        view.apply_alias_script(script, cx).unwrap();
    });
    s.output("\r\n[capaa@host ~]$ ", cx);
    s.writes.0.lock().unwrap().clear();
    let (_, ready) = s.start_switch(false, cx);
    let marker = |phase: &str| ready.replace(";R\x07", &format!(";{phase}\x07"));
    s.output(
        &format!("{}{}\r\n[capaa@host ~]$ ", marker("A"), marker("V;capaa")),
        cx,
    );
    s.pane.update(cx, |view, cx| {
        assert!(view.alias_ready().is_err());
        view.write_bytes(b"\x03", cx);
        assert!(view.applied_alias_names().is_empty());
    });
    s.output("\r\n[capaa@host ~]$ ", cx);
    cx.executor().advance_clock(Duration::from_millis(700));
    s.assert_alias_writes(2);
}

#[gpui_kit::test]
fn alias_revision_tracks_the_sent_script_and_coalesces_later_edits(cx: &mut TestAppContext) {
    let (s, cx) = Session::new(cx, false);
    let mut aliases = s.switch_aliases(cx);
    s.pane.update(cx, |view, cx| {
        view.start_session_aliases(&aliases, None, cx)
    });
    s.output("[root@host ~]# ", cx);
    cx.executor().advance_clock(Duration::from_millis(400));
    s.assert_alias_writes(1);
    for command in ["cd /intermediate", "cd /latest"] {
        aliases[1].expansion = command.into();
        s.pane
            .update(cx, |view, cx| view.sync_aliases(&aliases, cx));
    }
    s.assert_alias_writes(1);
    s.output("\r\n__KUN_ALIAS_EXISTS__ ll\r\n[root@host ~]# ", cx);
    s.assert_alias_writes(2);
    let expected = kun_proto::alias_sync_injection(&aliases, "posix", &["tde".into()]).unwrap();
    assert_eq!(
        s.writes.0.lock().unwrap().last().unwrap(),
        format!("{}\r", expected.line).as_bytes()
    );
    s.output("\r\n__KUN_ALIAS_EXISTS__ ll\r\n[root@host ~]# ", cx);
    s.submit_echoed("su - capaa", cx);
    s.output("\r\n[capaa@host ~]$ ", cx);
    cx.executor().advance_clock(Duration::from_millis(400));
    s.assert_alias_writes(3);
    s.output("\r\n[capaa@host ~]$ ", cx);
    s.submit_echoed("exit", cx);
    s.output("\r\n[root@host ~]# ", cx);
    cx.executor().advance_clock(Duration::from_millis(400));
    s.assert_alias_writes(3);
    s.pane
        .read_with(cx, |view, _| assert_eq!(view.alias_conflicts(), &["ll"]));
}

#[gpui_kit::test]
fn alias_write_failures_preserve_followups_and_retry_only_queued_edits(cx: &mut TestAppContext) {
    let (s, cx) = Session::new(cx, false);
    let aliases = s.switch_aliases(cx);
    s.fail_next_alias_write();
    s.pane.update(cx, |view, cx| {
        view.pending_directory = Some("/srv".into());
        view.start_session_aliases(
            &aliases,
            Some(crate::terminal_view::AfterInject::Directory),
            cx,
        );
    });
    s.output("user@host ~ % ", cx);
    cx.executor().advance_clock(Duration::from_millis(400));
    s.pane
        .read_with(cx, |view, _| assert!(view.awaiting_login_prompt()));
    s.output("\r\nuser@host ~ % ", cx);
    cx.executor().advance_clock(Duration::from_millis(400));
    s.assert_input(&["cd -- '/srv'", "\r"]);
    s.output("\r\nuser@host /srv % ", cx);
    s.fail_next_alias_write();
    s.pane.update(cx, |view, cx| {
        let script = view.alias_script(&aliases).unwrap();
        assert!(view.apply_alias_script(script, cx).is_err());
    });
    s.output("\r\nuser@host /srv % ", cx);
    s.assert_alias_writes(0);
    s.fail_next_alias_write();
    s.pane
        .update(cx, |view, cx| view.sync_aliases(&aliases, cx));
    s.assert_alias_writes(0);
    s.output("\r\nuser@host /srv % ", cx);
    s.assert_alias_writes(1);
}

fn wrapped_switch_echo(command: &str, zsh: bool) -> String {
    let mut echo = String::new();
    for (i, ch) in command.trim_end_matches('\r').chars().enumerate() {
        if (i + "[clog@MCDCAP ~]$ ".len()) % 80 == 0 {
            echo.push_str(" \r");
            if zsh {
                echo.push_str("\x1b[K");
                echo.push(ch);
                echo.push('\r');
            }
        }
        echo.push(ch);
    }
    echo.push_str("\r\n");
    echo
}

#[gpui_kit::test]
fn switch_compacts_fragmented_readline_and_zsh_echo_only(cx: &mut TestAppContext) {
    let (s, cx) = Session::new(cx, false);
    for zsh in [false, true] {
        let (command, ready) = s.start_switch(true, cx);
        // ED 2 sends the old viewport to scrollback, which ai_context also
        // reads. Clear it with ED 3 so each shell must emit exactly one echo.
        s.output(
            "\x1b[2J\x1b[3J\x1b[HLast login: today\r\n[clog@MCDCAP ~]$ ",
            cx,
        );
        for packet in wrapped_switch_echo(&command, zsh).as_bytes().chunks(11) {
            s.output(std::str::from_utf8(packet).unwrap(), cx);
        }
        s.output("Password: ", cx);
        s.assert_input(&[]);
        s.output(&ready, cx);
        s.output(&ready, cx);
        s.assert_input(&[" demo 密码 \r"]);
        s.output("\r\nsu: Authentication failure\r\n", cx);
        s.output(&ready.replace(";R\x07", ";X\x07"), cx);
        s.output("[clog@MCDCAP ~]$ echo ok\r\nok\r\n", cx);
        s.pane.read_with(cx, |view, _| {
            let screen = view.ai_context();
            assert!(screen.contains("Last login: today"));
            assert_eq!(screen.matches("su - root → su - capaa").count(), 1);
            assert!(!screen.contains("/bin/bash -pc") && !screen.contains("KunSu;"));
            assert!(!screen.contains("demo"));
            assert!(screen.contains("Password:"));
            assert!(screen.contains("su: Authentication failure"));
            assert!(screen.contains("echo ok"));
        });
        s.writes.0.lock().unwrap().clear();
    }
}

#[gpui_kit::test]
fn restored_switch_echo_is_compact_without_replaying_the_handshake(cx: &mut TestAppContext) {
    let (s, cx) = Session::new(cx, true);
    let (line, switch) = Handshake::new(
        SwitchPlan::new(kun_proto::SwitchStrategy::ViaRootSu, "capaa"),
        true,
    );
    let echo = wrapped_switch_echo(&line, false);
    let ready = format!("\x1b]777;KunSu;{};R\x07", switch.nonce());
    s.replay(
        &format!(
            "Last login: today\r\n[clog@MCDCAP ~]$ {echo}{ready}Password: \r\n[capaa@MCDCAP ~]$ "
        ),
        cx,
    );
    s.assert_input(&[]);
    s.pane.read_with(cx, |view, _| {
        let screen = view.ai_context();
        assert!(screen.contains("su - root → su - capaa"));
        assert!(!screen.contains("KunSu;") && !screen.contains("/bin/bash -pc"));
        assert!(screen.contains("Last login: today") && screen.contains("[capaa@MCDCAP ~]$"));
    });
}

fn new_switch_session(
    cx: &mut TestAppContext,
) -> (Session, tempfile::TempDir, &mut VisualTestContext) {
    let dir = tempfile::tempdir().unwrap();
    let store = ConfigStore::at(dir.path().join("config.json"));
    store
        .update_commands(|state| state.commands.push(switch_template()))
        .unwrap();
    cx.update(|cx| cx.set_global(DesktopRuntime::with_config(store)));
    let (s, cx) = Session::new(cx, false);
    s.pane.update(cx, |view, _| {
        view.shell_os = "linux".into();
    });
    (s, dir, cx)
}

fn reset_switch_pane(s: &Session, cx: &mut VisualTestContext) {
    s.pane.update(cx, |view, _| {
        view.take_command_run();
        view.capture = None;
        view.command_history = super::super::history::Recorder::default();
        view.engine.clear_history();
        view.output.feed(&mut view.engine, b"\x1b[2J\x1b[H");
    });
}

#[gpui_kit::test]
fn switch_allows_idle_grid_prompt_after_clear_osc133a_or_empty_keystroke(cx: &mut TestAppContext) {
    let (s, _dir, cx) = new_switch_session(cx);

    // Case A: Clear screen + cursor-home makes history parser mark overflow.
    s.output("\x1b[2J\x1b[H[clog@MCDCAP ~]$ ", cx);
    s.pane.update(cx, |view, cx| {
        assert!(!view.history_at_prompt());
        assert!(view.run_switch_command("switch", "capaa", cx));
    });

    // Case B: OSC 133;A without 133;B disables fallback prompt detection.
    reset_switch_pane(&s, cx);
    s.output("\x1b]133;A\x07[clog@MCDCAP ~]$ ", cx);
    s.pane.update(cx, |view, cx| {
        assert!(!view.history_at_prompt());
        assert!(view.run_switch_command("switch", "capaa", cx));
    });

    // Case C: Stray Backspace at an empty prompt marks history dirty while grid stays idle.
    reset_switch_pane(&s, cx);
    s.output("[clog@MCDCAP ~]$ ", cx);
    s.pane.update(cx, |view, cx| {
        view.write_bytes(b"\x7f", cx);
        assert!(!view.history_at_prompt());
        assert!(view.run_switch_command("switch", "capaa", cx));
    });

    // Case D: Manual Ctrl+C clears a dangling foreground AI capture.
    reset_switch_pane(&s, cx);
    s.output("[clog@MCDCAP ~]$ ", cx);
    let _rx = s.pane.update(cx, |view, cx| {
        let rx = view.run_confirmed_command("sleep 10", cx).unwrap();
        assert!(!view.run_switch_command("switch", "capaa", cx));
        view.write_bytes(b"\x03", cx);
        assert!(view.capture.is_none());
        rx
    });
    s.output("\r\n[clog@MCDCAP ~]$ ", cx);
    s.pane.update(cx, |view, cx| {
        assert!(view.run_switch_command("switch", "capaa", cx));
    });
}

#[gpui_kit::test]
fn switch_still_blocks_active_command_or_unsubmitted_input(cx: &mut TestAppContext) {
    let (s, _dir, cx) = new_switch_session(cx);

    // Case A: OSC 133;C marks a command currently executing.
    s.output(
        "\x1b]133;A\x07[clog@MCDCAP ~]$ \x1b]133;B\x07\x1b]133;C\x07[clog@MCDCAP ~]$ ",
        cx,
    );
    s.pane.update(cx, |view, cx| {
        assert!(view.history_in_command());
        assert!(!view.run_switch_command("switch", "capaa", cx));
    });

    // Case B: Unsubmitted command ending in '$' on a user@host prompt.
    reset_switch_pane(&s, cx);
    s.output("[clog@MCDCAP ~]$ echo $", cx);
    s.pane.update(cx, |view, cx| {
        assert!(!view.run_switch_command("switch", "capaa", cx));
    });

    // Case C: Unsubmitted '$'-ending input on a bare '$ ' prompt after a keystroke.
    reset_switch_pane(&s, cx);
    s.output("$ ", cx);
    s.pane.update(cx, |view, cx| {
        view.write_bytes(b"echo $", cx);
    });
    s.output("echo $", cx);
    s.pane.update(cx, |view, cx| {
        assert!(view.history_dirty());
        assert!(!view.run_switch_command("switch", "capaa", cx));
    });
}
