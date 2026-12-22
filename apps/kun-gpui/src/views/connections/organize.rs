use super::*;
use crate::app::connections::{BatchAction, McpAccess};
use crate::app::mcp::State as McpState;
use crate::i18n::english;
use crate::persistence::DesktopRuntime;
use gpui_kit::{WeakEntity, component::menu::PopupMenu};
use kun_proto::McpPolicy;
use marks::Mark;

fn t(zh: &'static str, en: &'static str) -> &'static str {
    if english() { en } else { zh }
}

fn mcp_locked_label() -> &'static str {
    t(
        "请先关闭「全部允许 SSH 连接」",
        "Turn off “Allow all SSH connections” first",
    )
}

pub(super) fn mcp_badge(
    conn: &Connection,
    settings: &kun_proto::Settings,
    theme: &KunTheme,
) -> AnyElement {
    let mode = kun_core::mcp::effective_policy(conn, settings);
    let source = match McpAccess::from_connection(conn) {
        McpAccess::Mode(_) => t("单独设置", "Individual mode"),
        _ => t("跟随全局", "Use default"),
    };
    crate::views::controls::mcp_badge(theme, Some(mode))
        .id(SharedString::from(format!("connection-mcp-{}", conn.id)))
        .tooltip(move |window, cx| {
            let mode = crate::app::mcp::policy_label(mode);
            Tooltip::new(format!("MCP · {mode} · {source}")).build(window, cx)
        })
        .test_support()
        .into_any_element()
}

#[derive(Clone)]
struct Selection {
    app: WeakEntity<KunTerminalApp>,
    ids: Rc<Vec<String>>,
    groups: Rc<[String]>,
    current: Option<String>,
    ssh: bool,
    mcp_access: Option<McpAccess>,
    mcp_ids: Rc<Vec<String>>,
    marks: kun_proto::ConnectionMarks,
    busy: bool,
}

impl Selection {
    fn new(
        app: WeakEntity<KunTerminalApp>,
        rows: &[&Connection],
        groups: Vec<String>,
        busy: bool,
    ) -> Self {
        let mut marks = kun_proto::ConnectionMarks::default();
        for mark in Mark::ALL {
            mark.set(
                &mut marks,
                !rows.is_empty() && rows.iter().all(|row| mark.enabled(row.marks)),
            );
        }
        let current = rows
            .first()
            .map(|row| group_name(row))
            .filter(|key| rows.iter().all(|row| group_name(row) == *key))
            .map(str::to_owned);
        let eligible: Vec<_> = rows
            .iter()
            .copied()
            .filter(|c| kun_core::mcp::eligible(c))
            .collect();
        Self {
            app,
            ids: Rc::new(rows.iter().map(|row| row.id.clone()).collect()),
            groups: groups.into(),
            current,
            ssh: rows.iter().all(|row| !is_ftp(row)),
            mcp_access: eligible
                .first()
                .map(|c| McpAccess::from_connection(c))
                .filter(|access| {
                    eligible
                        .iter()
                        .all(|c| McpAccess::from_connection(c) == *access)
                }),
            mcp_ids: Rc::new(eligible.iter().map(|c| c.id.clone()).collect()),
            marks,
            busy,
        }
    }

    fn batch(&self, label: impl Into<SharedString>, action: BatchAction) -> PopupMenuItem {
        let ids = if matches!(&action, BatchAction::Mcp(_)) {
            self.mcp_ids.clone()
        } else {
            self.ids.clone()
        };
        let app = self.app.clone();
        PopupMenuItem::new(label)
            .disabled(self.busy)
            .on_click(move |_, window, cx| {
                let _ = app.update(cx, |app, cx| {
                    app.run_batch((*ids).clone(), action.clone(), window, cx)
                });
            })
    }

    fn mark(&self, mark: Mark) -> PopupMenuItem {
        let active = mark.enabled(self.marks);
        self.batch(mark.action(active), BatchAction::Mark(mark, !active))
            .icon(Icon::new(mark.icon(active)))
    }

    fn groups_menu(&self, menu: PopupMenu) -> PopupMenu {
        std::iter::once("")
            .chain(self.groups.iter().map(String::as_str))
            .fold(menu.scrollable(true), |menu, group| {
                let same = self.current.as_deref() == Some(group);
                menu.item(
                    self.batch(
                        group_label(group).to_owned(),
                        BatchAction::Move(group.into()),
                    )
                    .checked(same)
                    .disabled(self.busy || same),
                )
            })
    }

    fn move_menu(
        &self,
        menu: PopupMenu,
        window: &mut Window,
        cx: &mut Context<PopupMenu>,
    ) -> PopupMenu {
        let selection = self.clone();
        menu.submenu_with_icon(
            Some(Icon::new(IconName::Layers)),
            tr("移动到分组"),
            window,
            cx,
            move |sub, _, _| selection.groups_menu(sub),
        )
    }

    fn mcp_menu(
        &self,
        menu: PopupMenu,
        window: &mut Window,
        cx: &mut Context<PopupMenu>,
    ) -> PopupMenu {
        if self.mcp_ids.is_empty() || self.busy {
            return menu;
        }
        let selection = self.clone();
        menu.submenu_with_icon(
            Some(Icon::new(IconName::Link)),
            t("MCP 访问", "MCP access"),
            window,
            cx,
            move |sub, _, cx| selection.mcp_choices(sub, cx),
        )
    }

    fn mcp_choices(&self, menu: PopupMenu, cx: &App) -> PopupMenu {
        let state = cx.global::<McpState>();
        if state.allow_all_ssh {
            return menu.item(PopupMenuItem::new(mcp_locked_label()).disabled(true));
        }
        let mut menu = menu;
        if self.ids.len() != self.mcp_ids.len() {
            menu = menu.label(t("仅限可用 SSH 连接", "Eligible SSH connections only"));
        }
        if self.mcp_access.is_none() {
            menu = menu.label(t("所选连接的设置不同", "Mixed access settings"));
        }
        let choice = |access: McpAccess| {
            let same = self.mcp_access == Some(access);
            self.batch(access.label(state.policy), BatchAction::Mcp(access))
                .checked(same)
                .disabled(self.busy || same)
        };
        menu.item(choice(McpAccess::Inherit))
            .item(choice(McpAccess::Mode(McpPolicy::Strict)))
            .item(choice(McpAccess::Mode(McpPolicy::Standard)))
            .item(choice(McpAccess::Mode(McpPolicy::Open)))
            .separator()
            .item(choice(McpAccess::Deny))
    }

    fn more(&self, menu: PopupMenu, window: &mut Window, cx: &mut Context<PopupMenu>) -> PopupMenu {
        let menu = menu.item(self.mark(Mark::Production));
        if !self.ssh || self.busy {
            return menu;
        }
        let jump = self.clone();
        let login = self.clone();
        let retry = self.clone();
        menu.separator()
            .submenu_with_icon(
                Some(Icon::new(IconName::CornerDownRight)),
                t("设置跳板机", "Set jump host"),
                window,
                cx,
                move |sub, _, cx| {
                    let mut sub = sub
                        .scrollable(true)
                        .item(jump.batch(
                            t("跟随分组", "Inherit from group"),
                            BatchAction::Jump(JumpHostMode::Inherit, String::new()),
                        ))
                        .item(jump.batch(
                            tr("直连"),
                            BatchAction::Jump(JumpHostMode::Direct, String::new()),
                        ));
                    if let Some(owner) = jump.app.upgrade() {
                        for conn in owner.read(cx).saved_ssh_connections() {
                            if !jump.ids.contains(&conn.id) {
                                let title = format!("{} · {}", conn.name, conn.host);
                                sub = sub.item(jump.batch(
                                    title,
                                    BatchAction::Jump(JumpHostMode::Custom, conn.id),
                                ));
                            }
                        }
                    }
                    sub
                },
            )
            .submenu_with_icon(
                Some(Icon::new(IconName::Terminal)),
                t("登录后自动运行", "Run on login"),
                window,
                cx,
                move |sub, _, cx| {
                    let state = cx
                        .global::<DesktopRuntime>()
                        .config
                        .load_readonly()
                        .state
                        .commands;
                    let mut sub = sub.scrollable(true).item(
                        login.batch(t("不运行", "Do not run"), BatchAction::Login(String::new())),
                    );
                    for command in &state.commands {
                        if command.id.is_empty() {
                            continue;
                        }
                        let title = if command.title.is_empty() {
                            &command.name
                        } else {
                            &command.title
                        };
                        if title.trim().is_empty() {
                            continue;
                        }
                        let label = state
                            .groups
                            .iter()
                            .find(|g| g.id == command.group_id)
                            .map_or_else(|| title.clone(), |g| format!("{} / {title}", g.name));
                        sub = sub.item(login.batch(label, BatchAction::Login(command.id.clone())));
                    }
                    sub
                },
            )
            .submenu_with_icon(
                Some(Icon::new(IconName::RefreshCw)),
                t("自动重连", "Auto reconnect"),
                window,
                cx,
                move |sub, _, _| {
                    sub.item(retry.batch(
                        t("跟随全局", "Use global setting"),
                        BatchAction::Reconnect(None),
                    ))
                    .item(retry.batch(t("开启", "On"), BatchAction::Reconnect(Some(true))))
                    .item(retry.batch(t("关闭", "Off"), BatchAction::Reconnect(Some(false))))
                },
            )
    }
}

pub(super) fn toolbar(
    rows: &[&Connection],
    groups: &[String],
    busy: bool,
    theme: &KunTheme,
    cx: &Context<KunTerminalApp>,
) -> AnyElement {
    let busy = busy || rows.is_empty();
    let selection = Selection::new(cx.weak_entity(), rows, groups.to_vec(), busy);
    let n = rows.len();
    let selected = if english() {
        format!("{n} selected")
    } else {
        format!("已选 {n} 台")
    };
    let ids = selection.ids.clone();
    let move_selection = selection.clone();
    let more = selection.clone();
    let mcp = selection.clone();
    let locked = cx.global::<McpState>().allow_all_ssh;
    let connect = if n == 1 {
        tr("连接")
    } else {
        t("批量连接", "Connect all")
    };
    let connect_ssh_only = n > 1 && !selection.ssh;
    div()
        .id("connections-selection")
        .flex()
        .items_center()
        .flex_wrap()
        .gap(px(7.))
        .px(px(14.))
        .py(px(6.))
        .flex_shrink_0()
        .when(n > 0, |el| el.bg(theme.primary_soft))
        .border_b_1()
        .border_color(theme.line_soft)
        .text_xs()
        .text_color(if n > 0 {
            theme.accent_text()
        } else {
            theme.secondary_text()
        })
        .font_weight(FontWeight::MEDIUM)
        .child(selected)
        .child(
            micro_button("connections-batch-connect", connect)
                .primary()
                .disabled(connect_ssh_only || busy)
                .when(connect_ssh_only, |b| {
                    b.tooltip(t(
                        "批量连接仅支持 SSH，请取消选择 FTP 连接",
                        "Deselect FTP profiles to open SSH tabs",
                    ))
                })
                .on_click(cx.listener(move |app, _, window, cx| {
                    if let [id] = ids.as_slice() {
                        app.handle_connection_action(
                            ConnectionAction::OpenOrConnect(id.clone()),
                            window,
                            cx,
                        );
                    } else {
                        app.run_batch((*ids).clone(), BatchAction::Connect, window, cx)
                    }
                })),
        )
        .child(
            micro_button("connections-batch-move", tr("移动到分组"))
                .dropdown_caret(true)
                .disabled(busy)
                .dropdown_menu(move |menu, _, _| move_selection.groups_menu(menu)),
        )
        .children([Mark::Favorite, Mark::Pinned].map(|mark| {
            let active = mark.enabled(selection.marks);
            let ids = selection.ids.clone();
            micro_button(
                if mark == Mark::Favorite {
                    "connections-batch-favorite"
                } else {
                    "connections-batch-pin"
                },
                mark.action(active),
            )
            .icon(mark.icon(active))
            .disabled(busy)
            .on_click(cx.listener(move |app, _, window, cx| {
                app.run_batch((*ids).clone(), BatchAction::Mark(mark, !active), window, cx)
            }))
        }))
        .child(
            micro_button("connections-batch-mcp", t("MCP 访问", "MCP access"))
                .dropdown_caret(true)
                .disabled(busy || mcp.mcp_ids.is_empty() || locked)
                .when(locked, |b| b.tooltip(mcp_locked_label()))
                .when(!locked && n > 0 && mcp.mcp_ids.is_empty(), |b| {
                    b.tooltip(t("仅限可用 SSH 连接", "Eligible SSH connections only"))
                })
                .dropdown_menu(move |menu, _, cx| mcp.mcp_choices(menu, cx)),
        )
        .child(
            micro_button("connections-batch-more", t("更多", "More"))
                .dropdown_caret(true)
                .disabled(busy)
                .dropdown_menu(move |menu, window, cx| more.more(menu, window, cx)),
        )
        .child(div().flex_1())
        .child(
            micro_button(
                "connections-clear-selection",
                t("取消选择", "Clear selection"),
            )
            .ghost()
            .disabled(n == 0)
            .on_click(cx.listener(|app, _, window, cx| app.clear_connection_selection(window, cx))),
        )
        .into_any_element()
}

pub(super) fn undo_bar(
    moves: &[(String, String, String)],
    busy: bool,
    theme: &KunTheme,
    cx: &Context<KunTerminalApp>,
) -> AnyElement {
    let group = group_label(&moves[0].1);
    let n = moves.len();
    let message = if english() {
        format!("Moved {n} to “{group}”")
    } else {
        format!("已将 {n} 个连接移到「{group}」")
    };
    div()
        .flex()
        .items_center()
        .px(px(16.))
        .py(px(4.))
        .gap(px(6.))
        .flex_shrink_0()
        .bg(theme.primary_soft)
        .text_color(theme.accent_text())
        .text_xs()
        .child(Icon::new(IconName::CircleCheck).size(px(14.)))
        .child(div().flex_1().truncate().child(message))
        .child(
            micro_button("connection-undo", t("撤销移动", "Undo move"))
                .icon(IconName::Undo2)
                .disabled(busy)
                .on_click(cx.listener(|app, _, window, cx| app.undo_group_move(window, cx))),
        )
        .child(
            small_icon_button("dismiss-connection-undo", IconName::X, tr("关闭")).on_click(
                cx.listener(|app, _, _, cx| {
                    app.connection_ui.undo_move = None;
                    cx.notify();
                }),
            ),
        )
        .into_any_element()
}

pub(super) fn context_menu(
    menu: PopupMenu,
    owner: &WeakEntity<KunTerminalApp>,
    id: &str,
    connected: bool,
    busy: bool,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let Some(entity) = owner.upgrade() else {
        return menu;
    };
    let app = entity.read(cx);
    let visible = app.visible_connection_ids(cx);
    let selected = app.connection_ui.selected.contains(id);
    let rows: Vec<_> = visible
        .iter()
        .filter(|key| key.as_str() == id || (selected && app.connection_ui.selected.contains(*key)))
        .filter_map(|key| app.saved_connection(key))
        .collect();
    if rows.is_empty() {
        return menu;
    }
    let selection = Selection::new(owner.clone(), &rows, app.all_connection_group_names(), busy);
    let mut menu = menu.scrollable(true);
    if rows.len() > 1 {
        if selection.ssh {
            menu = menu.item(
                selection
                    .batch(t("批量连接", "Connect all"), BatchAction::Connect)
                    .icon(Icon::new(IconName::Play))
                    .disabled(busy),
            );
        }
        menu = selection
            .move_menu(menu, window, cx)
            .item(selection.mark(Mark::Favorite))
            .item(selection.mark(Mark::Pinned));
        menu = selection.mcp_menu(menu, window, cx);
        return selection.more(menu, window, cx);
    }
    let item = |label: &'static str, icon: IconName, action: ConnectionAction| {
        let owner = owner.clone();
        PopupMenuItem::new(label)
            .icon(Icon::new(icon))
            .disabled(busy)
            .on_click(move |_, window, cx| {
                let _ = owner.update(cx, |app, cx| {
                    app.handle_connection_action(action.clone(), window, cx)
                });
            })
    };
    let id = id.to_owned();
    menu = menu.item(item(
        if connected && selection.ssh {
            t("切换到终端", "Show terminal")
        } else {
            tr("连接")
        },
        IconName::Play,
        ConnectionAction::OpenOrConnect(id.clone()),
    ));
    if selection.ssh {
        menu = menu
            .item(item(
                t("在新标签中连接", "Connect in new tab"),
                IconName::SquareTerminal,
                ConnectionAction::Run(id.clone(), SshOperation::Connect),
            ))
            .item(item(
                t("打开 SFTP", "Open SFTP"),
                IconName::FolderOpen,
                ConnectionAction::Files(id.clone()),
            ));
    }
    if connected {
        menu = menu.item(item(
            tr("断开"),
            IconName::Power,
            ConnectionAction::Disconnect(id.clone()),
        ));
    }
    menu = selection.move_menu(menu.separator(), window, cx);
    for mark in Mark::ALL {
        menu = menu.item(selection.mark(mark));
    }
    menu = selection.mcp_menu(menu, window, cx);
    menu = menu.separator().item(item(
        t("复制 IP / 主机名", "Copy IP / hostname"),
        IconName::Copy,
        ConnectionAction::CopyHost(id.clone()),
    ));
    if selection.ssh {
        menu = menu.item(item(
            t("复制 SSH 命令", "Copy SSH command"),
            IconName::Terminal,
            ConnectionAction::CopySsh(id.clone()),
        ));
    }
    menu.item(item(
        tr("复制连接配置"),
        IconName::CopyPlus,
        ConnectionAction::Duplicate(id.clone()),
    ))
    .separator()
    .item(item(
        tr("编辑连接"),
        IconName::Pencil,
        ConnectionAction::Edit(id.clone()),
    ))
    .item(
        item(
            tr("删除连接"),
            IconName::Trash,
            ConnectionAction::Delete(id),
        )
        .danger(),
    )
}
