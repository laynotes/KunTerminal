use gpui_kit::assets::IconName;
use gpui_kit::component::button::ButtonVariants;
use gpui_kit::component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::component::menu::{DropdownMenu, PopupMenuItem};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::{Disableable, Icon, Sizable, WindowExt};
use gpui_kit::{
    AnyElement, AppContext, ClipboardItem, Context, Entity, FontWeight, KeyDownEvent, SharedString,
    Window, div, prelude::*, px,
};
use kun_core::ConfigStore;
use kun_proto::{CommandGroup, CommandState, CustomCommand};
use uuid::Uuid;

use super::{KunTheme, TerminalWorkspace};
use crate::terminal_view::TerminalSessionStatus;
use crate::views::controls::{
    action_button, enter_panel, icon_button, icon_tile, list_button, small_icon_button,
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

pub(super) struct CommandPanel {
    state: CommandState,
    search: Entity<InputState>,
    draft: Option<Draft>,
    error: Option<String>,
}

struct Draft {
    title: Entity<InputState>,
    command: Option<Entity<TextareaState>>,
    description: Option<Entity<InputState>>,
    group: Option<Entity<InputState>>,
}

#[derive(Clone)]
struct CommandItem {
    id: String,
    title: String,
    command: String,
    description: String,
    builtin: bool,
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
            error: None,
        }
    }

    fn groups(&self, query: &str) -> Vec<(String, String, Vec<CommandItem>)> {
        let builtins = BUILTIN
            .iter()
            .filter(|(id, _, _)| {
                !self
                    .state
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
            })
            .collect();
        let mut groups = vec![(
            "builtin".into(),
            crate::i18n::tr("内置命令").into(),
            builtins,
        )];
        for group in &self.state.groups {
            groups.push((
                format!("custom-{}", group.id),
                group.name.clone(),
                Vec::new(),
            ));
        }
        for command in self
            .state
            .commands
            .iter()
            .filter(|cmd| !cmd.command.is_empty())
        {
            let key = format!("custom-{}", command.group_id);
            let index = if let Some(index) = groups.iter().position(|(id, _, _)| id == &key) {
                index
            } else if groups.len() > 1 {
                1
            } else {
                groups.push((
                    "custom-default".into(),
                    crate::i18n::tr("自定义命令").into(),
                    Vec::new(),
                ));
                1
            };
            groups[index].2.push(CommandItem {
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
        if !query.is_empty() {
            for (_, label, items) in &mut groups {
                if !label.to_lowercase().contains(query) {
                    items.retain(|item| {
                        [&item.title, &item.command, &item.description, &item.id]
                            .iter()
                            .any(|v| v.to_lowercase().contains(query))
                    });
                }
            }
            groups.retain(|(_, label, items)| {
                !items.is_empty() || label.to_lowercase().contains(query)
            });
        }
        groups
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
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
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
            let input = cx.new(|cx| InputState::new(window, cx));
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
                                workspace.open_command_draft(true, window, cx)
                            });
                        }),
                )
                .item(
                    PopupMenuItem::new(crate::i18n::tr("新建分组"))
                        .icon(Icon::new(IconName::FolderPlus))
                        .on_click(move |_, window, cx| {
                            let _ = group_app.update(cx, |workspace, cx| {
                                workspace.open_command_draft(false, window, cx)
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
                if event.keystroke.key == "escape" && workspace.command_panel.draft.is_some() {
                    workspace.command_panel.draft = None;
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
                    .gap(px(6.0))
                    .border_b_1()
                    .border_color(theme.line_soft)
                    .child(icon_tile(theme, IconName::Terminal))
                    .child(
                        div()
                            .flex_1()
                            .text_xs()
                            .font_weight(FontWeight::BOLD)
                            .child(crate::i18n::tr("快捷命令")),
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
                div().px(px(12.0)).py(px(9.0)).flex_shrink_0().child(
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
                    .gap(px(8.0))
                    .px(px(11.0))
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
                    .children(groups.into_iter().map(|(id, title, items)| {
                        let open = searched
                            || panel.state.collapsed_groups.open_key == id
                            || (id == "builtin"
                                && panel.state.collapsed_groups.open_key.is_empty());
                        let key = id.clone();
                        let count = items.len();
                        div()
                            .id(SharedString::from(format!("command-group-{id}")))
                            .flex_shrink_0()
                            .flex()
                            .flex_col()
                            .gap(px(4.0))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(5.0))
                                    .px(px(5.0))
                                    .h(px(29.0))
                                    .rounded(px(5.0))
                                    .bg(theme.canvas)
                                    .child(
                                        list_button(
                                            SharedString::from(format!("toggle-{id}")),
                                            title,
                                            Some(if open {
                                                IconName::ChevronDown
                                            } else {
                                                IconName::ChevronRight
                                            }),
                                        )
                                        .ghost()
                                        .min_w_0()
                                        .flex_1()
                                        .h(px(24.0))
                                        .disabled(searched)
                                        .on_click(
                                            cx.listener(move |this, _, _, cx| {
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
                                            }),
                                        ),
                                    )
                                    .child(
                                        div()
                                            .flex_shrink_0()
                                            .px(px(5.0))
                                            .text_size(px(10.0))
                                            .text_color(theme.secondary_text())
                                            .child(count.to_string()),
                                    ),
                            )
                            .when(open, |el| {
                                el.children(items.into_iter().map(|item| {
                                    self.render_command_item(item, session_active, theme, cx)
                                }))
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
            .gap(px(6.0))
            .p(px(9.0))
            .rounded(px(7.0))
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
                        action_button("commands-cancel", crate::i18n::tr("取消")).on_click(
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
        let builtin = item.builtin;
        let workspace = cx.weak_entity();
        let secondary = |id, icon, label| {
            icon_button(id, icon, label)
                .opacity(0.0)
                .group_hover("command-card", |el| el.opacity(1.0))
                .focus_visible(|el| el.opacity(1.0))
        };
        let menu = secondary("command-actions", IconName::Ellipsis, crate::i18n::tr("命令操作")).dropdown_menu(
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
                            workspace.change_commands(
                                |state| {
                                    if builtin {
                                        if !state.hidden_builtin_commands.contains(&id) {
                                            state.hidden_builtin_commands.push(id);
                                        }
                                    } else {
                                        state.commands.retain(|command| command.id != id);
                                    }
                                },
                                cx,
                            );
                        });
                    }),
                )
            },
        );
        let run = gpui_kit::base::Button::new("command-run")
            .accessibility_label(format!("{} · {}", crate::i18n::tr("运行命令"), item.title))
            .disabled(!session_active)
            .w_full()
            .p(px(10.0))
            .border_1()
            .border_color(gpui_kit::transparent_black())
            .rounded(px(8.0))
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
            .gap(px(7.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .pr(px(60.0))
                    .child(icon_tile(theme, IconName::Play))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_sm()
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
                    .px(px(6.0))
                    .py(px(4.0))
                    .rounded(px(4.0))
                    .bg(theme.canvas)
                    .font_family("monospace")
                    .text_size(px(11.0))
                    .text_color(theme.muted_strong)
                    .child(item.command),
            );
        // Keep secondary actions outside the run target, including while a menu is open.
        div()
            .id(SharedString::from(format!("command-{}", item.id)))
            .group("command-card")
            .relative()
            .child(run)
            .child(
                div()
                    .absolute()
                    .top(px(11.0))
                    .right(px(10.0))
                    .occlude()
                    .flex()
                    .gap(px(2.0))
                    .child(
                        secondary("command-copy", IconName::Copy, crate::i18n::tr("复制命令"))
                            .on_click(move |_, window, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(copy.clone()));
                                window.push_notification(
                                    Notification::success(crate::i18n::tr("命令已复制"))
                                        .id::<CommandItem>(),
                                    cx,
                                );
                            }),
                    )
                    .child(menu),
            )
            .into_any_element()
    }
}
