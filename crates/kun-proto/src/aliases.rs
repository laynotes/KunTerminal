//! Shell command aliases: config model, validation and session-start scripts.
//!
//! Aliases are only injected into the current shell process; no startup files
//! (`~/.zshrc`, `$PROFILE`, registry AutoRun) are modified.
use serde::{Deserialize, Serialize};

use crate::models::{CommandState, ResourceScope};

pub const ALIAS_SHELLS: [&str; 3] = ["posix", "powershell", "cmd"];

/// Marker printed by injected scripts instead of overriding an existing
/// alias/command; the UI hides it and reports the name as conflicted.
pub const ALIAS_CONFLICT_MARKER: &str = "__KUN_ALIAS_EXISTS__";

const MAX_NAME: usize = 32;
const MAX_EXPANSION: usize = 512;
const MAX_DESCRIPTION: usize = 120;

const RESERVED: &[&str] = &[
    "if", "then", "else", "elif", "elseif", "fi", "for", "foreach", "while", "until", "do", "done",
    "case", "esac", "in", "function", "select", "time", "coproc", "param", "begin", "process",
    "end", "switch", "break", "continue", "return", "exit", "trap", "alias", "unalias", "export",
    "local", "source",
];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct CommandAlias {
    #[serde(default)]
    pub id: String,
    /// Alias token typed in the shell, e.g. "ll".
    #[serde(default)]
    pub name: String,
    /// Expansion, e.g. "ls -l", "Get-ChildItem", "dir /a".
    #[serde(default)]
    pub expansion: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    /// Shell families this alias applies to: posix | powershell | cmd.
    /// Missing or `null` falls back to the struct default (`["posix"]`).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub shells: Vec<String>,
    #[serde(default)]
    pub scope: ResourceScope,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub connection_id: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub server_group: String,
    #[serde(default = "default_enabled")]
    pub enabled: bool,
}

fn default_enabled() -> bool {
    true
}

impl Default for CommandAlias {
    fn default() -> Self {
        Self {
            id: String::new(),
            name: String::new(),
            expansion: String::new(),
            description: String::new(),
            shells: vec!["posix".into()],
            scope: ResourceScope::Global,
            connection_id: String::new(),
            server_group: String::new(),
            enabled: true,
        }
    }
}

impl CommandAlias {
    pub fn matches_context(&self, connection_id: Option<&str>, server_group: Option<&str>) -> bool {
        match self.scope {
            ResourceScope::Global => true,
            ResourceScope::Group => server_group
                .map(str::trim)
                .filter(|g| !g.is_empty())
                .is_some_and(|g| g.eq_ignore_ascii_case(self.server_group.trim())),
            ResourceScope::Private => connection_id
                .filter(|id| !id.is_empty())
                .is_some_and(|id| id == self.connection_id),
        }
    }

    pub fn applies_to_shell(&self, shell_family: &str) -> bool {
        shell_family.is_empty() || self.shells.iter().any(|s| s == shell_family)
    }
}

pub fn shell_label(shell: &str) -> &'static str {
    match shell {
        "posix" => "Bash/Zsh",
        "powershell" => "PowerShell",
        "cmd" => "cmd",
        _ => "",
    }
}

pub fn shell_supported(shell: &str) -> bool {
    ALIAS_SHELLS.contains(&shell)
}

/// One-line command that declares enabled aliases for `shell`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AliasInjection {
    pub line: String,
    /// Number of enabled aliases defined by `line`.
    pub count: usize,
    /// Names defined by `line`, tracked per session so later edits can update
    /// or remove only the aliases this client injected.
    pub names: Vec<String>,
}

fn posix_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

/// Compare commands and normalize alias expansions without stripping escaped
/// spaces or control characters. Keep the original history text for replay.
pub fn command_key(raw: &str) -> &str {
    let value = raw.trim_start_matches(' ');
    let trimmed = value.trim_end_matches(' ');
    if trimmed.ends_with(['\\', '`', '^']) {
        value
    } else {
        trimmed
    }
}

impl CommandAlias {
    /// Validate fields only. Duplicate names across aliases are checked by
    /// [`validate_command_aliases`].
    pub fn validate(&self) -> Result<(), String> {
        let name = self.name.trim();
        if name.is_empty() {
            return Err("请填写别名".into());
        }
        if name.chars().count() > MAX_NAME {
            return Err(format!("别名不能超过 {MAX_NAME} 个字符"));
        }
        let mut chars = name.chars();
        let first_ok = chars
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic() || c == '_');
        if !first_ok || !chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-')) {
            return Err("别名只能包含字母、数字、_ . -，且以字母或下划线开头".into());
        }
        if RESERVED.iter().any(|word| word.eq_ignore_ascii_case(name)) {
            return Err(format!("「{name}」是 Shell 保留字，不能用作别名"));
        }
        Self::validate_expansion(&self.expansion, &self.shells)?;
        if command_key(&self.expansion) == name {
            return Err("展开内容不能与别名相同".into());
        }
        match self.scope {
            ResourceScope::Global => {}
            ResourceScope::Group if self.server_group.trim().is_empty() => {
                return Err("请选择所属服务器分组".into());
            }
            ResourceScope::Private if self.connection_id.trim().is_empty() => {
                return Err("请选择所属服务器".into());
            }
            _ => {}
        }
        Ok(())
    }

    /// Validate an expansion before a name is chosen, e.g. when importing
    /// a command from history. Keep these checks identical to the editor's.
    pub fn validate_expansion(expansion: &str, shells: &[String]) -> Result<(), String> {
        let expansion = command_key(expansion);
        if expansion.trim().is_empty() {
            return Err("展开内容不能为空".into());
        }
        if expansion.chars().count() > MAX_EXPANSION {
            return Err(format!("展开内容不能超过 {MAX_EXPANSION} 个字符"));
        }
        if expansion.chars().any(char::is_control) {
            return Err("展开内容不能包含换行或其他控制字符".into());
        }
        if shells.is_empty() {
            return Err("请至少选择一种适用的 Shell".into());
        }
        for (index, shell) in shells.iter().enumerate() {
            if !shell_supported(shell) {
                return Err("不支持的 Shell 类型".into());
            }
            if shells[..index].contains(shell) {
                return Err("适用的 Shell 不能重复".into());
            }
            if shell == "powershell" && (expansion.contains('{') || expansion.contains('}')) {
                return Err("PowerShell 展开内容暂不支持 { }".into());
            }
            if shell == "cmd" && expansion.contains(['&', '|', '<', '>', '^', '%', '$']) {
                return Err("cmd 展开内容不能包含 & | < > ^ % $".into());
            }
        }
        Ok(())
    }
}

/// Normalize whitespace around user-editable fields.
pub fn normalize_alias(alias: &mut CommandAlias) {
    alias.name = alias.name.trim().to_owned();
    alias.expansion = command_key(&alias.expansion).to_owned();
    alias.description = alias.description.trim().to_owned();
    alias.connection_id = alias.connection_id.trim().to_owned();
    alias.server_group = alias.server_group.trim().to_owned();
    match alias.scope {
        ResourceScope::Global => {
            alias.connection_id.clear();
            alias.server_group.clear();
        }
        ResourceScope::Group => alias.connection_id.clear(),
        ResourceScope::Private => alias.server_group.clear(),
    }
    if alias.shells.iter().any(|s| s.trim() != s) {
        alias.shells = alias.shells.iter().map(|s| s.trim().to_owned()).collect();
    }
}

/// Filter aliases applicable to a terminal context and order them by precedence:
/// `Private > Group > Global`, so `alias_injection` / `alias_sync_injection`
/// automatically lets narrower scopes override broader scopes on name collision.
pub fn effective_aliases(
    aliases: &[CommandAlias],
    connection_id: Option<&str>,
    server_group: Option<&str>,
) -> Vec<CommandAlias> {
    let mut matched: Vec<&CommandAlias> = aliases
        .iter()
        .filter(|alias| alias.matches_context(connection_id, server_group))
        .collect();
    matched.sort_by_key(|alias| alias.scope.priority());
    matched.into_iter().cloned().collect()
}

/// Validate every alias and reject duplicate names inside the same scope and shell.
/// Disabled aliases neither inject nor reserve a name.
pub fn validate_command_aliases(aliases: &[CommandAlias]) -> Result<(), String> {
    let mut seen: Vec<(u8, String, String, String)> = Vec::new();
    for alias in aliases {
        alias.validate()?;
        if alias.description.chars().count() > MAX_DESCRIPTION {
            return Err(format!("说明不能超过 {MAX_DESCRIPTION} 个字符"));
        }
        if !alias.enabled {
            continue;
        }
        let scope_target = match alias.scope {
            ResourceScope::Global => String::new(),
            ResourceScope::Group => alias.server_group.trim().to_ascii_lowercase(),
            ResourceScope::Private => alias.connection_id.trim().to_owned(),
        };
        let scope_kind = alias.scope.priority();
        let key = alias.name.trim().to_ascii_lowercase();
        for shell in &alias.shells {
            if seen
                .iter()
                .any(|(sk, st, s, n)| *sk == scope_kind && st == &scope_target && s == shell && n == &key)
            {
                return Err(format!(
                    "{} 下已存在同名别名 {}",
                    shell_label(shell),
                    alias.name.trim()
                ));
            }
            seen.push((scope_kind, scope_target.clone(), shell.clone(), key.clone()));
        }
    }
    Ok(())
}

impl CommandState {
    pub fn validate_aliases(&self) -> Result<(), String> {
        validate_command_aliases(&self.aliases)
    }
}

fn selected<'a>(aliases: &'a [CommandAlias], shell: &str) -> Vec<&'a CommandAlias> {
    let mut seen: Vec<String> = Vec::new();
    aliases
        .iter()
        .filter(|alias| alias.enabled && alias.shells.iter().any(|s| s == shell))
        .filter(|alias| alias.validate().is_ok())
        .filter(|alias| {
            let key = alias.name.trim().to_ascii_lowercase();
            if seen.contains(&key) {
                false
            } else {
                seen.push(key);
                true
            }
        })
        .collect()
}

fn posix_guard(name: &str, quote: &str) -> String {
    format!(
        "if type {name} >/dev/null 2>&1; then echo {ALIAS_CONFLICT_MARKER} {name}; else alias {name}={quote}; fi"
    )
}

fn powershell_guard(name: &str, expansion: &str) -> String {
    format!(
        "if (Get-Command '{name}' -ErrorAction SilentlyContinue) {{ Write-Output '{ALIAS_CONFLICT_MARKER} {name}' }} else {{ function global:{name} {{ {expansion} @args }} }}"
    )
}

fn cmd_guard(name: &str, expansion: &str) -> String {
    format!(
        "doskey /macros | findstr /b /c:\"{name}=\" >nul && echo {ALIAS_CONFLICT_MARKER} {name} || doskey {name}={expansion} $*"
    )
}

/// Build the one-line shell command that declares enabled aliases for `shell`.
/// Existing definitions are never overwritten; they report a conflict marker
/// instead so the client can show a conflict for this session.
/// Returns `None` when nothing applies or the shell family is unsupported.
pub fn alias_injection(aliases: &[CommandAlias], shell: &str) -> Option<AliasInjection> {
    alias_sync_injection(aliases, shell, &[])
}

/// Build a line that reconciles the shell with the current alias list:
/// newly added aliases keep the "do not override existing definitions" guard,
/// aliases injected earlier are overwritten directly on edit, and aliases that
/// were removed or disabled are undefined. `applied` holds names this client
/// previously injected into the session.
pub fn alias_sync_injection(
    aliases: &[CommandAlias],
    shell: &str,
    applied: &[String],
) -> Option<AliasInjection> {
    if !shell_supported(shell) {
        return None;
    }
    let items = selected(aliases, shell);
    let desired: Vec<String> = items.iter().map(|a| a.name.trim().to_owned()).collect();
    // On POSIX, managing "ll" does not give us ownership of "LL".
    let same_name = |a: &str, b: &str| {
        if shell == "posix" {
            a == b
        } else {
            a.eq_ignore_ascii_case(b)
        }
    };
    let was_applied = |name: &str| applied.iter().any(|old| same_name(old, name));
    let stale: Vec<&str> = applied
        .iter()
        .map(String::as_str)
        .filter(|name| !desired.iter().any(|new| same_name(new, name)))
        .collect();
    let mut parts: Vec<String> = Vec::new();
    match shell {
        "posix" => {
            for name in &stale {
                parts.push(format!("unalias {name} 2>/dev/null"));
            }
            for alias in &items {
                let name = alias.name.trim();
                let quote = posix_quote(command_key(&alias.expansion));
                if was_applied(name) {
                    parts.push(format!("alias {name}={quote}"));
                } else {
                    parts.push(posix_guard(name, &quote));
                }
            }
            if parts.is_empty() {
                return None;
            }
            Some(AliasInjection {
                line: format!(" {}", parts.join("; ")),
                count: items.len(),
                names: desired,
            })
        }
        "powershell" => {
            for name in &stale {
                parts.push(format!(
                    "Remove-Item function:global:{name} -ErrorAction SilentlyContinue"
                ));
            }
            for alias in &items {
                let name = alias.name.trim();
                let expansion = command_key(&alias.expansion);
                if was_applied(name) {
                    parts.push(format!("function global:{name} {{ {expansion} @args }}"));
                } else {
                    parts.push(powershell_guard(name, expansion));
                }
            }
            if parts.is_empty() {
                return None;
            }
            Some(AliasInjection {
                line: parts.join("; "),
                count: items.len(),
                names: desired,
            })
        }
        "cmd" => {
            for name in &stale {
                parts.push(format!("doskey {name}="));
            }
            for alias in &items {
                let name = alias.name.trim();
                let expansion = command_key(&alias.expansion);
                if was_applied(name) {
                    parts.push(format!("doskey {name}={expansion} $*"));
                } else {
                    parts.push(cmd_guard(name, expansion));
                }
            }
            if parts.is_empty() {
                return None;
            }
            Some(AliasInjection {
                line: parts.join(" & "),
                count: items.len(),
                names: desired,
            })
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn alias(name: &str, expansion: &str, shells: &[&str]) -> CommandAlias {
        CommandAlias {
            id: "a1".into(),
            name: name.into(),
            expansion: expansion.into(),
            shells: shells.iter().map(|s| (*s).into()).collect(),
            enabled: true,
            ..Default::default()
        }
    }

    #[test]
    fn accepts_common_aliases_and_serializes_camel_case() {
        let item = CommandAlias {
            id: "a1".into(),
            name: "ll".into(),
            expansion: "ls -l".into(),
            description: "详细列表".into(),
            shells: vec!["posix".into()],
            scope: ResourceScope::Global,
            connection_id: String::new(),
            server_group: String::new(),
            enabled: true,
        };
        assert_eq!(item.validate(), Ok(()));
        let value = serde_json::to_value(&item).unwrap();
        assert_eq!(value["shells"][0], "posix");
        assert_eq!(value["expansion"], "ls -l");
        let back: CommandAlias = serde_json::from_value(value).unwrap();
        assert_eq!(back, item);
        // An empty alias JSON falls back to the defaults.
        let default: CommandAlias = serde_json::from_str("{}").unwrap();
        assert_eq!(default.shells, vec!["posix".to_string()]);
        assert_eq!(default.scope, ResourceScope::Global);
        assert!(default.enabled);
    }

    #[test]
    fn scoped_aliases_allow_cross_scope_names_and_prioritize_private_over_group_over_global() {
        let global = CommandAlias {
            id: "g".into(),
            name: "logs".into(),
            expansion: "tail -f /var/log/syslog".into(),
            scope: ResourceScope::Global,
            ..Default::default()
        };
        let group_a = CommandAlias {
            id: "ga".into(),
            name: "logs".into(),
            expansion: "tail -f /app/dsc.log".into(),
            scope: ResourceScope::Group,
            server_group: "dsc".into(),
            ..Default::default()
        };
        let group_b = CommandAlias {
            id: "gb".into(),
            name: "logs".into(),
            expansion: "tail -f /app/pay.log".into(),
            scope: ResourceScope::Group,
            server_group: "pay".into(),
            ..Default::default()
        };
        let private = CommandAlias {
            id: "p".into(),
            name: "logs".into(),
            expansion: "tail -f /app/node1.log".into(),
            scope: ResourceScope::Private,
            connection_id: "srv-1".into(),
            ..Default::default()
        };
        let all = vec![global.clone(), group_a.clone(), group_b.clone(), private.clone()];
        assert_eq!(validate_command_aliases(&all), Ok(()));

        // Duplicate inside the same group & shell is still rejected.
        let mut dup = all.clone();
        dup.push(CommandAlias {
            id: "ga2".into(),
            name: "logs".into(),
            expansion: "echo other".into(),
            scope: ResourceScope::Group,
            server_group: "DSC".into(),
            ..Default::default()
        });
        assert!(validate_command_aliases(&dup).is_err());

        // srv-1 in dsc gets private > group > global.
        let eff_srv1 = effective_aliases(&all, Some("srv-1"), Some("dsc"));
        let inj_srv1 = alias_injection(&eff_srv1, "posix").unwrap();
        assert!(inj_srv1.line.contains("/app/node1.log"));
        assert!(!inj_srv1.line.contains("/app/dsc.log"));

        // srv-2 in dsc gets group > global.
        let eff_srv2 = effective_aliases(&all, Some("srv-2"), Some("dsc"));
        let inj_srv2 = alias_injection(&eff_srv2, "posix").unwrap();
        assert!(inj_srv2.line.contains("/app/dsc.log"));
        assert!(!inj_srv2.line.contains("syslog"));

        // Local terminal gets global only.
        let eff_local = effective_aliases(&all, None, None);
        let inj_local = alias_injection(&eff_local, "posix").unwrap();
        assert!(inj_local.line.contains("syslog"));
    }

    #[test]
    fn rejects_invalid_names_expansions_and_shell_rules() {
        for name in ["", "1ll", "l l", "ll;rm", "if", "Function", &"a".repeat(33)] {
            assert!(
                alias(name, "ls -l", &["posix"]).validate().is_err(),
                "{name}"
            );
        }
        for expansion in ["", "ll", "ls\n-l", "ls\t-l", &"x".repeat(513)] {
            assert!(
                alias("ll", expansion, &["posix"]).validate().is_err(),
                "{expansion:?}"
            );
        }
        assert!(
            alias("ll", "if ($true) { 1 }", &["powershell"])
                .validate()
                .is_err()
        );
        for expansion in [
            "dir & whoami",
            "dir | more",
            "dir > out",
            "echo %PATH%",
            "echo $x",
        ] {
            assert!(
                alias("ll", expansion, &["cmd"]).validate().is_err(),
                "{expansion}"
            );
        }
        assert!(alias("ll", "ls -l", &[]).validate().is_err());
        assert!(alias("ll", "ls -l", &["fish"]).validate().is_err());
        assert!(
            alias("ll", "ls -l", &["posix", "posix"])
                .validate()
                .is_err()
        );
        // Single quotes are legal in POSIX expansions and escaped at injection.
        assert!(alias("ll", "echo 'hi'", &["posix"]).validate().is_ok());
    }

    #[test]
    fn expansion_preflight_matches_config_and_preserves_escaped_spaces() {
        let posix = ["posix".to_string()];
        let preflight = CommandAlias::validate_expansion;
        assert_eq!(preflight(&"字".repeat(512), &posix), Ok(()));
        for invalid in ["  ", "\tfoo", "ls\r", "ls\n", &"字".repeat(513)] {
            assert!(preflight(invalid, &posix).is_err());
            let mut item = alias("x", invalid, &["posix"]);
            normalize_alias(&mut item);
            assert!(item.validate().is_err());
        }
        assert!(preflight("dir | more", &["cmd".into()]).is_err());
        assert!(preflight("{ pwd }", &["posix".into(), "powershell".into()]).is_err());
        for (shell, expansion) in [("posix", "cd dir\\ "), ("powershell", "cd dir` ")] {
            let mut item = alias("x", expansion, &[shell]);
            normalize_alias(&mut item);
            assert_eq!(item.expansion, expansion);
            let aliases = [item];
            let first = alias_injection(&aliases, shell).unwrap();
            let edit = alias_sync_injection(&aliases, shell, &["x".into()]).unwrap();
            assert!(first.line.contains(expansion));
            assert!(edit.line.contains(expansion));
        }
    }

    #[test]
    fn duplicate_names_are_rejected_per_shell_but_allowed_across_shells() {
        let mut posix = alias("ll", "ls -l", &["posix"]);
        posix.id = "a1".into();
        let mut powershell = alias("LL", "Get-ChildItem", &["powershell"]);
        powershell.id = "a2".into();
        assert_eq!(
            validate_command_aliases(&[posix.clone(), powershell.clone()]),
            Ok(())
        );

        let mut duplicate = alias("ll", "ls -la", &["posix"]);
        duplicate.id = "a3".into();
        let err = validate_command_aliases(&[posix.clone(), duplicate.clone()]).unwrap_err();
        assert!(err.contains("Bash/Zsh") && err.contains("ll"), "{err}");

        // Disabled entries neither inject nor reserve a name.
        duplicate.enabled = false;
        assert_eq!(validate_command_aliases(&[posix, duplicate]), Ok(()));
    }

    #[test]
    fn builds_per_shell_scripts_and_escapes_posix_quotes() {
        let aliases = [
            alias("ll", "ls -l", &["posix"]),
            alias("gs", "git status -sb", &["posix", "powershell"]),
            alias("ll", "Get-ChildItem", &["powershell"]),
            alias("ll", "dir /a", &["cmd"]),
            alias("quote", "echo 'hi'", &["posix"]),
            alias("off", "ls", &["posix"]),
        ];
        let mut aliases = aliases.to_vec();
        aliases[5].enabled = false;

        let posix = alias_injection(&aliases, "posix").unwrap();
        assert_eq!(posix.count, 3);
        assert!(posix.line.starts_with(
            " if type ll >/dev/null 2>&1; then echo __KUN_ALIAS_EXISTS__ ll; else alias ll='ls -l'; fi;"
        ));
        assert!(
            posix
                .line
                .contains("then echo __KUN_ALIAS_EXISTS__ gs; else alias gs='git status -sb'; fi")
        );
        assert!(
            posix
                .line
                .contains("else alias quote='echo '\\''hi'\\'''; fi")
        );
        assert!(!posix.line.contains("Get-ChildItem") && !posix.line.contains("off="));
        assert!(!posix.line.contains('\n'));

        let powershell = alias_injection(&aliases, "powershell").unwrap();
        assert_eq!(powershell.count, 2);
        assert!(powershell.line.contains(
            "if (Get-Command 'll' -ErrorAction SilentlyContinue) { Write-Output '__KUN_ALIAS_EXISTS__ ll' } else { function global:ll { Get-ChildItem @args } }"
        ));
        assert!(powershell.line.contains(
            "Write-Output '__KUN_ALIAS_EXISTS__ gs' } else { function global:gs { git status -sb @args } }"
        ));

        let cmd = alias_injection(&aliases, "cmd").unwrap();
        assert_eq!(cmd.count, 1);
        assert_eq!(
            cmd.line,
            "doskey /macros | findstr /b /c:\"ll=\" >nul && echo __KUN_ALIAS_EXISTS__ ll || doskey ll=dir /a $*"
        );

        assert!(alias_injection(&aliases, "fish").is_none());
        assert!(alias_injection(&aliases[..0], "posix").is_none());
    }

    #[test]
    fn sync_script_guards_new_names_overwrites_applied_ones_and_removes_stale() {
        let mut aliases = vec![
            alias("ll", "ls -la", &["posix"]),
            alias("gs", "git status -sb", &["posix"]),
            alias("ll", "Get-ChildItem -Force", &["powershell"]),
            alias("dir", "dir /a", &["cmd"]),
        ];
        aliases[1].enabled = false;

        // First sync defines only new names with the existing-definition guard.
        let first = alias_sync_injection(&aliases, "posix", &[]).unwrap();
        assert_eq!(first.count, 1);
        assert_eq!(first.names, vec!["ll".to_string()]);
        assert_eq!(
            first.line,
            " if type ll >/dev/null 2>&1; then echo __KUN_ALIAS_EXISTS__ ll; else alias ll='ls -la'; fi"
        );

        // Editing an alias defined earlier writes it directly; removing a
        // previously applied alias runs unalias.
        let applied = vec!["ll".to_string(), "gs".to_string()];
        let second = alias_sync_injection(&aliases, "posix", &applied).unwrap();
        assert_eq!(second.line, " unalias gs 2>/dev/null; alias ll='ls -la'");
        assert_eq!(second.names, vec!["ll".to_string()]);

        let renamed = alias_sync_injection(&aliases, "posix", &["LL".into()]).unwrap();
        assert!(
            renamed
                .line
                .starts_with(" unalias LL 2>/dev/null; if type ll ")
        );

        let powershell = alias_sync_injection(&aliases, "powershell", &["ll".into()]).unwrap();
        assert_eq!(
            powershell.line,
            "function global:ll { Get-ChildItem -Force @args }"
        );
        assert_eq!(
            alias_sync_injection(&[aliases[2].clone()], "powershell", &[])
                .unwrap()
                .line,
            "if (Get-Command 'll' -ErrorAction SilentlyContinue) { Write-Output '__KUN_ALIAS_EXISTS__ ll' } else { function global:ll { Get-ChildItem -Force @args } }"
        );

        let cmd = alias_sync_injection(&aliases, "cmd", &["old".into()]).unwrap();
        assert_eq!(
            cmd.line,
            "doskey old= & doskey /macros | findstr /b /c:\"dir=\" >nul && echo __KUN_ALIAS_EXISTS__ dir || doskey dir=dir /a $*"
        );

        // Removing everything leaves only the cleanup command.
        let removed = alias_sync_injection(&[], "posix", &["ll".into(), "gs".into()]).unwrap();
        assert_eq!(removed.count, 0);
        assert_eq!(
            removed.line,
            " unalias ll 2>/dev/null; unalias gs 2>/dev/null"
        );
        assert!(alias_sync_injection(&[], "posix", &[]).is_none());
    }

    #[test]
    fn command_state_without_aliases_still_parses() {
        let state: CommandState = serde_json::from_str(r#"{"groups":[],"commands":[]}"#).unwrap();
        assert!(state.aliases.is_empty());
        let mut state = state;
        state.aliases.push(alias("ll", "ls -l", &["posix"]));
        assert_eq!(state.validate_aliases(), Ok(()));
        let encoded = serde_json::to_string(&state).unwrap();
        assert!(encoded.contains("\"aliases\""));
        let empty = serde_json::to_string(&CommandState::default()).unwrap();
        assert!(!empty.contains("aliases"));
    }
}
