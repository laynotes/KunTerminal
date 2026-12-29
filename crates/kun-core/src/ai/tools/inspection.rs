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

/// Strictly for post-execution failure/timeout recovery — never for pre-execution
/// auto-approval. Recognizes compound read-only shell diagnostics (with `;`, `&&`,
/// `||`, `|`, and `>/dev/null` / `2>&1`) so a `grep` exit 1 or bounded scan timeout
/// returns to the model instead of pausing as a failed mutation.
pub fn is_diagnostic_script(command: &str) -> bool {
    let trimmed = command.trim();
    if trimmed.is_empty()
        || trimmed.len() > 16384
        || trimmed.contains('\0')
        || super::dangerous_command(trimmed)
    {
        return false;
    }
    let Some(segments) = split_diagnostic_segments(trimmed) else {
        return false;
    };
    !segments.is_empty() && segments.iter().all(|seg| is_diagnostic_segment(seg))
}

fn split_diagnostic_segments(command: &str) -> Option<Vec<Vec<String>>> {
    let mut segments: Vec<Vec<String>> = Vec::new();
    let mut tokens: Vec<String> = Vec::new();
    let mut cur = String::new();
    let mut pending_null_target = false;
    let mut in_single = false;
    let mut in_double = false;
    let mut expect_nonempty = false;

    let finish_token =
        |cur: &mut String, tokens: &mut Vec<String>, pending_null_target: &mut bool| -> bool {
            if cur.is_empty() {
                return true;
            }
            let tok = std::mem::take(cur);
            if *pending_null_target {
                *pending_null_target = false;
                return tok == "/dev/null";
            }
            tokens.push(tok);
            true
        };

    let mut chars = command.chars().peekable();
    while let Some(ch) = chars.next() {
        if in_single {
            if ch == '\'' {
                in_single = false;
            } else {
                cur.push(ch);
            }
            continue;
        }
        if in_double {
            match ch {
                '"' => in_double = false,
                '\\' => {
                    let next = chars.next()?;
                    if matches!(next, '"' | '\\' | '`' | '$') {
                        cur.push(next);
                    } else {
                        cur.push('\\');
                        cur.push(next);
                    }
                }
                '`' => return None,
                '$' if chars.peek() == Some(&'(') => return None,
                _ => cur.push(ch),
            }
            continue;
        }
        match ch {
            '\'' => in_single = true,
            '"' => in_double = true,
            '\\' => {
                let next = chars.next()?;
                cur.push(next);
            }
            '`' | '(' | ')' | '{' | '}' | '<' => return None,
            '$' if chars.peek() == Some(&'(') => return None,
            ' ' | '\t' | '\r' => {
                if !finish_token(&mut cur, &mut tokens, &mut pending_null_target) {
                    return None;
                }
            }
            ';' | '\n' => {
                if !finish_token(&mut cur, &mut tokens, &mut pending_null_target)
                    || pending_null_target
                {
                    return None;
                }
                if tokens.is_empty() {
                    if expect_nonempty {
                        return None;
                    }
                } else {
                    segments.push(std::mem::take(&mut tokens));
                    expect_nonempty = false;
                }
            }
            '|' => {
                let is_or = chars.peek() == Some(&'|');
                if is_or {
                    chars.next();
                }
                if !finish_token(&mut cur, &mut tokens, &mut pending_null_target)
                    || pending_null_target
                    || tokens.is_empty()
                {
                    return None;
                }
                segments.push(std::mem::take(&mut tokens));
                expect_nonempty = true;
            }
            '&' => {
                if chars.peek() == Some(&'&') {
                    chars.next();
                    if !finish_token(&mut cur, &mut tokens, &mut pending_null_target)
                        || pending_null_target
                        || tokens.is_empty()
                    {
                        return None;
                    }
                    segments.push(std::mem::take(&mut tokens));
                    expect_nonempty = true;
                } else if chars.peek() == Some(&'>') {
                    if !finish_token(&mut cur, &mut tokens, &mut pending_null_target)
                        || pending_null_target
                    {
                        return None;
                    }
                    chars.next();
                    if chars.peek() == Some(&'>') {
                        return None;
                    }
                    pending_null_target = true;
                } else {
                    return None;
                }
            }
            '>' => {
                if pending_null_target || chars.peek() == Some(&'>') {
                    return None;
                }
                // Treat standalone `1` / `2` immediately before `>` as an fd prefix.
                if matches!(cur.as_str(), "1" | "2") {
                    cur.clear();
                } else if (!cur.is_empty() && cur.bytes().all(|b| b.is_ascii_digit()))
                    || !finish_token(&mut cur, &mut tokens, &mut pending_null_target)
                {
                    return None;
                }
                if chars.peek() == Some(&'&') {
                    chars.next();
                    let fd = chars.next()?;
                    if !matches!(fd, '1' | '2') {
                        return None;
                    }
                    if matches!(chars.peek(), Some(c) if !matches!(c, ' ' | '\t' | '\r' | '\n' | ';' | '|' | '&'))
                    {
                        return None;
                    }
                } else {
                    pending_null_target = true;
                }
            }
            _ => cur.push(ch),
        }
    }
    if in_single || in_double {
        return None;
    }
    if !finish_token(&mut cur, &mut tokens, &mut pending_null_target) || pending_null_target {
        return None;
    }
    if !tokens.is_empty() {
        segments.push(tokens);
    } else if expect_nonempty {
        return None;
    }
    Some(segments)
}

fn strip_bin_prefix(exe: &str) -> &str {
    for prefix in ["/usr/bin/", "/bin/", "/usr/sbin/", "/sbin/"] {
        if let Some(rest) = exe.strip_prefix(prefix) {
            return rest;
        }
    }
    exe
}

fn is_allowed_env_assignment(token: &str) -> bool {
    let Some((key, _)) = token.split_once('=') else {
        return false;
    };
    matches!(
        key,
        "LC_ALL"
            | "LANG"
            | "LC_CTYPE"
            | "LC_TIME"
            | "LC_MESSAGES"
            | "TZ"
            | "COLUMNS"
            | "PAGER"
            | "SYSTEMD_PAGER"
            | "GIT_PAGER"
    )
}

fn strip_timeout_prefix(mut tokens: &[String]) -> Option<&[String]> {
    while let Some((first, rest)) = tokens.split_first() {
        if !matches!(strip_bin_prefix(first), "timeout" | "gtimeout") {
            break;
        }
        let mut i = 0;
        while i < rest.len() {
            let arg = rest[i].as_str();
            if matches!(arg, "--preserve-status" | "--foreground" | "-v" | "--verbose") {
                i += 1;
            } else if matches!(arg, "-k" | "--kill-after" | "-s" | "--signal") {
                if i + 1 >= rest.len() {
                    return None;
                }
                i += 2;
            } else if arg.starts_with("--kill-after=")
                || arg.starts_with("--signal=")
                || (arg.starts_with("-k") && arg.len() > 2)
                || (arg.starts_with("-s") && arg.len() > 2)
            {
                i += 1;
            } else if arg == "--" {
                i += 1;
                break;
            } else if arg.starts_with('-') {
                return None;
            } else {
                break;
            }
        }
        let dur = rest.get(i)?;
        if dur.is_empty() || !dur.as_bytes()[0].is_ascii_digit() {
            return None;
        }
        tokens = &rest[i + 1..];
    }
    (!tokens.is_empty()).then_some(tokens)
}

fn is_diagnostic_segment(raw_tokens: &[String]) -> bool {
    let mut start = 0;
    while let Some(tok) = raw_tokens.get(start) {
        if is_allowed_env_assignment(tok) {
            start += 1;
        } else {
            break;
        }
    }
    let rest = &raw_tokens[start..];
    let Some(tokens) = strip_timeout_prefix(rest) else {
        return false;
    };
    let Some((first, args)) = tokens.split_first() else {
        return false;
    };
    if first.contains('=') {
        return false;
    }
    let exe = strip_bin_prefix(first);
    match exe {
        "cd" | "pwd" | "echo" | "printf" | "true" | "false" | "test" | "[" | "ls" | "dir"
        | "stat" | "file" | "du" | "df" | "cat" | "tac" | "nl" | "od" | "hexdump" | "xxd"
        | "head" | "tail" | "grep" | "egrep" | "fgrep" | "rg" | "zgrep" | "zcat" | "bzcat"
        | "xzcat" | "zless" | "wc" | "cut" | "tr" | "column" | "fold" | "fmt" | "paste"
        | "join" | "comm" | "diff" | "cmp" | "less" | "more" | "strings" | "md5sum"
        | "sha1sum" | "sha256sum" | "cksum" | "readlink" | "realpath" | "dirname" | "basename"
        | "ps" | "pgrep" | "pidof" | "pstree" | "uptime" | "free" | "vmstat" | "iostat"
        | "mpstat" | "sar" | "uname" | "arch" | "hostname" | "id" | "whoami" | "groups" | "w"
        | "who" | "last" | "lastlog" | "cal" | "lscpu" | "lsblk" | "lspci" | "lsusb" | "lsmod"
        | "lsof" | "ss" | "netstat" | "arp" | "dig" | "nslookup" | "host" | "getent"
        | "printenv" | "which" | "whereis" | "type" | "ulimit" | "locale" => true,
        "env" => args.is_empty(),
        "command" => args.first().is_some_and(|a| a == "-v" || a == "-V"),
        "sort" => !args
            .iter()
            .any(|a| a == "-o" || a.starts_with("-o") || a == "--output" || a.starts_with("--output=")),
        "uniq" => args.iter().filter(|a| !a.starts_with('-')).count() <= 1,
        "date" => !args
            .iter()
            .any(|a| a == "-s" || a.starts_with("-s") || a.starts_with("--set")),
        "fuser" => !args.iter().any(|a| {
            a == "-k"
                || a.starts_with("--kill")
                || (a.starts_with('-') && !a.starts_with("--") && a.contains('k'))
        }),
        "find" => !args.iter().any(|a| {
            matches!(
                a.as_str(),
                "-delete"
                    | "-exec"
                    | "-execdir"
                    | "-ok"
                    | "-okdir"
                    | "-fls"
                    | "-fprint"
                    | "-fprint0"
                    | "-fprintf"
            )
        }),
        "sed" => is_safe_sed_args(args),
        "awk" | "gawk" | "mawk" | "nawk" => args.iter().all(|a| is_safe_awk_arg(a)),
        "top" => args.iter().any(|a| {
            a == "-b"
                || a == "-l"
                || (a.starts_with('-') && !a.starts_with("--") && (a.contains('b') || a.contains('l')))
        }),
        "ping" => args.iter().any(|a| a == "-c" || a.starts_with("-c")),
        "nc" | "ncat" => args.iter().any(|a| {
            a == "-z" || (a.starts_with('-') && !a.starts_with("--") && a.contains('z'))
        }),
        "hostnamectl" | "timedatectl" => args
            .iter()
            .filter(|a| !a.starts_with('-'))
            .all(|sub| matches!(sub.as_str(), "status" | "show")),
        "ifconfig" => args.len() <= 1,
        "route" => !args
            .iter()
            .any(|a| matches!(a.as_str(), "add" | "del" | "delete" | "change" | "replace" | "flush")),
        "ip" => !args.iter().any(|a| {
            matches!(
                a.as_str(),
                "add"
                    | "del"
                    | "delete"
                    | "change"
                    | "replace"
                    | "set"
                    | "flush"
                    | "append"
                    | "prepend"
                    | "exec"
            )
        }),
        "sysctl" => !args.iter().any(|a| {
            a.contains('=')
                || matches!(a.as_str(), "-w" | "--write" | "-p" | "--load" | "--system")
        }),
        "dmesg" => !args.iter().any(|a| {
            matches!(
                a.as_str(),
                "-c" | "-C"
                    | "--clear"
                    | "--read-clear"
                    | "-n"
                    | "--console-level"
                    | "--console-on"
                    | "--console-off"
            )
        }),
        "journalctl" => !args.iter().any(|a| {
            a.starts_with("--vacuum")
                || a.starts_with("--rotate")
                || a.starts_with("--flush")
                || a.starts_with("--sync")
                || a.starts_with("--relinquish")
        }),
        "systemctl" => args
            .iter()
            .find(|a| !a.starts_with('-'))
            .is_some_and(|sub| {
                matches!(
                    sub.as_str(),
                    "status"
                        | "is-active"
                        | "is-enabled"
                        | "is-failed"
                        | "show"
                        | "list-units"
                        | "list-unit-files"
                        | "list-timers"
                        | "list-sockets"
                        | "list-dependencies"
                        | "cat"
                        | "help"
                )
            }),
        "service" => {
            (args.len() == 2 && args[1] == "status")
                || (args.len() == 1 && args[0] == "--status-all")
        }
        "docker" | "podman" | "nerdctl" => {
            let mut pos = args.iter().filter(|a| !a.starts_with('-'));
            matches!(
                (pos.next().map(String::as_str), pos.next().map(String::as_str)),
                (
                    Some(
                        "ps" | "inspect" | "logs" | "stats" | "images" | "info" | "version"
                            | "port" | "top" | "diff" | "history",
                    ),
                    _,
                ) | (
                    Some("network" | "volume" | "container" | "image" | "service" | "node"),
                    Some("ls" | "list" | "inspect" | "ps" | "logs"),
                )
            )
        }
        "kubectl" => args
            .iter()
            .find(|a| !a.starts_with('-'))
            .is_some_and(|sub| {
                matches!(
                    sub.as_str(),
                    "get"
                        | "describe"
                        | "logs"
                        | "top"
                        | "version"
                        | "cluster-info"
                        | "api-resources"
                        | "api-versions"
                        | "explain"
                        | "events"
                )
            }),
        _ => false,
    }
}

fn is_safe_awk_arg(arg: &str) -> bool {
    if arg == "-f"
        || arg.starts_with("-f")
        || arg.starts_with("--file")
        || arg == "-i"
        || arg.starts_with("-i")
        || arg.starts_with("--include")
        || arg.contains("inplace")
    {
        return false;
    }
    let mut in_double = false;
    let mut in_print = false;
    let mut print_paren_depth = 0usize;
    let mut word = String::new();
    let mut chars = arg.chars().peekable();
    let flush_word =
        |word: &mut String, in_print: &mut bool, print_paren_depth: &mut usize| -> bool {
            if word.is_empty() {
                return true;
            }
            let ident = std::mem::take(word);
            match ident.as_str() {
                "system" | "getline" => return false,
                "print" | "printf" => {
                    *in_print = true;
                    *print_paren_depth = 0;
                }
                _ => {}
            }
            true
        };
    while let Some(ch) = chars.next() {
        if in_double {
            match ch {
                '\\' => {
                    chars.next();
                }
                '"' => in_double = false,
                _ => {}
            }
            continue;
        }
        if ch.is_ascii_alphanumeric() || ch == '_' {
            word.push(ch);
            continue;
        }
        if !flush_word(&mut word, &mut in_print, &mut print_paren_depth) {
            return false;
        }
        match ch {
            '"' => in_double = true,
            '>' => {
                if chars.peek() == Some(&'>') {
                    return false;
                }
                if in_print && print_paren_depth == 0 {
                    return false;
                }
            }
            '|' => {
                if chars.peek() == Some(&'&') {
                    return false;
                }
                if chars.peek() == Some(&'|') {
                    chars.next();
                } else if in_print && print_paren_depth == 0 {
                    return false;
                }
            }
            '(' if in_print => print_paren_depth += 1,
            ')' if in_print => print_paren_depth = print_paren_depth.saturating_sub(1),
            ';' | '}' | '\n' if in_print && print_paren_depth == 0 => in_print = false,
            _ => {}
        }
    }
    if in_double {
        return false;
    }
    flush_word(&mut word, &mut in_print, &mut print_paren_depth)
}

fn is_safe_sed_args(args: &[String]) -> bool {
    let mut scripts: Vec<&str> = Vec::new();
    let mut saw_explicit_expr = false;
    let mut saw_positional_script = false;
    let mut flags_done = false;
    let mut i = 0usize;
    while i < args.len() {
        let arg = args[i].as_str();
        if !flags_done && arg == "--" {
            flags_done = true;
            i += 1;
            continue;
        }
        if !flags_done && arg.starts_with('-') && arg != "-" {
            if arg == "-e" || arg == "--expression" {
                let Some(expr) = args.get(i + 1) else {
                    return false;
                };
                saw_explicit_expr = true;
                scripts.push(expr.as_str());
                i += 2;
            } else if let Some(expr) = arg.strip_prefix("--expression=") {
                saw_explicit_expr = true;
                scripts.push(expr);
                i += 1;
            } else if arg.starts_with("--in-place") || arg.starts_with("--file") {
                return false;
            } else if !arg.starts_with("--") {
                let short = &arg[1..];
                if let Some(pos) = short.find('e') {
                    if short[..pos].contains(['i', 'f']) {
                        return false;
                    }
                    saw_explicit_expr = true;
                    let rest = &short[pos + 1..];
                    if rest.is_empty() {
                        let Some(expr) = args.get(i + 1) else {
                            return false;
                        };
                        scripts.push(expr.as_str());
                        i += 2;
                    } else {
                        scripts.push(rest);
                        i += 1;
                    }
                } else {
                    if short.contains(['i', 'f']) {
                        return false;
                    }
                    i += 1;
                }
            } else {
                i += 1;
            }
        } else {
            if !saw_explicit_expr && !saw_positional_script {
                saw_positional_script = true;
                scripts.push(arg);
            }
            i += 1;
        }
    }
    !scripts.is_empty() && scripts.into_iter().all(is_safe_sed_script)
}

fn is_safe_sed_script(script: &str) -> bool {
    let chars: Vec<char> = script.chars().collect();
    let mut i = 0usize;
    while i < chars.len() {
        while i < chars.len() && matches!(chars[i], ' ' | '\t' | '\r' | '\n' | ';' | '{' | '}') {
            i += 1;
        }
        if i >= chars.len() {
            break;
        }
        if chars[i] == '#' {
            while i < chars.len() && chars[i] != '\n' {
                i += 1;
            }
            continue;
        }
        // Skip address prefixes (line numbers, $, ranges, negation, and /regex/).
        while i < chars.len() {
            match chars[i] {
                ' ' | '\t' | '0'..='9' | '$' | ',' | '+' | '~' | '!' => i += 1,
                '/' => {
                    i += 1;
                    let mut closed = false;
                    while i < chars.len() {
                        if chars[i] == '\\' {
                            i += 2;
                            continue;
                        }
                        if chars[i] == '/' {
                            i += 1;
                            closed = true;
                            break;
                        }
                        i += 1;
                    }
                    if !closed {
                        return false;
                    }
                }
                _ => break,
            }
        }
        if i >= chars.len() || matches!(chars[i], ';' | '\n' | '{' | '}') {
            continue;
        }
        let cmd = chars[i];
        i += 1;
        match cmd {
            'w' | 'W' | 'e' => return false,
            's' | 'y' => {
                let Some(&delim) = chars.get(i) else {
                    return false;
                };
                i += 1;
                for _ in 0..2 {
                    let mut closed = false;
                    while i < chars.len() {
                        if chars[i] == '\\' {
                            i += 2;
                            continue;
                        }
                        if chars[i] == delim {
                            i += 1;
                            closed = true;
                            break;
                        }
                        i += 1;
                    }
                    if !closed {
                        return false;
                    }
                }
                while i < chars.len() && !matches!(chars[i], ';' | '\n' | '}') {
                    if cmd == 's' && matches!(chars[i], 'w' | 'W' | 'e') {
                        return false;
                    }
                    i += 1;
                }
            }
            _ => {
                while i < chars.len() && !matches!(chars[i], ';' | '\n' | '}') {
                    i += 1;
                }
            }
        }
    }
    true
}

#[cfg(test)]
mod tests;
