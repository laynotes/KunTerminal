//! Only for application-generated, single-line POSIX setup. Never wrap typed
//! text, user-defined commands, passwords, or AI commands in this helper.
use kun_terminal::env::{BASH_SETUP_PATTERN, ZSH_SETUP_PATTERN};
use uuid::Uuid;

pub(super) const MARKER: &str = ": __KUN_INTERNAL_";

pub(super) fn setup(script: &str) -> String {
    tagged(script, &Uuid::new_v4().simple().to_string())
}

// A login via su starts with the target account's environment. Supply its
// native filter before interactive startup, just like a local terminal.
pub(super) fn login_filter() -> String {
    format!(
        r#"case "$SHELL" in */bash) export HISTIGNORE="${{HISTIGNORE:+$HISTIGNORE:}}{BASH_SETUP_PATTERN}";; */zsh) export HISTORY_IGNORE="(${{HISTORY_IGNORE:+$HISTORY_IGNORE|}}{ZSH_SETUP_PATTERN})";; esac; "#
    )
}

const PS_CONFLICT_PREFIX: &str = "Write-Output '__KUN_ALIAS_EXISTS__ ";
pub(super) const PS_DONE_SUFFIX: &str =
    "; [Console]::Write(\"$([char]27)]777;KunAliasDone$([char]7)\")";

fn rewrite_powershell_conflicts(script: &str) -> String {
    let mut out = String::with_capacity(script.len());
    let mut rest = script;
    while let Some(pos) = rest.find(PS_CONFLICT_PREFIX) {
        out.push_str(&rest[..pos]);
        let after = &rest[pos + PS_CONFLICT_PREFIX.len()..];
        if let Some(end_quote) = after.find('\'') {
            let name = &after[..end_quote];
            out.push_str("[Console]::Write(\"$([char]27)]777;KunAliasExists;");
            out.push_str(name);
            out.push_str("$([char]7)\")");
            rest = &after[end_quote + 1..];
        } else {
            out.push_str(PS_CONFLICT_PREFIX);
            rest = after;
        }
    }
    out.push_str(rest);
    out
}

pub(super) fn powershell_setup(
    script: &str,
    clear_screen: bool,
    cols: usize,
    prompt_cols: usize,
) -> String {
    let body = rewrite_powershell_conflicts(script);
    if clear_screen {
        return format!("Clear-Host; {body}{PS_DONE_SUFFIX}");
    }
    let cols = cols.max(1);
    let mut rows = 1usize;
    for _ in 0..4 {
        let candidate = format!(
            "[Console]::Write(\"$([char]27)[{rows}A$([char]13)$([char]27)[J\"); {body}{PS_DONE_SUFFIX}"
        );
        let next = (prompt_cols + candidate.chars().count())
            .div_ceil(cols)
            .max(1);
        if next == rows {
            return candidate;
        }
        rows = next;
    }
    format!(
        "[Console]::Write(\"$([char]27)[{rows}A$([char]13)$([char]27)[J\"); {body}{PS_DONE_SUFFIX}"
    )
}

pub(super) fn cmd_setup(script: &str, clear_screen: bool) -> String {
    if clear_screen {
        format!("cls & {script}")
    } else {
        script.to_owned()
    }
}

/// Shell-integration setup for interactive Bash/Zsh: keep the tagged prefix at
/// the start so history filtering still recognizes it, and append a cursor-up
/// erase so the echoed pasted line never stays in scrollback.
pub(super) fn integration_setup(script: &str, cols: usize, prompt_cols: usize) -> String {
    let body = tagged(script, &Uuid::new_v4().simple().to_string());
    let cols = cols.max(1);
    let prompt_cols = prompt_cols.min(cols);
    let mut rows = 1usize;
    for _ in 0..6 {
        let candidate = format!("{body}; printf '\\r\\033[{rows}A\\033[J' 2>/dev/null");
        let next = (prompt_cols + candidate.chars().count())
            .div_ceil(cols)
            .max(1);
        if next == rows {
            return candidate;
        }
        rows = next;
    }
    format!("{body}; printf '\\r\\033[{rows}A\\033[J' 2>/dev/null")
}

pub(super) fn tagged(script: &str, id: &str) -> String {
    // Bash may have already added this line before running it. Check the
    // actual last entry for this request's unique marker and use only the
    // number from that same entry. If ignorespace skipped us, do nothing.
    // No history file edits, global history toggles or shell profile changes.
    format!(
        concat!(
            r#" : __KUN_INTERNAL_{0}; "#,
            r#"if [ -n "${{BASH_VERSION-}}" ]; then "#,
            r#"case ${{HISTIGNORE-}} in *'{3}'*) ;; *) HISTIGNORE="${{HISTIGNORE:+$HISTIGNORE:}}{3}";; esac; "#,
            r#"if [ -z "${{__kun_hist_id+x}}" ]; then "#,
            r#"__kun_hist_id=$(HISTTIMEFORMAT= builtin history 1 | {{ IFS=' ' read -r n op tag rest && [ "$op $tag" = ': __KUN_INTERNAL_{0};' ] && printf %s "$n"; }}) || :; "#,
            r#"case $__kun_hist_id in ''|*[^0-9]*) ;; *) builtin history -d "$__kun_hist_id" 2>/dev/null || :;; esac; unset __kun_hist_id; fi; "#,
            r#"elif [ -n "${{ZSH_VERSION-}}" ]; then "#,
            r#"case ${{HISTORY_IGNORE-}} in *'{2}'*) ;; *) HISTORY_IGNORE="(${{HISTORY_IGNORE:+$HISTORY_IGNORE|}}{2})";; esac; fi; {1}"#,
        ),
        id, script, ZSH_SETUP_PATTERN, BASH_SETUP_PATTERN
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn integration_setup_keeps_tag_prefix_and_erases_wrapped_echo() {
        for (cols, prompt_cols) in [(80usize, 20usize), (100, 32), (50, 8)] {
            let out = integration_setup("true", cols, prompt_cols);
            assert!(out.starts_with(" : __KUN_INTERNAL_"), "{out}");
            let rows = (prompt_cols + out.chars().count()).div_ceil(cols).max(1);
            assert!(
                out.ends_with(&format!("; printf '\\r\\033[{rows}A\\033[J' 2>/dev/null")),
                "{out}"
            );
            assert!(!out.contains(['\r', '\n']), "script must stay single-line");
        }
    }

    #[test]
    fn powershell_setup_rewrites_conflicts_and_wraps_cleanly() {
        let raw = "if (Get-Command 'll' -ErrorAction SilentlyContinue) { Write-Output '__KUN_ALIAS_EXISTS__ ll' } else { function global:ll { ls @args } }";
        let cleared = powershell_setup(raw, true, 120, 20);
        assert!(cleared.starts_with("Clear-Host; "));
        assert!(cleared.ends_with(PS_DONE_SUFFIX));
        assert!(
            cleared.contains("[Console]::Write(\"$([char]27)]777;KunAliasExists;ll$([char]7)\")")
        );
        assert!(!cleared.contains("Write-Output '__KUN_ALIAS_EXISTS__"));

        let erased = powershell_setup(raw, false, 80, 20);
        let expected_rows = (20 + erased.chars().count()).div_ceil(80);
        assert!(
            erased.starts_with(&format!(
                "[Console]::Write(\"$([char]27)[{expected_rows}A$([char]13)$([char]27)[J\"); "
            )),
            "{erased}"
        );
        assert!(erased.ends_with(PS_DONE_SUFFIX));
        assert_eq!(
            cmd_setup("doskey ll=dir $*", true),
            "cls & doskey ll=dir $*"
        );
        assert_eq!(cmd_setup("doskey ll=dir $*", false), "doskey ll=dir $*");
    }
}
