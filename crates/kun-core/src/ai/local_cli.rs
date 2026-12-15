mod images;

use std::collections::HashSet;
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::process::Stdio;

use kun_proto::AIProviderSettings;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::process::{ChildStderr, Command};
use tokio::sync::Mutex;
use tokio::task::JoinHandle;

use super::{ChatRequest, RESPONSE_LIMIT, ai_error, messages, redact};
use crate::CoreError;

const STDERR_LIMIT: usize = 16 * 1024;
pub const LOCAL_CLI_PRESETS: &[(&str, &str)] = &[
    ("Codex", "codex"),
    ("Claude", "claude"),
    ("Gemini", "gemini"),
    ("Ollama", "ollama run qwen2.5-coder:7b"),
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LocalCliModel {
    pub id: String,
    pub label: String,
}

#[derive(Clone, Debug)]
pub struct LocalCliOption {
    pub label: &'static str,
    pub command: &'static str,
    pub path: Option<PathBuf>,
    pub models: Vec<LocalCliModel>,
    pub supports_effort: bool,
}

struct LocalCli {
    executable: PathBuf,
    arguments: Vec<String>,
    path: OsString,
}

pub fn start_cli_discovery() -> Result<JoinHandle<Vec<LocalCliOption>>, CoreError> {
    Ok(crate::ssh::ssh_runtime()?.spawn(async { discover_with_models(&local_cli_path(true).await).await }))
}

pub fn start_cli_detection(
    command: String,
) -> Result<JoinHandle<Result<PathBuf, CoreError>>, CoreError> {
    Ok(crate::ssh::ssh_runtime()?
        .spawn(async move { Ok(resolve_cli(&command, true).await?.executable) }))
}

fn cli_model(id: impl Into<String>, label: impl Into<String>) -> LocalCliModel {
    LocalCliModel {
        id: id.into(),
        label: label.into(),
    }
}

fn read_codex_configured_model() -> Option<String> {
    let home = dirs::home_dir()?;
    let contents = std::fs::read_to_string(home.join(".codex").join("config.toml")).ok()?;
    for line in contents.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') {
            break;
        }
        if let Some(rest) = trimmed.strip_prefix("model") {
            let rest = rest.trim_start();
            if let Some(val) = rest.strip_prefix('=') {
                let raw = val.split('#').next().unwrap_or_default().trim();
                let unquoted = raw.trim_matches(|c| c == '"' || c == '\'').trim();
                if !unquoted.is_empty() {
                    return Some(unquoted.to_owned());
                }
            }
        }
    }
    None
}

fn preset_models(command: &str) -> (Vec<LocalCliModel>, bool) {
    let program = command.split_ascii_whitespace().next().unwrap_or_default();
    match program {
        "codex" => {
            let mut models = Vec::new();
            if let Some(configured) = read_codex_configured_model() {
                models.push(cli_model(configured.clone(), configured));
            }
            for id in ["gpt-5.4", "gpt-5.3-codex", "gpt-5.2-codex", "o3", "o4-mini"] {
                if !models.iter().any(|existing| existing.id == id) {
                    models.push(cli_model(id, id));
                }
            }
            (models, true)
        }
        "claude" => (
            vec![
                cli_model("sonnet", "Claude Sonnet"),
                cli_model("opus", "Claude Opus"),
                cli_model("haiku", "Claude Haiku"),
            ],
            true,
        ),
        "gemini" => (
            ["gemini-2.5-pro", "gemini-2.5-flash", "gemini-2.5-flash-lite"]
                .into_iter()
                .map(|id| cli_model(id, id))
                .collect(),
            false,
        ),
        "ollama" => (vec![cli_model("qwen2.5-coder:7b", "qwen2.5-coder:7b")], false),
        _ => (Vec::new(), false),
    }
}

fn parse_ollama_list(output: &str) -> Vec<LocalCliModel> {
    let mut models = Vec::new();
    for line in output.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let name = trimmed.split_whitespace().next().unwrap_or_default();
        if name.is_empty() || name.eq_ignore_ascii_case("NAME") {
            continue;
        }
        if !models.iter().any(|existing: &LocalCliModel| existing.id == name) {
            models.push(cli_model(name, name));
        }
    }
    models
}

async fn discover_ollama_models(executable: &Path) -> Vec<LocalCliModel> {
    use std::time::Duration;

    let mut command = Command::new(executable);
    command
        .arg("list")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    let Ok(Ok(output)) = tokio::time::timeout(Duration::from_secs(2), command.output()).await else {
        return Vec::new();
    };
    if !output.status.success() {
        return Vec::new();
    }
    parse_ollama_list(&String::from_utf8_lossy(&output.stdout))
}

async fn discover_with_models(path: &OsStr) -> Vec<LocalCliOption> {
    let mut options = discover_in(path);
    for option in &mut options {
        if option.command.starts_with("ollama")
            && let Some(executable) = &option.path
        {
            let discovered = discover_ollama_models(executable).await;
            if !discovered.is_empty() {
                option.models = discovered;
            }
        }
    }
    options
}

fn discover_in(path: &OsStr) -> Vec<LocalCliOption> {
    LOCAL_CLI_PRESETS
        .iter()
        .map(|&(label, command)| {
            let program = command.split_ascii_whitespace().next().expect("CLI preset");
            let (models, supports_effort) = preset_models(command);
            LocalCliOption {
                label,
                command,
                path: which::which_in(program, Some(path), ".").ok(),
                models,
                supports_effort,
            }
        })
        .collect()
}

/// Share the same fallback policy between the UI and command execution.
/// A custom command always refers to the exact executable chosen by the user.
pub fn preferred_local_cli<'a>(
    command: &str,
    options: &'a [LocalCliOption],
) -> Option<&'a LocalCliOption> {
    let command = command.trim();
    if !command.is_empty()
        && !LOCAL_CLI_PRESETS
            .iter()
            .any(|&(_, preset)| preset == command)
    {
        return None;
    }
    options
        .iter()
        .find(|option| option.command == command && option.path.is_some())
        .or_else(|| options.iter().find(|option| option.path.is_some()))
}

fn command_words(command: &str) -> Result<Vec<String>, shell_words::ParseError> {
    // Unquoted paths entered on Windows use literal backslashes, while shell_words
    // treats those as escapes. Keep the executable separate from its options.
    #[cfg(windows)]
    {
        let command = command.trim();
        let (program, args) = command
            .split_once(char::is_whitespace)
            .unwrap_or((command, ""));
        if program.contains('\\') && !program.starts_with(['\'', '"']) {
            let mut words = vec![program.to_owned()];
            words.extend(shell_words::split(args)?);
            return Ok(words);
        }
    }
    shell_words::split(command)
}

fn tool_name(program: &Path) -> &str {
    let name = program
        .file_name()
        .and_then(OsStr::to_str)
        .unwrap_or_default();
    match name.rsplit_once('.') {
        Some((stem, suffix))
            if matches!(suffix.to_ascii_lowercase().as_str(), "exe" | "cmd" | "bat") =>
        {
            stem
        }
        _ => name,
    }
}

pub fn local_cli_supports_images(command: &str) -> bool {
    if command.trim().is_empty() {
        return true;
    }
    command_words(command).is_ok_and(|words| {
        words.first().is_some_and(|program| {
            let name = tool_name(Path::new(program));
            LOCAL_CLI_PRESETS
                .iter()
                .any(|(label, _)| name.eq_ignore_ascii_case(label))
        })
    })
}

async fn resolve_cli(command: &str, refresh: bool) -> Result<LocalCli, CoreError> {
    let cwd =
        std::env::current_dir().map_err(|err| ai_error(format!("无法读取当前目录：{err}")))?;
    let path = local_cli_path(refresh).await;
    let (executable, arguments) = find_cli(command, &path, &cwd)?;
    Ok(LocalCli {
        executable,
        arguments,
        path,
    })
}

fn find_cli(command: &str, path: &OsStr, cwd: &Path) -> Result<(PathBuf, Vec<String>), CoreError> {
    if let Some(option) = preferred_local_cli(command, &discover_in(path))
        && let Some(executable) = &option.path
    {
        let args = option
            .command
            .split_ascii_whitespace()
            .skip(1)
            .map(str::to_owned)
            .collect();
        return Ok((executable.clone(), args));
    }
    let words = command_words(command).map_err(|_| ai_error("本地 CLI 命令格式无效。"))?;
    let Some((program, arguments)) = words.split_first() else {
        return Err(ai_error(
            "未找到 Codex、Claude、Gemini 或 Ollama。请在 AI 设置填写本地 CLI 的可执行文件路径。",
        ));
    };
    let executable = which::which_in(program, Some(path), cwd).map_err(|_| {
        ai_error(format!(
            "找不到本地 CLI「{}」。请在 AI 设置检查命令或填写可执行文件的完整路径。",
            redact(program)
        ))
    })?;

    Ok((executable, arguments.to_vec()))
}

async fn local_cli_path(refresh: bool) -> OsString {
    // Cache search directories only. Recheck that executables still exist on every lookup.
    static CACHE: Mutex<Option<OsString>> = Mutex::const_new(None);
    let mut cached = CACHE.lock().await;
    if !refresh && let Some(path) = cached.as_ref() {
        return path.clone();
    }
    let path = build_cli_path().await;
    *cached = Some(path.clone());
    path
}

async fn build_cli_path() -> OsString {
    let inherited = std::env::var_os("PATH").unwrap_or_default();
    let mut dirs = std::env::split_paths(&inherited).collect::<Vec<_>>();
    #[cfg(unix)]
    dirs.extend(
        [
            "/opt/homebrew/bin",
            "/usr/local/bin",
            "/usr/bin",
            "/bin",
            "/opt/homebrew/sbin",
        ]
        .map(PathBuf::from),
    );
    if let Some(home) = dirs::home_dir() {
        dirs.push(home.join(".local/bin"));
        dirs.push(home.join("go/bin"));
    }
    #[cfg(windows)]
    if let Some(app_data) = dirs::config_dir() {
        dirs.push(app_data.join("npm"));
    }
    #[cfg(unix)]
    {
        let shell = kun_terminal::default_shell_command();
        let program = Path::new(&shell.get_argv()[0]);
        let base = shell.get_env("PATH").unwrap_or(&inherited);
        if let Some(login) = shell_path(program, shell.get_cwd().map(Path::new), base).await {
            dirs.extend(std::env::split_paths(&login));
        }
    }
    let mut seen = HashSet::new();
    let paths = dirs
        .into_iter()
        .filter(|dir| dir.is_absolute() && seen.insert(dir.clone()));
    std::env::join_paths(paths).unwrap_or(inherited)
}

#[cfg(unix)]
async fn shell_path(shell: &Path, cwd: Option<&Path>, inherited: &OsStr) -> Option<OsString> {
    use std::os::unix::ffi::OsStringExt;
    use std::time::Duration;

    // A login shell picks up version managers, even when the desktop starts with a minimal PATH.
    // Delimit the exported PATH so startup banners do not become search directories.
    const MARKER: &[u8] = b"\0kunterminal-path\0";
    let name = shell.file_name()?.to_str()?;
    if !matches!(name, "zsh" | "bash" | "sh" | "dash" | "ksh" | "fish") {
        return None;
    }
    let mut command = Command::new(shell);
    command
        .args([
            "-ilc",
            r"printf '\000kunterminal-path\000'; /usr/bin/printenv PATH; printf '\000'",
        ])
        .env("PATH", inherited)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    if let Some(cwd) = cwd {
        command.current_dir(cwd);
    }
    let output = tokio::time::timeout(Duration::from_secs(2), command.output())
        .await
        .ok()?
        .ok()?;
    let marker = output
        .stdout
        .windows(MARKER.len())
        .rposition(|part| part == MARKER)?;
    let path = &output.stdout[marker + MARKER.len()..];
    let path = path.split(|byte| *byte == 0).next()?.strip_suffix(b"\n")?;
    (!path.is_empty()).then(|| OsString::from_vec(path.to_vec()))
}

pub(super) async fn call_cli(
    provider: AIProviderSettings,
    request: ChatRequest,
) -> Result<String, CoreError> {
    if !request.attachments.is_empty() && !local_cli_supports_images(&provider.local_command) {
        return Err(ai_error("当前本地 CLI 不支持图片输入。"));
    }
    let cli = resolve_cli(&provider.local_command, false).await?;
    complete_local(
        cli,
        &provider.local_model,
        &provider.reasoning_effort,
        request,
    )
    .await
}

async fn complete_local(
    mut cli: LocalCli,
    model: &str,
    effort: &str,
    mut request: ChatRequest,
) -> Result<String, CoreError> {
    let attachments = std::mem::take(&mut request.attachments);
    let mut content = messages(request)
        .iter()
        .filter_map(|message| {
            Some(format!(
                "{}:\n{}",
                message.get("role")?.as_str()?,
                message.get("content")?.as_str()?
            ))
        })
        .collect::<Vec<_>>()
        .join("\n\n");
    let images = if attachments.is_empty() {
        None
    } else {
        let files = tokio::task::spawn_blocking(move || images::LocalImages::write(attachments))
            .await
            .map_err(|err| ai_error(format!("处理本地图片失败：{err}")))??;
        content.push_str("\n\n本地图片文件路径：");
        for path in &files.paths {
            content.push_str("\n- ");
            content.push_str(&path.to_string_lossy());
        }
        Some(files)
    };
    let paths = images
        .as_ref()
        .map(|files| files.paths.as_slice())
        .unwrap_or_default();
    prepare_arguments_with_options(&cli.executable, &mut cli.arguments, paths, model, effort);
    run_cli(cli, content).await
}

fn has_flag(args: &[String], names: &[&str]) -> bool {
    args.iter().any(|arg| {
        let flag = arg.split_once('=').map_or(arg.as_str(), |(name, _)| name);
        names.contains(&flag)
    })
}

#[cfg(test)]
fn prepare_arguments(executable: &Path, args: &mut Vec<String>, images: &[PathBuf]) {
    prepare_arguments_with_options(executable, args, images, "", "");
}

fn prepare_arguments_with_options(
    executable: &Path,
    args: &mut Vec<String>,
    images: &[PathBuf],
    model: &str,
    effort: &str,
) {
    let model = model.trim();
    let effort = super::normalize_reasoning_effort(effort).unwrap_or_default();
    let image_dir = images.first().and_then(|path| path.parent());
    match tool_name(executable).to_ascii_lowercase().as_str() {
        "codex" => {
            let explicit_exec = matches!(args.first().map(String::as_str), Some("exec" | "e"));
            let simple_exec = args == &["exec"] || args == &["exec", "-"];
            let stdin = args.last().is_some_and(|arg| arg == "-");
            if stdin {
                args.pop();
            }
            if !explicit_exec {
                args.insert(0, "exec".into());
            }
            if !effort.is_empty() && !args.iter().any(|a| a.contains("model_reasoning_effort")) {
                args.splice(
                    1..1,
                    [
                        "-c".into(),
                        format!("model_reasoning_effort=\"{effort}\""),
                    ],
                );
            }
            if !model.is_empty() && !has_flag(args, &["-m", "--model"]) {
                args.splice(1..1, ["-m".into(), model.to_owned()]);
            }
            if !explicit_exec || simple_exec {
                if !has_flag(args, &["--sandbox", "-s"]) {
                    args.extend(["--sandbox".into(), "read-only".into()]);
                }
                if !has_flag(args, &["--skip-git-repo-check"]) {
                    args.push("--skip-git-repo-check".into());
                }
            }
            for image in images {
                args.extend(["--image".into(), image.to_string_lossy().into_owned()]);
            }
            if stdin || !explicit_exec || simple_exec {
                args.push("-".into());
            }
        }
        "claude" => {
            if !has_flag(args, &["-p", "--print"]) {
                args.push("-p".into());
                if !has_flag(args, &["--tools"]) {
                    let tools = if images.is_empty() { "" } else { "Read" };
                    args.extend(["--tools".into(), tools.into()]);
                }
                if !has_flag(args, &["--strict-mcp-config"]) {
                    args.push("--strict-mcp-config".into());
                }
            }
            if !model.is_empty() && !has_flag(args, &["--model"]) {
                args.extend(["--model".into(), model.to_owned()]);
            }
            if !effort.is_empty() && !has_flag(args, &["--effort"]) {
                args.extend(["--effort".into(), effort.to_owned()]);
            }
            if let Some(dir) = image_dir {
                args.extend(["--add-dir".into(), dir.to_string_lossy().into_owned()]);
            }
        }
        "gemini" => {
            if !has_flag(args, &["-p", "--prompt"]) {
                if !has_flag(args, &["--approval-mode"]) {
                    args.extend(["--approval-mode".into(), "default".into()]);
                }
                args.extend(["-p".into(), "Respond to the input on stdin.".into()]);
            }
            if !model.is_empty() && !has_flag(args, &["-m", "--model"]) {
                args.extend(["-m".into(), model.to_owned()]);
            }
            if let Some(dir) = image_dir {
                args.extend([
                    "--include-directories".into(),
                    dir.to_string_lossy().into_owned(),
                ]);
            }
        }
        "ollama" => {
            if !model.is_empty() {
                if args.first().map(String::as_str) == Some("run") && args.len() >= 2 {
                    args[1] = model.to_owned();
                } else if args.is_empty() {
                    args.extend(["run".into(), model.to_owned()]);
                }
            } else if args.is_empty() {
                args.extend(["run".into(), "qwen2.5-coder:7b".into()]);
            }
        }
        _ => {}
    }
}

async fn run_cli(cli: LocalCli, content: String) -> Result<String, CoreError> {
    let mut child = Command::new(&cli.executable)
        .args(cli.arguments)
        .env("PATH", cli.path)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|err| {
            ai_error(format!(
                "无法启动本地 CLI「{}」：{err}",
                cli.executable.display()
            ))
        })?;
    let mut input = child.stdin.take().expect("piped stdin");
    let mut output = child
        .stdout
        .take()
        .expect("piped stdout")
        .take(RESPONSE_LIMIT as u64 + 1);
    let errors = child.stderr.take().expect("piped stderr");
    let mut stdout = Vec::new();
    let (write, (), stderr) = tokio::try_join!(
        async move { Ok(input.write_all(content.as_bytes()).await) },
        async {
            output
                .read_to_end(&mut stdout)
                .await
                .map_err(|err| ai_error(err.to_string()))?;
            if stdout.len() > RESPONSE_LIMIT {
                return Err(ai_error("本地 CLI 的回复超限。"));
            }
            Ok(())
        },
        async {
            read_error_tail(errors)
                .await
                .map_err(|err| ai_error(err.to_string()))
        },
    )?;
    let status = child
        .wait()
        .await
        .map_err(|err| ai_error(err.to_string()))?;
    if !status.success() {
        return Err(ai_error(format!(
            "本地 CLI 退出（{status}）。{}",
            redact(&String::from_utf8_lossy(&stderr)),
        )));
    }
    write.map_err(|err| ai_error(err.to_string()))?;
    let reply = String::from_utf8_lossy(&stdout);
    if reply.trim().is_empty() {
        return Err(ai_error("本地 CLI 未返回内容，请检查命令参数和模型配置。"));
    }
    Ok(reply.trim().into())
}

async fn read_error_tail(mut errors: ChildStderr) -> std::io::Result<Vec<u8>> {
    let mut tail = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        let count = errors.read(&mut chunk).await?;
        if count == 0 {
            return Ok(tail);
        }
        let excess = (tail.len() + count).saturating_sub(STDERR_LIMIT);
        tail.drain(..excess);
        tail.extend_from_slice(&chunk[..count]);
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::ai::Attachment;
    use std::os::unix::fs::PermissionsExt;

    fn write_executable(directory: &Path, name: &str, source: &str) -> PathBuf {
        let path = directory.join(name);
        std::fs::write(&path, source).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
        path
    }

    #[test]
    fn detects_cli_by_priority_and_accepts_a_saved_tool_name() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().as_os_str();
        assert!(find_cli("", path, directory.path()).is_err());

        let claude = write_executable(directory.path(), "claude", "#!/bin/sh\n");
        assert_eq!(find_cli("", path, directory.path()).unwrap().0, claude);
        assert_eq!(find_cli("codex", path, directory.path()).unwrap().0, claude);
        assert!(find_cli("codex --model custom", path, directory.path()).is_err());

        let codex = write_executable(directory.path(), "codex", "#!/bin/sh\n");
        let options = discover_in(path);
        assert_eq!(options.len(), 4);
        assert_eq!(options[0].path.as_ref(), Some(&codex));
        assert_eq!(options[1].path.as_ref(), Some(&claude));
        assert!(options[2].path.is_none() && options[3].path.is_none());
        assert_eq!(
            preferred_local_cli("claude", &options).unwrap().label,
            "Claude"
        );
        assert!(preferred_local_cli("unknown tool", &options).is_none());
        let (program, mut args) = find_cli("", path, directory.path()).unwrap();
        assert_eq!(program, codex);
        prepare_arguments(&program, &mut args, &[]);
        assert!(args.iter().any(|arg| arg == "--skip-git-repo-check"));
        let (program, mut args) = find_cli("claude", path, directory.path()).unwrap();
        assert_eq!(program, claude);
        prepare_arguments(&program, &mut args, &[]);
        assert_eq!(args.first().map(String::as_str), Some("-p"));
    }

    #[test]
    fn normalizes_options_and_leaves_explicit_prompts_intact() {
        for (command, expected) in [
            (
                "codex --model local",
                "exec --model local --sandbox read-only --skip-git-repo-check -",
            ),
            ("codex exec --model local -", "exec --model local -"),
            ("codex e --model local -", "e --model local -"),
            (
                "claude --model local",
                "--model local -p --tools '' --strict-mcp-config",
            ),
            ("claude --print --model local", "--print --model local"),
            (
                "gemini -m local",
                "-m local --approval-mode default -p 'Respond to the input on stdin.'",
            ),
            ("gemini --prompt=hello", "--prompt=hello"),
            ("ollama run my-model", "run my-model"),
            ("my-cli --custom 'hello there'", "--custom 'hello there'"),
        ] {
            let mut args = shell_words::split(command).unwrap();
            let program = args.remove(0);
            prepare_arguments(Path::new(&program), &mut args, &[]);
            assert_eq!(args, shell_words::split(expected).unwrap(), "{command}");
        }
        assert!(local_cli_supports_images(
            "'/my app/bin/claude' --model local"
        ));
        assert!(local_cli_supports_images("codex.cmd exec -"));
        assert!(!local_cli_supports_images("custom assistant"));
    }

    #[tokio::test]
    async fn passes_images_to_codex_and_removes_them_after_the_request() {
        let directory = tempfile::tempdir().unwrap();
        let executable = write_executable(
            directory.path(),
            "codex",
            r#"#!/bin/sh
while test "$1" != --image; do
    test $# -gt 0 || exit 1
    shift
done
test "$3" = '-' || exit 1
printf '%s\n' "$2"
/bin/cat "$2"
/bin/cat
"#,
        );
        let attachment = Attachment {
            name: "../../malformed-name".to_owned(),
            data_url: "data:image/png;base64,aW1hZ2U=".to_owned(),
        };
        let cli = LocalCli {
            executable,
            arguments: Vec::new(),
            path: "/usr/bin:/bin".into(),
        };
        let request = ChatRequest {
            prompt: "examine this image".into(),
            context: "local terminal".into(),
            history: Vec::new(),
            instructions: String::new(),
            attachments: vec![attachment],
        };
        let reply = complete_local(cli, "", "", request).await.unwrap();
        let (path, content) = reply.split_once('\n').unwrap();
        assert!(content.starts_with("imagesystem:"));
        assert!(content.contains("examine this image"));
        assert!(content.contains(path));
        assert!(!content.contains("data:image"));
        let image = Path::new(path);
        assert_eq!(image.file_name().unwrap(), "image-0.png");
        assert!(!image.parent().unwrap().exists());
    }

    #[tokio::test]
    async fn extracts_shell_path_despite_startup_output() {
        let directory = tempfile::tempdir().unwrap();
        let bin = directory.path().join("CLI tools");
        let shell = write_executable(
            directory.path(),
            "zsh",
            "#!/bin/sh\nprintf 'Welcome\\n'\nexec /bin/sh -c \"$2\"\n",
        );
        assert_eq!(
            shell_path(&shell, Some(directory.path()), bin.as_os_str()).await,
            Some(bin.into_os_string())
        );
    }

    #[tokio::test]
    async fn keeps_stdin_and_cli_arguments_with_verbose_stderr() {
        let directory = tempfile::tempdir().unwrap();
        let script = write_executable(
            directory.path(),
            "local assistant",
            "#!/bin/sh\n/usr/bin/awk 'BEGIN { for (i = 0; i < 40000; i++) printf \"x\" }' >&2\nprintf '%s\\n' \"$1\"\n/bin/cat\n",
        );
        let path = OsString::from("/usr/bin:/bin");
        let command = format!("'{}' 'an argument with spaces'", script.display());
        let (executable, arguments) = find_cli(&command, &path, directory.path()).unwrap();
        let reply = run_cli(
            LocalCli {
                executable,
                arguments,
                path,
            },
            "a prompt on stdin".into(),
        )
        .await
        .unwrap();
        assert_eq!(reply, "an argument with spaces\na prompt on stdin");
    }

    #[test]
    fn injects_local_model_and_reasoning_effort_without_overwriting_explicit_flags() {
        let mut codex = Vec::new();
        prepare_arguments_with_options(Path::new("codex"), &mut codex, &[], "gpt-5.4", "high");
        assert_eq!(
            codex,
            shell_words::split(
                "exec -m gpt-5.4 -c 'model_reasoning_effort=\"high\"' --sandbox read-only --skip-git-repo-check -"
            )
            .unwrap()
        );

        let mut codex_explicit = shell_words::split("codex --model custom -").unwrap();
        codex_explicit.remove(0);
        prepare_arguments_with_options(
            Path::new("codex"),
            &mut codex_explicit,
            &[],
            "gpt-5.4",
            "low",
        );
        assert_eq!(
            codex_explicit,
            shell_words::split(
                "exec -c 'model_reasoning_effort=\"low\"' --model custom --sandbox read-only --skip-git-repo-check -"
            )
            .unwrap()
        );

        let mut claude = Vec::new();
        prepare_arguments_with_options(Path::new("claude"), &mut claude, &[], "opus", "medium");
        assert_eq!(
            claude,
            shell_words::split("-p --tools '' --strict-mcp-config --model opus --effort medium")
                .unwrap()
        );

        let mut gemini = Vec::new();
        prepare_arguments_with_options(
            Path::new("gemini"),
            &mut gemini,
            &[],
            "gemini-2.5-pro",
            "high",
        );
        assert_eq!(
            gemini,
            shell_words::split(
                "--approval-mode default -p 'Respond to the input on stdin.' -m gemini-2.5-pro"
            )
            .unwrap()
        );

        let mut ollama = vec!["run".into(), "qwen2.5-coder:7b".into()];
        prepare_arguments_with_options(Path::new("ollama"), &mut ollama, &[], "llama3.2", "high");
        assert_eq!(ollama, vec!["run", "llama3.2"]);
    }

    #[test]
    fn parses_ollama_list_output() {
        let sample = "NAME ID SIZE MODIFIED\nqwen2.5-coder:7b abc 4.7 GB 2 days ago\nllama3.2:latest def 2.0 GB 1 week ago\n";
        let models = parse_ollama_list(sample);
        assert_eq!(
            models,
            vec![
                cli_model("qwen2.5-coder:7b", "qwen2.5-coder:7b"),
                cli_model("llama3.2:latest", "llama3.2:latest"),
            ]
        );
    }
}
