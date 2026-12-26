#[cfg(any(target_os = "macos", test))]
use std::collections::HashSet;
use std::path::Path;
#[cfg(windows)]
use std::path::PathBuf;

use portable_pty::CommandBuilder;

/// Detect default interactive shell and build a clean UTF-8 environment.
/// Preserves legacy `locale_env.go` guarantees so macOS `.app` launches never
/// suffer broken CJK UTF-8 rendering or missing Homebrew CLI paths.
pub fn default_shell_command() -> CommandBuilder {
    shell_command(None, None)
}

/// Build an interactive shell command with optional shell program and starting
/// directory overrides. Leading `~` paths are expanded via `HOME` / `USERPROFILE`.
pub fn shell_command(shell_override: Option<&str>, cwd_override: Option<&str>) -> CommandBuilder {
    let shell = shell_override
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(expand_home_prefix)
        .unwrap_or_else(resolve_default_shell);
    let mut cmd = CommandBuilder::new(&shell);
    cmd.env("SHELL", &shell);
    cmd.env("TERM", "xterm-256color");
    cmd.env("COLORTERM", "truecolor");
    // Zsh may append to the shared file before executing the very first
    // command. Install a narrow filter in the child environment up front.
    if let Some(name) = Path::new(&shell).file_name().and_then(|s| s.to_str()) {
        configure_internal_history(&mut cmd, name);
    }

    // Match the Go implementation: skip the PowerShell logo on Windows.
    #[cfg(windows)]
    if shell.to_ascii_lowercase().contains("powershell") {
        cmd.arg("-NoLogo");
    }

    if !has_utf8_locale() {
        cmd.env("LANG", "en_US.UTF-8");
        cmd.env("LC_ALL", "en_US.UTF-8");
        cmd.env("LC_CTYPE", "en_US.UTF-8");
    }

    #[cfg(target_os = "macos")]
    {
        let current_path = std::env::var("PATH").unwrap_or_default();
        let enriched = enrich_macos_path(&current_path);
        if !enriched.is_empty() {
            cmd.env("PATH", enriched);
        }
        // Start login/interactive zsh or bash naturally on macOS unless overridden.
        if shell.ends_with("/zsh") || shell.ends_with("/bash") {
            cmd.arg("-l");
        }
    }

    let custom_dir = cwd_override
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(expand_home_prefix)
        .filter(|dir| Path::new(dir).is_dir());
    if let Some(dir) = custom_dir {
        cmd.cwd(dir);
    } else if let Some(home) = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"))
    {
        let home_path = Path::new(&home);
        if home_path.is_dir() {
            cmd.cwd(home_path);
        }
    }

    cmd
}

fn expand_home_prefix(raw: &str) -> String {
    let home = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .and_then(|value| value.into_string().ok());
    let Some(home) = home else {
        return raw.to_owned();
    };
    if raw == "~" {
        return home;
    }
    if let Some(rest) = raw.strip_prefix("~/").or_else(|| raw.strip_prefix("~\\")) {
        return Path::new(&home).join(rest).to_string_lossy().into_owned();
    }
    raw.to_owned()
}

// Match the leading space, setup tag and guard, never a manual "alias" or "su".
// Bash uses ':' to separate patterns, so match that one character with '?'.
pub const BASH_SETUP_PATTERN: &str = " ? __KUN_INTERNAL_*; if *";
// HIST_REDUCE_BLANKS can remove the initial space before the filter runs.
pub const ZSH_SETUP_PATTERN: &str = "( |): __KUN_INTERNAL_*; if *";

fn configure_internal_history(cmd: &mut CommandBuilder, shell: &str) {
    let (key, pattern) = match shell {
        "bash" => ("HISTIGNORE", BASH_SETUP_PATTERN),
        "zsh" => ("HISTORY_IGNORE", ZSH_SETUP_PATTERN),
        _ => return,
    };
    let Some(old) = cmd.get_env(key).unwrap_or_default().to_str() else {
        return;
    };
    if old.contains(pattern) {
        return;
    }
    let filter = match (old, shell) {
        ("", _) => pattern.to_owned(),
        (_, "bash") => format!("{old}:{pattern}"),
        _ => format!("({old}|{pattern})"),
    };
    cmd.env(key, filter);
}

/// Shell family of the default local shell, used for alias injection.
/// Empty means alias injection is not supported for that shell (e.g. fish).
pub fn default_shell_family() -> &'static str {
    shell_family(resolve_default_shell().as_str())
}

/// Shell family for an arbitrary local shell path or command name.
pub fn shell_family_for(shell: &str) -> &'static str {
    shell_family(shell)
}

/// Absolute path (or bare command) of the default local shell program.
pub fn default_shell_program() -> String {
    resolve_default_shell()
}

/// Existing local interactive shell executables detected on this host.
pub fn available_local_shells() -> Vec<String> {
    let mut shells = Vec::new();
    let mut push = |candidate: String| {
        let trimmed = candidate.trim();
        if !trimmed.is_empty()
            && Path::new(trimmed).is_file()
            && !shells.iter().any(|existing: &String| {
                if cfg!(windows) {
                    existing.eq_ignore_ascii_case(trimmed)
                } else {
                    existing == trimmed
                }
            })
        {
            shells.push(trimmed.to_owned());
        }
    };

    #[cfg(windows)]
    {
        let sysroot = std::env::var_os("SystemRoot")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
        for base in [
            std::env::var_os("ProgramFiles").map(PathBuf::from),
            std::env::var_os("ProgramFiles(x86)").map(PathBuf::from),
        ]
        .into_iter()
        .flatten()
        {
            for relative in [
                r"PowerShell\7\pwsh.exe",
                r"PowerShell\6\pwsh.exe",
                r"Git\bin\bash.exe",
            ] {
                push(base.join(relative).to_string_lossy().into_owned());
            }
        }
        push(
            sysroot
                .join(r"System32\WindowsPowerShell\v1.0\powershell.exe")
                .to_string_lossy()
                .into_owned(),
        );
        if let Ok(comspec) = std::env::var("COMSPEC") {
            push(comspec);
        }
        push(
            sysroot
                .join(r"System32\cmd.exe")
                .to_string_lossy()
                .into_owned(),
        );
        push(
            sysroot
                .join(r"System32\wsl.exe")
                .to_string_lossy()
                .into_owned(),
        );
    }

    #[cfg(not(windows))]
    {
        if let Ok(shell) = std::env::var("SHELL") {
            push(shell);
        }
        for candidate in [
            "/bin/zsh",
            "/bin/bash",
            "/opt/homebrew/bin/fish",
            "/usr/local/bin/fish",
            "/usr/bin/fish",
            "/bin/sh",
        ] {
            push(candidate.to_owned());
        }
    }

    shells
}

fn shell_family(shell: &str) -> &'static str {
    // Split on both separators so Windows-style paths work on Unix runners too.
    let name = shell
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(shell)
        .to_ascii_lowercase();
    let name = name.strip_suffix(".exe").unwrap_or(&name);
    match name {
        "pwsh" | "powershell" => "powershell",
        "cmd" => "cmd",
        "fish" => "",
        _ => "posix",
    }
}

fn resolve_default_shell() -> String {
    #[cfg(windows)]
    {
        // Mirror the legacy Go implementation: only probe absolute paths.
        // Never hand a bare `pwsh.exe` to ConPTY, because GUI-launched apps do
        // not inherit a shell PATH that contains PowerShell 7.
        let sysroot = std::env::var_os("SystemRoot")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(r"C:\Windows"));

        for base in [
            std::env::var_os("ProgramFiles").map(PathBuf::from),
            std::env::var_os("ProgramFiles(x86)").map(PathBuf::from),
        ]
        .into_iter()
        .flatten()
        {
            for relative in [r"PowerShell\7\pwsh.exe", r"PowerShell\6\pwsh.exe"] {
                let candidate = base.join(relative);
                if candidate.is_file() {
                    return candidate.to_string_lossy().into_owned();
                }
            }
        }

        for root in [
            sysroot.clone(),
            PathBuf::from(r"C:\"),
            PathBuf::from(r"D:\"),
        ] {
            let candidate = root.join(r"System32\WindowsPowerShell\v1.0\powershell.exe");
            if candidate.is_file() {
                return candidate.to_string_lossy().into_owned();
            }
        }

        if let Ok(comspec) = std::env::var("COMSPEC") {
            let trimmed = comspec.trim();
            if !trimmed.is_empty() && Path::new(trimmed).is_file() {
                return trimmed.to_string();
            }
        }

        let cmd = sysroot.join(r"System32\cmd.exe");
        if cmd.is_file() {
            return cmd.to_string_lossy().into_owned();
        }
        r"C:\Windows\System32\cmd.exe".to_string()
    }

    #[cfg(not(windows))]
    {
        if let Ok(shell) = std::env::var("SHELL") {
            let trimmed = shell.trim();
            if !trimmed.is_empty() && Path::new(trimmed).exists() {
                return trimmed.to_string();
            }
        }
        for candidate in ["/bin/zsh", "/bin/bash", "/bin/sh"] {
            if Path::new(candidate).exists() {
                return candidate.to_string();
            }
        }
        "/bin/sh".to_string()
    }
}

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

#[cfg(any(target_os = "macos", test))]
fn enrich_macos_path(current: &str) -> String {
    let mut seen: HashSet<String> = HashSet::new();
    let mut parts: Vec<String> = Vec::new();
    for entry in current.split(':').filter(|s| !s.is_empty()) {
        if seen.insert(entry.to_string()) {
            parts.push(entry.to_string());
        }
    }
    for extra in ["/opt/homebrew/bin", "/opt/homebrew/sbin", "/usr/local/bin"] {
        if Path::new(extra).is_dir() && seen.insert(extra.to_string()) {
            parts.push(extra.to_string());
        }
    }
    parts.join(":")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn internal_history_filter_keeps_existing_rules() {
        for (shell, key, expected) in [
            ("bash", "HISTIGNORE", format!("ls:pwd:{BASH_SETUP_PATTERN}")),
            (
                "zsh",
                "HISTORY_IGNORE",
                format!("(ls:pwd|{ZSH_SETUP_PATTERN})"),
            ),
            ("fish", "HISTORY_IGNORE", "ls:pwd".to_owned()),
        ] {
            let mut cmd = CommandBuilder::new(shell);
            cmd.env(key, "ls:pwd");
            configure_internal_history(&mut cmd, shell);
            configure_internal_history(&mut cmd, shell);
            assert_eq!(cmd.get_env(key).unwrap(), expected.as_str());
        }
    }

    #[test]
    fn enriches_path_without_duplicates() {
        let joined = enrich_macos_path("/usr/bin:/bin:/usr/bin");
        assert!(joined.starts_with("/usr/bin:/bin"));
        assert_eq!(joined.matches("/usr/bin").count(), 1);
    }

    #[test]
    fn recognizes_shell_families_for_alias_injection() {
        assert_eq!(shell_family("/usr/bin/pwsh"), "powershell");
        assert_eq!(
            shell_family(r"C:\Program Files\PowerShell\7\pwsh.exe"),
            "powershell"
        );
        assert_eq!(shell_family(r"C:\Windows\System32\cmd.exe"), "cmd");
        assert_eq!(shell_family("/usr/bin/fish"), "");
        assert_eq!(shell_family("/bin/zsh"), "posix");
        assert_eq!(shell_family("/bin/bash"), "posix");
    }

    #[cfg(windows)]
    #[test]
    fn windows_default_shell_resolves_to_existing_file() {
        let shell = resolve_default_shell();
        assert!(
            Path::new(&shell).is_absolute() && Path::new(&shell).is_file(),
            "resolved shell is not an existing absolute path: {shell}"
        );
    }

    #[test]
    fn shell_command_respects_shell_and_existing_cwd_override() {
        let cmd = shell_command(Some("/bin/sh"), Some("/"));
        assert_eq!(cmd.get_env("SHELL").unwrap(), "/bin/sh");
        assert_eq!(cmd.get_cwd().and_then(|p| p.to_str()), Some("/"));

        let fallback = shell_command(Some("  "), Some("/definitely-missing-kun-dir"));
        assert!(!fallback.get_env("SHELL").unwrap().is_empty());
        assert_ne!(
            fallback.get_cwd().and_then(|p| p.to_str()),
            Some("/definitely-missing-kun-dir")
        );
        assert!(!available_local_shells().is_empty());
    }
}
