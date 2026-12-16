use gpui_kit::assets::IconName;
use gpui_kit::component::button::ButtonVariants;
use gpui_kit::component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::component::menu::{DropdownMenu, PopupMenuItem};
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::{Disableable, Icon, Sizable, WindowExt};
use gpui_kit::{
    AnyElement, App, AppContext, ClickEvent, ClipboardItem, Context, Entity, FontWeight,
    KeyDownEvent, SharedString, Window, div, prelude::*, px,
};
use kun_core::ConfigStore;
use kun_proto::{CommandGroup, CommandState, CustomCommand};
use uuid::Uuid;

use super::{KunTheme, TerminalWorkspace};
use crate::terminal_view::TerminalSessionStatus;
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
}

pub(super) struct CommandPanel {
    state: CommandState,
    search: Entity<InputState>,
    draft: Option<Draft>,
    pending_delete: Option<PendingDelete>,
    error: Option<String>,
}

struct Draft {
    title: Entity<InputState>,
    command: Option<Entity<TextareaState>>,
    description: Option<Entity<InputState>>,
    group: Option<Entity<InputState>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct CommandItem {
    id: String,
    title: String,
    command: String,
    description: String,
    builtin: bool,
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
        .filter(|(id, _, _)| !state.hidden_builtin_commands.iter().any(|hidden| hidden == id))
        .map(|(id, label, body)| CommandItem {
            id: (*id).into(),
            title: crate::i18n::tr(label).into(),
            command: (*body).into(),
            description: String::new(),
            builtin: true,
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
    for command in state.commands.iter().filter(|cmd| !cmd.command.is_empty()) {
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
            command: command.command.clone(),
            description: command.description.clone(),
            builtin: false,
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
        groups.retain(|group| !group.items.is_empty() || group.title.to_lowercase().contains(query));
    }
    groups
}

fn remove_custom_group(state: &mut CommandState, group_id: &str) -> usize {
    state.groups.retain(|group| group.id != group_id);
    let before = state.commands.len();
    state.commands.retain(|command| command.group_id != group_id);
    let removed_commands = before - state.commands.len();
    if state.collapsed_groups.open_key == format!("custom-{group_id}") {
        state.collapsed_groups.open_key.clear();
    }
    removed_commands
}

impl CommandPanel {
    pub(super) fn new(
        state: CommandState,
        window: &mut Window,
        cx: &mut Context<TerminalWorkspace>,
    ) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx));
        crate::i18n::placeholder(&search, "搜索命令", window, cx);
        cx.subscribe(&search, |_, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        })
        .detach();
        Self {
            state,
            search,
            draft: None,
            pending_delete: None,
            error: None,
        }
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
        match ConfigStore::default_store().update_commands(edit) {
            Ok(state) => {
                self.command_panel.state = state;
                self.command_panel.error = None;
                cx.notify();
                true
            }
            Err(err) => {
                self.command_panel.error = Some(err.to_string());
                cx.notify();
                false
            }
        }
    }

    fn open_command_draft(
        &mut self,
        create_command: bool,
        preset_group: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.command_panel.pending_delete = None;
        let title = cx.new(|cx| InputState::new(window, cx));
        let title_hint = if create_command { "命令名称" } else { "分组名称" };
        crate::i18n::placeholder(&title, title_hint, window, cx);
        let command = create_command.then(|| {
            let body = cx.new(|cx| TextareaState::new(window, cx).auto_grow(3, 6));
            crate::i18n::placeholder(&body, "命令内容", window, cx);
            body
        });
        let description = create_command.then(|| {
            let input = cx.new(|cx| InputState::new(window, cx));
            crate::i18n::placeholder(&input, "说明（可选）", window, cx);
            input
        });
        let group = create_command.then(|| {
            let input = cx.new(|cx| {
                let state = InputState::new(window, cx);
                if let Some(name) = preset_group.as_deref() {
                    state.default_value(name)
                } else {
                    state
                }
            });
            crate::i18n::placeholder(&input, "分组名称（可选）", window, cx);
            input
        });
        cx.subscribe_in(
            &title,
            window,
            move |workspace, _, event, _, cx| match event {
                InputEvent::PressEnter { .. } if !create_command => {
                    workspace.save_command_draft(cx)
                }
                InputEvent::Change => cx.notify(),
                _ => {}
            },
        )
        .detach();
        if let Some(body) = &command {
            cx.subscribe_in(body, window, |workspace, _, event, _, cx| match event {
                InputEvent::PressEnter {
                    secondary: true, ..
                } => workspace.save_command_draft(cx),
                InputEvent::Change => cx.notify(),
                _ => {}
            })
            .detach();
        }
        cx.focus_view(&title, window);
        self.command_panel.draft = Some(Draft {
            title,
            command,
            group,
            description,
        });
        self.command_panel.error = None;
        cx.notify();
    }

    fn save_command_draft(&mut self, cx: &mut Context<Self>) {
        let Some(draft) = &self.command_panel.draft else {
            return;
        };
        let title = draft.title.read(cx).value().trim().to_owned();
        let body = draft
            .command
            .as_ref()
            .map(|input| input.read(cx).value().to_string());
        let description = draft
            .description
            .as_ref()
            .map(|input| input.read(cx).value().trim().to_owned())
            .unwrap_or_default();
        if title.is_empty() || body.as_ref().is_some_and(|value| value.trim().is_empty()) {
            self.command_panel.error = Some("请填写名称和命令内容。".into());
            cx.notify();
            return;
        }
        let group = draft
            .group
            .as_ref()
            .map(|input| input.read(cx).value().trim().to_owned());
        if self.change_commands(
            move |state| {
                let group_name = if body.is_some() {
                    group
                        .filter(|v| !v.is_empty())
                        .unwrap_or_else(|| crate::i18n::tr("我的命令").into())
                } else {
                    title.clone()
                };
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
                if let Some(command) = body {
                    state.commands.push(CustomCommand {
                        id: Uuid::new_v4().to_string(),
                        name: title.clone(),
                        title,
                        command,
                        group_id,
                        description,
                    });
                }
            },
            cx,
        ) {
            self.command_panel.draft = None;
            cx.notify();
        }
    }

    fn request_delete_group(&mut self, group_id: String, cx: &mut Context<Self>) {
        self.command_panel.draft = None;
        self.command_panel.error = None;
        let target = PendingDelete::Group(group_id);
        self.command_panel.pending_delete =
            if self.command_panel.pending_delete.as_ref() == Some(&target) {
                None
            } else {
                Some(target)
            };
        cx.notify();
    }

    fn request_delete_command(&mut self, command_id: String, cx: &mut Context<Self>) {
        self.command_panel.draft = None;
        self.command_panel.error = None;
        let target = PendingDelete::Command(command_id);
        self.command_panel.pending_delete =
            if self.command_panel.pending_delete.as_ref() == Some(&target) {
                None
            } else {
                Some(target)
            };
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
        cx.focus_view(&self.command_panel.search, window);
    }

    pub(super) fn render_commands_panel(
        &self,
        theme: &KunTheme,
        animate_enter: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let panel = &self.command_panel;
        let query = panel.search.read(cx).value().trim().to_lowercase();
        let groups = panel.groups(&query);
        let total_commands: usize = groups.iter().map(|group| group.total_count).sum();
        let total_groups = groups.len();
        let header_subtitle = if crate::i18n::english() {
            let cmd_noun = if total_commands == 1 {
                "command"
            } else {
                "commands"
            };
            let grp_noun = if total_groups == 1 { "group" } else { "groups" };
            format!("{total_commands} {cmd_noun} · {total_groups} {grp_noun}")
        } else {
            format!("{total_commands} 条命令 · {total_groups} 个分组")
        };
        let searched = !query.is_empty();
        let workspace = cx.weak_entity();
        let has_hidden = !panel.state.hidden_builtin_commands.is_empty();
        let add = icon_button("commands-add", IconName::Plus, crate::i18n::tr("新建快捷命令或分组")).dropdown_menu(
            move |menu, _, _| {
                let app = workspace.clone();
                let group_app = workspace.clone();
                let restore_app = workspace.clone();
                menu.item(
                    PopupMenuItem::new(crate::i18n::tr("新建命令"))
                        .icon(Icon::new(IconName::Terminal))
                        .on_click(move |_, window, cx| {
                            let _ = app.update(cx, |workspace, cx| {
                                workspace.open_command_draft(true, None, window, cx)
                            });
                        }),
                )
                .item(
                    PopupMenuItem::new(crate::i18n::tr("新建分组"))
                        .icon(Icon::new(IconName::FolderPlus))
                        .on_click(move |_, window, cx| {
                            let _ = group_app.update(cx, |workspace, cx| {
                                workspace.open_command_draft(false, None, window, cx)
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
            },
        );
        let session_active = self
            .focused_pane_entity()
            .is_some_and(|pane| pane.read(cx).status == TerminalSessionStatus::Active);

        let panel = div()
            .id("command-workspace")
            .w(px(360.0))
            .h_full()
            .min_h_0()
            .flex_shrink_0()
            .flex()
            .flex_col()
            .bg(theme.surface)
            .border_l_1()
            .border_color(theme.line)
            .capture_key_down(cx.listener(|workspace, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape"
                    && (workspace.command_panel.draft.is_some()
                        || workspace.command_panel.pending_delete.is_some())
                {
                    workspace.command_panel.draft = None;
                    workspace.command_panel.pending_delete = None;
                    workspace.command_panel.error = None;
                    workspace.focus_command_search(window, cx);
                    cx.stop_propagation();
                    cx.notify();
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
                    .child(add)
                    .child(
                        icon_button("commands-clear", IconName::Eraser, crate::i18n::tr("清屏"))
                            .disabled(!session_active)
                            .on_click(cx.listener(|this, _, window, cx| {
                                if let Some(pane) = this.focused_pane_entity() {
                                    pane.update(cx, |view, cx| view.clear_buffer(cx));
                                    this.focus_active_terminal(window, cx);
                                }
                            })),
                    ),
            )
            .child(
                div().px(px(12.0)).pt(px(10.0)).pb(px(8.0)).flex_shrink_0().child(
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
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.command_panel.search.update(cx, |input, cx| {
                                            input.set_value("", window, cx)
                                        });
                                        this.focus_command_search(window, cx);
                                    })),
                            )
                        }),
                ),
            )
            .child(
                div()
                    .id("commands-list-viewport")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scrollbar()
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .px(px(12.0))
                    .pb(px(12.0))
                    .children(
                        panel
                            .draft
                            .as_ref()
                            .map(|draft| self.render_command_draft(draft, theme, cx)),
                    )
                    .when_some(panel.error.clone(), |el, err| {
                        el.child(
                            div()
                                .flex_shrink_0()
                                .px(px(8.0))
                                .py(px(6.0))
                                .rounded(px(5.0))
                                .bg(theme.danger_soft)
                                .text_xs()
                                .text_color(theme.error_text())
                                .child(crate::i18n::error(&err)),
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
                        let confirming_delete = group.custom_group_id.as_ref().is_some_and(|gid| {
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
                                        gpui_kit::base::Button::new(SharedString::from(format!(
                                            "toggle-{}",
                                            group.key
                                        )))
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
                                            .group_hover("command-group-row", |el| el.opacity(1.0))
                                            .focus_visible(|el| el.opacity(1.0))
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                this.open_command_draft(
                                                    true,
                                                    Some(add_name.clone()),
                                                    window,
                                                    cx,
                                                );
                                            })),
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
                                                this.request_delete_group(del_gid.clone(), cx);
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
                                            .group_hover("command-group-row", |el| el.opacity(1.0))
                                            .focus_visible(|el| el.opacity(1.0))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.change_commands(
                                                    |state| state.hidden_builtin_commands.clear(),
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
                                el.child(
                                    div().ml(px(6.0)).child(render_delete_confirm(
                                        &format!("group-{}", group.key),
                                        confirm_text,
                                        theme,
                                        cx.listener(|this, _, _, cx| {
                                            this.command_panel.pending_delete = None;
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
                                    )),
                                )
                            })
                            .when(open && count == 0 && !searched && !confirming_delete, |el| {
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
                                                .on_click(cx.listener(move |this, _, window, cx| {
                                                    this.open_command_draft(
                                                        true,
                                                        Some(empty_name.clone()),
                                                        window,
                                                        cx,
                                                    );
                                                })),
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
                                                            state.hidden_builtin_commands.clear()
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
                                                theme,
                                                cx,
                                            )
                                        }),
                                    ),
                                )
                            })
                    })),
            );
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
        let has_title = !draft.title.read(cx).value().trim().is_empty();
        let has_body = draft
            .command
            .as_ref()
            .is_none_or(|body| !body.read(cx).value().trim().is_empty());
        let command_form = draft.command.is_some();
        let groups: Vec<String> = self
            .command_panel
            .state
            .groups
            .iter()
            .map(|group| group.name.clone())
            .collect();
        div()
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
                    .child(if command_form {
                        crate::i18n::tr("新建命令")
                    } else {
                        crate::i18n::tr("新建分组")
                    }),
            )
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
                    .description
                    .as_ref()
                    .map(|description| Input::new(description).small().aria_label(crate::i18n::tr("说明"))),
            )
            .children(draft.group.as_ref().map(|group| {
                let group = group.clone();
                div()
                    .flex()
                    .items_center()
                    .gap(px(4.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(Input::new(&group).small().aria_label(crate::i18n::tr("命令分组"))),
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
            .children(draft.command.as_ref().map(|command| {
                Textarea::new(command)
                    .h(px(66.0))
                    .small()
                    .font_family("monospace")
                    .aria_label(crate::i18n::tr("命令内容"))
            }))
            .child(
                div()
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
                        action_button("commands-save", crate::i18n::tr("保存"))
                            .h(px(28.0))
                            .primary()
                            .disabled(!has_title || !has_body)
                            .on_click(cx.listener(|workspace, _, window, cx| {
                                workspace.save_command_draft(cx);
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
        let id = item.id.clone();
        let item_title = item.title.clone();
        let builtin = item.builtin;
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
        let menu = secondary(action_id, IconName::Ellipsis, crate::i18n::tr("命令操作")).dropdown_menu(
            move |menu, _, _| {
                let app = workspace.clone();
                let id = id.clone();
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
                                workspace.request_delete_command(id, cx);
                            }
                        });
                    }),
                )
            },
        );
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
                    pane.update(cx, |view, cx| view.run_command_snippet(&body, cx));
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
                                Icon::new(IconName::Play)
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
                    ),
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
        let card = div()
            .group("command-card")
            .relative()
            .child(run)
            .child(
                div()
                    .absolute()
                    .top(px(7.0))
                    .right(px(7.0))
                    .occlude()
                    .flex()
                    .gap(px(2.0))
                    .child(
                        secondary(copy_id, IconName::Copy, crate::i18n::tr("复制命令"))
                            .on_click(move |_, window, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(copy.clone()));
                                window.push_notification(
                                    notice_notification(crate::i18n::tr("命令已复制"), cx)
                                        .id::<CommandItem>(),
                                    cx,
                                );
                            }),
                    )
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
                    &format!("command-{}", confirm_id),
                    confirm_msg,
                    theme,
                    cx.listener(|this, _, _, cx| {
                        this.command_panel.pending_delete = None;
                        cx.notify();
                    }),
                    cx.listener(move |this, _, window, cx| {
                        this.delete_custom_command(&confirm_id, &confirm_title, window, cx);
                    }),
                ))
            })
            .into_any_element()
    }
}

fn render_delete_confirm(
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
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use kun_proto::CommandCollapseState;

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
                    command: "systemctl status app".into(),
                    group_id: "g1".into(),
                },
                CustomCommand {
                    id: "c2".into(),
                    name: "Logs".into(),
                    title: "Logs".into(),
                    description: String::new(),
                    command: "journalctl -u app".into(),
                    group_id: "g1".into(),
                },
                CustomCommand {
                    id: "c3".into(),
                    name: "Release".into(),
                    title: "Release".into(),
                    description: String::new(),
                    command: "./deploy.sh".into(),
                    group_id: "g2".into(),
                },
            ],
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
                    command: "echo orphan".into(),
                    group_id: "missing-group".into(),
                },
                CustomCommand {
                    id: "c1".into(),
                    name: "Check Cluster".into(),
                    title: "Check Cluster".into(),
                    description: String::new(),
                    command: "kubectl get pods".into(),
                    group_id: "dsc".into(),
                },
                CustomCommand {
                    id: "c2".into(),
                    name: "Tail Logs".into(),
                    title: "Tail Logs".into(),
                    description: String::new(),
                    command: "kubectl logs -f app".into(),
                    group_id: "dsc".into(),
                },
            ],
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
