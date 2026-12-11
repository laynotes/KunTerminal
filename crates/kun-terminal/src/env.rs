use std::collections::HashSet;
use std::path::Path;

use portable_pty::CommandBuilder;

/// Detect default interactive shell and build a clean UTF-8 environment.
/// Preserves legacy `locale_env.go` guarantees so macOS `.app` launches never
/// suffer broken CJK UTF-8 rendering or missing Homebrew CLI paths.
pub fn default_shell_command() -> CommandBuilder {
    let shell = resolve_default_shell();
    let mut cmd = CommandBuilder::new(&shell);
    cmd.env("SHELL", &shell);
    cmd.env("TERM", "xterm-256color");
    cmd.env("COLORTERM", "truecolor");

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

    if let Some(home) = std::env::var_os("HOME") {
        let home_path = Path::new(&home);
        if home_path.is_dir() {
            cmd.cwd(home_path);
        }
    }

    cmd
}

fn resolve_default_shell() -> String {
    #[cfg(windows)]
    {
        for candidate in ["pwsh.exe", "powershell.exe", "cmd.exe"] {
            if let Ok(path) = std::env::var("COMSPEC") {
                if candidate == "cmd.exe" && !path.is_empty() {
                    return path;
                }
            }
            return candidate.to_string();
        }
        "cmd.exe".to_string()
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
    fn enriches_path_without_duplicates() {
        let joined = enrich_macos_path("/usr/bin:/bin:/usr/bin");
        assert!(joined.starts_with("/usr/bin:/bin"));
        assert_eq!(joined.matches("/usr/bin").count(), 1);
    }
}
