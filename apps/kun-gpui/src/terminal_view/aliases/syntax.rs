//! Only recognize simple, complete commands and conventional user@host prompts.
//! Neither a prompt alone nor a submitted command proves a successful switch.
use crate::terminal_view::valid_su_user;

#[derive(Debug, Clone, Eq, PartialEq)]
pub(crate) enum Transition {
    Enter(String),
    Leave,
    Uncertain,
}

pub(crate) fn transition(command: &str) -> Option<Transition> {
    if command.len() > 512 || command.chars().any(|c| c.is_control() && c != '\t') {
        return None;
    }
    let words: Vec<_> = command.split_ascii_whitespace().collect();
    let target = match words.as_slice() {
        ["exit" | "logout"] => return Some(Transition::Leave),
        ["exit" | "logout", code] if code.parse::<u8>().is_ok() => return Some(Transition::Leave),
        ["su" | "/bin/su" | "/usr/bin/su", args @ ..]
        | [
            "sudo" | "/usr/bin/sudo",
            "su" | "/bin/su" | "/usr/bin/su",
            args @ ..,
        ] => match args {
            [] | ["-" | "-l" | "--login"] => "root",
            [name] | ["-" | "-l" | "--login", name] => *name,
            _ => return None,
        },
        ["sudo" | "/usr/bin/sudo", args @ ..] => match args {
            ["-i" | "--login"] => "root",
            ["-iu", name]
            | ["-i" | "--login", "-u" | "--user", name]
            | ["-u" | "--user", name, "-i" | "--login"] => *name,
            [arg] if arg.starts_with("-iu") => &arg[3..],
            ["-s" | "--shell"] => return Some(Transition::Uncertain),
            _ => return None,
        },
        ["bash" | "zsh" | "sh", args @ ..] | ["exec", "bash" | "zsh" | "sh", args @ ..]
            if matches!(args, [] | ["-l" | "-i" | "-il" | "-li" | "--login"]) =>
        {
            return Some(Transition::Uncertain);
        }
        _ => return None,
    };
    valid_su_user(target).then(|| Transition::Enter(target.to_owned()))
}

/// Locate the *first* prompt terminator. A command ending with another '$'
/// or '#' must not turn the whole line back into an idle prompt.
fn split_prompt(line: &str) -> Option<(&str, &str)> {
    if line.len() > 1024 || line.chars().any(char::is_control) {
        return None;
    }
    let end = line.find(['$', '#', '%'])?;
    let prefix = &line[..end];
    let bracketed = prefix.starts_with('[');
    let body = if bracketed {
        prefix.strip_prefix('[')?.strip_suffix(']')?
    } else {
        prefix
    };
    let (user, rest) = body.split_once('@')?;
    if !valid_su_user(user) {
        return None;
    }
    let (host, path) = rest.split_at(rest.find([':', ' ']).unwrap_or(rest.len()));
    if host.is_empty()
        || !host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
    {
        return None;
    }
    let path = path.trim_end_matches(' ');
    if !path.is_empty() {
        let dir = path.strip_prefix([':', ' '])?;
        if dir.is_empty()
            || dir.contains(['@', '[', ']', ':'])
            || (!dir.starts_with(['/', '~']) && (!bracketed || dir.contains(' ')))
        {
            return None;
        }
    }
    Some((user, &line[end + 1..]))
}

pub(crate) fn prompt_user(prompt: &str) -> Option<&str> {
    let (user, tail) = split_prompt(prompt)?;
    tail.trim_matches(' ').is_empty().then_some(user)
}

pub(crate) fn prompt_command(line: &str) -> Option<(&str, &str)> {
    let (_, tail) = split_prompt(line)?;
    let command = tail.trim_start_matches(' ');
    (!command.is_empty()).then(|| line.split_at(line.len() - command.len()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizes_only_standalone_switches_and_returns() {
        for (command, user) in [
            ("su", "root"),
            ("su -", "root"),
            ("su -l", "root"),
            ("su root", "root"),
            (" su  -  capaa ", "capaa"),
            ("su --login capaa", "capaa"),
            ("/bin/su -l admin-2", "admin-2"),
            ("sudo su - user", "user"),
            ("sudo -i", "root"),
            ("sudo -iu user", "user"),
            ("sudo -i -u _app", "_app"),
            ("sudo -u svc.test -i", "svc.test"),
        ] {
            assert_eq!(
                transition(command),
                Some(Transition::Enter(user.into())),
                "{command}"
            );
        }
        for command in ["exit", "exit 0", "logout"] {
            assert_eq!(transition(command), Some(Transition::Leave));
        }
        for command in ["bash", "zsh -il", "exec sh -l", "sudo -s"] {
            assert_eq!(transition(command), Some(Transition::Uncertain));
        }
        for command in [
            "sudo -i id",
            "sudo -u app -i command",
            "su -c whoami",
            "su --help",
            "echo su - app",
            "su - $USER",
            "su - app;id",
            "su - app && true",
            "su - app\nexit",
            "sudo su - app -c whoami",
            "bash -c id",
            "exit | cat",
        ] {
            assert_eq!(transition(command), None, "{command}");
        }
    }

    #[test]
    fn separates_prompt_account_from_echoed_command() {
        for (prompt, user) in [
            ("[root@MCDCAP ~]# ", "root"),
            ("[capaa@MCDCAP ~]$", "capaa"),
            ("[user@host svc-tde]$ ", "user"),
            ("svc.test@host-1.example:~/work$ ", "svc.test"),
            ("user@host ~ % ", "user"),
            ("user@host $ ", "user"),
        ] {
            assert_eq!(prompt_user(prompt), Some(user));
            assert_eq!(prompt_command(prompt), None);
            let line = format!("{prompt}su - capaa");
            assert_eq!(prompt_command(&line), Some((prompt, "su - capaa")));
            assert_eq!(prompt_user(&line), None);
            assert_eq!(prompt_user(&format!("{prompt}echo # ")), None);
        }
        for text in [
            "Password: ",
            "[sudo] password for root: ",
            "root@host's password: ",
            "Last login: root@host ~ # ",
            "echo [user@host ~]$ ",
            "root@host ordinary output # ",
            "root@host: Password # ",
            "[root@@host ~]# ",
            "root@host ~ %\n",
            "# ",
            "$ ",
        ] {
            assert_eq!(prompt_user(text), None, "{text}");
            assert_eq!(prompt_command(text), None, "{text}");
        }
    }
}
