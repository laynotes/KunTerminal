use super::*;
use kun_core::resolve_jump_chain;

type Move = (String, String, String);

fn group(key: &str) -> &str {
    if key.is_empty() { tr("默认") } else { key }
}

// Compare effective routes after *all* moves. A selected bastion may change
// the route of a connection whose own group didn't change.
pub(super) fn impact(state: &LegacyConfigState, moves: &[Move]) -> Result<Option<String>, String> {
    let mut proposed = state.connections.clone();
    for (id, from, to) in moves {
        let Some(conn) = proposed
            .iter_mut()
            .find(|c| &c.id == id && group_name(c) == from)
        else {
            return Err(t(
                "原分组已变化，无法移动。",
                "The source group changed. Nothing moved.",
            )
            .into());
        };
        conn.group = to.clone();
    }
    let mut notes = Vec::new();
    for (old, new) in state.connections.iter().zip(&proposed) {
        if is_ftp(new) {
            continue;
        }
        let previous = resolve_jump_chain(old, &state.connections, &state.group_jump_hosts);
        let next = resolve_jump_chain(new, &proposed, &state.group_jump_hosts);
        let names = |chain: &kun_core::ResolvedJumpChain| {
            if chain.hops.is_empty() {
                tr("直连").to_owned()
            } else {
                chain
                    .hops
                    .iter()
                    .map(|h| h.name.as_str())
                    .collect::<Vec<_>>()
                    .join(" → ")
            }
        };
        match (previous, next) {
            (Ok(before), Ok(after))
                if before
                    .hops
                    .iter()
                    .map(|c| &c.id)
                    .ne(after.hops.iter().map(|c| &c.id)) =>
            {
                notes.push(format!(
                    "{} · {}  →  {}",
                    new.name,
                    names(&before),
                    names(&after)
                ));
            }
            (Err(_), Ok(after)) => notes.push(format!(
                "{} · {}  →  {}",
                new.name,
                tr("链路异常"),
                names(&after)
            )),
            (Err(before), Err(after)) if old.group == new.group && before == after => {}
            (_, Err(error)) => return Err(error.to_user_message()),
            _ => {}
        }
        if old.group == new.group {
            continue;
        }
        let count = |c: &Connection| {
            state
                .port_forwards
                .iter()
                .filter(|r| r.is_shared() && r.applies_to(c))
                .count()
        };
        let (removed, added) = (count(old), count(new));
        if removed + added > 0 {
            notes.push(if english() {
                format!(
                    "{} · Shared forwards removed {removed}, inherited {added}",
                    new.name
                )
            } else {
                format!(
                    "{} · 移除 {removed} 条转发，继承 {added} 条转发",
                    new.name
                )
            });
        }
    }
    if notes.is_empty() {
        return Ok(None);
    }
    let count = notes.len();
    notes.truncate(7);
    if count > 7 {
        notes.push(if english() {
            format!("… and {} more changes", count - 7)
        } else {
            format!("另有 {} 项变化", count - 7)
        });
    }
    Ok(Some(notes.join("\n")))
}

impl KunTerminalApp {
    pub(crate) fn move_connections(
        &mut self,
        ids: Vec<String>,
        group: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut moves = Vec::new();
        for id in ids {
            let Some(conn) = self.saved_connection(&id) else {
                return;
            };
            let from = group_name(conn).to_owned();
            if from != group {
                moves.push((id, from, group.clone()));
            }
        }
        self.request_move(moves, false, window, cx);
    }

    pub(crate) fn undo_group_move(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(moves) = self.connection_ui.undo_move.as_deref() {
            self.request_move(moves.clone(), true, window, cx);
        }
    }

    fn request_move(
        &mut self,
        moves: Vec<Move>,
        undo: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.connection_ui.progress.is_some() || moves.is_empty() {
            return;
        }
        let snapshot = self.list_snapshot();
        let details = match impact(&snapshot, &moves) {
            Err(error) => {
                window.push_notification(warning_notification(error, cx), cx);
                return;
            }
            Ok(None) => return self.finish_move(moves, undo, &snapshot, cx),
            Ok(Some(details)) => details,
        };
        let to = group(&moves[0].2);
        let count = moves.len();
        let title = if undo {
            t("将连接移回原分组？", "Restore the previous groups?").into()
        } else if english() {
            format!("Move {count} connections?")
        } else {
            format!("移动 {count} 个连接？")
        };
        let button = if undo {
            t("撤销移动", "Undo move")
        } else {
            t("确认移动", "Move")
        };
        let destination = if undo { String::new() } else {
            format!("{} · {to}", t("目标分组", "Destination group"))
        };
        let answer = crate::views::confirm::Confirm::new(
            gpui_kit::assets::IconName::FolderSync,
            title,
            &destination,
            button,
        )
        .panel(details)
        .warning(t(
            "终端保持连接。失效的共享转发将停止，新规则在下次连接时按设置启动。",
            "Terminals stay connected. Removed shared forwards stop. New rules follow their startup settings on next connection.",
        ))
        .open(window, cx);
        cx.spawn(async move |this, cx| {
            if answer.await.ok() == Some(true) {
                let _ = this.update(cx, |app, cx| app.finish_move(moves, undo, &snapshot, cx));
            }
        })
        .detach();
    }

    fn finish_move(
        &mut self,
        moves: Vec<Move>,
        undo: bool,
        expected: &LegacyConfigState,
        cx: &mut Context<Self>,
    ) {
        if !self.commit_organization(ConnectionChange::Move(moves.clone()), expected, cx) {
            return;
        }
        let manager = &cx.global::<DesktopRuntime>().port_forwards;
        for (id, from, _) in &moves {
            for rule in expected
                .port_forwards
                .iter()
                .filter(|r| r.is_shared() && r.group.trim() == from)
            {
                manager.clear_state_for_connection(&rule.id, id);
            }
        }
        self.terminal_workspace.update(cx, |ws, cx| {
            ws.sync_port_forward_ticker(cx);
            cx.notify();
        });
        self.connection_ui.clear_selection();
        self.connection_ui.undo_move = (!undo).then(|| {
            let reverse = moves
                .into_iter()
                .map(|(id, from, to)| (id, to, from))
                .collect();
            Timed::new(reverse, cx, |app| app.connection_ui.undo_move = None)
        });
        cx.notify();
    }
}
