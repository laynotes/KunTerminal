//! Hidden local background shell execution for AI built-in commands. Commands
//! run in fresh non-interactive child processes with piped output and never
//! write to the user's visible terminal. Output is redacted like SSH output.

mod output;
#[cfg(windows)]
mod windows;

use std::path::PathBuf;
use std::process::{ExitStatus, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use tokio::io::AsyncReadExt;
use tokio::process::{Child, Command};

use super::{AiCommandProgress, AiToolResult};

const RAW_LIMIT: usize = 512 * 1024;
const OUTPUT_LIMIT: usize = 64 * 1024;
const DRAIN_TIMEOUT: Duration = Duration::from_secs(2);
const COMMAND_TIMEOUT: Duration = Duration::from_secs(120);

pub fn local_username() -> String {
    std::env::var("USERNAME")
        .or_else(|_| std::env::var("USER"))
        .unwrap_or_default()
}

#[cfg(any(windows, test))]
fn normalize_windows_osc_path(text: &str) -> String {
    let b = text.as_bytes();
    if b.len() >= 3
        && b[0] == b'/'
        && b[1].is_ascii_alphabetic()
        && b[2] == b':'
        && (b.len() == 3 || matches!(b[3], b'/' | b'\\'))
    {
        let mut out = text[1..].to_owned();
        if out.len() == 2 {
            out.push('/');
        }
        out
    } else {
        text.to_owned()
    }
}

/// Resolve an OSC 7 path without silently selecting a different directory.
/// Invalid or unknown paths are reported as such to the caller.
pub fn local_reported_cwd(reported: &[u8]) -> Option<PathBuf> {
    let text = std::str::from_utf8(reported).ok()?;
    #[cfg(windows)]
    let text = normalize_windows_osc_path(text);
    let path = PathBuf::from(text);
    (path.is_absolute() && path.is_dir()).then_some(path)
}

/// Prefer a valid OSC 7 path, falling back to the user's home directory.
pub fn local_default_cwd(reported: Option<&[u8]>) -> PathBuf {
    reported
        .and_then(local_reported_cwd)
        .or_else(|| dirs::home_dir().filter(|p| p.is_dir()))
        .or_else(|| std::env::current_dir().ok())
        .unwrap_or_else(|| PathBuf::from("."))
}

#[derive(Default)]
struct AnsiStripper(String);

impl vte::Perform for AnsiStripper {
    fn print(&mut self, c: char) {
        self.0.push(c);
    }

    fn execute(&mut self, byte: u8) {
        // Keep raw C0 control characters (including \n, \r, \t, \0) so
        // downstream sanitizers continue to detect binary/unsafe output.
        self.0.push(byte as char);
    }
}

/// Remove CSI, OSC, DCS and other escape sequences so colored command output
/// is not misclassified as containing unsafe control characters.
pub fn strip_ansi(text: &str) -> String {
    let mut parser = vte::Parser::new();
    let mut stripper = AnsiStripper(String::with_capacity(text.len()));
    parser.advance(&mut stripper, text.as_bytes());
    stripper.0
}

#[cfg(not(windows))]
fn has_utf8_locale() -> bool {
    for key in ["LANG", "LC_ALL", "LC_CTYPE"] {
        if let Ok(val) = std::env::var(key) {
            let lower = val.to_ascii_lowercase();
            if lower.contains("utf-8") || lower.contains("utf8") {
                return true;
            }
        }
    }
    false
}

/// Run this script only in a fresh PowerShell process. A successful cmdlet
/// does not reset a previous native error code, so check the last operation
/// first. Preserve a native failure code when the last operation failed.
pub fn powershell_command_script(command: &str) -> String {
    format!(
        "$OutputEncoding = [Console]::OutputEncoding = [System.Text.UTF8Encoding]::new($false)\n\
         $global:LASTEXITCODE = $null\n\
         {command}\n\
         $__ok = $?\n\
         if ($__ok) {{ exit 0 }}\n\
         if ($LASTEXITCODE) {{ exit $LASTEXITCODE }}\n\
         exit 1"
    )
}

fn build_command(shell_program: &str, family: &str, command: &str) -> Command {
    let mut cmd = Command::new(shell_program);
    match family {
        "powershell" => {
            let script = powershell_command_script(command);
            cmd.args(["-NoLogo", "-NoProfile", "-Command", &script]);
        }
        "cmd" => {
            cmd.args(["/D", "/C", &format!("chcp 65001 >nul & {command}")]);
        }
        _ => {
            cmd.args(["-c", command]);
        }
    }
    cmd
}

fn truncate_output(mut clean: String, raw_truncated: bool, limit: usize) -> String {
    if raw_truncated {
        if clean.len() > limit {
            clean.truncate(clean.floor_char_boundary(limit));
        }
        clean.push_str("\n… (output truncated)");
        clean
    } else if clean.len() > limit {
        let start = clean.ceil_char_boundary(clean.len() - limit);
        format!("… (output truncated)\n{}", &clean[start..])
    } else {
        clean
    }
}

// The shell can exit while descendants still own the pipes. Keep the
// process group armed until both the wait and the bounded drain succeed.
// Dropping the entire future (the panel's abort path) must do the same
// cleanup as cancellation through the flag.
#[cfg(not(windows))]
struct ProcessTree(Option<u32>);

#[cfg(not(windows))]
impl ProcessTree {
    fn disarm(&mut self) {
        self.0 = None;
    }
}

#[cfg(not(windows))]
impl Drop for ProcessTree {
    fn drop(&mut self) {
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        if let Some(group) = self
            .0
            .and_then(|id| rustix::process::Pid::from_raw(id as i32))
        {
            let _ = rustix::process::kill_process_group(group, rustix::process::Signal::KILL);
        }
    }
}

#[cfg(not(windows))]
fn spawn(cmd: &mut Command) -> std::io::Result<(Child, ProcessTree)> {
    #[cfg(unix)]
    cmd.process_group(0);
    let child = cmd.spawn()?;
    let guard = ProcessTree(child.id());
    Ok((child, guard))
}

#[cfg(windows)]
use windows::spawn;

async fn wait_for_cancel(cancel: &AtomicBool) {
    while !cancel.load(Ordering::Acquire) {
        tokio::time::sleep(Duration::from_millis(60)).await;
    }
}

async fn collect(
    child: &mut Child,
    progress: Option<AiCommandProgress>,
) -> std::io::Result<(ExitStatus, String)> {
    let mut stdout = child.stdout.take().expect("piped stdout");
    let mut stderr = child.stderr.take().expect("piped stderr");
    let mut out_buf = [0; 8192];
    let mut err_buf = [0; 8192];
    let mut output = output::Output::new(progress);
    let (mut out_done, mut err_done) = (false, false);
    let mut status = None;
    let mut drain_until = tokio::time::Instant::now();

    // A single owner keeps both partial lines available at the drain deadline.
    // Reads keep draining after the byte budget is exhausted to avoid deadlock.
    loop {
        tokio::select! {
            res = child.wait(), if status.is_none() => {
                status = Some(res?);
                drain_until = tokio::time::Instant::now() + DRAIN_TIMEOUT;
            }
            res = stdout.read(&mut out_buf), if !out_done => {
                let n = res?;
                out_done = n == 0;
                if out_done {
                    output.finish_pipe(0);
                } else {
                    output.push(0, &out_buf[..n]);
                }
            }
            res = stderr.read(&mut err_buf), if !err_done => {
                let n = res?;
                err_done = n == 0;
                if err_done {
                    output.finish_pipe(1);
                } else {
                    output.push(1, &err_buf[..n]);
                }
            }
            _ = tokio::time::sleep_until(drain_until), if status.is_some() => break,
        }
        if status.is_some() && out_done && err_done {
            break;
        }
    }
    Ok((status.expect("shell exited before drain"), output.finish()))
}

async fn execute_local_command_with_timeout(
    command: String,
    cwd: Option<PathBuf>,
    cancel: Arc<AtomicBool>,
    progress: Option<AiCommandProgress>,
    timeout: Duration,
) -> Result<AiToolResult, String> {
    if cancel.load(Ordering::Acquire) {
        return Err("已取消执行。".into());
    }
    let started = std::time::Instant::now();
    let family = kun_terminal::default_shell_family();
    let shell = kun_terminal::default_shell_program();
    let mut cmd = build_command(&shell, family, &command);
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .env("NO_COLOR", "1")
        .env("CLICOLOR", "0")
        .env("TERM", "dumb");
    let path = super::local_cli::local_cli_path(false).await;
    if !path.is_empty() {
        cmd.env("PATH", path);
    }
    #[cfg(not(windows))]
    if !has_utf8_locale() {
        cmd.env("LANG", "en_US.UTF-8")
            .env("LC_ALL", "en_US.UTF-8")
            .env("LC_CTYPE", "en_US.UTF-8");
    }
    if let Some(dir) = cwd {
        // Never silently substitute the GUI process's cwd if the directory
        // selected for this turn disappears while awaiting approval.
        cmd.current_dir(dir);
    }
    if cancel.load(Ordering::Acquire) {
        return Err("已取消执行。".into());
    }
    let (mut child, mut tree) =
        spawn(&mut cmd).map_err(|err| format!("后台命令启动失败：{err}"))?;

    let (status, clean) = tokio::select! {
        biased;
        _ = wait_for_cancel(&cancel) => return Err("已取消执行。".into()),
        _ = tokio::time::sleep(timeout) => return Err("后台命令执行超时，已终止。".into()),
        result = collect(&mut child, progress) => {
            result.map_err(|err| format!("后台命令等待失败：{err}"))?
        }
    };
    // The last pipe may close between two polls of the cancellation flag.
    if cancel.load(Ordering::Acquire) {
        return Err("已取消执行。".into());
    }
    tree.disarm();
    let exit_code = Some(status.code().unwrap_or(1));
    Ok(AiToolResult {
        tool: "exec_command".into(),
        success: exit_code == Some(0),
        exit_code,
        output: clean.trim_end().to_owned(),
        switched_user: None,
        backup_path: None,
        rollback: None,
        duration_ms: started.elapsed().as_millis() as u64,
    })
}

pub async fn execute_local_command(
    command: String,
    cwd: Option<PathBuf>,
    cancel: Arc<AtomicBool>,
    progress: Option<AiCommandProgress>,
) -> Result<AiToolResult, String> {
    execute_local_command_with_timeout(command, cwd, cancel, progress, COMMAND_TIMEOUT).await
}

pub fn start_execute_local_command(
    command: String,
    cwd: Option<PathBuf>,
    cancel: Arc<AtomicBool>,
    progress: Option<AiCommandProgress>,
) -> Result<tokio::task::JoinHandle<Result<AiToolResult, String>>, crate::CoreError> {
    Ok(crate::ssh::ssh_runtime()?.spawn(execute_local_command(command, cwd, cancel, progress)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn runs_hidden_local_commands_with_exit_code_and_scrubbing() {
        let progress = AiCommandProgress::default();
        let family = kun_terminal::default_shell_family();
        let echo = if family == "powershell" {
            "Write-Output 'kun-local-ok'"
        } else {
            "echo kun-local-ok"
        };
        let result = execute_local_command(
            echo.into(),
            None,
            Arc::new(AtomicBool::new(false)),
            Some(progress),
        )
        .await
        .unwrap();
        assert!(result.success, "{:?}", result.output);
        assert_eq!(result.exit_code, Some(0));
        assert!(result.output.contains("kun-local-ok"), "{}", result.output);

        let failed = execute_local_command(
            "exit 7".into(),
            None,
            Arc::new(AtomicBool::new(false)),
            None,
        )
        .await
        .unwrap();
        assert!(!failed.success);
        assert_eq!(failed.exit_code, Some(7));
    }

    #[tokio::test]
    async fn cancels_pre_cancelled_local_commands() {
        let cancel = Arc::new(AtomicBool::new(true));
        let result = execute_local_command("echo never".into(), None, cancel, None).await;
        assert_eq!(result.unwrap_err(), "已取消执行。");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn cancels_and_times_out_grandchild_processes() {
        let dir = tempfile::tempdir().unwrap();
        let pid_file = dir.path().join("grandchild.pid");
        let cmd = format!("sleep 30 & echo $! > '{}' ; wait", pid_file.display());

        let cancel = Arc::new(AtomicBool::new(false));
        let cancel_clone = cancel.clone();
        let killer = tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(250)).await;
            cancel_clone.store(true, Ordering::Release);
        });
        let err = execute_local_command(cmd.clone(), None, cancel, None)
            .await
            .unwrap_err();
        killer.await.unwrap();
        assert_eq!(err, "已取消执行。");
        let pid: i32 = std::fs::read_to_string(&pid_file)
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        tokio::time::sleep(Duration::from_millis(100)).await;
        let alive = std::process::Command::new("kill")
            .args(["-0", &pid.to_string()])
            .stderr(Stdio::null())
            .status()
            .unwrap()
            .success();
        assert!(!alive, "grandchild pid {pid} should be dead after cancel");

        let pid_file_timeout = dir.path().join("grandchild-timeout.pid");
        let cmd_timeout = format!(
            "sleep 30 & echo $! > '{}' ; wait",
            pid_file_timeout.display()
        );
        let err = execute_local_command_with_timeout(
            cmd_timeout,
            None,
            Arc::new(AtomicBool::new(false)),
            None,
            Duration::from_millis(300),
        )
        .await
        .unwrap_err();
        assert_eq!(err, "后台命令执行超时，已终止。");
        let pid: i32 = std::fs::read_to_string(&pid_file_timeout)
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        tokio::time::sleep(Duration::from_millis(100)).await;
        let alive = std::process::Command::new("kill")
            .args(["-0", &pid.to_string()])
            .stderr(Stdio::null())
            .status()
            .unwrap()
            .success();
        assert!(!alive, "grandchild pid {pid} should be dead after timeout");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn cancelling_during_drain_still_stops_the_group() {
        for abort in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let cancel = Arc::new(AtomicBool::new(false));
            // The direct child exits first. Its descendant holds both pipes
            // until released, so cancelling the job must also clean up here.
            let job = tokio::spawn(execute_local_command(
                "sh -c 'echo ready > ready; for i in 1 2 3 4 5 6 7 8 9 10; do if test -e release; then echo late > late; break; fi; sleep 0.1; done' &".into(),
                Some(dir.path().to_owned()),
                cancel.clone(),
                None,
            ));
            tokio::time::timeout(Duration::from_secs(5), async {
                while !dir.path().join("ready").exists() {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            })
            .await
            .unwrap();
            tokio::time::sleep(Duration::from_millis(100)).await;
            assert!(!job.is_finished());
            cancel.store(true, Ordering::Release);
            if abort {
                job.abort();
                assert!(job.await.is_err_and(|e| e.is_cancelled()));
            } else {
                assert_eq!(job.await.unwrap().unwrap_err(), "已取消执行。");
            }
            std::fs::write(dir.path().join("release"), b"go").unwrap();
            tokio::time::sleep(Duration::from_millis(250)).await;
            assert!(!dir.path().join("late").exists());
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn drain_timeout_keeps_unterminated_output_from_both_pipes() {
        let result = execute_local_command(
            "printf 'ok'; printf 'password=abc123' >&2; sleep 2.4 &".into(),
            None,
            Arc::new(AtomicBool::new(false)),
            None,
        )
        .await
        .unwrap();
        assert!(result.success);
        assert!(result.output.lines().any(|line| line == "ok"));
        assert!(result.output.contains("[REDACTED]"));
        assert!(!result.output.contains("abc123"));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn long_credential_line_stays_hidden_when_stderr_arrives_mid_line() {
        let progress = AiCommandProgress::default();
        let result = execute_local_command(
            "printf '%8183s' ''; printf 'password='; sleep 0.1; echo warning >&2; sleep 0.1; echo abc123".into(),
            None,
            Arc::new(AtomicBool::new(false)),
            Some(progress.clone()),
        ).await.unwrap();
        for text in [progress.take().unwrap(), result.output] {
            assert!(text.contains("warning") && text.contains("[REDACTED]"));
            assert!(!text.contains("abc123"));
        }
    }

    #[tokio::test]
    async fn missing_selected_directory_does_not_run_in_the_app_directory() {
        let dir = tempfile::tempdir().unwrap();
        let cwd = dir.path().to_owned();
        dir.close().unwrap();
        let err = execute_local_command(
            "echo should-not-run".into(),
            Some(cwd),
            Arc::new(AtomicBool::new(false)),
            None,
        )
        .await
        .unwrap_err();
        assert!(err.starts_with("后台命令启动失败"), "{err}");
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn powershell_reports_the_last_operation_and_preserves_native_failures() {
        for (command, expected) in [
            ("cmd.exe /d /c exit 7", 7),
            ("cmd.exe /d /c exit 7; Write-Output 'recovered'", 0),
            ("cmd.exe /d /c exit 0; Write-Error 'failed'", 1),
            ("Write-Error 'failed'", 1),
        ] {
            let mut cmd = build_command("powershell.exe", "powershell", command);
            cmd.stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null());
            let (mut child, mut tree) = spawn(&mut cmd).unwrap();
            let status = child.wait().await.unwrap();
            tree.disarm();
            assert_eq!(status.code(), Some(expected), "{command}");
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn concurrent_utf8_stdout_and_stderr_do_not_corrupt_live_preview() {
        let progress = AiCommandProgress::default();
        let command = "for i in $(seq 1 40); do printf '标准输出-%s\\n' \"$i\"; printf '标准错误-%s\\n' \"$i\" >&2; done";
        let result = execute_local_command(
            command.into(),
            None,
            Arc::new(AtomicBool::new(false)),
            Some(progress.clone()),
        )
        .await
        .unwrap();
        assert!(result.success);
        assert!(result.output.contains("标准输出-40"));
        assert!(result.output.contains("标准错误-40"));
        let preview = progress.take().unwrap_or_default();
        assert_ne!(preview, "[REDACTED]");
        assert!(!preview.contains('\u{fffd}'));
    }

    #[test]
    fn truncates_multibyte_utf8_without_panicking() {
        let sample = format!("a{}", "中".repeat(25_000));
        assert!(sample.len() > OUTPUT_LIMIT);
        let tail = truncate_output(sample.clone(), false, OUTPUT_LIMIT);
        assert!(tail.starts_with("… (output truncated)\n"));
        assert!(tail.ends_with("中"));
        let head = truncate_output(sample, true, OUTPUT_LIMIT);
        assert!(head.starts_with("a中"));
        assert!(head.ends_with("\n… (output truncated)"));
    }

    #[test]
    fn strips_ansi_sequences_and_preserves_nul_for_redaction() {
        assert_eq!(
            strip_ansi("\x1b[31mred\x1b[0m \x1b]0;title\x07ok"),
            "red ok"
        );
        assert_eq!(strip_ansi("\x1b]0;title\x1b\\ok"), "ok");
        assert_eq!(strip_ansi("\x1b(Bhello\x1b)0world"), "helloworld");
        assert_eq!(strip_ansi("\x1b[32m中文\x1b[0m"), "中文");
        assert_eq!(strip_ansi("a\x00b"), "a\x00b");
        assert_eq!(
            AiCommandProgress::sanitize_terminal(&strip_ansi("a\x00b")),
            "[REDACTED]"
        );
        assert_eq!(
            AiCommandProgress::sanitize_terminal(&strip_ansi("\x1b[32mgreen\x1b[0m\n")).trim_end(),
            "green"
        );
    }

    #[test]
    fn normalizes_windows_osc_paths_and_default_cwd() {
        assert_eq!(
            normalize_windows_osc_path("/C:/Users/demo"),
            "C:/Users/demo"
        );
        assert_eq!(
            normalize_windows_osc_path("/c:/Program Files"),
            "c:/Program Files"
        );
        assert_eq!(normalize_windows_osc_path("/C:"), "C:/");
        assert_eq!(normalize_windows_osc_path("/Users/demo"), "/Users/demo");
        assert_eq!(normalize_windows_osc_path("/a:b"), "/a:b");

        let home = dirs::home_dir().unwrap();
        let raw = home.to_string_lossy().into_owned();
        assert_eq!(local_default_cwd(Some(raw.as_bytes())), home);
        assert_eq!(local_default_cwd(Some(b"/definitely/missing/dir")), home);
    }

    #[test]
    fn build_command_preserves_powershell_cmdlet_errors_and_cmd_utf8() {
        let ps = build_command("pwsh", "powershell", "Get-Item missing");
        let ps_args: Vec<_> = ps
            .as_std()
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert_eq!(ps_args[0], "-NoLogo");
        assert_eq!(ps_args[1], "-NoProfile");
        assert_eq!(ps_args[2], "-Command");
        assert!(ps_args[3].contains("$global:LASTEXITCODE = $null"));
        assert!(ps_args[3].contains("$__ok = $?\nif ($__ok) { exit 0 }"));
        assert!(ps_args[3].ends_with("if ($LASTEXITCODE) { exit $LASTEXITCODE }\nexit 1"));

        let cmd = build_command("cmd.exe", "cmd", "echo hi");
        let cmd_args: Vec<_> = cmd
            .as_std()
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert_eq!(cmd_args, vec!["/D", "/C", "chcp 65001 >nul & echo hi"]);
    }
}
