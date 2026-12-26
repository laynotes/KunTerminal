//! The window owns one Copilot. A surface supplies its own target on mount.
//! Never hold an SSH session open after its owning tab or IDE has closed it.
use gpui_kit::{
    App, Context, Entity, EventEmitter, FocusHandle, KeyDownEvent, WeakEntity, Window, div,
    prelude::*,
};
use kun_proto::Connection;

use super::{Copilot, SavedScopeState};
#[cfg(test)]
mod tests;
use crate::app::KunTerminalApp;
use crate::i18n::tr;
use crate::terminal_view::TerminalView;
use crate::theme::{KunTheme, ThemeSkin};

pub(crate) enum PanelEvent {
    CloseDrawer,
    CloseIde,
    RevealIdeTerminal(String),
    OpenIdeTerminal(String),
    FileWritten {
        connection_id: String,
        switch_action_id: Option<String>,
        path: String,
    },
}

pub(crate) struct AiHost {
    pub(super) title: String,
    pub(super) connection_id: Option<String>,
    pub(super) production: bool,
    scope: String,
    pane: Option<WeakEntity<TerminalView>>,
    pub(super) ide: bool,
    pub(super) files: Option<super::ide::FileTarget>,
    pub(super) current_file: Option<super::ide::FileContext>,
}

impl AiHost {
    pub(super) fn is_local_terminal(&self) -> bool {
        !self.ide && self.connection_id.is_none() && self.pane.is_some()
    }

    pub(super) fn matches_session(&self, session_id: &str, cx: &App) -> bool {
        self.pane
            .as_ref()
            .and_then(WeakEntity::upgrade)
            .is_some_and(|pane| {
                let view = pane.read(cx);
                view.session_id == session_id && view.connection_id == self.connection_id
            })
    }

    pub(crate) fn terminal(pane: Option<&Entity<TerminalView>>, cx: &App) -> Self {
        let view = pane.map(|p| p.read(cx));
        let connection_id = view.and_then(|v| v.connection_id.clone());
        let scope = match (&connection_id, view) {
            (Some(id), _) => format!("conn:{id}"),
            (_, Some(v)) => format!("pane:{}", v.pane_id),
            _ => "global".to_owned(),
        };
        Self {
            title: view.map_or_else(|| tr("无活跃终端").to_owned(), |v| v.display_title()),
            scope,
            connection_id,
            production: false,
            pane: pane.map(Entity::downgrade),
            ide: false,
            files: None,
            current_file: None,
        }
    }

    pub(crate) fn ide(
        profile: Option<&Connection>,
        pane: Option<&Entity<TerminalView>>,
        cx: &App,
    ) -> Self {
        // A saved connection is sufficient for background tools, even before
        // the bottom terminal is opened. Never fall back to the terminal tab.
        let connection_id = profile.map(|p| p.id.clone());
        let pane =
            pane.filter(|p| connection_id.is_some() && p.read(cx).connection_id == connection_id);
        Self {
            scope: connection_id
                .as_ref()
                .map_or_else(|| "ide".to_owned(), |id| format!("conn:{id}")),
            title: profile.map_or_else(
                || tr("选择服务器连接…").to_owned(),
                |p| {
                    if p.name.trim().is_empty() {
                        format!("{}@{}", p.username, p.host)
                    } else {
                        p.name.clone()
                    }
                },
            ),
            production: profile.is_some_and(|p| p.marks.production),
            connection_id,
            pane: pane.map(Entity::downgrade),
            ide: true,
            files: None,
            current_file: None,
        }
    }
}

/// Immutable binding for a turn. A reconnect on the same pane is a new target.
#[derive(Clone, Debug)]
pub(super) struct TerminalTarget {
    pane: WeakEntity<TerminalView>,
    pub(super) pane_id: String,
    pub(super) session_id: String,
}

impl TerminalTarget {
    pub(super) fn capture(pane: &Entity<TerminalView>, cx: &App) -> Option<Self> {
        let view = pane.read(cx);
        (view.status == crate::terminal_view::TerminalSessionStatus::Active
            && !view.session_id.is_empty())
        .then(|| Self {
            pane: pane.downgrade(),
            pane_id: view.pane_id.clone(),
            session_id: view.session_id.clone(),
        })
    }

    pub(super) fn resolve(&self, cx: &App) -> Option<Entity<TerminalView>> {
        self.pane.upgrade().filter(|p| {
            let view = p.read(cx);
            view.status == crate::terminal_view::TerminalSessionStatus::Active
                && view.pane_id == self.pane_id
                && view.session_id == self.session_id
        })
    }
}

pub(crate) struct AiPanel {
    pub(super) copilot: Copilot,
    pub(super) host: AiHost,
    pub(super) app: WeakEntity<KunTerminalApp>,
    pub(crate) focus: FocusHandle,
    width: f32,
    theme: KunTheme,
    animate: bool,
    pub(super) file_dismissed: bool,
}

impl EventEmitter<PanelEvent> for AiPanel {}

impl AiPanel {
    pub(crate) fn new(
        app: WeakEntity<KunTerminalApp>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            copilot: Copilot::new(window, cx),
            host: AiHost::terminal(None, cx),
            app,
            focus: cx.focus_handle(),
            width: 380.,
            theme: KunTheme::for_skin(ThemeSkin::Paper),
            animate: false,
            file_dismissed: false,
        }
    }

    #[cfg(test)]
    pub(crate) fn busy(&self) -> bool {
        self.copilot.busy()
            || self.copilot.saved_scopes.values().any(|scope| {
                scope.pending_action.is_some()
                    || scope
                        .turns
                        .iter()
                        .any(|t| t.inline_plan.as_ref().is_some_and(|plan| plan.pending()))
            })
    }

    /// Reason to block an app update/restart (canonical Chinese message translated
    /// dynamically by `i18n::error`). Unlike `busy()`, only genuinely live work
    /// counts: dormant `Waiting`/`Paused` plan proposals, unexecuted approval
    /// prompts, and snapshots of inactive scopes do not run anything and must
    /// not block installation invisibly from the Settings tab.
    pub(crate) fn update_block_reason(&self) -> Option<&'static str> {
        let has_running_plan = |turns: &[super::model::Turn]| {
            turns.iter().any(|t| {
                t.inline_plan
                    .as_ref()
                    .is_some_and(|plan| plan.phase == super::model::PlanPhase::Running)
            })
        };
        if self.copilot.rollback_job.is_some() {
            Some("AI 助手正在回滚文件更改，请等待完成后再安装更新。")
        } else if !self.copilot.executions.is_empty()
            || self.copilot.turns.iter().any(|t| t.status.is_running())
            || has_running_plan(&self.copilot.turns)
            || self
                .copilot
                .saved_scopes
                .values()
                .any(|scope| has_running_plan(&scope.turns))
        {
            Some("AI 助手有正在执行的任务或回复，请先停止或等待完成后再安装更新。")
        } else {
            None
        }
    }

    pub(crate) fn mount(
        &mut self,
        host: AiHost,
        width: f32,
        theme: &KunTheme,
        animate: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.bind_host(host, window, cx);
        self.width = width;
        self.theme = theme.clone();
        self.animate = animate;
    }

    pub(super) fn bind_host(&mut self, host: AiHost, window: &mut Window, cx: &mut Context<Self>) {
        if self.host.scope != host.scope || self.host.current_file != host.current_file {
            self.file_dismissed = false;
        }
        self.copilot
            .bind_policy(&host.scope, host.connection_id.as_deref(), cx);
        self.host = host;
        let state = &mut self.copilot;
        // Drop a previously selected excerpt if the file account changed.
        // Switching editor tabs under the same account keeps the selection.
        if let Some(files) = &self.host.files
            && state.active_scope == self.host.scope
            && state
                .ide_attachment
                .as_ref()
                .is_some_and(|file| file.target != *files)
        {
            state.ide_attachment = None;
        }
        if self.host.scope == state.active_scope {
            return;
        }
        if let Some(active) = state.executions.get_mut(&state.active_scope) {
            active.advance_queue = false;
        }
        state.history.mount(&self.host.scope, window, cx);
        let previous = std::mem::replace(&mut state.active_scope, self.host.scope.clone());
        if previous.is_empty() {
            return;
        }
        state.saved_scopes.insert(
            previous,
            SavedScopeState {
                turns: std::mem::take(&mut state.turns),
                outbox: std::mem::take(&mut state.outbox),
                pending_action: state.pending_action.take(),
                pending_turn_id: state.pending_turn_id.take(),
                ide_attachment: state.ide_attachment.take(),
                draft: Some(state.input.read(cx).content()),
                quotes: std::mem::take(&mut state.quotes),
                attached_snippet: state.attached_snippet.take(),
                skill: state.skill.take(),
                context_chips: std::mem::take(&mut state.context_chips),
                manual_knowledge_refs: std::mem::take(&mut state.manual_knowledge_refs),
                attachments: std::mem::take(&mut state.attachments),
            },
        );
        let restored = state
            .saved_scopes
            .remove(&state.active_scope)
            .unwrap_or_default();
        state.turns = restored.turns;
        state.outbox = restored.outbox;
        state.pending_action = restored.pending_action;
        state.pending_turn_id = restored.pending_turn_id;
        state.ide_attachment = restored.ide_attachment.filter(|file| {
            self.host
                .files
                .as_ref()
                .is_none_or(|files| file.target == *files)
        });
        state.skill = restored.skill;
        state.attached_snippet = restored.attached_snippet;
        state.context_chips = restored.context_chips;
        state.manual_knowledge_refs = restored.manual_knowledge_refs;
        state.attachments = restored.attachments;
        state.quotes = restored.quotes;
        state.image_dialog = None;
        state.input.update(cx, |input, cx| {
            input.set_value(restored.draft.unwrap_or_else(|| "".into()), window, cx);
        });
        state.autocomplete = None;
        state.autocomplete_index = 0;
        state.sub_drawer = None;
        state.error = None;
        state.notice = None;
        state.auto_follow_bottom = true;
        state.unread_below = false;
        state.scroll.handle.scroll_to_bottom();
    }

    pub(super) fn focused_pane_entity(&self) -> Option<Entity<TerminalView>> {
        self.host.pane.as_ref()?.upgrade()
    }

    pub(super) fn dismiss(&self, cx: &mut Context<Self>) {
        cx.emit(if self.host.ide {
            PanelEvent::CloseIde
        } else {
            PanelEvent::CloseDrawer
        });
    }

    pub(super) fn focus_active_terminal(&self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(pane) = self.focused_pane_entity() {
            if self.host.ide {
                cx.emit(PanelEvent::RevealIdeTerminal(
                    pane.read(cx).session_id.clone(),
                ));
            } else {
                window.focus(&pane.read(cx).focus_handle.clone(), cx);
            }
        }
    }
}

impl Render for AiPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .track_focus(&self.focus)
            .when(self.host.ide, |el| {
                el.capture_key_down(cx.listener(|panel, event: &KeyDownEvent, _, cx| {
                    if event.keystroke.key == "escape"
                        && event.keystroke.modifiers == Default::default()
                    {
                        if !panel.handle_ai_escape(cx) {
                            panel.dismiss(cx);
                        }
                        cx.stop_propagation();
                    }
                }))
            })
            .child(self.render_ai_panel(self.width, &self.theme, self.animate, cx))
    }
}
