use super::*;

fn submit(rec: &mut Recorder, command: &[u8]) {
    rec.stream.input(false, false, true);
    rec.stream.input(true, false, true);
    rec.feed(command);
}

#[test]
fn prompt_detection_is_live_and_independent_of_recording() {
    let mut rec = Recorder::default();
    for bytes in b"\x1b]7;file://host/tmp/a%25b\x07\x1b]133;A\x07me$ \x1b]133;B\x07".chunks(2) {
        rec.feed(bytes);
    }
    assert!(rec.stream.idle());
    assert_eq!(rec.stream.cwd.as_ref().unwrap().as_bytes(), b"/tmp/a%b");
    rec.stream.input(false, false, false);
    assert!(!rec.stream.idle());
    rec.stream.input(true, false, false);
    rec.feed(b"echo sample\r\n\x1b]133;C\x07");
    assert!(!rec.stream.idle());
    rec.feed(b"result\r\n\x1b]133;D;0\x07\x1b]7;file://host/%00\x07");
    assert!(rec.stream.finished.is_none());
    assert!(rec.stream.cwd.is_none());
}

#[test]
fn disabling_and_reenabling_history_discards_in_flight_commands() {
    let mut log = History::default();
    let mut rec = Recorder::default();
    assert!(rec.sync(Some(&log)));
    rec.feed(b"u@host $ ");
    submit(&mut rec, b"echo previous\r\n");
    assert!(rec.stream.running.is_some());
    log.set_enabled(false);
    log.set_enabled(true);
    assert!(rec.sync(Some(&log)));
    rec.feed(b"previous\r\nu@host $ ");
    assert!(rec.stream.finished.is_none());
    submit(&mut rec, b"pwd\r\n/tmp\r\nu@host $ ");
    assert_eq!(rec.stream.finished.unwrap().command, "pwd");
}

#[test]
fn identity_requires_integration_and_is_invalidated_on_input_or_switch() {
    let mut rec = Recorder::default();
    rec.feed(b"[root@host ~]# \x1b]777;KunUser;root\x07");
    assert!(rec.stream.user.is_none());
    for chunk in b"\x1b]133;A\x07\x1b]777;KunUser;root\x07test\x1b]133;B\x07".chunks(2) {
        rec.feed(chunk);
    }
    assert_eq!(rec.stream.user.as_deref(), Some("root"));
    rec.stream.input(true, false, false);
    assert!(rec.stream.user.is_none());
    rec.feed(b"\x1b]133;A\x07\x1b]777;KunUser;not valid\x07");
    assert!(rec.stream.user.is_none());
    rec.feed(b"\x1b]133;A\x07\x1b]777;KunUser;test\x07");
    assert_eq!(rec.stream.user.as_deref(), Some("test"));
    rec.feed(b"\x1b]777;KunSu;instance;A\x07");
    assert!(rec.stream.user.is_none());
}

#[test]
fn switched_shell_does_not_inherit_directory_or_idle_markers() {
    let mut rec = Recorder::default();
    rec.feed(b"\x1b]7;file://host/old\x07\x1b]133;A\x07old$ \x1b]133;B\x07");
    assert!(rec.stream.idle());
    rec.feed(b"\x1b]777;KunSu;instance;R\x07");
    assert!(!rec.stream.idle() && !rec.stream.integrated && rec.stream.cwd.is_none());
    rec.feed(b"\r\n[new@host ~]$ ");
    assert!(rec.stream.idle() && !rec.stream.integrated);
}

#[test]
fn zsh_ansi_and_split_frames_produce_one_result_block() {
    let mut rec = Recorder::default();
    rec.feed(b"\x1b]133;A\x07\r\x1b[0muser@host ~ % \x1b]133;B\x07\x1b[K\x1b[?2004h");
    rec.stream.input(false, false, true);
    rec.feed(b"e\x08echo");
    rec.stream.input(true, false, true);
    for bytes in " hello\x1b[?2004l\r\r\n\x1b]133;C\x07\x1b[35m你好\x1b[0m\r\n\x1b]133;D;7\x07\x1b]133;A\x07host % \x1b]133;B\x07".as_bytes().chunks(3) {
        rec.feed(bytes);
    }
    let run = rec.stream.finished.unwrap();
    assert_eq!(run.command, "echo hello");
    assert_eq!(run.output.trim_end(), "你好");
    assert_eq!(run.exit, Some(7));
}

#[test]
fn osc_633_command_can_replace_a_partial_echo_with_a_multiline_command() {
    let mut rec = Recorder::default();
    rec.feed(b"\x1b]633;A\x07demo$ \x1b]633;B\x07");
    submit(&mut rec,b"echo one\r\n\x1b]633;E;echo one\\x0aecho two;nonce\x07\x1b]633;C\x07one\r\ntwo\r\n\x1b]633;D;0\x07");
    let block = rec.stream.finished.unwrap();
    assert_eq!(block.command, "echo one\necho two");
    assert_eq!(block.output.trim_end(), "one\ntwo");
    assert_eq!(block.exit, Some(0));
}

#[test]
fn ordinary_shell_uses_only_echo_and_does_not_guess_exit_codes() {
    let mut rec = Recorder::default();
    rec.feed(b"\r\n[user@host ~]$ ");
    submit(&mut rec, b"pwd\r\n/home/demo\r\n[user@host ~]$ ");
    let block = rec.stream.finished.take().unwrap();
    assert_eq!(block.command, "pwd");
    assert_eq!(block.output.trim_end(), "/home/demo");
    assert_eq!(block.exit, None);
    rec.feed(b"old data\r\n[user@host ~]$ pwd\r\n/home/demo\r\n[user@host ~]$ ");
    assert!(rec.stream.finished.is_none());
}

#[test]
fn sensitive_commands_and_prompt_answers_are_excluded() {
    for command in [
        " echo private",
        "su - root",
        "ssh demo",
        "curl -u username:pwd https://example.invalid",
        "curl --proxy-user=abc:example",
        "kubectl create configmap x --from-literal=a=example",
        "docker run -p example",
        "cli --pass example",
        "cat ~/.ssh/id_rsa",
        "gh auth login",
        "echo API_KEY=sample",
        "read -s password",
        "sh -c 'KUN:abc'",
    ] {
        assert!(!store::allowed(command, ""), "{command}");
    }
    assert!(store::allowed("df -h", ""));
    assert!(!store::allowed("ls /var/data", "one，/VAR"));
    let mut rec = Recorder::default();
    rec.feed(b"[demo@host ~]$ ");
    submit(&mut rec, b"su - root\r\nPassword: ");
    submit(&mut rec, b"\r\n[root@host ~]# ");
    assert!(rec.stream.finished.is_none());
    submit(&mut rec, b"echo yes\r\nPassword: ");
    submit(&mut rec, b"plain-auth-response\r\n[root@host ~]# ");
    let block = rec.stream.finished.unwrap();
    assert!(block.hidden && block.output.is_empty());
}

#[test]
fn output_is_bounded_and_alternate_screen_is_private() {
    let mut rec = Recorder::default();
    rec.feed(b"$ ");
    submit(&mut rec, b"ls -al\r\n");
    rec.feed("a row\r\n".repeat(5000).as_bytes());
    rec.feed(b"$ ");
    let block = rec.stream.finished.take().unwrap();
    assert!(block.output.len() <= MAX_OUTPUT && block.truncated);
    submit(&mut rec, b"vi\r\n\x1b[?1049h");
    rec.feed(b"private editor text\r\n\x1b[?1049l\r\n$ ");
    assert!(rec.stream.finished.unwrap().hidden);
}

#[cfg(unix)]
#[test]
fn real_shell_setup_tracks_status_and_directory_without_profile_edits() {
    use portable_pty::{CommandBuilder, native_pty_system};
    use std::io::{Read, Write};
    use std::time::Duration;
    for (shell, args) in [
        ("/bin/bash", vec!["--noprofile", "--norc", "-i"]),
        ("/bin/zsh", vec!["-f", "-i"]),
    ] {
        if !std::path::Path::new(shell).exists() {
            continue;
        }
        let home = tempfile::tempdir().unwrap();
        let dir = home.path().join("work % area");
        std::fs::create_dir(&dir).unwrap();
        let pair = native_pty_system().openpty(Default::default()).unwrap();
        let mut cmd = CommandBuilder::new(shell);
        cmd.env_clear();
        cmd.env("PATH", "/usr/bin:/bin");
        cmd.env("TERM", "xterm-256color");
        cmd.env("HOME", home.path());
        cmd.env("HISTFILE", "/dev/null");
        cmd.env("ZDOTDIR", home.path());
        cmd.env("PS1", "test@machine $ ");
        cmd.env("BASH_SILENCE_DEPRECATION_WARNING", "1");
        cmd.cwd(home.path());
        cmd.args(args);
        let mut child = pair.slave.spawn_command(cmd).unwrap();
        drop(pair.slave);
        let mut reader = pair.master.try_clone_reader().unwrap();
        let mut writer = pair.master.take_writer().unwrap();
        let (send, recv) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut buf = [0; 97];
            while let Ok(n) = reader.read(&mut buf) {
                if n == 0 || send.send(buf[..n].to_vec()).is_err() {
                    break;
                }
            }
        });
        let mut rec = Recorder::default();
        let mut await_prompt = |rec: &mut Recorder, integrated: bool| {
            let deadline = Instant::now() + Duration::from_secs(6);
            while !rec.stream.idle() || (integrated && !rec.stream.integrated) {
                let Ok(bytes) =
                    recv.recv_timeout(deadline.saturating_duration_since(Instant::now()))
                else {
                    let _ = child.kill();
                    panic!("No prompt from {shell}");
                };
                rec.feed(&bytes);
            }
        };
        await_prompt(&mut rec, false);
        rec.stream.input(true, false, false);
        writer
            .write_all(format!("{INTEGRATION}\r").as_bytes())
            .unwrap();
        await_prompt(&mut rec, true);
        assert!(rec.stream.integrated && rec.stream.finished.is_none());
        let actual = std::process::Command::new("/usr/bin/id")
            .arg("-un")
            .output()
            .unwrap();
        let actual = String::from_utf8(actual.stdout).unwrap();
        assert_eq!(rec.stream.user.as_deref(), Some(actual.trim()), "{shell}");
        for (command, exit) in [("echo sample", 0), ("false", 1), ("cd 'work % area'", 0)] {
            rec.stream.input(false, false, true);
            rec.stream.input(true, false, true);
            writer.write_all(format!("{command}\r").as_bytes()).unwrap();
            await_prompt(&mut rec, true);
            assert_eq!(rec.stream.user.as_deref(), Some(actual.trim()), "{shell}");
            let block = rec
                .stream
                .finished
                .take()
                .unwrap_or_else(|| panic!("missing block for {command} on {shell}"));
            assert_eq!(block.command, command, "{shell}");
            assert_eq!(block.exit, Some(exit), "{shell}");
            if command == "echo sample" {
                assert_eq!(block.output.trim(), "sample");
            }
        }
        let _ = child.kill();
        let _ = child.wait();
        assert!(
            rec.stream
                .cwd
                .unwrap()
                .as_bytes()
                .ends_with(b"/work % area"),
            "{shell}"
        );
    }
}
