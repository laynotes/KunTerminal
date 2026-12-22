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
