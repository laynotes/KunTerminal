use super::*;
use crate::persistence::DesktopRuntime;

// The same profile can appear in several splits. Keep the order and the pane IDs
// from the layout so the confirmation describes exactly what will be opened.
fn profiles(tab: &TerminalTab, cx: &App) -> Option<Vec<Connection>> {
    let mut layout = tab.layout.clone();
    let mut targets = Vec::new();
    for id in layout.pane_ids() {
        if let LayoutNode::Pane {
            connection_id: Some(profile),
            ..
        } = layout.pane_mut(&id)?
        {
            targets.push(profile.clone());
        }
    }
    if targets.is_empty() {
        return Some(Vec::new());
    }
    let runtime = cx
        .try_global::<DesktopRuntime>()
        .filter(|runtime| !runtime.quitting)?;
    let state = runtime.config.load_readonly().state;
    targets
        .into_iter()
        .map(|id| {
            state
                .connections
                .iter()
                .find(|conn| !id.is_empty() && conn.id == id && kun_core::is_ssh_capable(conn))
                .cloned()
        })
        .collect()
}

impl TerminalWorkspace {
    pub(in crate::terminal_workspace) fn reopen_tab(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(tab) = self.tab_tools.closed.last() else {
            return;
        };
        let Some(targets) = profiles(tab, cx) else {
            self.tab_tools.closed.pop();
            window.push_notification(
                warning_notification(tr("原连接配置已移除，无法重连"), cx),
                cx,
            );
            cx.notify();
            return;
        };
        let tab_id = tab.id.clone();
        if targets.is_empty() {
            self.restore_closed(&tab_id, targets, window, cx);
            return;
        }
        let destinations = targets
            .iter()
            .map(|conn| {
                let production = if conn.marks.production {
                    format!("[{}] ", marks::production_label())
                } else {
                    String::new()
                };
                format!(
                    "{production}{} · {}@{}:{}",
                    conn.name, conn.username, conn.host, conn.port
                )
            })
            .collect::<Vec<_>>();
        let prompt = crate::views::confirm::Confirm::new(
            gpui_kit::assets::IconName::ClockArrowLeft,
            t(
                "重新打开 SSH 会话？",
                "Reopen SSH sessions?",
            ),
            t("将新建以下会话并运行各自绑定的登录命令。", "These sessions will reconnect and run their configured login commands."),
            t("重新打开", "Reopen"),
        )
        .panel(destinations.join("\n"))
        .open(window, cx);
        cx.spawn_in(window, async move |this, cx| {
            if prompt.await.ok() == Some(true) {
                let _ = this.update_in(cx, |ws, window, cx| {
                    ws.restore_closed(&tab_id, targets, window, cx)
                });
            }
        })
        .detach();
    }

    fn restore_closed(
        &mut self,
        id: &str,
        targets: Vec<Connection>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(closed) = self.tab_tools.closed.last().filter(|tab| tab.id == id) else {
            return;
        };
        // The prompt may have stayed open while another window edited a profile.
        // Revalidate all splits before creating any panes. ConfigStore redacts secrets.
        if profiles(closed, cx).as_ref() != Some(&targets) {
            window.push_notification(
                warning_notification(
                    t(
                        "连接配置已变更，请重新打开标签并确认。",
                        "Connection changed. Reopen the tab to confirm again.",
                    ),
                    cx,
                ),
                cx,
            );
            return;
        }
        let mut tab = self.tab_tools.closed.pop().unwrap();
        let mut targets = targets.into_iter();
        for old in tab.layout.pane_ids() {
            let Some(node) = tab.layout.pane_mut(&old) else {
                continue;
            };
            let LayoutNode::Pane { connection_id, .. } = node else {
                continue;
            };
            let (key, entity) = if connection_id.is_some() {
                self.spawn_connecting_ssh(targets.next().expect("validated SSH pane"), None, cx)
            } else {
                self.spawn_local_pane(cx)
            };
            if tab.focused_pane_id == old {
                tab.focused_pane_id = key.clone();
            }
            let view = entity.read(cx);
            *node = pane_layout(&key, "", view.connection_id.as_deref(), &view.title);
            self.register_pane(key, entity, window, cx);
        }
        tab.id = format!("tab-{}", Uuid::new_v4());
        let next = tab.id.clone();
        let index = if tab.options.pinned {
            self.tabs.partition_point(|t| t.options.pinned)
        } else {
            self.tabs.len()
        };
        self.tabs.insert(index, tab);
        self.select_tab(Some(next), cx);
        self.focus_active_terminal(window, cx);
        cx.notify();
    }
}
