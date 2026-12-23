mod aliases;
mod mcp;
#[cfg(test)]
mod scroll_tests;
mod steps;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::ButtonVariants;
use gpui_kit::component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::component::menu::{DropdownMenu, PopupMenuItem};
use gpui_kit::component::{Disableable, Icon, Sizable, WindowExt};
use gpui_kit::{
    AnyElement, App, AppContext, ClickEvent, ClipboardItem, Context, Entity, FontWeight,
    KeyDownEvent, SharedString, Window, div, prelude::*, px,
};
use kun_proto::{
    ALIAS_SHELLS, CommandState, CustomCommand, ResourceScope, shell_label, shell_supported,
};
use std::collections::HashMap;
use uuid::Uuid;

#[cfg(test)]
use self::steps::su_template;
use self::steps::{StepDraft, SwitchDraft};
use super::{KunTheme, PanelScroll, TerminalWorkspace};
use crate::feedback::{FormError, Timed};
use crate::i18n::tr;
use crate::persistence::DesktopRuntime;
use crate::terminal_view::{TerminalSessionStatus, resolve_switch};
use crate::views::controls::{
    action_button, compact_button, enter_panel, icon_button, icon_tile, micro_button,
    notice_notification, small_icon_button, toggle_button,
};

type BuiltinEntry = (&'static str, &'static str, &'static str);

const BUILTIN_LINUX: &[BuiltinEntry] = &[
    ("pwd", "当前目录", "pwd"),
    ("ls_home", "主目录文件", "ls -la ~"),
    ("system", "系统与内核信息", "uname -a && uptime"),
    ("disk_usage", "磁盘空间占用", "df -h"),
    ("memory", "内存使用概览", "free -h"),
    ("net_ports", "监听端口列表", "ss -tlnp"),
    ("processes", "进程资源使用", "ps aux | head -n 11"),
    (
        "journal_tail",
        "系统日志",
        "journalctl -xe --no-pager | tail -80",
    ),
    (
        "nginx_status",
        "Nginx 状态",
        "systemctl status nginx --no-pager",
    ),
    (
        "git_status",
        "Git 状态与近期提交",
        "git status -sb && git log --oneline -n 5",
    ),
];

const BUILTIN_MACOS: &[BuiltinEntry] = &[
    ("pwd", "当前目录", "pwd"),
    ("ls_home", "主目录文件", "ls -la ~"),
    ("system", "系统与内核信息", "uname -a && uptime"),
    ("disk_usage", "磁盘空间占用", "df -h"),
    ("memory", "内存使用概览", "vm_stat | head -n 12"),
    ("net_ports", "监听端口列表", "lsof -nP -iTCP -sTCP:LISTEN"),
    ("processes", "进程资源使用", "ps aux | head -n 11"),
    (
        "git_status",
        "Git 状态与近期提交",
        "git status -sb && git log --oneline -n 5",
    ),
];

const BUILTIN_POWERSHELL: &[BuiltinEntry] = &[
    ("pwd", "当前目录", "Get-Location"),
    ("ls_home", "主目录文件", "Get-ChildItem -Force ~"),
    (
        "system",
        "系统与内核信息",
        "Get-CimInstance Win32_OperatingSystem | Select-Object Caption, Version, LastBootUpTime",
    ),
    (
        "disk_usage",
        "磁盘空间占用",
        "Get-PSDrive -PSProvider FileSystem",
    ),
    (
        "memory",
        "内存使用概览",
        "Get-CimInstance Win32_OperatingSystem | Select-Object TotalVisibleMemorySize, FreePhysicalMemory",
    ),
    (
        "net_ports",
        "监听端口列表",
        "Get-NetTCPConnection -State Listen | Select-Object LocalAddress, LocalPort, OwningProcess",
    ),
    (
        "processes",
        "进程资源使用",
        "Get-Process | Sort-Object CPU -Descending | Select-Object -First 10 Name, Id, CPU",
    ),
    (
        "git_status",
        "Git 状态与近期提交",
        "git status -sb; git log --oneline -n 5",
    ),
];

const BUILTIN_CMD: &[BuiltinEntry] = &[
    ("pwd", "当前目录", "cd"),
    ("ls_home", "主目录文件", "dir /a %USERPROFILE%"),
    (
        "system",
        "系统与内核信息",
        "systeminfo | findstr /B /C:\"OS Name\" /C:\"OS Version\"",
    ),
    (
        "disk_usage",
        "磁盘空间占用",
        "wmic logicaldisk get caption,freespace,size",
    ),
    (
        "net_ports",
        "监听端口列表",
        "netstat -ano | findstr LISTENING",
    ),
    ("processes", "进程资源使用", "tasklist"),
    (
        "git_status",
        "Git 状态与近期提交",
        "git status -sb && git log --oneline -n 5",
    ),
];

pub(super) fn builtin_commands(
    shell_family: &str,
    shell_os: &str,
    is_ssh: bool,
) -> (&'static str, &'static [BuiltinEntry]) {
    match shell_family {
        "powershell" => ("PowerShell", BUILTIN_POWERSHELL),
        "cmd" => ("cmd", BUILTIN_CMD),
        _ => {
            let is_macos =
                shell_os == "macos" || (!is_ssh && shell_os.is_empty() && cfg!(target_os = "macos"));
            if is_macos {
                ("Bash/Zsh · macOS", BUILTIN_MACOS)
            } else {
                ("Bash/Zsh · Linux", BUILTIN_LINUX)
            }
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct CommandContext {
    pub(super) connection_id: Option<String>,
    pub(super) server_name: Option<String>,
    pub(super) server_group: Option<String>,
    pub(super) shell_family: String,
    pub(super) shell_os: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum PendingDelete {
    Command(String),
    Alias(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum PanelTab {
    Commands,
    Aliases,
}

pub(super) struct CommandPanel {
    state: CommandState,
    scroll: PanelScroll,
    search: Entity<InputState>,
    draft: Option<Draft>,
    alias_draft: Option<aliases::AliasDraft>,
    show_all_commands: bool,
    show_all_aliases: bool,
    tab: PanelTab,
    pending_delete: Option<PendingDelete>,
    error: Option<FormError>,
}

struct Draft {
    title: Entity<InputState>,
    command: Option<CommandDraft>,
}

impl Draft {
    fn refresh_title_hint(&self, window: &mut Window, cx: &mut App) {
        let hint = match self.command.as_ref().map(|cmd| cmd.mode) {
            Some(CommandMode::SwitchUser) => "命令名称（留空时按目标用户命名）",
            _ => "命令名称",
        };
        self.title.update(cx, |input, cx| {
            input.set_placeholder(tr(hint), window, cx);
        });
    }

    fn title(&self, cx: &App) -> String {
        let title = self.title.read(cx).value();
        if title.trim().is_empty()
            && let Some(cmd) = &self.command
            && cmd.mode == CommandMode::SwitchUser
        {
            return cmd.switch.default_title(cx);
        }
        title.trim().to_owned()
    }
}

fn history_command_name(command: &str) -> String {
    // Keep arguments and directory names out of labels and accessibility text.
    let executable = command
        .split_whitespace()
        .next()
        .and_then(|word| word.rsplit(['/', '\\']).next())
        .unwrap_or_default();
    let mut name: String = executable.chars().take(24).collect();
    if executable.chars().count() > 24 {
        name.push('…');
    }
    if name.is_empty() {
        if crate::i18n::english() {
            "History command".into()
        } else {
            "历史命令".into()
        }
    } else {
        name
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CommandMode {
    Plain,
    Interactive,
    SwitchUser,
}

struct CommandDraft {
    id: String,
    from_history: bool,
    description: Entity<InputState>,
    scope: ResourceScope,
    connection_id: String,
    server_group: String,
    shells: Vec<String>,
    mode: CommandMode,
    // Each mode keeps its own inputs. Only the selected mode is serialized.
    body: Entity<TextareaState>,
    steps: Vec<StepDraft>,
    switch: SwitchDraft,
    scroll: PanelScroll,
}

impl CommandDraft {
    fn read(&self, title: &str, cx: &App) -> Result<CustomCommand, &'static str> {
        match self.scope {
            ResourceScope::Private if self.connection_id.trim().is_empty() => {
                return Err("请选择所属服务器。");
            }
            ResourceScope::Group if self.server_group.trim().is_empty() => {
                return Err("请选择所属服务器分组。");
            }
            _ => {}
        }
        let (command, steps, switch_user, shells) = match self.mode {
            CommandMode::SwitchUser => (
                String::new(),
                Vec::new(),
                Some(self.switch.read(cx)?),
                Vec::new(),
            ),
            CommandMode::Interactive => {
                if self.shells.is_empty() {
                    return Err("请至少选择一种适用的 Shell");
                }
                let steps = self
                    .steps
                    .iter()
                    .enumerate()
                    .map(|(index, step)| {
                        step.read(index, cx).inspect_err(|_| {
                            self.scroll.request(step.id.clone());
                        })
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                (String::new(), steps, None, self.ordered_shells())
            }
            CommandMode::Plain => {
                if self.shells.is_empty() {
                    return Err("请至少选择一种适用的 Shell");
                }
                (
                    self.body.read(cx).value().to_string(),
                    Vec::new(),
                    None,
                    self.ordered_shells(),
                )
            }
        };
        if command.trim().is_empty() && steps.is_empty() && switch_user.is_none() {
            return Err("请填写名称和命令内容。");
        }
        Ok(CustomCommand {
            id: self.id.clone(),
            name: title.to_owned(),
            title: title.to_owned(),
            description: self.description.read(cx).value().trim().to_owned(),
            command,
            scope: self.scope,
            connection_id: if self.scope == ResourceScope::Private {
                self.connection_id.trim().to_owned()
            } else {
                String::new()
            },
            server_group: if self.scope == ResourceScope::Group {
                self.server_group.trim().to_owned()
            } else {
                String::new()
            },
            shells,
            steps,
            switch_user,
            ..Default::default()
        })
    }

    fn ordered_shells(&self) -> Vec<String> {
        ALIAS_SHELLS
            .iter()
            .filter(|shell| self.shells.iter().any(|s| s == *shell))
            .map(|shell| (*shell).to_owned())
            .collect()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct CommandItem {
    id: String,
    title: String,
    command: String,
    description: String,
    builtin: bool,
    interactive: bool,
    switch_user: bool,
    shells: Vec<String>,
    applies_here: bool,
    mcp_allowed: bool,
    mcp_eligible: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum SectionKind {
    Private(String),
    Group(String),
    Global,
    Builtin,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct CommandGroupView {
    key: String,
    kind: SectionKind,
    title: String,
    items: Vec<CommandItem>,
    total_count: usize,
}

fn command_applies_to_shell(command: &CustomCommand, family: &str) -> bool {
    if family.is_empty() {
        return true;
    }
    if resolve_switch(command).is_some() {
        return family == "posix";
    }
    command.applies_to_shell(family)
}

fn build_command_groups(
    state: &CommandState,
    ctx: &CommandContext,
    server_names: &HashMap<String, String>,
    show_all: bool,
    query: &str,
) -> (Vec<CommandGroupView>, usize) {
    let (builtin_badge, builtin_entries) = builtin_commands(
        &ctx.shell_family,
        &ctx.shell_os,
        ctx.connection_id.is_some(),
    );
    let builtins: Vec<CommandItem> = builtin_entries
        .iter()
        .filter(|(id, _, _)| {
            !state
                .hidden_builtin_commands
                .iter()
                .any(|hidden| hidden == id)
        })
        .map(|(id, label, body)| CommandItem {
            id: (*id).into(),
            title: crate::i18n::tr(label).into(),
            command: (*body).into(),
            description: String::new(),
            builtin: true,
            interactive: false,
            switch_user: false,
            shells: Vec::new(),
            applies_here: true,
            mcp_allowed: false,
            mcp_eligible: false,
        })
        .collect();

    let mut groups: Vec<CommandGroupView> = Vec::new();
    if let Some(conn_id) = ctx.connection_id.as_ref() {
        let name = ctx
            .server_name
            .as_deref()
            .filter(|s| !s.is_empty())
            .or_else(|| server_names.get(conn_id).map(String::as_str))
            .unwrap_or(conn_id.as_str());
        groups.push(CommandGroupView {
            key: "scope-private".into(),
            kind: SectionKind::Private(conn_id.clone()),
            title: format!("{} · {name}", crate::i18n::tr("当前服务器")),
            items: Vec::new(),
            total_count: 0,
        });
    }
    if let Some(group) = ctx.server_group.as_ref().filter(|g| !g.trim().is_empty()) {
        groups.push(CommandGroupView {
            key: "scope-group".into(),
            kind: SectionKind::Group(group.clone()),
            title: format!("{} · {group}", crate::i18n::tr("分组共享")),
            items: Vec::new(),
            total_count: 0,
        });
    }
    groups.push(CommandGroupView {
        key: "scope-global".into(),
        kind: SectionKind::Global,
        title: crate::i18n::tr("全局命令").into(),
        items: Vec::new(),
        total_count: 0,
    });
    let builtin_index = groups.len();
    groups.push(CommandGroupView {
        key: "builtin".into(),
        kind: SectionKind::Builtin,
        title: format!("{} · {builtin_badge}", crate::i18n::tr("内置命令")),
        items: builtins,
        total_count: 0,
    });
    let _ = builtin_index;

    let mut hidden_count = 0usize;
    for command in state
        .commands
        .iter()
        .filter(|cmd| !cmd.command.is_empty() || !cmd.steps.is_empty() || cmd.switch_user.is_some())
    {
        let matches_scope = command.matches_context(
            ctx.connection_id.as_deref(),
            ctx.server_group.as_deref(),
        );
        let matches_shell = command_applies_to_shell(command, &ctx.shell_family);
        let applies_here = matches_scope && matches_shell;
        if !applies_here {
            hidden_count += 1;
            if !show_all {
                continue;
            }
        }
        let target_index = match command.scope {
            ResourceScope::Private => {
                if ctx.connection_id.as_deref() == Some(command.connection_id.as_str()) {
                    groups
                        .iter()
                        .position(|g| g.key == "scope-private")
                        .unwrap_or(0)
                } else {
                    let key = format!("scope-other-private-{}", command.connection_id);
                    if let Some(pos) = groups.iter().position(|g| g.key == key) {
                        pos
                    } else {
                        let name = server_names
                            .get(&command.connection_id)
                            .map(String::as_str)
                            .unwrap_or(command.connection_id.as_str());
                        groups.push(CommandGroupView {
                            key,
                            kind: SectionKind::Private(command.connection_id.clone()),
                            title: format!("{} · {name}", crate::i18n::tr("其他服务器")),
                            items: Vec::new(),
                            total_count: 0,
                        });
                        groups.len() - 1
                    }
                }
            }
            ResourceScope::Group => {
                if ctx
                    .server_group
                    .as_deref()
                    .is_some_and(|g| g.eq_ignore_ascii_case(command.server_group.trim()))
                {
                    groups
                        .iter()
                        .position(|g| g.key == "scope-group")
                        .unwrap_or(0)
                } else {
                    let grp = command.server_group.trim().to_owned();
                    let key = format!("scope-other-group-{}", grp.to_ascii_lowercase());
                    if let Some(pos) = groups.iter().position(|g| g.key == key) {
                        pos
                    } else {
                        groups.push(CommandGroupView {
                            key,
                            kind: SectionKind::Group(grp.clone()),
                            title: format!("{} · {grp}", crate::i18n::tr("其他分组")),
                            items: Vec::new(),
                            total_count: 0,
                        });
                        groups.len() - 1
                    }
                }
            }
            ResourceScope::Global => groups
                .iter()
                .position(|g| g.key == "scope-global")
                .unwrap_or(0),
        };
        let switch_plan = resolve_switch(command);
        let shells = if switch_plan.is_some() {
            vec!["posix".to_owned()]
        } else {
            command.shells.clone()
        };
        groups[target_index].items.push(CommandItem {
            id: command.id.clone(),
            title: if command.title.is_empty() {
                command.name.clone()
            } else {
                command.title.clone()
            },
            command: if let Some(plan) = &switch_plan {
                plan.display()
            } else if command.steps.is_empty() {
                command.command.clone()
            } else {
                command
                    .steps
                    .iter()
                    .map(|step| {
                        if step.secret {
                            "••••••"
                        } else {
                            step.send.as_str()
                        }
                    })
                    .collect::<Vec<_>>()
                    .join(" → ")
            },
            description: command.description.clone(),
            builtin: false,
            interactive: !command.steps.is_empty() || command.switch_user.is_some(),
            switch_user: switch_plan.is_some(),
            shells,
            applies_here,
            mcp_allowed: command.mcp_allowed,
            mcp_eligible: kun_core::mcp_command_eligible(command),
        });
    }
    for group in &mut groups {
        group.total_count = group.items.len();
    }
    if !query.is_empty() {
        for group in &mut groups {
            if !group.title.to_lowercase().contains(query) {
                group.items.retain(|item| {
                    [&item.title, &item.command, &item.description, &item.id]
                        .iter()
                        .any(|value| value.to_lowercase().contains(query))
                });
            }
        }
        groups
            .retain(|group| !group.items.is_empty() || group.title.to_lowercase().contains(query));
    }
    (groups, hidden_count)
}

fn hidden_commands_hint(count: usize) -> String {
    if crate::i18n::english() {
        format!(
            "{count} command{} for other scopes/shells hidden",
            if count == 1 { "" } else { "s" }
        )
    } else {
        format!("已隐藏其他范围/终端的 {count} 条命令")
    }
}

impl CommandPanel {
    pub(super) fn has_draft(&self) -> bool {
        self.draft.is_some() || self.alias_draft.is_some()
    }

    pub(super) fn new(
        state: CommandState,
        window: &mut Window,
        cx: &mut Context<TerminalWorkspace>,
    ) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx));
        crate::i18n::placeholder(&search, "搜索命令", window, cx);
        cx.observe_global_in::<crate::i18n::Language>(window, |ws, window, cx| {
            if let Some(draft) = &ws.command_panel.draft {
                draft.refresh_title_hint(window, cx);
            }
        })
        .detach();
        cx.subscribe(&search, |ws, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                ws.command_panel.dismiss_delete();
                cx.notify();
            }
        })
        .detach();
        Self {
            state,
            scroll: PanelScroll::default(),
            search,
            draft: None,
            alias_draft: None,
            show_all_commands: false,
            show_all_aliases: false,
            tab: PanelTab::Commands,
            pending_delete: None,
            error: None,
        }
    }

    pub(super) fn aliases(&self) -> &[kun_proto::CommandAlias] {
        &self.state.aliases
    }

    fn dismiss_delete(&mut self) {
        if self.pending_delete.take().is_some() {
            self.scroll.restore();
        }
    }

    fn command_draft_mut(&mut self) -> Option<&mut CommandDraft> {
        self.draft.as_mut()?.command.as_mut()
    }

    fn history_duplicate(&self, ctx: &CommandContext, cx: &App) -> Option<&str> {
        let draft = self.draft.as_ref()?.command.as_ref()?;
        if !draft.from_history || draft.mode != CommandMode::Plain {
            return None;
        }
        let value = draft.body.read(cx).value();
        let command = kun_proto::command_key(&value);
        if command.is_empty() {
            return None;
        }
        if let Some(existing) = self.state.commands.iter().find(|item| {
            item.steps.is_empty()
                && item.switch_user.is_none()
                && item.matches_context(ctx.connection_id.as_deref(), ctx.server_group.as_deref())
                && kun_proto::command_key(&item.command) == command
        }) {
            return Some(if existing.title.is_empty() {
                &existing.name
            } else {
                &existing.title
            });
        }
        let (_, builtins) = builtin_commands(
            &ctx.shell_family,
            &ctx.shell_os,
            ctx.connection_id.is_some(),
        );
        builtins.iter().find_map(|(id, label, body)| {
            (*body == command && !self.state.hidden_builtin_commands.iter().any(|s| s == id))
                .then(|| tr(label))
        })
    }
}

impl TerminalWorkspace {
    pub(super) fn pane_scope(
        &self,
        view: &crate::terminal_view::TerminalView,
        cx: &App,
    ) -> (Option<String>, Option<String>, Option<String>) {
        let Some(conn_id) = view.connection_id.clone().filter(|id| !id.is_empty()) else {
            return (None, None, None);
        };
        if let Some(runtime) = cx.try_global::<DesktopRuntime>() {
            let state = runtime.config.load_readonly().state;
            if let Some(conn) = state.connections.iter().find(|c| c.id == conn_id) {
                let name = if conn.name.trim().is_empty() {
                    conn.host.trim().to_owned()
                } else {
                    conn.name.trim().to_owned()
                };
                let group = (!conn.group.trim().is_empty()).then(|| conn.group.trim().to_owned());
                return (
                    Some(conn_id),
                    (!name.is_empty()).then_some(name),
                    group,
                );
            }
        }
        let fallback_name = self
            .recovery
            .session(&view.pane_id)
            .map(|s| {
                if s.name.trim().is_empty() {
                    s.host.trim().to_owned()
                } else {
                    s.name.trim().to_owned()
                }
            })
            .filter(|s| !s.is_empty());
        (Some(conn_id), fallback_name, None)
    }

    pub(super) fn command_context(&self, cx: &App) -> CommandContext {
        let Some(pane) = self.focused_pane_entity() else {
            return CommandContext::default();
        };
        let view = pane.read(cx);
        let (connection_id, server_name, server_group) = self.pane_scope(view, cx);
        CommandContext {
            connection_id,
            server_name,
            server_group,
            shell_family: view.shell_family().to_owned(),
            shell_os: view.shell_os.clone(),
        }
    }

    pub(super) fn server_catalog(&self, cx: &App) -> (Vec<String>, Vec<(String, String)>) {
        let Some(runtime) = cx.try_global::<DesktopRuntime>() else {
            return (Vec::new(), Vec::new());
        };
        let state = runtime.config.load_readonly().state;
        let mut groups = Vec::new();
        for g in state
            .connection_groups
            .iter()
            .map(String::as_str)
            .chain(state.connections.iter().map(|c| c.group.as_str()))
        {
            let trimmed = g.trim();
            if !trimmed.is_empty()
                && !groups
                    .iter()
                    .any(|existing: &String| existing.eq_ignore_ascii_case(trimmed))
            {
                groups.push(trimmed.to_owned());
            }
        }
        let servers = state
            .connections
            .iter()
            .filter(|c| !c.id.trim().is_empty())
            .map(|c| {
                let label = if c.name.trim().is_empty() {
                    c.host.trim().to_owned()
                } else {
                    c.name.trim().to_owned()
                };
                (c.id.clone(), label)
            })
            .collect();
        (groups, servers)
    }

    fn server_name_map(&self, cx: &App) -> HashMap<String, String> {
        let (_, servers) = self.server_catalog(cx);
        servers.into_iter().collect()
    }

    pub(super) fn effective_aliases_for_pane(
        &self,
        aliases: &[kun_proto::CommandAlias],
        view: &crate::terminal_view::TerminalView,
        cx: &App,
    ) -> Vec<kun_proto::CommandAlias> {
        let (conn_id, _, group) = self.pane_scope(view, cx);
        kun_proto::effective_aliases(aliases, conn_id.as_deref(), group.as_deref())
    }
    fn change_commands(
        &mut self,
        edit: impl FnOnce(&mut CommandState),
        cx: &mut Context<Self>,
    ) -> bool {
        match cx.global::<DesktopRuntime>().config.update_commands(edit) {
            Ok(state) => {
                self.command_panel.state = state;
                self.command_panel.error = None;
                cx.notify();
                true
            }
            Err(err) => {
                self.command_panel.error = Some(FormError::Operation(Timed::new(
                    err.to_string(),
                    cx,
                    |ws| ws.command_panel.error = None,
                )));
                if self.command_panel.draft.is_none() {
                    self.command_panel.scroll.request("error".into());
                }
                cx.notify();
                false
            }
        }
    }

    pub(super) fn new_command_from_history(
        &mut self,
        command: String,
        host: &str,
        host_count: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.set_drawer(Some(super::Drawer::Commands), window, cx);
        if self.command_panel.has_draft() {
            window.push_notification(
                crate::views::controls::warning_notification(tr("请先完成或取消当前编辑。"), cx),
                cx,
            );
            return;
        }
        let host = host.trim();
        let description = if host_count > 1 {
            if crate::i18n::english() {
                format!("From history on {host_count} hosts")
            } else {
                format!("来自 {host_count} 台主机的历史命令")
            }
        } else if host.is_empty() {
            if crate::i18n::english() {
                "From history".to_owned()
            } else {
                "来自历史命令".to_owned()
            }
        } else if crate::i18n::english() {
            format!("From history on {host}")
        } else {
            format!("来自 {host} 的历史命令")
        };
        let name = history_command_name(&command);
        let template = CustomCommand {
            name: name.clone(),
            title: name,
            description,
            command,
            ..Default::default()
        };
        self.command_panel.tab = PanelTab::Commands;
        self.open_command_draft(Some(template), None, window, cx);
        if let Some(draft) = self.command_panel.command_draft_mut() {
            draft.from_history = true;
        }
    }

    pub(super) fn new_switch_command(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.set_drawer(Some(super::Drawer::Commands), window, cx);
        // Never discard an unfinished edit when opening the shortcut from the status bar.
        if self.command_panel.has_draft() {
            window.push_notification(
                crate::views::controls::warning_notification(tr("请先完成或取消当前编辑。"), cx),
                cx,
            );
            return;
        }
        let ctx = self.command_context(cx);
        let preset = ctx.connection_id.map(SectionKind::Private);
        self.open_command_draft(Some(CustomCommand::default()), preset, window, cx);
        if let Some(draft) = self.command_panel.draft.as_mut()
            && let Some(command) = draft.command.as_mut()
        {
            command.mode = CommandMode::SwitchUser;
            draft.refresh_title_hint(window, cx);
        }
    }

    fn open_command_draft(
        &mut self,
        original: Option<CustomCommand>,
        preset_scope: Option<SectionKind>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.command_panel.dismiss_delete();
        let ctx = self.command_context(cx);
        let cmd = original.unwrap_or_default();
        let name = if cmd.title.is_empty() {
            cmd.name.clone()
        } else {
            cmd.title.clone()
        };
        let title = cx.new(|cx| InputState::new(window, cx).default_value(name));
        cx.subscribe_in(
            &title,
            window,
            move |_, _, event, _, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            },
        )
        .detach();
        let is_new = cmd.id.is_empty();
        let (scope, connection_id, server_group) = if let Some(preset) = preset_scope {
            match preset {
                SectionKind::Private(cid) => (ResourceScope::Private, cid, String::new()),
                SectionKind::Group(grp) => (ResourceScope::Group, String::new(), grp),
                SectionKind::Global | SectionKind::Builtin => {
                    (ResourceScope::Global, String::new(), String::new())
                }
            }
        } else if !is_new || cmd.scope != ResourceScope::Global {
            (
                cmd.scope,
                cmd.connection_id.clone(),
                cmd.server_group.clone(),
            )
        } else {
            (ResourceScope::Global, String::new(), String::new())
        };
        let shells = if !cmd.shells.is_empty() {
            cmd.shells.clone()
        } else if shell_supported(&ctx.shell_family) {
            vec![ctx.shell_family.clone()]
        } else {
            vec!["posix".into()]
        };
        let is_switch = resolve_switch(&cmd).is_some();
        let mode = if is_switch {
            CommandMode::SwitchUser
        } else if cmd.steps.is_empty() {
            CommandMode::Plain
        } else {
            CommandMode::Interactive
        };
        let switch = SwitchDraft::new(is_switch.then_some(&cmd), window, cx);
        let body = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(3, 6)
                .default_value(if mode == CommandMode::Plain {
                    cmd.command
                } else {
                    String::new()
                })
        });
        crate::i18n::placeholder(&body, "命令内容", window, cx);
        cx.subscribe_in(
            &body,
            window,
            |workspace, _, event, window, cx| match event {
                InputEvent::PressEnter {
                    secondary: true, ..
                } if workspace
                    .command_panel
                    .history_duplicate(&workspace.command_context(cx), cx)
                    .is_none() =>
                {
                    workspace.save_command_draft(window, cx)
                }
                InputEvent::Change => cx.notify(),
                _ => {}
            },
        )
        .detach();
        let steps = if mode == CommandMode::Interactive {
            cmd.steps
                .into_iter()
                .enumerate()
                .map(|(index, step)| StepDraft::new(step, index == 0, window, cx))
                .collect()
        } else {
            Vec::new()
        };
        let description = cx.new(|cx| InputState::new(window, cx).default_value(cmd.description));
        crate::i18n::placeholder(&description, "说明（可选）", window, cx);
        let command = Some(CommandDraft {
            id: cmd.id,
            from_history: false,
            description,
            scope,
            connection_id,
            server_group,
            shells,
            mode,
            body,
            steps,
            switch,
            scroll: PanelScroll::default(),
        });
        let draft = Draft { title, command };
        draft.refresh_title_hint(window, cx);
        cx.focus_view(&draft.title, window);
        self.command_panel.draft = Some(draft);
        self.command_panel.error = None;
        cx.notify();
    }

    fn save_command_draft(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(draft) = &self.command_panel.draft else {
            return;
        };
        let from_history = draft.command.as_ref().is_some_and(|cmd| cmd.from_history);
        let title = draft.title(cx);
        if title.is_empty() {
            self.command_panel.error = Some(FormError::Validation("请填写名称和命令内容。".into()));
            cx.notify();
            return;
        }
        let command = match draft
            .command
            .as_ref()
            .map(|cmd| cmd.read(&title, cx))
            .transpose()
        {
            Ok(Some(command)) => command,
            Ok(None) => return,
            Err(message) => {
                self.command_panel.error = Some(FormError::Validation(message.into()));
                cx.notify();
                return;
            }
        };
        let ctx = self.command_context(cx);
        let open_key = match command.scope {
            ResourceScope::Private => {
                if ctx.connection_id.as_deref() == Some(command.connection_id.as_str()) {
                    "scope-private".to_owned()
                } else {
                    format!("scope-other-private-{}", command.connection_id)
                }
            }
            ResourceScope::Group => {
                if ctx
                    .server_group
                    .as_deref()
                    .is_some_and(|g| g.eq_ignore_ascii_case(command.server_group.trim()))
                {
                    "scope-group".to_owned()
                } else {
                    format!(
                        "scope-other-group-{}",
                        command.server_group.trim().to_ascii_lowercase()
                    )
                }
            }
            ResourceScope::Global => "scope-global".to_owned(),
        };
        let applies_here = command.matches_context(
            ctx.connection_id.as_deref(),
            ctx.server_group.as_deref(),
        ) && command_applies_to_shell(&command, &ctx.shell_family);
        let mut saved_item = None;
        if self.change_commands(
            |state| {
                state.collapsed_groups.open_key = open_key;
                let mut command = command;
                if command.id.is_empty() {
                    command.id = Uuid::new_v4().to_string();
                    saved_item = Some(format!("item-{}", command.id));
                    state.commands.push(command);
                } else if let Some(previous) =
                    state.commands.iter_mut().find(|item| item.id == command.id)
                {
                    saved_item = Some(format!("item-{}", command.id));
                    // Retain consent only for an unchanged action. ConfigStore
                    // checks the body, scope and name against the on-disk version.
                    command.mcp_allowed = previous.mcp_allowed;
                    *previous = command;
                }
            },
            cx,
        ) {
            self.command_panel.draft = None;
            if !applies_here {
                self.command_panel.show_all_commands = true;
            }
            if let Some(target) = saved_item {
                if from_history && let Some(id) = target.strip_prefix("item-") {
                    let query = self.command_panel.search.read(cx).value().trim().to_lowercase();
                    if !query.is_empty() {
                        let servers = self.server_name_map(cx);
                        let (groups, _) = build_command_groups(
                            &self.command_panel.state,
                            &ctx,
                            &servers,
                            self.command_panel.show_all_commands,
                            &query,
                        );
                        if !groups
                            .iter()
                            .any(|group| group.items.iter().any(|item| item.id == id))
                        {
                            self.command_panel
                                .search
                                .update(cx, |input, cx| input.set_value("", window, cx));
                        }
                    }
                }
                self.command_panel.scroll.request(target);
            }
            cx.notify();
        }
    }

    fn request_delete(&mut self, target: PendingDelete, cx: &mut Context<Self>) {
        self.command_panel.draft = None;
        self.command_panel.error = None;
        if self.command_panel.pending_delete.as_ref() == Some(&target) {
            self.command_panel.dismiss_delete();
        } else {
            self.command_panel.pending_delete = Some(target);
            self.command_panel.scroll.request("delete".into());
        }
        cx.notify();
    }

    fn delete_custom_command(
        &mut self,
        command_id: &str,
        command_title: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let id = command_id.to_owned();
        if self.change_commands(
            move |state| {
                state.commands.retain(|command| command.id != id);
            },
            cx,
        ) {
            self.command_panel.pending_delete = None;
            self.command_panel.draft = None;
            window.push_notification(
                notice_notification(
                    crate::i18n::Message::Named("已删除命令", command_title.to_owned()).text(),
                    cx,
                )
                .id::<CommandItem>(),
                cx,
            );
        }
    }

    pub(super) fn focus_command_search(&self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(draft) = &self.command_panel.draft {
            cx.focus_view(&draft.title, window);
        } else if let Some(draft) = &self.command_panel.alias_draft {
            cx.focus_view(&draft.name, window);
        } else {
            cx.focus_view(&self.command_panel.search, window);
        }
    }

    pub(super) fn render_commands_panel(
        &self,
        width: f32,
        theme: &KunTheme,
        animate_enter: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let panel = &self.command_panel;
        let query = panel.search.read(cx).value().trim().to_lowercase();
        let ctx = self.command_context(cx);
        let server_names = self.server_name_map(cx);
        let (groups, hidden_commands) = build_command_groups(
            &panel.state,
            &ctx,
            &server_names,
            panel.show_all_commands,
            &query,
        );
        let total_commands: usize = groups.iter().map(|group| group.total_count).sum();
        let total_groups = groups.len();
        let (alias_total, alias_enabled) = self.alias_counts(cx);
        let header_subtitle = if crate::i18n::english() {
            if panel.tab == PanelTab::Aliases {
                let noun = if alias_total == 1 { "alias" } else { "aliases" };
                format!("{alias_total} {noun} · {alias_enabled} enabled")
            } else {
                let cmd_noun = if total_commands == 1 {
                    "command"
                } else {
                    "commands"
                };
                let grp_noun = if total_groups == 1 { "section" } else { "sections" };
                format!("{total_commands} {cmd_noun} · {total_groups} {grp_noun}")
            }
        } else if panel.tab == PanelTab::Aliases {
            format!("{alias_total} 个别名 · {alias_enabled} 个已启用")
        } else {
            format!("{total_commands} 条命令 · {total_groups} 个分区")
        };
        let searched = !query.is_empty();
        let workspace = cx.weak_entity();
        let has_hidden = !panel.state.hidden_builtin_commands.is_empty();
        let show_all_commands = panel.show_all_commands;
        let add = icon_button(
            "commands-add",
            IconName::Plus,
            crate::i18n::tr("新建快捷命令或别名"),
        )
        .dropdown_menu(move |menu, _, _| {
            let app = workspace.clone();
            let switch_app = workspace.clone();
            let alias_app = workspace.clone();
            let restore_app = workspace.clone();
            menu.item(
                PopupMenuItem::new(crate::i18n::tr("新建命令"))
                    .icon(Icon::new(IconName::Terminal))
                    .on_click(move |_, window, cx| {
                        let _ = app.update(cx, |workspace, cx| {
                            workspace.open_command_draft(
                                Some(CustomCommand::default()),
                                None,
                                window,
                                cx,
                            )
                        });
                    }),
            )
            .item(
                PopupMenuItem::new(crate::i18n::tr("新建切换用户"))
                    .icon(Icon::new(IconName::User))
                    .on_click(move |_, window, cx| {
                        let _ = switch_app.update(cx, |workspace, cx| {
                            workspace.new_switch_command(window, cx)
                        });
                    }),
            )
            .item(
                PopupMenuItem::new(crate::i18n::tr("新建别名"))
                    .icon(Icon::new(IconName::Zap))
                    .on_click(move |_, window, cx| {
                        let _ = alias_app.update(cx, |workspace, cx| {
                            workspace.open_alias_draft(None, window, cx)
                        });
                    }),
            )
            .when(has_hidden, |menu| {
                menu.separator().item(
                    PopupMenuItem::new(crate::i18n::tr("恢复内置命令"))
                        .icon(Icon::new(IconName::Undo2))
                        .on_click(move |_, _, cx| {
                            let _ = restore_app.update(cx, |workspace, cx| {
                                workspace.change_commands(
                                    |state| state.hidden_builtin_commands.clear(),
                                    cx,
                                );
                            });
                        }),
                )
            })
        });
        let session_active = self
            .focused_pane_entity()
            .is_some_and(|pane| pane.read(cx).status == TerminalSessionStatus::Active);

        let header = div()
            .id("command-workspace")
            .w(px(width))
            .h_full()
            .min_h_0()
            .flex_shrink_0()
            .flex()
            .flex_col()
            .bg(theme.surface)
            .capture_key_down(cx.listener(|workspace, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    if workspace.command_panel.draft.is_some()
                        || workspace.command_panel.alias_draft.is_some()
                        || workspace.command_panel.pending_delete.is_some()
                    {
                        workspace.command_panel.draft = None;
                        workspace.command_panel.alias_draft = None;
                        workspace.command_panel.dismiss_delete();
                        workspace.command_panel.error = None;
                        workspace.focus_command_search(window, cx);
                        cx.notify();
                    } else {
                        workspace.set_drawer(None, window, cx);
                    }
                    cx.stop_propagation();
                }
            }))
            .child(
                div()
                    .h(px(44.0))
                    .flex_shrink_0()
                    .px(px(12.0))
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .border_b_1()
                    .border_color(theme.line_soft)
                    .child(icon_tile(theme, IconName::Terminal))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::BOLD)
                                    .truncate()
                                    .child(crate::i18n::tr("快捷命令")),
                            )
                            .child(
                                div()
                                    .text_size(px(10.0))
                                    .text_color(theme.secondary_text())
                                    .truncate()
                                    .child(header_subtitle),
                            ),
                    )
                    .when(panel.draft.is_none() && panel.alias_draft.is_none(), |el| {
                        el.child(add)
                    })
                    .child(
                        icon_button("commands-clear", IconName::Eraser, crate::i18n::tr("清屏"))
                            .disabled(!session_active)
                            .on_click(cx.listener(|this, _, window, cx| {
                                if let Some(pane) = this.focused_pane_entity() {
                                    pane.update(cx, |view, cx| view.clear_buffer(cx));
                                    this.focus_active_terminal(window, cx);
                                }
                            })),
                    )
                    .child(
                        icon_button("commands-close", IconName::X, tr("关闭")).on_click(
                            cx.listener(|ws, _, window, cx| ws.set_drawer(None, window, cx)),
                        ),
                    ),
            );
        if let Some(draft) = &panel.draft {
            return header
                .child(self.render_command_draft(draft, theme, cx))
                .into_any_element();
        }
        if panel.alias_draft.is_some() {
            return header
                .child(self.render_alias_draft(theme, cx))
                .into_any_element();
        }
        let header = header.child(self.render_command_tabs(total_commands, alias_total, theme, cx));
        let panel = header
            .child(
                div()
                    .px(px(12.0))
                    .pt(px(8.0))
                    .pb(px(8.0))
                    .flex_shrink_0()
                    .child(
                        Input::new(&panel.search)
                            .small()
                            .aria_label(crate::i18n::tr("搜索命令"))
                            .prefix(
                                Icon::new(IconName::Search)
                                    .size(px(14.0))
                                    .text_color(theme.secondary_text()),
                            )
                            .when(searched, |el| {
                                el.suffix(
                                    small_icon_button(
                                        "commands-clear-search",
                                        IconName::X,
                                        crate::i18n::tr("清除搜索"),
                                    )
                                    .on_click(cx.listener(
                                        |this, _, window, cx| {
                                            this.command_panel.search.update(cx, |input, cx| {
                                                input.set_value("", window, cx)
                                            });
                                            this.focus_command_search(window, cx);
                                        },
                                    )),
                                )
                            }),
                    ),
            )
            .child(if panel.tab == PanelTab::Aliases {
                panel.scroll.viewport(
                    "commands-list-viewport",
                    self.render_alias_list(theme, &query, cx),
                )
            } else {
                let default_open_key = groups
                    .iter()
                    .find(|g| g.kind != SectionKind::Builtin && !g.items.is_empty())
                    .map(|g| g.key.clone())
                    .unwrap_or_else(|| "builtin".to_owned());
                panel.scroll.viewport(
                    "commands-list-viewport",
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(6.0))
                        .px(px(12.0))
                        .pb(px(12.0))
                        .when(hidden_commands > 0 || show_all_commands, |el| {
                            el.child(
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .items_center()
                                    .gap(px(6.0))
                                    .child(
                                        toggle_button(
                                            "commands-show-all",
                                            tr("显示全部"),
                                            show_all_commands,
                                            theme,
                                        )
                                        .on_click(cx.listener(|ws, _, _, cx| {
                                            ws.command_panel.dismiss_delete();
                                            ws.command_panel.show_all_commands =
                                                !ws.command_panel.show_all_commands;
                                            cx.notify();
                                        })),
                                    )
                                    .when(!show_all_commands && hidden_commands > 0, |el| {
                                        el.child(
                                            div()
                                                .text_size(px(10.0))
                                                .text_color(theme.secondary_text())
                                                .child(hidden_commands_hint(hidden_commands)),
                                        )
                                    }),
                            )
                        })
                        .when_some(panel.error.as_deref(), |el, err| {
                            el.child(
                                panel.scroll.reveal_start(
                                    "error",
                                    div()
                                        .flex_shrink_0()
                                        .px(px(8.0))
                                        .py(px(6.0))
                                        .rounded(px(5.0))
                                        .bg(theme.danger_soft)
                                        .text_xs()
                                        .text_color(theme.error_text())
                                        .child(crate::i18n::error(&err)),
                                ),
                            )
                        })
                        .when(groups.is_empty(), |el| {
                            el.child(
                                div()
                                    .px(px(4.0))
                                    .py(px(18.0))
                                    .text_center()
                                    .text_xs()
                                    .text_color(theme.secondary_text())
                                    .child(crate::i18n::tr("无匹配命令")),
                            )
                        })
                        .children(groups.into_iter().map(|group| {
                            let open = searched
                                || panel.state.collapsed_groups.open_key == group.key
                                || (panel.state.collapsed_groups.open_key.is_empty()
                                    && group.key == default_open_key);
                            let is_builtin = group.kind == SectionKind::Builtin;
                            let key = group.key.clone();
                            let count = group.items.len();
                            let preset = group.kind.clone();
                            let group_icon = match &group.kind {
                                SectionKind::Builtin => IconName::Terminal,
                                SectionKind::Private(_) => IconName::Server,
                                SectionKind::Global => IconName::Globe,
                                SectionKind::Group(_) => {
                                    if open {
                                        IconName::FolderOpen
                                    } else {
                                        IconName::Folder
                                    }
                                }
                            };
                            let accent = if open {
                                theme.accent_text()
                            } else {
                                theme.secondary_text()
                            };
                            div()
                                .id(SharedString::from(format!("command-group-{}", group.key)))
                                .flex_shrink_0()
                                .flex()
                                .flex_col()
                                .gap(px(5.0))
                                .child(
                                    div()
                                        .group("command-group-row")
                                        .flex()
                                        .items_center()
                                        .gap(px(4.0))
                                        .h(px(34.0))
                                        .px(px(6.0))
                                        .rounded(px(7.0))
                                        .border_1()
                                        .border_color(if open {
                                            theme.line_soft
                                        } else {
                                            gpui_kit::transparent_black()
                                        })
                                        .bg(if open {
                                            theme.canvas
                                        } else {
                                            gpui_kit::transparent_black()
                                        })
                                        .hover(|el| {
                                            el.bg(theme.surface_hover).border_color(theme.line_soft)
                                        })
                                        .child(
                                            gpui_kit::base::Button::new(SharedString::from(
                                                format!("toggle-{}", group.key),
                                            ))
                                            .accessibility_label(group.title.clone())
                                            .disabled(searched)
                                            .flex_1()
                                            .min_w_0()
                                            .h_full()
                                            .px(px(2.0))
                                            .rounded(px(5.0))
                                            .border_1()
                                            .border_color(gpui_kit::transparent_black())
                                            .focus_visible(|el| el.border_color(theme.primary))
                                            .when(!searched, |el| el.cursor_pointer())
                                            .flex()
                                            .items_center()
                                            .justify_start()
                                            .gap(px(6.0))
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.command_panel.dismiss_delete();
                                                if !open {
                                                    this.command_panel.scroll.request(key.clone());
                                                }
                                                let key = key.clone();
                                                this.change_commands(
                                                    |state| {
                                                        state.collapsed_groups.open_key = if open {
                                                            "closed".into()
                                                        } else {
                                                            key
                                                        };
                                                    },
                                                    cx,
                                                );
                                            }))
                                            .child(
                                                Icon::new(if open {
                                                    IconName::ChevronDown
                                                } else {
                                                    IconName::ChevronRight
                                                })
                                                .size(px(13.0))
                                                .flex_shrink_0()
                                                .text_color(accent),
                                            )
                                            .child(
                                                Icon::new(group_icon)
                                                    .size(px(13.0))
                                                    .flex_shrink_0()
                                                    .text_color(accent),
                                            )
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .truncate()
                                                    .text_xs()
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(if open {
                                                        theme.text
                                                    } else {
                                                        theme.muted_strong
                                                    })
                                                    .child(group.title.clone()),
                                            ),
                                        )
                                        .when(!is_builtin, |el| {
                                            let add_preset = preset.clone();
                                            el.child(
                                                small_icon_button(
                                                    SharedString::from(format!(
                                                        "group-add-{}",
                                                        group.key
                                                    )),
                                                    IconName::Plus,
                                                    crate::i18n::tr("在此范围新建命令"),
                                                )
                                                .opacity(0.0)
                                                .group_hover("command-group-row", |el| {
                                                    el.opacity(1.0)
                                                })
                                                .focus_visible(|el| el.opacity(1.0))
                                                .on_click(cx.listener(
                                                    move |this, _, window, cx| {
                                                        this.open_command_draft(
                                                            Some(CustomCommand::default()),
                                                            Some(add_preset.clone()),
                                                            window,
                                                            cx,
                                                        );
                                                    },
                                                )),
                                            )
                                        })
                                        .when(is_builtin && has_hidden, |el| {
                                            el.child(
                                                small_icon_button(
                                                    "group-restore-builtins",
                                                    IconName::Undo2,
                                                    crate::i18n::tr("恢复内置命令"),
                                                )
                                                .opacity(0.0)
                                                .group_hover("command-group-row", |el| {
                                                    el.opacity(1.0)
                                                })
                                                .focus_visible(|el| el.opacity(1.0))
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.change_commands(
                                                        |state| {
                                                            state.hidden_builtin_commands.clear()
                                                        },
                                                        cx,
                                                    );
                                                })),
                                            )
                                        })
                                        .child(
                                            div()
                                                .flex_shrink_0()
                                                .min_w(px(22.0))
                                                .h(px(18.0))
                                                .px(px(6.0))
                                                .rounded_full()
                                                .bg(if open {
                                                    theme.primary_soft
                                                } else {
                                                    theme.canvas
                                                })
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .text_size(px(10.0))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(if open {
                                                    theme.accent_text()
                                                } else {
                                                    theme.secondary_text()
                                                })
                                                .child(count.to_string()),
                                        ),
                                )
                                .when(open && count == 0 && !searched, |el| {
                                    let empty_preset = preset.clone();
                                    let empty_key = group.key.clone();
                                    el.child(
                                        div()
                                            .ml(px(6.0))
                                            .px(px(10.0))
                                            .py(px(10.0))
                                            .rounded(px(7.0))
                                            .border_1()
                                            .border_color(theme.line_soft)
                                            .bg(theme.canvas)
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .gap(px(8.0))
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .text_color(theme.secondary_text())
                                                    .child(crate::i18n::tr("该范围暂无命令")),
                                            )
                                            .when(!is_builtin, |el| {
                                                el.child(
                                                    micro_button(
                                                        SharedString::from(format!(
                                                            "empty-add-{empty_key}"
                                                        )),
                                                        crate::i18n::tr("添加命令"),
                                                    )
                                                    .on_click(cx.listener(
                                                        move |this, _, window, cx| {
                                                            this.open_command_draft(
                                                                Some(CustomCommand::default()),
                                                                Some(empty_preset.clone()),
                                                                window,
                                                                cx,
                                                            );
                                                        },
                                                    )),
                                                )
                                            })
                                            .when(is_builtin && has_hidden, |el| {
                                                el.child(
                                                    micro_button(
                                                        "empty-restore-builtins",
                                                        crate::i18n::tr("恢复内置命令"),
                                                    )
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.change_commands(
                                                            |state| {
                                                                state
                                                                    .hidden_builtin_commands
                                                                    .clear()
                                                            },
                                                            cx,
                                                        );
                                                    })),
                                                )
                                            }),
                                    )
                                })
                                .when(open && !group.items.is_empty(), |el| {
                                    el.child(
                                        div().pl(px(6.0)).flex().flex_col().gap(px(5.0)).children(
                                            group.items.into_iter().map(|item| {
                                                self.render_command_item(
                                                    item,
                                                    session_active,
                                                    show_all_commands,
                                                    theme,
                                                    cx,
                                                )
                                            }),
                                        ),
                                    )
                                })
                                .map(|block| panel.scroll.reveal_start(&group.key, block))
                        })),
                )
            });
        if animate_enter {
            enter_panel(panel, "commands-panel-enter", cx)
        } else {
            panel.into_any_element()
        }
    }

    fn render_command_draft(
        &self,
        draft: &Draft,
        theme: &KunTheme,
        cx: &Context<Self>,
    ) -> AnyElement {
        let ctx = self.command_context(cx);
        let (server_groups, servers) = self.server_catalog(cx);
        let has_title = !draft.title(cx).is_empty();
        let has_body = draft.command.as_ref().is_none_or(|cmd| {
            cmd.mode != CommandMode::Plain || !cmd.body.read(cx).value().trim().is_empty()
        });
        let editing = draft.command.as_ref().is_some_and(|cmd| !cmd.id.is_empty());
        let history = draft
            .command
            .as_ref()
            .is_some_and(|cmd| cmd.from_history && cmd.mode == CommandMode::Plain);
        let duplicate = self.command_panel.history_duplicate(&ctx, cx);
        let save_label = if duplicate.is_some() {
            if crate::i18n::english() {
                "Save copy"
            } else {
                "保存副本"
            }
        } else {
            tr("保存")
        };
        let workspace = cx.weak_entity();
        let form = div()
            .flex_shrink_0()
            .flex()
            .flex_col()
            .gap(px(7.0))
            .p(px(10.0))
            .rounded(px(8.0))
            .border_1()
            .border_color(theme.line)
            .bg(theme.canvas)
            .child(
                div()
                    .text_xs()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(if editing {
                        tr("编辑命令")
                    } else {
                        crate::i18n::tr("新建命令")
                    }),
            )
            .when(editing, |form| {
                form.child(
                    div()
                        .text_xs()
                        .text_color(theme.secondary_text())
                        .child(tr("保存后，所有绑定此命令的连接都会使用新内容。")),
                )
            })
            .when(history, |form| {
                form.child(
                    div()
                        .min_w_0()
                        .text_xs()
                        .text_color(theme.secondary_text())
                        .child(super::history_save_notice()),
                )
            })
            .child(
                Input::new(&draft.title)
                    .small()
                    .aria_label(crate::i18n::tr("命令名称")),
            )
            .children(
                draft
                    .command
                    .as_ref()
                    .map(|cmd| Input::new(&cmd.description).small().aria_label(tr("说明"))),
            )
            .children(draft.command.as_ref().map(|cmd| {
                let current_scope = cmd.scope;
                let has_private = ctx.connection_id.is_some() || !servers.is_empty();
                let has_group = ctx.server_group.is_some() || !server_groups.is_empty();
                let default_conn_id = ctx
                    .connection_id
                    .clone()
                    .or_else(|| servers.first().map(|(id, _)| id.clone()))
                    .unwrap_or_default();
                let default_group = ctx
                    .server_group
                    .clone()
                    .or_else(|| server_groups.first().cloned())
                    .unwrap_or_default();

                let scope_btn = |scope: ResourceScope,
                                 id: &'static str,
                                 label: &'static str,
                                 enabled: bool| {
                    let conn_fallback = default_conn_id.clone();
                    let group_fallback = default_group.clone();
                    toggle_button(id, tr(label), current_scope == scope, theme)
                        .flex_1()
                        .min_w_0()
                        .px(px(4.0))
                        .disabled(!enabled)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let Some(cmd) = this.command_panel.command_draft_mut() else {
                                return;
                            };
                            cmd.scope = scope;
                            match scope {
                                ResourceScope::Private => {
                                    if cmd.connection_id.is_empty() {
                                        cmd.connection_id = conn_fallback.clone();
                                    }
                                }
                                ResourceScope::Group => {
                                    if cmd.server_group.is_empty() {
                                        cmd.server_group = group_fallback.clone();
                                    }
                                }
                                ResourceScope::Global => {}
                            }
                            this.command_panel.error = None;
                            cx.notify();
                        }))
                };

                let target_picker = match current_scope {
                    ResourceScope::Private => {
                        let label = servers
                            .iter()
                            .find(|(id, _)| id == &cmd.connection_id)
                            .map(|(_, name)| name.clone())
                            .or_else(|| {
                                (ctx.connection_id.as_deref() == Some(cmd.connection_id.as_str()))
                                    .then(|| ctx.server_name.clone())
                                    .flatten()
                            })
                            .filter(|s| !s.is_empty())
                            .unwrap_or_else(|| {
                                if cmd.connection_id.is_empty() {
                                    tr("选择服务器").to_owned()
                                } else {
                                    cmd.connection_id.clone()
                                }
                            });
                        let list = servers.clone();
                        let ws = workspace.clone();
                        Some(
                            micro_button("command-scope-server-picker", label)
                                .ghost()
                                .w_full()
                                .justify_between()
                                .border_1()
                                .border_color(theme.line_soft)
                                .bg(theme.surface)
                                .icon(IconName::Server)
                                .dropdown_caret(true)
                                .disabled(list.is_empty())
                                .dropdown_menu(move |menu, _, _| {
                                    list.iter().fold(menu, |menu, (id, name)| {
                                        let id = id.clone();
                                        let ws = ws.clone();
                                        menu.item(PopupMenuItem::new(name.clone()).on_click(
                                            move |_, _, cx| {
                                                let _ = ws.update(cx, |this, cx| {
                                                    if let Some(cmd) =
                                                        this.command_panel.command_draft_mut()
                                                    {
                                                        cmd.connection_id = id.clone();
                                                        this.command_panel.error = None;
                                                        cx.notify();
                                                    }
                                                });
                                            },
                                        ))
                                    })
                                })
                                .into_any_element(),
                        )
                    }
                    ResourceScope::Group => {
                        let label = if cmd.server_group.is_empty() {
                            tr("选择服务器分组").to_owned()
                        } else {
                            cmd.server_group.clone()
                        };
                        let list = server_groups.clone();
                        let ws = workspace.clone();
                        Some(
                            micro_button("command-scope-group-picker", label)
                                .ghost()
                                .w_full()
                                .justify_between()
                                .border_1()
                                .border_color(theme.line_soft)
                                .bg(theme.surface)
                                .icon(IconName::Folder)
                                .dropdown_caret(true)
                                .disabled(list.is_empty())
                                .dropdown_menu(move |menu, _, _| {
                                    list.iter().fold(menu, |menu, grp| {
                                        let grp = grp.clone();
                                        let ws = ws.clone();
                                        menu.item(PopupMenuItem::new(grp.clone()).on_click(
                                            move |_, _, cx| {
                                                let _ = ws.update(cx, |this, cx| {
                                                    if let Some(cmd) =
                                                        this.command_panel.command_draft_mut()
                                                    {
                                                        cmd.server_group = grp.clone();
                                                        this.command_panel.error = None;
                                                        cx.notify();
                                                    }
                                                });
                                            },
                                        ))
                                    })
                                })
                                .into_any_element(),
                        )
                    }
                    ResourceScope::Global => None,
                };

                let show_shells = cmd.mode != CommandMode::SwitchUser;
                div()
                    .flex()
                    .flex_col()
                    .gap(px(5.0))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(4.0))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme.muted_strong)
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(tr("适用范围")),
                            )
                            .child(
                                div()
                                    .flex()
                                    .gap(px(5.0))
                                    .child(scope_btn(
                                        ResourceScope::Private,
                                        "command-scope-private",
                                        "服务器私有",
                                        has_private,
                                    ))
                                    .child(scope_btn(
                                        ResourceScope::Group,
                                        "command-scope-group",
                                        "分组共享",
                                        has_group,
                                    ))
                                    .child(scope_btn(
                                        ResourceScope::Global,
                                        "command-scope-global",
                                        "全局",
                                        true,
                                    )),
                            )
                            .children(target_picker),
                    )
                    .when(show_shells, |el| {
                        el.child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(4.0))
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(theme.muted_strong)
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .child(tr("适用终端")),
                                )
                                .child(div().flex().gap(px(5.0)).children(ALIAS_SHELLS.iter().map(
                                    |shell| {
                                        let active = cmd.shells.iter().any(|s| s == shell);
                                        let key = (*shell).to_owned();
                                        toggle_button(
                                            SharedString::from(format!("command-shell-{shell}")),
                                            shell_label(shell),
                                            active,
                                            theme,
                                        )
                                        .flex_1()
                                        .min_w_0()
                                        .px(px(4.0))
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            if let Some(cmd) =
                                                this.command_panel.command_draft_mut()
                                            {
                                                if let Some(pos) =
                                                    cmd.shells.iter().position(|s| s == &key)
                                                {
                                                    cmd.shells.remove(pos);
                                                } else {
                                                    cmd.shells.push(key.clone());
                                                }
                                                this.command_panel.error = None;
                                                cx.notify();
                                            }
                                        }))
                                    },
                                ))),
                        )
                    })
            }))
            .children(draft.command.as_ref().map(|cmd| {
                cmd.scroll
                    .reveal_start("mode", self.render_command_body(cmd, theme, cx))
            }));
        let editor = if let Some(cmd) = &draft.command
            && cmd.mode == CommandMode::Interactive
        {
            cmd.scroll.viewport("commands-editor", form)
        } else {
            // Keep Save next to a short form, still scroll on small windows.
            div()
                .id("commands-editor")
                .min_h_0()
                .overflow_y_scroll()
                .when_some(draft.command.as_ref(), |el, cmd| {
                    el.track_scroll(&cmd.scroll.handle)
                })
                .child(form)
                .into_any_element()
        };
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .p(px(12.0))
            .child(editor)
            .when_some(duplicate, |el, title| {
                let mut name: String = title.chars().take(24).collect();
                if title.chars().count() > 24 {
                    name.push('…');
                }
                el.child(
                    div()
                        .id("history-command-duplicate")
                        .min_w_0()
                        .flex_shrink_0()
                        .text_xs()
                        .text_color(theme.secondary_text())
                        .child(if crate::i18n::english() {
                            format!(
                                "“{name}” already uses this command. Edit it or choose Save copy."
                            )
                        } else {
                            format!("已有相同命令「{name}」。请修改内容或选择保存副本。")
                        }),
                )
            })
            .when_some(self.command_panel.error.as_deref(), |el, err| {
                el.child(
                    div()
                        .text_xs()
                        .text_color(theme.error_text())
                        .child(crate::i18n::error(err)),
                )
            })
            .child(
                div()
                    .flex_shrink_0()
                    .flex()
                    .justify_end()
                    .gap(px(5.0))
                    .child(
                        compact_button("commands-cancel", crate::i18n::tr("取消")).on_click(
                            cx.listener(|workspace, _, window, cx| {
                                workspace.command_panel.draft = None;
                                workspace.command_panel.error = None;
                                workspace.focus_command_search(window, cx);
                                cx.notify();
                            }),
                        ),
                    )
                    .child(
                        action_button("commands-save", save_label)
                            .h(px(28.0))
                            .primary()
                            .disabled(!has_title || !has_body)
                            .on_click(cx.listener(|workspace, _, window, cx| {
                                workspace.save_command_draft(window, cx);
                                if workspace.command_panel.draft.is_none() {
                                    workspace.focus_command_search(window, cx);
                                }
                            })),
                    ),
            )
            .into_any_element()
    }

    fn render_command_item(
        &self,
        item: CommandItem,
        session_active: bool,
        show_all: bool,
        theme: &KunTheme,
        cx: &Context<Self>,
    ) -> AnyElement {
        let body = item.command.clone();
        let copy = body.clone();
        let interactive = item.interactive;
        let run_command_id = item.id.clone();
        let id = item.id.clone();
        let item_title = item.title.clone();
        let builtin = item.builtin;
        let mcp_allowed = item.mcp_allowed;
        let mcp_eligible = item.mcp_eligible;
        let mcp_global = cx
            .try_global::<crate::app::mcp::State>()
            .is_some_and(|s| s.allow_all_commands);
        let mcp_effective = mcp_eligible && (mcp_allowed || mcp_global);
        let confirming_delete = !builtin
            && matches!(
                &self.command_panel.pending_delete,
                Some(PendingDelete::Command(pending)) if pending == &item.id
            );
        let workspace = cx.weak_entity();
        let copy_id = SharedString::from(format!("command-copy-{}", item.id));
        let action_id = SharedString::from(format!("command-actions-{}", item.id));
        let run_id = SharedString::from(format!("command-run-{}", item.id));
        let secondary = |btn_id: SharedString, icon, label| {
            small_icon_button(btn_id, icon, label)
                .opacity(0.0)
                .group_hover("command-card", |el| el.opacity(1.0))
                .focus_visible(|el| el.opacity(1.0))
        };
        let menu = secondary(action_id, IconName::Ellipsis, crate::i18n::tr("命令操作"))
            .dropdown_menu(move |menu, _, _| {
                let app = workspace.clone();
                let id = id.clone();
                let menu = menu.when(!builtin, |menu| {
                    let editor = workspace.clone();
                    let edit_id = id.clone();
                    menu.item(
                        PopupMenuItem::new(tr("编辑命令"))
                            .icon(Icon::new(IconName::Pencil))
                            .on_click(move |_, window, cx| {
                                let _ = editor.update(cx, |workspace, cx| {
                                    if let Some(cmd) = workspace
                                        .command_panel
                                        .state
                                        .commands
                                        .iter()
                                        .find(|command| command.id == edit_id)
                                        .cloned()
                                    {
                                        workspace.open_command_draft(Some(cmd), None, window, cx);
                                    }
                                });
                            }),
                    )
                });
                let menu = menu.when(!builtin && mcp_eligible, |menu| {
                    let owner = workspace.clone();
                    let command_id = id.clone();
                    menu.item(
                        PopupMenuItem::new(mcp::access_label(mcp_allowed))
                            .icon(Icon::new(if mcp_allowed {
                                IconName::Unlink
                            } else {
                                IconName::Link
                            }))
                            .on_click(move |_, window, cx| {
                                let _ = owner.update(cx, |ws, cx| {
                                    ws.toggle_mcp_command(&command_id, !mcp_allowed, window, cx)
                                });
                            }),
                    )
                });
                menu.item(
                    PopupMenuItem::new(if builtin {
                        crate::i18n::tr("隐藏内置命令")
                    } else {
                        crate::i18n::tr("删除自定义命令")
                    })
                    .icon(Icon::new(if builtin {
                        IconName::EyeOff
                    } else {
                        IconName::Trash
                    }))
                    .when(!builtin, |item| item.danger())
                    .on_click(move |_, _, cx| {
                        let _ = app.update(cx, |workspace, cx| {
                            let id = id.clone();
                            if builtin {
                                workspace.change_commands(
                                    |state| {
                                        if !state.hidden_builtin_commands.contains(&id) {
                                            state.hidden_builtin_commands.push(id);
                                        }
                                    },
                                    cx,
                                );
                            } else {
                                workspace.request_delete(PendingDelete::Command(id), cx);
                            }
                        });
                    }),
                )
            });
        let run = gpui_kit::base::Button::new(run_id)
            .accessibility_label(format!("{} · {}", crate::i18n::tr("运行命令"), item.title))
            .disabled(!session_active)
            .w_full()
            .px(px(10.0))
            .py(px(8.0))
            .bg(theme.canvas)
            .border_1()
            .border_color(theme.line_soft)
            .rounded(px(7.0))
            .when(session_active, |el| el.cursor_pointer())
            .hover(|el| el.bg(theme.surface_hover).border_color(theme.line))
            .active(|el| el.bg(theme.primary_soft))
            .focus_visible(|el| el.border_color(theme.primary))
            .on_click(cx.listener(move |workspace, _, window, cx| {
                if let Some(pane) = workspace.focused_pane_entity()
                    && pane.read(cx).status == TerminalSessionStatus::Active
                {
                    pane.update(cx, |view, cx| {
                        if interactive {
                            view.run_interactive_command(&run_command_id, cx);
                        } else {
                            view.run_command_snippet(&body, cx);
                        }
                    });
                    workspace.focus_active_terminal(window, cx);
                }
            }))
            .flex_col()
            .items_stretch()
            .gap(px(6.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(7.0))
                    .pr(px(52.0))
                    .child(
                        div()
                            .size(px(22.0))
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(5.0))
                            .bg(if session_active {
                                theme.primary_soft
                            } else {
                                theme.surface
                            })
                            .child(
                                Icon::new(if item.switch_user {
                                    IconName::User
                                } else if interactive {
                                    IconName::ListChecks
                                } else {
                                    IconName::Play
                                })
                                .size(px(11.0))
                                .text_color(if session_active {
                                    theme.accent_text()
                                } else {
                                    theme.secondary_text()
                                }),
                            ),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .when(!session_active, |el| el.text_color(theme.secondary_text()))
                            .child(item.title),
                    )
                    .when(mcp_effective, |el| {
                        el.child(crate::views::controls::mcp_badge(theme, None))
                    }),
            )
            .when(!item.description.is_empty(), |el| {
                el.child(
                    div()
                        .text_xs()
                        .text_color(theme.secondary_text())
                        .child(item.description),
                )
            })
            .when(show_all && (!item.shells.is_empty() || !item.applies_here), |el| {
                el.child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(px(4.0))
                        .children(item.shells.iter().map(|shell| {
                            div()
                                .px(px(4.0))
                                .py(px(0.5))
                                .rounded(px(3.0))
                                .border_1()
                                .border_color(theme.line_soft)
                                .text_size(px(9.0))
                                .text_color(theme.secondary_text())
                                .child(shell_label(shell))
                        }))
                        .when(!item.applies_here, |el| {
                            el.child(
                                div()
                                    .px(px(4.0))
                                    .py(px(0.5))
                                    .rounded(px(3.0))
                                    .bg(theme.surface)
                                    .text_size(px(9.0))
                                    .text_color(theme.secondary_text())
                                    .child(tr("不适用于当前终端")),
                            )
                        }),
                )
            })
            .child(
                div()
                    .px(px(7.0))
                    .py(px(5.0))
                    .rounded(px(5.0))
                    .bg(theme.surface)
                    .border_1()
                    .border_color(theme.line_soft)
                    .font_family("monospace")
                    .text_size(px(11.0))
                    .text_color(theme.muted_strong)
                    .child(item.command),
            );
        // Keep secondary actions outside the run target, including while a menu is open.
        let card = div().group("command-card").relative().child(run).child(
            div()
                .absolute()
                .top(px(7.0))
                .right(px(7.0))
                .occlude()
                .flex()
                .gap(px(2.0))
                .when(!interactive, |el| {
                    el.child(
                        secondary(copy_id, IconName::Copy, crate::i18n::tr("复制命令")).on_click(
                            move |_, window, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(copy.clone()));
                                window.push_notification(
                                    notice_notification(crate::i18n::tr("命令已复制"), cx)
                                        .id::<CommandItem>(),
                                    cx,
                                );
                            },
                        ),
                    )
                })
                .child(menu),
        );
        let confirm_id = item.id.clone();
        let confirm_title = item_title;
        let confirm_msg = if crate::i18n::english() {
            format!("Delete command “{}”?", confirm_title)
        } else {
            format!("确定删除命令「{}」？", confirm_title)
        };
        div()
            .id(SharedString::from(format!("command-{}", item.id)))
            .flex()
            .flex_col()
            .gap(px(4.0))
            .child(card)
            .when(confirming_delete, |el| {
                el.child(render_delete_confirm(
                    &self.command_panel.scroll,
                    &format!("command-{}", confirm_id),
                    confirm_msg,
                    theme,
                    cx.listener(|this, _, _, cx| {
                        this.command_panel.dismiss_delete();
                        cx.notify();
                    }),
                    cx.listener(move |this, _, window, cx| {
                        this.delete_custom_command(&confirm_id, &confirm_title, window, cx);
                    }),
                ))
            })
            .map(|card| {
                self.command_panel
                    .scroll
                    .reveal_start(&format!("item-{}", item.id), card)
            })
    }
}

fn render_delete_confirm(
    scroll: &PanelScroll,
    id_suffix: &str,
    message: String,
    theme: &KunTheme,
    on_cancel: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    on_confirm: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    div()
        .p(px(9.0))
        .rounded(px(7.0))
        .bg(theme.danger_soft)
        .border_1()
        .border_color(theme.error_text().opacity(0.35))
        .flex()
        .flex_col()
        .gap(px(8.0))
        .child(
            div()
                .flex()
                .items_start()
                .gap(px(6.0))
                .child(
                    Icon::new(IconName::TriangleAlert)
                        .size(px(14.0))
                        .flex_shrink_0()
                        .text_color(theme.error_text()),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_xs()
                        .text_color(theme.text)
                        .child(message),
                ),
        )
        .child(
            div()
                .flex()
                .items_center()
                .justify_end()
                .gap(px(6.0))
                .child(
                    micro_button(
                        SharedString::from(format!("cancel-delete-{id_suffix}")),
                        crate::i18n::tr("取消"),
                    )
                    .on_click(on_cancel),
                )
                .child(
                    micro_button(
                        SharedString::from(format!("confirm-delete-{id_suffix}")),
                        crate::i18n::tr("删除"),
                    )
                    .danger()
                    .on_click(on_confirm),
                ),
        )
        .map(|confirm| scroll.reveal("delete", confirm))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interactive_cards_show_only_safe_step_previews_and_search_terms() {
        let mut command = su_template();
        command.id = "test".into();
        command.steps[1].send = "example-secret".into();
        let state = CommandState {
            commands: vec![command],
            ..Default::default()
        };
        let ctx = CommandContext {
            shell_family: "posix".into(),
            shell_os: "linux".into(),
            ..Default::default()
        };
        let servers = HashMap::new();

        let (groups, _) = build_command_groups(&state, &ctx, &servers, false, "su - capaa");
        let card = &groups[0].items[0];
        assert!(card.interactive);
        assert_eq!(card.command, "su - root → su - capaa");
        assert!(
            build_command_groups(&state, &ctx, &servers, false, "example-secret")
                .0
                .is_empty()
        );
        let mut generic = state;
        generic.commands[0].steps[0].send = "su - other".into();
        let (groups, _) = build_command_groups(&generic, &ctx, &servers, false, "su - other");
        assert_eq!(
            groups[0].items[0].command,
            "su - other → •••••• → su - capaa"
        );
        assert!(
            build_command_groups(&generic, &ctx, &servers, false, "example-secret")
                .0
                .is_empty()
        );
    }

    #[test]
    fn build_command_groups_filters_by_server_scope_and_shell_and_adapts_builtins() {
        let state = CommandState {
            commands: vec![
                CustomCommand {
                    id: "priv".into(),
                    title: "Host restart".into(),
                    command: "systemctl restart app".into(),
                    scope: ResourceScope::Private,
                    connection_id: "srv-1".into(),
                    shells: vec!["posix".into()],
                    ..Default::default()
                },
                CustomCommand {
                    id: "grp".into(),
                    title: "DSC status".into(),
                    command: "kubectl get pods".into(),
                    scope: ResourceScope::Group,
                    server_group: "dsc".into(),
                    shells: vec!["posix".into()],
                    ..Default::default()
                },
                CustomCommand {
                    id: "other-grp".into(),
                    title: "Pay logs".into(),
                    command: "journalctl -u pay".into(),
                    scope: ResourceScope::Group,
                    server_group: "pay".into(),
                    shells: vec!["posix".into()],
                    ..Default::default()
                },
                CustomCommand {
                    id: "ps-global".into(),
                    title: "PS Disk".into(),
                    command: "Get-PSDrive".into(),
                    scope: ResourceScope::Global,
                    shells: vec!["powershell".into()],
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        let mut servers = HashMap::new();
        servers.insert("srv-1".into(), "Dsc_245.5".into());

        // Linux SSH in group "dsc" sees Private + Group(dsc) + Global(empty) + Linux builtins;
        // hides Pay logs (other group) and PS Disk (powershell).
        let linux_ctx = CommandContext {
            connection_id: Some("srv-1".into()),
            server_name: Some("Dsc_245.5".into()),
            server_group: Some("dsc".into()),
            shell_family: "posix".into(),
            shell_os: "linux".into(),
        };
        let (groups, hidden) = build_command_groups(&state, &linux_ctx, &servers, false, "");
        assert_eq!(hidden, 2);
        assert_eq!(groups[0].key, "scope-private");
        assert_eq!(groups[0].items[0].id, "priv");
        assert_eq!(groups[1].key, "scope-group");
        assert_eq!(groups[1].items[0].id, "grp");
        let builtin = groups.iter().find(|g| g.key == "builtin").unwrap();
        assert!(builtin.items.iter().any(|i| i.command == "free -h"));
        assert!(builtin.items.iter().any(|i| i.command == "ss -tlnp"));

        // show_all surfaces hidden groups and PowerShell items.
        let (all_groups, _) = build_command_groups(&state, &linux_ctx, &servers, true, "");
        assert!(all_groups.iter().any(|g| g.key == "scope-other-group-pay"));
        let global = all_groups.iter().find(|g| g.key == "scope-global").unwrap();
        assert_eq!(global.items.len(), 1);
        assert!(!global.items[0].applies_here);

        // PowerShell context gets PowerShell builtins + ps-global, hides POSIX commands.
        let ps_ctx = CommandContext {
            shell_family: "powershell".into(),
            shell_os: "windows".into(),
            ..Default::default()
        };
        let (ps_groups, ps_hidden) = build_command_groups(&state, &ps_ctx, &servers, false, "");
        assert_eq!(ps_hidden, 3);
        let ps_builtin = ps_groups.iter().find(|g| g.key == "builtin").unwrap();
        assert!(ps_builtin.items.iter().any(|i| i.command == "Get-Location"));
        let ps_global = ps_groups.iter().find(|g| g.key == "scope-global").unwrap();
        assert_eq!(ps_global.items[0].id, "ps-global");

        // macOS local terminal gets vm_stat and lsof, not free -h or journalctl.
        let mac_ctx = CommandContext {
            shell_family: "posix".into(),
            shell_os: "macos".into(),
            ..Default::default()
        };
        let (mac_groups, _) = build_command_groups(&state, &mac_ctx, &servers, false, "");
        let mac_builtin = mac_groups.iter().find(|g| g.key == "builtin").unwrap();
        assert!(mac_builtin.items.iter().any(|i| i.command.contains("vm_stat")));
        assert!(!mac_builtin.items.iter().any(|i| i.command.contains("journalctl")));
    }
}
