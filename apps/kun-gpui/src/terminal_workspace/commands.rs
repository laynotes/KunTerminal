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
use kun_proto::{CommandGroup, CommandState, CustomCommand};
use uuid::Uuid;

#[cfg(test)]
use self::steps::su_template;
use self::steps::{StepDraft, SwitchDraft};
use super::{KunTheme, PanelScroll, TerminalWorkspace};
use crate::feedback::{FormError, Timed};
use crate::i18n::tr;
use crate::persistence::DesktopRuntime;
use crate::terminal_view::{TerminalSessionStatus, su_target};
use crate::views::controls::{
    action_button, compact_button, enter_panel, icon_button, icon_tile, micro_button,
    notice_notification, small_icon_button,
};

const BUILTIN: &[(&str, &str, &str)] = &[
    ("pwd", "当前目录", "pwd"),
    ("ls_home", "主目录文件", "ls -la ~"),
    ("system", "系统与内核信息", "uname -a && uptime"),
    ("disk_usage", "磁盘空间占用", "df -h"),
    (
        "memory",
        "内存使用概览",
        if cfg!(target_os = "macos") {
            "vm_stat | head -n 12"
        } else {
            "free -h"
        },
    ),
    (
        "net_ports",
        "监听端口列表",
        if cfg!(target_os = "macos") {
            "lsof -nP -iTCP -sTCP:LISTEN"
        } else {
            "ss -tlnp"
        },
    ),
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

#[derive(Clone, Debug, PartialEq, Eq)]
enum PendingDelete {
    Group(String),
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
            Some(_) => "命令名称",
            None => "分组名称",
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
    group: Entity<InputState>,
    mode: CommandMode,
    // Each mode keeps its own inputs. Only the selected mode is serialized.
    body: Entity<TextareaState>,
    steps: Vec<StepDraft>,
    switch: SwitchDraft,
    scroll: PanelScroll,
}

impl CommandDraft {
    fn read(&self, title: &str, cx: &App) -> Result<CustomCommand, &'static str> {
        let (command, steps) = match self.mode {
            CommandMode::SwitchUser => (String::new(), self.switch.read(cx)?),
            CommandMode::Interactive => {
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
                (String::new(), steps)
            }
            CommandMode::Plain => (self.body.read(cx).value().to_string(), Vec::new()),
        };
        if command.trim().is_empty() && steps.is_empty() {
            return Err("请填写名称和命令内容。");
        }
        Ok(CustomCommand {
            id: self.id.clone(),
            name: title.to_owned(),
            title: title.to_owned(),
            description: self.description.read(cx).value().trim().to_owned(),
            command,
            steps,
            ..Default::default()
        })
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
    mcp_allowed: bool,
    mcp_eligible: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct CommandGroupView {
    key: String,
    custom_group_id: Option<String>,
    title: String,
    items: Vec<CommandItem>,
    total_count: usize,
}

fn build_command_groups(state: &CommandState, query: &str) -> Vec<CommandGroupView> {
    let builtins = BUILTIN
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
            mcp_allowed: false,
            mcp_eligible: false,
        })
        .collect();
    let mut groups = vec![CommandGroupView {
        key: "builtin".into(),
        custom_group_id: None,
        title: crate::i18n::tr("内置命令").into(),
        items: builtins,
        total_count: 0,
    }];
    for group in &state.groups {
        groups.push(CommandGroupView {
            key: format!("custom-{}", group.id),
            custom_group_id: Some(group.id.clone()),
            title: group.name.clone(),
            items: Vec::new(),
            total_count: 0,
        });
    }
    for command in state
        .commands
        .iter()
        .filter(|cmd| !cmd.command.is_empty() || !cmd.steps.is_empty())
    {
        let key = format!("custom-{}", command.group_id);
        let index = if let Some(index) = groups.iter().position(|group| group.key == key) {
            index
        } else if let Some(index) = groups
            .iter()
            .position(|group| group.key == "custom-default")
        {
            index
        } else {
            groups.push(CommandGroupView {
                key: "custom-default".into(),
                custom_group_id: None,
                title: crate::i18n::tr("自定义命令").into(),
                items: Vec::new(),
                total_count: 0,
            });
            groups.len() - 1
        };
        groups[index].items.push(CommandItem {
            id: command.id.clone(),
            title: if command.title.is_empty() {
                command.name.clone()
            } else {
                command.title.clone()
            },
            command: if let Some(target) = su_target(command) {
                format!("su - root → su - {target}")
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
            interactive: !command.steps.is_empty(),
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
    groups
}

fn remove_custom_group(state: &mut CommandState, group_id: &str) -> usize {
    state.groups.retain(|group| group.id != group_id);
    let before = state.commands.len();
    state
        .commands
        .retain(|command| command.group_id != group_id);
    let removed_commands = before - state.commands.len();
    if state.collapsed_groups.open_key == format!("custom-{group_id}") {
        state.collapsed_groups.open_key.clear();
    }
    removed_commands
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

    fn history_duplicate(&self, cx: &App) -> Option<&str> {
        let draft = self.draft.as_ref()?.command.as_ref()?;
        if !draft.from_history || draft.mode != CommandMode::Plain {
            return None;
        }
        let value = draft.body.read(cx).value();
        let command = kun_proto::command_key(&value);
        if command.is_empty() {
            return None;
        }
        if let Some(existing) =
            self.state.commands.iter().find(|item| {
                item.steps.is_empty() && kun_proto::command_key(&item.command) == command
            })
        {
            return Some(if existing.title.is_empty() {
                &existing.name
            } else {
                &existing.title
            });
        }
        BUILTIN.iter().find_map(|(id, label, body)| {
            (*body == command && !self.state.hidden_builtin_commands.iter().any(|s| s == id))
                .then(|| tr(label))
        })
    }

    fn groups(&self, query: &str) -> Vec<CommandGroupView> {
        build_command_groups(&self.state, query)
    }
}

impl TerminalWorkspace {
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
        self.open_command_draft(Some(CustomCommand::default()), None, window, cx);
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
        preset_group: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.command_panel.dismiss_delete();
        let create_command = original.is_some();
        let name = original.as_ref().map(|cmd| {
            if cmd.title.is_empty() {
                cmd.name.clone()
            } else {
                cmd.title.clone()
            }
        });
        let title =
            cx.new(|cx| InputState::new(window, cx).default_value(name.unwrap_or_default()));
        cx.subscribe_in(
            &title,
            window,
            move |workspace, _, event, window, cx| match event {
                InputEvent::PressEnter { .. } if !create_command => {
                    workspace.save_command_draft(window, cx)
                }
                InputEvent::Change => cx.notify(),
                _ => {}
            },
        )
        .detach();
        let command = original.map(|cmd| {
            let group_name = preset_group.or_else(|| {
                self.command_panel
                    .state
                    .groups
                    .iter()
                    .find(|group| group.id == cmd.group_id)
                    .map(|group| group.name.clone())
            });
            let group = cx.new(|cx| {
                InputState::new(window, cx).default_value(group_name.unwrap_or_default())
            });
            crate::i18n::placeholder(&group, "分组名称（可选）", window, cx);
            let target = su_target(&cmd);
            let mode = if target.is_some() {
                CommandMode::SwitchUser
            } else if cmd.steps.is_empty() {
                CommandMode::Plain
            } else {
                CommandMode::Interactive
            };
            let switch =
                SwitchDraft::new(target.map(|user| (user, cmd.steps.as_slice())), window, cx);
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
                    } if workspace.command_panel.history_duplicate(cx).is_none() => {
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
            let description =
                cx.new(|cx| InputState::new(window, cx).default_value(cmd.description));
            crate::i18n::placeholder(&description, "说明（可选）", window, cx);
            CommandDraft {
                id: cmd.id,
                from_history: false,
                description,
                group,
                mode,
                body,
                steps,
                switch,
                scroll: PanelScroll::default(),
            }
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
            Ok(command) => command,
            Err(message) => {
                self.command_panel.error = Some(FormError::Validation(message.into()));
                cx.notify();
                return;
            }
        };
        let group_name = draft.command.as_ref().map_or(title, |cmd| {
            let name = cmd.group.read(cx).value();
            if name.trim().is_empty() {
                tr("我的命令").to_owned()
            } else {
                name.trim().to_owned()
            }
        });
        let mut saved_item = None;
        if self.change_commands(
            |state| {
                let group_id = if let Some(group) = state
                    .groups
                    .iter()
                    .find(|group| group.name.eq_ignore_ascii_case(&group_name))
                {
                    group.id.clone()
                } else {
                    let id = Uuid::new_v4().to_string();
                    state.groups.push(CommandGroup {
                        id: id.clone(),
                        name: group_name,
                    });
                    id
                };
                state.collapsed_groups.open_key = format!("custom-{group_id}");
                if let Some(mut command) = command {
                    command.group_id = group_id;
                    if command.id.is_empty() {
                        command.id = Uuid::new_v4().to_string();
                        saved_item = Some(format!("item-{}", command.id));
                        state.commands.push(command);
                    } else if let Some(previous) =
                        state.commands.iter_mut().find(|item| item.id == command.id)
                    {
                        saved_item = Some(format!("item-{}", command.id));
                        // Retain consent only for an unchanged action. ConfigStore
                        // checks the body and name against the on-disk version.
                        command.mcp_allowed = previous.mcp_allowed;
                        *previous = command;
                    }
                } else {
                    saved_item = Some(state.collapsed_groups.open_key.clone());
                }
            },
            cx,
        ) {
            self.command_panel.draft = None;
            if let Some(target) = saved_item {
                if from_history && let Some(id) = target.strip_prefix("item-") {
                    let panel = &self.command_panel;
                    let query = panel.search.read(cx).value().trim().to_lowercase();
                    if !query.is_empty()
                        && !panel
                            .groups(&query)
                            .iter()
                            .any(|group| group.items.iter().any(|item| item.id == id))
                    {
                        panel
                            .search
                            .update(cx, |input, cx| input.set_value("", window, cx));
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

    fn delete_custom_group(
        &mut self,
        group_id: &str,
        group_name: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let id = group_id.to_owned();
        if self.change_commands(
            move |state| {
                remove_custom_group(state, &id);
            },
            cx,
        ) {
            self.command_panel.pending_delete = None;
            self.command_panel.draft = None;
            window.push_notification(
                notice_notification(
                    crate::i18n::Message::Named("已删除分组", group_name.to_owned()).text(),
                    cx,
                )
                .id::<CommandGroupView>(),
                cx,
            );
        }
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
        let groups = panel.groups(&query);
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
                let grp_noun = if total_groups == 1 { "group" } else { "groups" };
                format!("{total_commands} {cmd_noun} · {total_groups} {grp_noun}")
            }
        } else if panel.tab == PanelTab::Aliases {
            format!("{alias_total} 个别名 · {alias_enabled} 个已启用")
        } else {
            format!("{total_commands} 条命令 · {total_groups} 个分组")
        };
        let searched = !query.is_empty();
        let workspace = cx.weak_entity();
        let has_hidden = !panel.state.hidden_builtin_commands.is_empty();
        let add = icon_button(
            "commands-add",
            IconName::Plus,
            crate::i18n::tr("新建快捷命令或分组"),
        )
        .dropdown_menu(move |menu, _, _| {
            let app = workspace.clone();
            let group_app = workspace.clone();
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
                PopupMenuItem::new(crate::i18n::tr("新建分组"))
                    .icon(Icon::new(IconName::FolderPlus))
                    .on_click(move |_, window, cx| {
                        let _ = group_app.update(cx, |workspace, cx| {
                            workspace.open_command_draft(None, None, window, cx)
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
                panel.scroll.viewport(
                    "commands-list-viewport",
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(6.0))
                        .px(px(12.0))
                        .pb(px(12.0))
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
                                || (group.key == "builtin"
                                    && panel.state.collapsed_groups.open_key.is_empty());
                            let confirming_delete =
                                group.custom_group_id.as_ref().is_some_and(|gid| {
                                    matches!(
                                        &panel.pending_delete,
                                        Some(PendingDelete::Group(pending)) if pending == gid
                                    )
                                });
                            let is_builtin = group.key == "builtin";
                            let key = group.key.clone();
                            let count = group.items.len();
                            let total_count = group.total_count;
                            let custom_group_id = group.custom_group_id.clone();
                            let group_title = group.title.clone();
                            let group_icon = if is_builtin {
                                IconName::Terminal
                            } else if open {
                                IconName::FolderOpen
                            } else {
                                IconName::Folder
                            };
                            let accent = if open {
                                theme.accent_text()
                            } else {
                                theme.secondary_text()
                            };
                            let confirm_text = if total_count == 0 {
                                if crate::i18n::english() {
                                    format!("Delete group “{}”?", group.title)
                                } else {
                                    format!("确定删除分组「{}」？", group.title)
                                }
                            } else if crate::i18n::english() {
                                let noun = if total_count == 1 {
                                    "command"
                                } else {
                                    "commands"
                                };
                                format!(
                                    "Delete group “{}” and {} {noun}?",
                                    group.title, total_count
                                )
                            } else {
                                format!(
                                    "确定删除分组「{}」及其中 {} 条命令？",
                                    group.title, total_count
                                )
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
                                        .border_color(if open || confirming_delete {
                                            theme.line_soft
                                        } else {
                                            gpui_kit::transparent_black()
                                        })
                                        .bg(if open || confirming_delete {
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
                                        .when_some(custom_group_id.clone(), |el, gid| {
                                            let add_name = group_title.clone();
                                            let del_gid = gid;
                                            el.child(
                                                small_icon_button(
                                                    SharedString::from(format!(
                                                        "group-add-{}",
                                                        group.key
                                                    )),
                                                    IconName::Plus,
                                                    crate::i18n::tr("在此分组新建命令"),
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
                                                            Some(add_name.clone()),
                                                            window,
                                                            cx,
                                                        );
                                                    },
                                                )),
                                            )
                                            .child(
                                                small_icon_button(
                                                    SharedString::from(format!(
                                                        "group-delete-{}",
                                                        group.key
                                                    )),
                                                    IconName::Trash,
                                                    crate::i18n::tr("删除分组"),
                                                )
                                                .tint(theme.danger_soft, theme.error_text())
                                                .when(!confirming_delete, |btn| {
                                                    btn.opacity(0.0)
                                                        .group_hover("command-group-row", |el| {
                                                            el.opacity(1.0)
                                                        })
                                                        .focus_visible(|el| el.opacity(1.0))
                                                })
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.request_delete(
                                                        PendingDelete::Group(del_gid.clone()),
                                                        cx,
                                                    );
                                                })),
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
                                .when(confirming_delete, |el| {
                                    let confirm_gid = custom_group_id.clone().unwrap_or_default();
                                    let confirm_name = group.title.clone();
                                    el.child(div().ml(px(6.0)).child(render_delete_confirm(
                                        &panel.scroll,
                                        &format!("group-{}", group.key),
                                        confirm_text,
                                        theme,
                                        cx.listener(|this, _, _, cx| {
                                            this.command_panel.dismiss_delete();
                                            cx.notify();
                                        }),
                                        cx.listener(move |this, _, window, cx| {
                                            this.delete_custom_group(
                                                &confirm_gid,
                                                &confirm_name,
                                                window,
                                                cx,
                                            );
                                        }),
                                    )))
                                })
                                .when(
                                    open && count == 0 && !searched && !confirming_delete,
                                    |el| {
                                        let empty_name = group.title.clone();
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
                                                        .child(crate::i18n::tr("该分组暂无命令")),
                                                )
                                                .when(custom_group_id.is_some(), |el| {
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
                                                                    Some(empty_name.clone()),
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
                                    },
                                )
                                .when(open && !group.items.is_empty(), |el| {
                                    el.child(
                                        div().pl(px(6.0)).flex().flex_col().gap(px(5.0)).children(
                                            group.items.into_iter().map(|item| {
                                                self.render_command_item(
                                                    item,
                                                    session_active,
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
        let has_title = !draft.title(cx).is_empty();
        let has_body = draft.command.as_ref().is_none_or(|cmd| {
            cmd.mode != CommandMode::Plain || !cmd.body.read(cx).value().trim().is_empty()
        });
        let command_form = draft.command.is_some();
        let editing = draft.command.as_ref().is_some_and(|cmd| !cmd.id.is_empty());
        let history = draft
            .command
            .as_ref()
            .is_some_and(|cmd| cmd.from_history && cmd.mode == CommandMode::Plain);
        let duplicate = self.command_panel.history_duplicate(cx);
        let save_label = if duplicate.is_some() {
            if crate::i18n::english() {
                "Save copy"
            } else {
                "保存副本"
            }
        } else {
            tr("保存")
        };
        let groups: Vec<String> = self
            .command_panel
            .state
            .groups
            .iter()
            .map(|group| group.name.clone())
            .collect();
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
                    } else if command_form {
                        crate::i18n::tr("新建命令")
                    } else {
                        crate::i18n::tr("新建分组")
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
                    .aria_label(if command_form {
                        crate::i18n::tr("命令名称")
                    } else {
                        crate::i18n::tr("分组名称")
                    }),
            )
            .children(
                draft
                    .command
                    .as_ref()
                    .map(|cmd| Input::new(&cmd.description).small().aria_label(tr("说明"))),
            )
            .children(draft.command.as_ref().map(|cmd| {
                let group = cmd.group.clone();
                div()
                    .flex()
                    .items_center()
                    .gap(px(4.0))
                    .child(
                        div().flex_1().min_w_0().child(
                            Input::new(&group)
                                .small()
                                .aria_label(crate::i18n::tr("命令分组")),
                        ),
                    )
                    .when(!groups.is_empty(), |el| {
                        el.child(
                            small_icon_button(
                                "commands-draft-groups",
                                IconName::ChevronDown,
                                crate::i18n::tr("选择已有分组"),
                            )
                            .dropdown_menu(move |menu, _, _| {
                                groups.iter().fold(menu, |menu, name| {
                                    let input = group.clone();
                                    let name = name.clone();
                                    menu.item(PopupMenuItem::new(name.clone()).on_click(
                                        move |_, window, cx| {
                                            input.update(cx, |input, cx| {
                                                input.set_value(name.clone(), window, cx)
                                            });
                                        },
                                    ))
                                })
                            }),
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
                                Icon::new(if interactive {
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
    use kun_proto::CommandCollapseState;

    #[test]
    fn interactive_cards_show_only_safe_step_previews_and_search_terms() {
        let mut command = su_template();
        command.id = "test".into();
        command.steps[1].send = "example-secret".into();
        let state = CommandState {
            commands: vec![command],
            ..Default::default()
        };

        let groups = build_command_groups(&state, "su - capaa");
        let card = &groups[0].items[0];
        assert!(card.interactive);
        assert_eq!(card.command, "su - root → su - capaa");
        assert!(build_command_groups(&state, "example-secret").is_empty());
        let mut generic = state;
        generic.commands[0].steps[0].send = "su - other".into();
        let groups = build_command_groups(&generic, "su - other");
        assert_eq!(
            groups[0].items[0].command,
            "su - other → •••••• → su - capaa"
        );
        assert!(build_command_groups(&generic, "example-secret").is_empty());
    }

    #[test]
    fn remove_custom_group_deletes_group_commands_and_resets_open_key() {
        let mut state = CommandState {
            groups: vec![
                CommandGroup {
                    id: "g1".into(),
                    name: "Ops".into(),
                },
                CommandGroup {
                    id: "g2".into(),
                    name: "Deploy".into(),
                },
            ],
            commands: vec![
                CustomCommand {
                    id: "c1".into(),
                    name: "Status".into(),
                    title: "Status".into(),
                    description: String::new(),
                    steps: Vec::new(),
                    mcp_allowed: false,
                    command: "systemctl status app".into(),
                    group_id: "g1".into(),
                },
                CustomCommand {
                    id: "c2".into(),
                    name: "Logs".into(),
                    title: "Logs".into(),
                    description: String::new(),
                    steps: Vec::new(),
                    mcp_allowed: false,
                    command: "journalctl -u app".into(),
                    group_id: "g1".into(),
                },
                CustomCommand {
                    id: "c3".into(),
                    name: "Release".into(),
                    title: "Release".into(),
                    description: String::new(),
                    steps: Vec::new(),
                    mcp_allowed: false,
                    command: "./deploy.sh".into(),
                    group_id: "g2".into(),
                },
            ],
            aliases: Vec::new(),
            hidden_builtin_commands: Vec::new(),
            collapsed_groups: CommandCollapseState {
                open_key: "custom-g1".into(),
            },
        };

        let removed = remove_custom_group(&mut state, "g1");
        assert_eq!(removed, 2);
        assert_eq!(state.groups.len(), 1);
        assert_eq!(state.groups[0].id, "g2");
        assert_eq!(state.commands.len(), 1);
        assert_eq!(state.commands[0].id, "c3");
        assert!(state.collapsed_groups.open_key.is_empty());
    }

    #[test]
    fn build_command_groups_preserves_total_count_under_search_and_isolates_orphans() {
        let state = CommandState {
            groups: vec![
                CommandGroup {
                    id: "empty".into(),
                    name: "My commands".into(),
                },
                CommandGroup {
                    id: "dsc".into(),
                    name: "dsc".into(),
                },
            ],
            commands: vec![
                CustomCommand {
                    id: "orphan".into(),
                    name: "Orphan".into(),
                    title: "Orphan".into(),
                    description: String::new(),
                    steps: Vec::new(),
                    mcp_allowed: false,
                    command: "echo orphan".into(),
                    group_id: "missing-group".into(),
                },
                CustomCommand {
                    id: "c1".into(),
                    name: "Check Cluster".into(),
                    title: "Check Cluster".into(),
                    description: String::new(),
                    steps: Vec::new(),
                    mcp_allowed: false,
                    command: "kubectl get pods".into(),
                    group_id: "dsc".into(),
                },
                CustomCommand {
                    id: "c2".into(),
                    name: "Tail Logs".into(),
                    title: "Tail Logs".into(),
                    description: String::new(),
                    steps: Vec::new(),
                    mcp_allowed: false,
                    command: "kubectl logs -f app".into(),
                    group_id: "dsc".into(),
                },
            ],
            aliases: Vec::new(),
            hidden_builtin_commands: Vec::new(),
            collapsed_groups: CommandCollapseState::default(),
        };

        let all = build_command_groups(&state, "");
        assert_eq!(all.len(), 4);
        let empty = all
            .iter()
            .find(|group| group.custom_group_id.as_deref() == Some("empty"))
            .unwrap();
        assert_eq!(empty.total_count, 0);
        assert!(empty.items.is_empty());

        let dsc = all
            .iter()
            .find(|group| group.custom_group_id.as_deref() == Some("dsc"))
            .unwrap();
        assert_eq!(dsc.total_count, 2);
        assert_eq!(dsc.items.len(), 2);

        let fallback = all
            .iter()
            .find(|group| group.key == "custom-default")
            .unwrap();
        assert!(fallback.custom_group_id.is_none());
        assert_eq!(fallback.total_count, 1);

        let filtered = build_command_groups(&state, "pods");
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].custom_group_id.as_deref(), Some("dsc"));
        assert_eq!(filtered[0].items.len(), 1);
        assert_eq!(filtered[0].total_count, 2);
    }
}
