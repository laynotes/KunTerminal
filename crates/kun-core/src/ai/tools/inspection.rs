//! A deliberately small grammar for the desktop assistant. The MCP service
//! keeps its single-command policy. Anything else goes through normal approval.
use crate::mcp::{policy::routine_command, valid_command};

pub(super) fn is_read_only(line: &str) -> bool {
    if !valid_command(line) || crate::sensitive_command(line) {
        return false;
    }
    let mut rest = line.trim_start_matches(' ');
    // Check both ends of every pipe. Only the source may open files.
    for index in 0..4 {
        let Some((stage, tail)) = stage(rest) else {
            return false;
        };
        let Some((&exe, args)) = stage.split_first() else {
            return false;
        };
        let name = exe
            .strip_prefix("/usr/bin/")
            .or_else(|| exe.strip_prefix("/bin/"))
            .unwrap_or(exe);
        let stdin = index != 0;
        let allowed = match name {
            "grep" => grep(args, stdin),
            "head" | "tail" => lines(args, stdin),
            "wc" => count(args, stdin),
            "journalctl" if !stdin => journal(args, tail.is_some()),
            // Never turn a quoted argument containing spaces into multiple
            // arguments for the existing single-command checker.
            _ => {
                !stdin
                    && !stage.iter().any(|s| s.contains(' '))
                    && routine_command(&stage.join(" "))
            }
        };
        if !allowed {
            return false;
        }
        let Some(next) = tail else {
            return true;
        };
        rest = next;
    }
    false
}

// Whole-word quotes only. In particular no adjacent fragments, escapes,
// substitutions, shell variables, globs, comments, redirections or chaining.
// Quoted regex alternation is data, never a pipeline separator.
fn stage(mut text: &str) -> Option<(Vec<&str>, Option<&str>)> {
    let mut words = Vec::new();
    loop {
        text = text.trim_start_matches(' ');
        if text.is_empty() || text.starts_with('|') {
            return Some((words, text.strip_prefix('|')));
        }
        let simple = |c: char| c.is_alphanumeric() || "/._:@,+-%=".contains(c);
        let (word, tail) = match text.chars().next()? {
            quote @ ('\'' | '"') if !words.is_empty() => {
                let (word, tail) = text[1..].split_once(quote)?;
                if (!tail.is_empty() && !tail.starts_with([' ', '|']))
                    || !word.chars().all(|c| simple(c) || " |[]^*?()".contains(c))
                {
                    return None;
                }
                (word, tail)
            }
            _ => {
                let (word, tail) = text.split_at(text.find([' ', '|']).unwrap_or(text.len()));
                if !word.chars().all(simple) {
                    return None;
                }
                (word, tail)
            }
        };
        if word.is_empty() || crate::sensitive_command(word) || sensitive_source(word) {
            return None;
        }
        words.push(word);
        text = tail;
    }
}

// Check whole path components on absolute and relative paths. Even a harmless
// search expression can reveal credentials from the files it reads.
pub(super) fn sensitive_source(word: &str) -> bool {
    let path = word.trim_matches('/').to_ascii_lowercase();
    let name = path.rsplit('/').next().unwrap_or_default();
    if name.ends_with("_history")
        || matches!(name, ".history" | "shadow-" | "gshadow" | "gshadow-")
        || [
            ".pgpass",
            ".pg_service.conf",
            "pg_service.conf",
            ".my.cnf",
            "my.cnf",
            "my.ini",
            ".mylogin.cnf",
            ".pypirc",
            ".netrc",
            "_netrc",
            ".npmrc",
            ".yarnrc",
            ".gitconfig",
            ".git-credentials",
            ".gitmodules",
            ".dockercfg",
            ".claude.json",
            "credentials",
            "auth.json",
            "kubeconfig",
            "pip.conf",
            "pip.ini",
            "pgpass.conf",
            "application_default_credentials.json",
        ]
        .iter()
        .any(|&file| name == file || name.strip_prefix(file).is_some_and(|s| s.starts_with('.')))
    {
        return true;
    }
    let mut parts = path.split('/').peekable();
    while let Some(dir) = parts.next() {
        if dir.ends_with(".git")
            || matches!(
                dir,
                ".ssh"
                    | ".aws"
                    | ".azure"
                    | ".oci"
                    | ".kube"
                    | ".docker"
                    | ".gnupg"
                    | ".terraform.d"
                    | ".codex"
                    | ".claude"
                    | ".gemini"
            )
            || matches!(
                (dir, parts.peek().copied()),
                (
                    ".config",
                    Some(
                        "gh" | "glab-cli" | "gcloud" | "git" | "rclone" | "containers" | "composer"
                    )
                ) | (".m2", Some("settings.xml"))
                    | (".gradle", Some("gradle.properties"))
                    | (".bundle", Some("config"))
                    | (".svn", Some("auth"))
            )
        {
            return true;
        }
    }
    false
}

fn input_file(path: &str) -> bool {
    if path.starts_with('-') || path.contains(['|', '[', ']', '^', '*', '?', '(', ')']) {
        return false;
    }
    if path.starts_with('/') {
        super::validate_ai_file_path(path).is_ok()
    } else {
        super::validate_ai_file_path(&format!("/{path}")).is_ok()
    }
}

fn bounded(n: &str) -> bool {
    n.bytes().all(|b| b.is_ascii_digit()) && n.parse::<u16>().is_ok_and(|n| (1..=1000).contains(&n))
}

fn flags(arg: &str, allowed: &str) -> bool {
    arg.strip_prefix('-')
        .is_some_and(|s| !s.is_empty() && s.chars().all(|c| allowed.contains(c)))
}

fn lines(args: &[&str], stdin: bool) -> bool {
    let options = if stdin {
        args
    } else if let Some((_, opts)) = args.split_last().filter(|(file, _)| input_file(file)) {
        opts
    } else {
        return false;
    };
    match options {
        [] => true,
        ["-n", n] => bounded(n),
        [arg] => arg
            .strip_prefix("-n")
            .or_else(|| arg.strip_prefix('-'))
            .is_some_and(bounded),
        _ => false,
    }
}

fn count(mut rest: &[&str], stdin: bool) -> bool {
    while let Some((_, args)) = rest.split_first().filter(|(arg, _)| flags(arg, "lcwmL")) {
        rest = args;
    }
    if stdin {
        rest.is_empty()
    } else {
        !rest.is_empty() && rest.iter().all(|s| input_file(s))
    }
}

fn grep(mut args: &[&str], stdin: bool) -> bool {
    while let Some((&arg, rest)) = args.split_first() {
        if flags(arg, "EFHachilnoqsvwx") || arg == "--color=never" {
            args = rest;
        } else if matches!(arg, "-A" | "-B" | "-C" | "-m") {
            let Some((n, more)) = rest.split_first() else {
                return false;
            };
            if !bounded(n) {
                return false;
            }
            args = more;
        } else {
            break;
        }
    }
    let Some((pattern, files)) = args.split_first() else {
        return false;
    };
    !pattern.starts_with('-')
        && pattern.len() <= 256
        && if stdin {
            files.is_empty()
        } else {
            !files.is_empty() && files.iter().all(|s| input_file(s))
        }
}

fn journal(mut args: &[&str], piped: bool) -> bool {
    let mut no_pager = piped;
    let mut limited = false;
    while let Some((&option, rest)) = args.split_first() {
        args = rest;
        match option {
            "--no-pager" => no_pager = true,
            "-k" | "--dmesg" | "-b" | "--boot" | "-r" | "--reverse" | "-q" | "--quiet" => (),
            _ => {
                let (flag, value) = if let Some(pair) = option.split_once('=') {
                    pair
                } else {
                    let Some((&value, rest)) = args.split_first() else {
                        return false;
                    };
                    args = rest;
                    (option, value)
                };
                match flag {
                    "-n" | "--lines" if bounded(value) => limited = true,
                    "-u" | "--unit" if crate::ssh::mcp::valid_service(value) => (),
                    "-p" | "--priority" if priority(value) => (),
                    _ => return false,
                }
            }
        }
    }
    no_pager && limited
}

fn priority(value: &str) -> bool {
    matches!(value.as_bytes(), [b'0'..=b'7'])
        || matches!(
            value,
            "emerg" | "alert" | "crit" | "err" | "warning" | "notice" | "info" | "debug"
        )
}

#[cfg(test)]
mod tests;
