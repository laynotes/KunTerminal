//! Unified Turn-based DevOps AI Copilot panel.
mod activity;
mod approval;
mod code;
mod composer;
mod context;
mod engine;
mod file_tools;
mod grants;
mod header;
mod history;
mod host;
mod ide;
mod model;
mod model_picker;
mod pictures;
mod plan_card;
mod policy;
mod queue;
mod quote;
mod route;
mod timeline;
mod waiting;

pub(crate) fn fallback_window_for_model(
    model: &str,
    settings: &kun_proto::AiContextSettings,
) -> u64 {
    context::fallback_window_for_model(model, settings)
}

use std::collections::HashMap;
use std::sync::Arc;

use gpui_kit::component::input::{InputEvent, TextareaState};
use gpui_kit::component::text::{MarkdownExtensions, TextView};
use gpui_kit::{
    AnyElement, AppContext, Context, Entity, FontWeight, ImageSource, SharedString, Window, div,
    prelude::*, px,
};
use kun_core::ConfigStore;
use kun_core::ai::{AiExecutionChannel, AiPolicyMode, Message, available_switch_actions};
use uuid::Uuid;

use super::PanelScroll;
use crate::app::ai_settings::AiProviders;
use crate::feedback::Timed;
use crate::i18n::tr;
use crate::terminal_view::TerminalSessionStatus;
use crate::theme::KunTheme;
use crate::views::controls::{enter_panel, small_icon_button};
pub(crate) use host::{AiHost, AiPanel, PanelEvent};
use model::{
    ActiveExecution, ArchivedChat, AutocompleteKind, ContextChip, KnowledgeRef, PendingToolAction,
    SavedScopeState, Turn,
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum SubDrawer {
    Memory,
    History,
}

struct Copilot {
    input: Entity<TextareaState>,
    scroll: PanelScroll,
    model_picker: model_picker::ModelPicker,
    policy_memory: policy::PolicyMemory,
    pub(super) policy_mode: AiPolicyMode,
    pub(super) channel: AiExecutionChannel,
    pub(super) allow_privilege_escalation: bool,
    pub(super) production_guard: bool,
    pub(super) include_terminal: bool,
    pub(super) include_memory: bool,
    ide_attachment: Option<ide::FileContext>,
    skill: Option<String>,
    attached_snippet: Option<String>,
    context_chips: Vec<ContextChip>,
    manual_knowledge_refs: Vec<KnowledgeRef>,
    quotes: Vec<String>,
    autocomplete: Option<AutocompleteKind>,
    autocomplete_index: usize,
    autocomplete_scroll: gpui_kit::ScrollHandle,
    image_dialog: Option<Uuid>,
    turns: Vec<Turn>,
    outbox: queue::Outbox,
    rollback_job: Option<file_tools::RollbackJob>,
    pending_action: Option<PendingToolAction>,
    pending_turn_id: Option<Uuid>,
    // One active turn per host or local pane. A pending approval on a hidden
    // host must not occupy another host's composer or cancellation control.
    executions: HashMap<String, ActiveExecution>,
    active_scope: String,
    saved_scopes: HashMap<String, SavedScopeState>,
    archives: HashMap<String, Vec<ArchivedChat>>,
    history: history::History,
    sub_drawer: Option<SubDrawer>,
    extensions: MarkdownExtensions,
    attachments: Vec<pictures::DraftImage>,
    auto_follow_bottom: bool,
    unread_below: bool,
    notice: Option<Timed<String>>,
    error: Option<Timed<String>>,
}

pub(super) fn ai_error(message: impl Into<String>, cx: &mut Context<AiPanel>) -> Timed<String> {
    Timed::new(message.into(), cx, |ws| ws.copilot.error = None)
}

pub(super) fn ai_notice(message: impl Into<String>, cx: &mut Context<AiPanel>) -> Timed<String> {
    Timed::new(message.into(), cx, |ws| ws.copilot.notice = None)
}

impl Copilot {
    fn execution(&self, scope: &str, id: Uuid) -> Option<&ActiveExecution> {
        self.executions.get(scope).filter(|exec| exec.turn_id == id)
    }

    fn execution_mut(&mut self, scope: &str, id: Uuid) -> Option<&mut ActiveExecution> {
        self.executions
            .get_mut(scope)
            .filter(|exec| exec.turn_id == id)
    }

    pub(super) fn is_active_turn_running(&self) -> bool {
        self.rollback_job.as_ref().is_some_and(|job| job.scope == self.active_scope)
            || self.executions.contains_key(&self.active_scope)
            || self
                .turns
                .iter()
                .any(|t| t.status.is_running() || t.has_running_tool())
    }

    pub(super) fn has_pending_plan(&self) -> bool {
        self.turns
            .iter()
            .any(|t| t.inline_plan.as_ref().is_some_and(|p| p.pending()))
    }

    pub(super) fn busy(&self) -> bool {
        self.rollback_job.is_some()
            || !self.executions.is_empty()
            || self.is_active_turn_running()
            || self.has_pending_plan()
            || self.pending_action.is_some()
    }

    pub(super) fn new(window: &mut Window, cx: &mut Context<AiPanel>) -> Self {
        policy::observe_changes(cx);
        cx.observe_global_in::<crate::i18n::Language>(window, |workspace, window, cx| {
            workspace.refresh_ai_placeholder(window, cx);
            cx.notify();
        })
        .detach();
        cx.observe_global::<AiProviders>(|panel, cx| {
            panel.history_preferences_changed(cx);
            cx.notify();
        })
        .detach();
        let input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder(tr("随心输入，@ 引用终端/主机，/ 使用技能"))
                .submit_on_enter(true)
                .auto_grow(2, 6)
        });
        let workspace = cx.weak_entity();
        cx.subscribe_in(
            &input,
            window,
            |workspace, _, event: &InputEvent, window, cx| match event {
                InputEvent::PressEnter { shift: false, .. } => {
                    if workspace.copilot.autocomplete.is_none() {
                        workspace.send_ai_message(window, cx);
                    }
                }
                InputEvent::Change => {
                    workspace.sync_image_tokens(window, cx);
                    workspace.sync_ai_autocomplete(cx);
                    cx.notify();
                }
                _ => {}
            },
        )
        .detach();
        let defaults = kun_core::config::AiToolPolicy::default();
        Self {
            input,
            scroll: PanelScroll::default(),
            model_picker: model_picker::ModelPicker::new(workspace, window, cx),
            policy_memory: policy::PolicyMemory::default(),
            policy_mode: defaults.mode,
            channel: defaults.channel,
            allow_privilege_escalation: defaults.allow_privilege,
            production_guard: defaults.guard_production,
            include_terminal: true,
            include_memory: true,
            ide_attachment: None,
            skill: None,
            attached_snippet: None,
            context_chips: Vec::new(),
            manual_knowledge_refs: Vec::new(),
            quotes: Vec::new(),
            autocomplete: None,
            autocomplete_index: 0,
            autocomplete_scroll: Default::default(),
            image_dialog: None,
            turns: Vec::new(),
            outbox: Default::default(),
            rollback_job: None,
            pending_action: None,
            pending_turn_id: None,
            executions: HashMap::new(),
            active_scope: String::new(),
            saved_scopes: HashMap::new(),
            archives: HashMap::new(),
            history: history::History::new(window, cx),
            sub_drawer: None,
            extensions: code::extensions(cx.weak_entity()),
            attachments: Vec::new(),
            auto_follow_bottom: true,
            unread_below: false,
            notice: None,
            error: None,
        }
    }
}

impl Drop for Copilot {
    fn drop(&mut self) {
        for (_, exec) in self.executions.drain() {
            if let Some(abort) = exec.llm_abort {
                abort.abort();
            }
            if let Some(cancel) = exec.tool_cancel {
                cancel.store(true, std::sync::atomic::Ordering::Release);
            }
            if let Some(abort) = exec.tool_abort {
                abort.abort();
            }
        }
    }
}

impl AiPanel {
    /// Layered Escape key handler for the AI drawer:
    /// 1) close autocomplete menu or sub-drawer,
    /// 2) cancel any in-flight turn / background tool,
    /// 3) otherwise return false so the caller collapses the drawer.
    pub(super) fn handle_ai_escape(&mut self, cx: &mut Context<Self>) -> bool {
        if self.copilot.autocomplete.is_some() {
            self.copilot.autocomplete = None;
            self.copilot.autocomplete_index = 0;
            cx.notify();
            return true;
        }
        if self.copilot.sub_drawer.is_some() {
            self.copilot.sub_drawer = None;
            cx.notify();
            return true;
        }
        if self.copilot.is_active_turn_running() {
            return self.abort_active_turn(cx);
        }
        false
    }

    fn start_new_ai_chat(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.abort_active_turn(cx);
        self.archive_active_chat();
        self.reset_chat_draft(window, cx);
    }

    fn archive_active_chat(&mut self) {
        let scope = self.copilot.active_scope.clone();
        let item = self.copilot.history.archive(&scope, &self.copilot.turns);
        if self.copilot.turns.is_empty() && self.copilot.outbox.is_empty() {
            return;
        }
        let archive = ArchivedChat {
            id: item.id,
            title: item.title,
            meta: item.preview,
            updated_ms: item.updated_ms,
            turns: std::mem::take(&mut self.copilot.turns),
            outbox: std::mem::take(&mut self.copilot.outbox),
        };
        let list = self.copilot.archives.entry(scope).or_default();
        list.insert(0, archive);
        list.truncate(self.copilot.history.limit);
    }

    fn reset_chat_draft(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.reset_images(window, cx);
        self.copilot.quotes.clear();
        self.copilot.pending_action = None;
        self.copilot.pending_turn_id = None;
        self.copilot.ide_attachment = None;
        self.copilot.sub_drawer = None;
        self.copilot.autocomplete = None;
        self.copilot.context_chips.clear();
        self.copilot.manual_knowledge_refs.clear();
        self.copilot.attached_snippet = None;
        self.copilot.notice = Some(ai_notice(tr("已归档当前对话并开启新会话"), cx));
        cx.focus_view(&self.copilot.input, window);
        cx.notify();
    }

    fn restore_archived_chat(&mut self, id: Uuid, window: &mut Window, cx: &mut Context<Self>) {
        let scope = self.copilot.active_scope.clone();
        let Some(found) = self.copilot.archives.get_mut(&scope).and_then(|list| {
            let index = list.iter().position(|a| a.id == id)?;
            Some(list.remove(index))
        }) else {
            return;
        };
        self.abort_active_turn(cx);
        self.archive_active_chat();
        self.copilot.history.activate(
            &scope,
            kun_core::ai::ChatSummary {
                id: found.id,
                title: found.title,
                preview: found.meta,
                updated_ms: found.updated_ms,
            },
        );
        // A restored queue only runs after an explicit resume.
        self.copilot.outbox = found.outbox;
        self.copilot.turns = found.turns;
        self.after_chat_restore(window, cx);
        cx.notify();
    }

    fn after_chat_restore(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.reset_images(window, cx);
        self.copilot.quotes.clear();
        self.copilot.pending_action = None;
        self.copilot.pending_turn_id = None;
        self.copilot.sub_drawer = None;
        self.copilot.auto_follow_bottom = true;
        self.copilot.scroll.handle.scroll_to_bottom();
    }

    // Bind the originating pane before changing the draft. The other surface
    // may have used this shared panel for a different connection.
    pub(crate) fn ask_with_selection(
        &mut self,
        host: AiHost,
        event: &crate::terminal_view::AskAiSelection,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if event.text.trim().is_empty() || !host.matches_session(&event.session_id, cx) {
            return false;
        }
        self.bind_host(host, window, cx);
        self.copilot.attached_snippet = Some(event.text.clone());
        // An explicit selection replaces the live @selection reference.
        self.copilot.context_chips.retain(|chip| chip.kind != model::ContextChipKind::TerminalSelection);
        self.copilot.sub_drawer = None;
        self.copilot.autocomplete = None;
        self.copilot.autocomplete_index = 0;
        self.copilot.error = None;
        self.focus_ai_input(window, cx);
        cx.notify();
        true
    }

    fn attach_terminal_selection(&mut self, cx: &mut Context<Self>) {
        let snippet = self
            .focused_pane_entity()
            .and_then(|pane| pane.read(cx).selected_ai_snippet());
        match snippet {
            Some(text) => {
                self.copilot.attached_snippet = Some(text);
                cx.notify();
            }
            None => {
                self.copilot.error = Some(ai_error("请先在终端中选中一段输出文本。", cx));
                cx.notify();
            }
        }
    }

    fn refresh_ai_placeholder(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.copilot.input.update(cx, |input, cx| {
            input.set_placeholder(tr("随心输入，@ 引用终端/主机，/ 使用技能"), window, cx);
        });
    }

    pub(crate) fn focus_ai_input(&self, window: &mut Window, cx: &mut Context<Self>) {
        cx.focus_view(&self.copilot.input, window);
    }

    pub(super) fn render_ai_panel(
        &self,
        width: f32,
        theme: &KunTheme,
        animate_enter: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let state = &self.copilot;
        let session_title = self.host.title.clone();
        let connection_id = self.host.connection_id.clone();
        let pane = self.focused_pane_entity();
        let session_active = pane
            .as_ref()
            .is_some_and(|pane| pane.read(cx).status == TerminalSessionStatus::Active);
        let has_selection = pane.is_some_and(|pane| pane.read(cx).selected_ai_snippet().is_some());
        let config = ConfigStore::default_store().load_readonly();
        let conn = connection_id
            .as_deref()
            .and_then(|id| config.state.connections.iter().find(|c| c.id == id));
        let production = self.host.production || conn.is_some_and(|c| c.marks.production);
        let switches = connection_id
            .as_deref()
            .map(|id| available_switch_actions(&config, id))
            .unwrap_or_default();
        let host_memory = connection_id.as_deref().and_then(|id| {
            config
                .state
                .ai_server_memories
                .iter()
                .find(|v| v["connectionId"].as_str() == Some(id))
                .cloned()
        });
        let default_switch = switches
            .first()
            .map(|s| s.strategy_display.clone());

        let sub_drawer_el = match state.sub_drawer {
            Some(SubDrawer::Memory) => {
                let notes = host_memory
                    .as_ref()
                    .and_then(|m| m["facts"]["notes"].as_str())
                    .unwrap_or(tr("暂无主机记忆，可在 AI 设置 → 主机记忆中自动采集或添加。"));
                let os = host_memory
                    .as_ref()
                    .and_then(|m| m["facts"]["os"].as_str());
                let app = self.app.clone();
                Some(
                    div()
                        .mx(px(10.0))
                        .mt(px(8.0))
                        .p(px(9.0))
                        .rounded(px(8.0))
                        .bg(theme.canvas)
                        .border_1()
                        .border_color(theme.line)
                        .flex()
                        .flex_col()
                        .gap(px(5.0))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.0))
                                .child(
                                    div()
                                        .min_w_0()
                                        .flex_1()
                                        .truncate()
                                        .text_xs()
                                        .font_weight(FontWeight::BOLD)
                                        .child(format!("{} · {session_title}", tr("主机记忆"))),
                                )
                                .child(
                                    small_icon_button(
                                        "ai-open-mem-settings",
                                        gpui_kit::assets::IconName::Settings,
                                        tr("去设置"),
                                    )
                                    .on_click(
                                        move |_, window, cx| {
                                            let _ = app.update(cx, |app, cx| {
                                                app.open_ai_memory_settings(window, cx);
                                            });
                                        },
                                    ),
                                ),
                        )
                        .when_some(os, |el, os| {
                            el.child(
                                div()
                                    .text_size(px(11.0))
                                    .text_color(theme.accent_text())
                                    .child(format!("OS: {os}")),
                            )
                        })
                        .child(
                            div()
                                .text_xs()
                                .text_color(theme.secondary_text())
                                .child(notes.to_owned()),
                        )
                        .into_any_element(),
                )
            }
            Some(SubDrawer::History) => Some(self.render_history(theme, cx)),
            None => None,
        };

        let panel = div()
            .id("ai-copilot")
            .w(px(width))
            .h_full()
            .min_h_0()
            .flex_shrink_0()
            .flex()
            .flex_col()
            .bg(theme.surface)
            .child(self.render_header(production, theme, cx))
            .children(sub_drawer_el)
            .child(self.render_ai_timeline(
                session_active,
                has_selection,
                default_switch,
                theme,
                cx,
            ))
            .child(self.render_ai_composer(
                width,
                production,
                &switches,
                host_memory.as_ref(),
                &config.state.ai_knowledge_documents,
                theme,
                cx,
            ));

        if animate_enter {
            enter_panel(panel, "ai-panel-enter", cx)
        } else {
            panel.into_any_element()
        }
    }
}

/// Renders a single message. Assistant replies render full-width and borderless
/// (no left robot avatar column or outer box) to maximize readability in narrow drawers.
pub(super) fn render_message(
    index: usize,
    message: &Message,
    theme: &KunTheme,
    extensions: &MarkdownExtensions,
) -> impl IntoElement + use<> {
    let user = message.role == "user";
    let content = TextView::markdown(
        SharedString::from(format!("ai-message-{index}")),
        message.content.clone(),
    )
    .selectable(true)
    .when(!user, |view| view.markdown_extensions(extensions.clone()))
    .image_source(|_| ImageSource::Custom(Arc::new(|_, _| None)))
    .on_link_click(|url, _, _, cx| {
        if url.starts_with("https://") || url.starts_with("http://") {
            cx.open_url(url);
        }
    });
    if user {
        div()
            .flex_shrink_0()
            .w_full()
            .flex()
            .justify_end()
            .child(
                div()
                    .min_w_0()
                    .max_w_full()
                    .px(px(10.0))
                    .py(px(7.0))
                    .rounded(px(10.0))
                    .border_1()
                    .border_color(theme.primary.opacity(0.28))
                    .bg(theme.primary_soft)
                    .text_size(px(13.0))
                    .child(content),
            )
            .into_any_element()
    } else {
        div()
            .flex_shrink_0()
            .w_full()
            .min_w_0()
            .px(px(2.0))
            .text_size(px(12.5))
            .text_color(theme.text)
            .child(content)
            .into_any_element()
    }
}
