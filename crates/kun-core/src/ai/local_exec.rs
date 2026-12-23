//! Hidden local background shell execution for AI built-in commands. Commands
//! run in fresh non-interactive child processes with piped output and never
//! write to the user's visible terminal. Output is redacted like SSH output.
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::process::Command;

use super::{AiCommandProgress, AiToolResult};

const RAW_LIMIT: usize = 512 * 1024;
const OUTPUT_LIMIT: usize = 64 * 1024;
const COMMAND_TIMEOUT: Duration = Duration::from_secs(120);
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

pub fn local_username() -> String {
    std::env::var("USERNAME")
        .or_else(|_| std::env::var("USER"))
        .unwrap_or_default()
}

/// Pick a starting directory for local background commands. OSC 7 reported
/// directories take precedence, falling back to the user home directory.
pub fn local_default_cwd(reported: Option<&[u8]>) -> PathBuf {
    if let Some(bytes) = reported {
        let mut text = String::from_utf8_lossy(bytes).into_owned();
        // Windows OSC 7 URIs decode to `/C:/Users/...`; drop the leading slash.
        let b = text.as_bytes();
        if b.len() > 3 && b[0] == b'/' && b[1].is_ascii_alphabetic() && b[2] == b':' {
            text.remove(0);
        }
        let path = PathBuf::from(text);
        if path.is_dir() {
            return path;
        }
    }
    dirs::home_dir()
        .filter(|p| p.is_dir())
        .or_else(|| std::env::current_dir().ok())
        .unwrap_or_else(|| PathBuf::from("."))
}

/// Remove CSI, OSC and other escape sequences so colored command output is
/// not misclassified as containing unsafe control characters.
pub fn strip_ansi(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] != 0x1b {
            out.push(bytes[i]);
            i += 1;
            continue;
        }
        i += 1;
        match bytes.get(i).copied() {
            Some(b'[') => {
                i += 1;
                while i < bytes.len() {
                    let b = bytes[i];
                    i += 1;
                    if (0x40..=0x7e).contains(&b) {
                        break;
                    }
                }
            }
            Some(b']') => {
                i += 1;
                while i < bytes.len() {
                    if bytes[i] == 0x07 {
                        i += 1;
                        break;
                    }
                    if bytes[i] == 0x1b && bytes.get(i + 1) == Some(&b'\\') {
                        i += 2;
                        break;
                    }
                    i += 1;
                }
            }
            Some(_) => {
                i += 1;
            }
            None => {}
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn scrub(bytes: &[u8]) -> String {
    let text = String::from_utf8_lossy(bytes);
    AiCommandProgress::sanitize_terminal(&strip_ansi(&text))
}

fn build_command(shell_program: &str, family: &str, command: &str) -> Command {
    let mut cmd = Command::new(shell_program);
    match family {
        "powershell" => {
            // Force UTF-8 console output so localized PowerShell output is not
            // decoded as the legacy OEM code page on non-English Windows.
            let script = format!(
                "$OutputEncoding = [Console]::OutputEncoding = [System.Text.UTF8Encoding]::new($false); {command}\nif ($null -ne $LASTEXITCODE) {{ exit $LASTEXITCODE }}"
            );
            cmd.args(["-NoLogo", "-NoProfile", "-Command", &script]);
        }
        "cmd" => {
            cmd.args(["/D", "/C", command]);
        }
        _ => {
            cmd.args(["-c", command]);
        }
    }
    cmd
}

async fn pump<R: AsyncRead + Unpin>(
    mut reader: R,
    shared: Arc<Mutex<Vec<u8>>>,
    progress: Option<AiCommandProgress>,
) {
    let mut chunk = [0u8; 8192];
    loop {
        match reader.read(&mut chunk).await {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                let mut buf = shared.lock().unwrap_or_else(|e| e.into_inner());
                if buf.len() < RAW_LIMIT {
                    let take = (RAW_LIMIT - buf.len()).min(n);
                    buf.extend_from_slice(&chunk[..take]);
                    if let Some(progress) = &progress {
                        progress.update(&buf, scrub);
                    }
                }
                // Keep draining beyond RAW_LIMIT so the child never blocks on
                // a full pipe, while discarding excess bytes.
            }
        }
    }
}

pub async fn execute_local_command(
    command: String,
    cwd: Option<PathBuf>,
    cancel: Arc<AtomicBool>,
    progress: Option<AiCommandProgress>,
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
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);
    if let Some(dir) = cwd.filter(|dir| dir.is_dir()) {
        cmd.current_dir(dir);
    }

    let mut child = cmd
        .spawn()
        .map_err(|err| format!("后台命令启动失败：{err}"))?;
    let stdout = child.stdout.take().expect("piped stdout");
    let stderr = child.stderr.take().expect("piped stderr");
    let raw = Arc::new(Mutex::new(Vec::new()));
    let mut out_task = tokio::spawn(pump(stdout, raw.clone(), progress.clone()));
    let mut err_task = tokio::spawn(pump(stderr, raw.clone(), progress));

    let deadline = tokio::time::Instant::now() + COMMAND_TIMEOUT;
    let mut cancelled = false;
    let mut timed_out = false;
    let status = loop {
        tokio::select! {
            res = child.wait() => {
                break Some(res.map_err(|err| format!("后台命令等待失败：{err}"))?);
            }
            _ = tokio::time::sleep(Duration::from_millis(120)) => {
                if cancel.load(Ordering::Acquire) {
                    cancelled = true;
                } else if tokio::time::Instant::now() >= deadline {
                    timed_out = true;
                } else {
                    continue;
                }
                let _ = child.kill().await;
                let _ = tokio::time::timeout(Duration::from_secs(3), child.wait()).await;
                break None;
            }
        }
    };

    // A spawned grandchild may inherit pipe handles and keep them open; do not
    // hang the tool forever waiting for EOF.
    let drain = async {
        let _ = (&mut out_task).await;
        let _ = (&mut err_task).await;
    };
    if tokio::time::timeout(Duration::from_secs(2), drain)
        .await
        .is_err()
    {
        out_task.abort();
        err_task.abort();
    }

    if cancelled {
        return Err("已取消执行。".into());
    }
    if timed_out {
        return Err("后台命令执行超时，已终止。".into());
    }

    let raw_bytes = raw
        .lock()
        .map(|buf| buf.clone())
        .unwrap_or_default();
    let mut text = String::from_utf8_lossy(&raw_bytes).into_owned();
    if raw_bytes.len() >= RAW_LIMIT {
        text.push_str("\n… (output truncated)");
    }
    let mut clean = AiCommandProgress::sanitize_terminal(&strip_ansi(&text));
    if clean.len() > OUTPUT_LIMIT {
        clean = clean[clean.len() - clean.floor_char_boundary(OUTPUT_LIMIT)..].to_owned();
    }
    let exit_code = status
        .as_ref()
        .and_then(|s| s.code())
        .or(if status.is_some() { Some(1) } else { None });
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

pub fn start_execute_local_command(
    command: String,
    cwd: Option<PathBuf>,
    cancel: Arc<AtomicBool>,
    progress: Option<AiCommandProgress>,
) -> Result<tokio::task::JoinHandle<Result<AiToolResult, String>>, crate::CoreError> {
    Ok(crate::ssh::ssh_runtime()?.spawn(execute_local_command(
        command, cwd, cancel, progress,
    )))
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
        let result = execute_local_command(echo.into(), None, Arc::new(AtomicBool::new(false)), Some(progress))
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
    async fn cancels_running_local_commands() {
        let cancel = Arc::new(AtomicBool::new(true));
        let result = execute_local_command("echo never".into(), None, cancel, None).await;
        assert_eq!(result.unwrap_err(), "已取消执行。");
    }

    #[test]
    fn strips_ansi_and_normalizes_windows_osc_paths() {
        assert_eq!(strip_ansi("\x1b[31mred\x1b[0m \x1b]0;title\x07ok"), "red ok");
        assert_eq!(
            AiCommandProgress::sanitize_terminal(&strip_ansi("\x1b[32mgreen\x1b[0m\n")).trim_end(),
            "green"
        );
        let home = dirs::home_dir().unwrap();
        let raw = home.to_string_lossy().into_owned();
        assert_eq!(local_default_cwd(Some(raw.as_bytes())), home);
        assert_eq!(local_default_cwd(Some(b"/definitely/missing/dir")), home);
    }
}
