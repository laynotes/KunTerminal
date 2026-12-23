mod agent;
mod code;
mod model_picker;
mod tasks;
mod waiting;

use crate::feedback::Timed;
use std::collections::HashMap;
use std::fs::File;
use std::io::Read;
use std::path::Path;
use std::sync::Arc;

use base64::Engine;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::ButtonVariants;
use gpui_kit::component::input::{InputEvent, Textarea, TextareaState};
use gpui_kit::component::menu::{DropdownMenu, PopupMenuItem};
use gpui_kit::component::popover::Popover;
use gpui_kit::component::text::{MarkdownExtensions, TextView};
use gpui_kit::component::{Disableable, Icon, Selectable};
use gpui_kit::{
    Anchor, AnyElement, AppContext, Context, Entity, FontWeight, ImageSource, PathPromptOptions,
    SharedString, Window, div, prelude::*, px,
};
use kun_core::ConfigStore;
use kun_core::ai::{
    AiExecutionChannel, AiPolicyMode, AiToolCall, Attachment, BUILTIN_SKILLS, ChatRequest,
    Message, Reply, StreamEvent, SwitchActionInfo, available_switch_actions, match_knowledge_docs,
    redact, start_chat_stream,
};
use uuid::Uuid;

use super::{PanelScroll, TerminalWorkspace};
use crate::app::ai_settings::AiProviders;
use crate::i18n::tr;
use crate::terminal_view::TerminalSessionStatus;
use crate::theme::KunTheme;
use crate::views::controls::{
    compact_button, enter_feedback, enter_panel, icon_button, icon_tile, micro_button,
    small_icon_button, toggle_button,
};
use agent::{AgentTrace, ArchivedChat, PendingToolAction, SavedScopeState};
use tasks::Task;

const IMAGE_LIMIT: usize = 5 * 1024 * 1024;
const MAX_REACT_STEPS: usize = 8;

#[derive(Clone, Copy, PartialEq, Eq)]
enum SubDrawer {
    Memory,
    History,
}

pub(super) struct Copilot {
    input: Entity<TextareaState>,
    scroll: PanelScroll,
    model_picker: model_picker::ModelPicker,
    pub(super) policy_mode: AiPolicyMode,
    pub(super) channel: AiExecutionChannel,
    pub(super) allow_privilege_escalation: bool,
    pub(super) production_guard: bool,
    pub(super) include_terminal: bool,
    pub(super) include_memory: bool,
    pub(super) session_allow_ro_priv: bool,
    skill: Option<String>,
    attached_snippet: Option<String>,
    transcript: Vec<Message>,
    streaming_reply: Option<String>,
    traces: Vec<AgentTrace>,
    pending_action: Option<PendingToolAction>,
    memory_proposal: Option<String>,
    hit_knowledge: Vec<String>,
    react_steps: usize,
    active_scope: String,
    saved_scopes: HashMap<String, SavedScopeState>,
    archives: HashMap<String, Vec<ArchivedChat>>,
    sub_drawer: Option<SubDrawer>,
    extensions: MarkdownExtensions,
    attachments: Vec<Attachment>,
    job: Option<tokio::task::AbortHandle>,
    task: Option<Task>,
    error: Option<Timed<String>>,
}

fn ai_error(message: impl Into<String>, cx: &mut Context<TerminalWorkspace>) -> Timed<String> {
    Timed::new(message.into(), cx, |ws| ws.copilot.error = None)
}

impl Copilot {
    pub(super) fn busy(&self) -> bool {
        self.job.is_some()
            || self.task.as_ref().is_some_and(Task::pending)
            || self.pending_action.is_some()
            || self.traces.iter().any(|t| t.success.is_none())
    }

    pub(super) fn new(window: &mut Window, cx: &mut Context<TerminalWorkspace>) -> Self {
        cx.observe_global_in::<crate::i18n::Language>(window, |workspace, window, cx| {
            workspace.refresh_ai_placeholder(window, cx);
            cx.notify();
        })
        .detach();
        cx.observe_global::<AiProviders>(|workspace, cx| {
            if workspace.drawer == Some(super::Drawer::Ai) {
                cx.notify();
            }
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
                    workspace.send_ai_message(window, cx)
                }
                InputEvent::Change => cx.notify(),
                _ => {}
            },
        )
        .detach();
        let default_policy = AiPolicyMode::from_mcp(
            ConfigStore::default_store()
                .load_readonly()
                .state
                .settings
                .mcp_policy,
        );
        Self {
            input,
            scroll: PanelScroll::default(),
            model_picker: model_picker::ModelPicker::new(workspace, window, cx),
            policy_mode: default_policy,
            channel: AiExecutionChannel::BackgroundSsh,
            allow_privilege_escalation: true,
            production_guard: true,
            include_terminal: true,
            include_memory: true,
            session_allow_ro_priv: false,
            skill: None,
            attached_snippet: None,
            transcript: Vec::new(),
            streaming_reply: None,
            traces: Vec::new(),
            pending_action: None,
            memory_proposal: None,
            hit_knowledge: Vec::new(),
            react_steps: 0,
            active_scope: String::new(),
            saved_scopes: HashMap::new(),
            archives: HashMap::new(),
            sub_drawer: None,
            extensions: code::extensions(cx.weak_entity()),
            attachments: Vec::new(),
            job: None,
            task: None,
            error: None,
        }
    }
}

impl Drop for Copilot {
    fn drop(&mut self) {
        if let Some(job) = &self.job {
            job.abort();
        }
    }
}

impl TerminalWorkspace {
    fn current_ai_scope(&self, cx: &Context<Self>) -> String {
        self.focused_pane_entity()
            .map(|pane| {
                let view = pane.read(cx);
                if let Some(conn_id) = &view.connection_id {
                    format!("conn:{conn_id}")
                } else {
                    format!("pane:{}", view.pane_id)
                }
            })
            .unwrap_or_else(|| "global".to_owned())
    }

    /// Keep per-host / per-pane AI conversations strictly isolated when switching tabs.
    pub(super) fn sync_ai_scope(&mut self, cx: &Context<Self>) {
        let target = self.current_ai_scope(cx);
        if self.copilot.active_scope == target {
            return;
        }
        if !self.copilot.active_scope.is_empty() {
            let old_key = self.copilot.active_scope.clone();
            let snapshot = SavedScopeState {
                transcript: std::mem::take(&mut self.copilot.transcript),
                traces: std::mem::take(&mut self.copilot.traces),
                hit_knowledge: std::mem::take(&mut self.copilot.hit_knowledge),
                memory_proposal: self.copilot.memory_proposal.take(),
                session_allow_ro_priv: self.copilot.session_allow_ro_priv,
            };
            self.copilot.saved_scopes.insert(old_key, snapshot);
        }
        if let Some(restored) = self.copilot.saved_scopes.remove(&target) {
            self.copilot.transcript = restored.transcript;
            self.copilot.traces = restored.traces;
            self.copilot.hit_knowledge = restored.hit_knowledge;
            self.copilot.memory_proposal = restored.memory_proposal;
            self.copilot.session_allow_ro_priv = restored.session_allow_ro_priv;
        } else {
            self.copilot.transcript.clear();
            self.copilot.traces.clear();
            self.copilot.hit_knowledge.clear();
            self.copilot.memory_proposal = None;
            self.copilot.session_allow_ro_priv = false;
        }
        self.copilot.pending_action = None;
        self.copilot.streaming_reply = None;
        self.copilot.sub_drawer = None;
        self.copilot.active_scope = target;
    }

    fn start_new_ai_chat(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.sync_ai_scope(cx);
        if let Some(job) = self.copilot.job.take() {
            job.abort();
        }
        if !self.copilot.transcript.is_empty() {
            let title = self
                .copilot
                .transcript
                .iter()
                .find(|m| m.role == "user")
                .map(|m| m.content.chars().take(42).collect::<String>())
                .unwrap_or_else(|| tr("历史对话").to_owned());
            let steps = self.copilot.traces.len();
            let meta = format!(
                "{} · {} {}",
                jiff::ZonedDateTime::now().strftime("%H:%M"),
                steps,
                tr("步")
            );
            let archive = ArchivedChat {
                id: Uuid::new_v4(),
                title,
                meta,
                transcript: std::mem::take(&mut self.copilot.transcript),
                traces: std::mem::take(&mut self.copilot.traces),
            };
            let scope = self.copilot.active_scope.clone();
            let list = self.copilot.archives.entry(scope).or_default();
            list.insert(0, archive);
            list.truncate(20);
        }
        self.copilot.streaming_reply = None;
        self.copilot.pending_action = None;
        self.copilot.memory_proposal = None;
        self.copilot.hit_knowledge.clear();
        self.copilot.task = None;
        self.copilot.react_steps = 0;
        self.copilot.session_allow_ro_priv = false;
        self.copilot.sub_drawer = None;
        cx.focus_view(&self.copilot.input, window);
        cx.notify();
    }

    fn restore_archived_chat(&mut self, id: Uuid, cx: &mut Context<Self>) {
        let scope = self.copilot.active_scope.clone();
        let Some(found) = self
            .copilot
            .archives
            .get(&scope)
            .and_then(|list| list.iter().find(|a| a.id == id))
            .cloned()
        else {
            return;
        };
        if let Some(job) = self.copilot.job.take() {
            job.abort();
        }
        self.copilot.transcript = found.transcript;
        self.copilot.traces = found.traces;
        self.copilot.pending_action = None;
        self.copilot.streaming_reply = None;
        self.copilot.sub_drawer = None;
        self.copilot.scroll.handle.scroll_to_bottom();
        cx.notify();
    }

    fn compact_ai_history(&mut self, cx: &mut Context<Self>) {
        if self.copilot.transcript.len() <= 4 {
            return;
        }
        let keep_from = self.copilot.transcript.len().saturating_sub(4);
        let summary_count = keep_from;
        let mut compacted = vec![Message {
            role: "assistant".into(),
            content: format!("（已压缩较早的 {summary_count} 条对话历史以释放上下文）"),
        }];
        compacted.extend(self.copilot.transcript.drain(keep_from..));
        self.copilot.transcript = compacted;
        cx.notify();
    }

    fn send_quick_prompt(&mut self, prompt: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.copilot
            .input
            .update(cx, |input, cx| input.set_value(prompt, window, cx));
        self.send_ai_message(window, cx);
    }

    fn send_ai_message(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.sync_ai_scope(cx);
        let prompt = self.copilot.input.read(cx).value().trim().to_owned();
        let providers = cx.global::<AiProviders>();
        if prompt.is_empty()
            || self.copilot.job.is_some()
            || providers.saving
            || providers.local_unavailable()
        {
            return;
        }
        if !self.copilot.attachments.is_empty() && !providers.supports_images() {
            self.copilot.error = Some(ai_error("请移除图片或选择支持图片的模型", cx));
            cx.notify();
            return;
        }
        if self.copilot.pending_action.is_some() {
            self.copilot.error = Some(ai_error("请先处理当前待确认的操作卡片。", cx));
            cx.notify();
            return;
        }

        // Support typing `/skill query` directly.
        let mut effective_prompt = prompt.clone();
        if let Some(first_word) = prompt.split_whitespace().next()
            && first_word.starts_with('/')
            && let Some(skill) = BUILTIN_SKILLS
                .iter()
                .find(|s| s.slash.eq_ignore_ascii_case(first_word))
        {
            self.copilot.skill = Some(skill.id.to_owned());
            let rest = prompt[first_word.len()..].trim();
            effective_prompt = if rest.is_empty() {
                skill.name.to_owned()
            } else {
                rest.to_owned()
            };
        }

        let attachments = std::mem::take(&mut self.copilot.attachments);
        let snippet = self.copilot.attached_snippet.take();
        self.copilot
            .input
            .update(cx, |input, cx| input.set_value("", window, cx));
        let mut display_user = redact(&effective_prompt);
        if let Some(s) = &snippet {
            display_user.push_str(&format!("\n\n```\n{}\n```", redact(s)));
        }
        self.copilot.transcript.push(Message {
            role: "user".into(),
            content: display_user,
        });
        self.copilot.react_steps = 0;
        self.copilot.error = None;
        self.copilot.scroll.handle.scroll_to_bottom();
        self.dispatch_ai_turn(effective_prompt, attachments, snippet, window, cx);
    }

    pub(super) fn continue_react_with_observation(
        &mut self,
        observation: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.copilot.react_steps >= MAX_REACT_STEPS {
            self.copilot.transcript.push(Message {
                role: "assistant".into(),
                content: tr("已达到单轮自主排查步数上限，请查看上方步骤结果或继续提问。").into(),
            });
            self.copilot.scroll.handle.scroll_to_bottom();
            cx.notify();
            return;
        }
        self.copilot.react_steps += 1;
        let prompt = format!(
            "Tool execution observation (step {}):\n{}\n\nAnalyze this result. If further inspection or fix is needed, call the next tool; otherwise provide a clear root-cause summary in the user's language.",
            self.copilot.react_steps,
            redact(&observation)
        );
        self.dispatch_ai_turn(prompt, Vec::new(), None, window, cx);
    }

    fn dispatch_ai_turn(
        &mut self,
        prompt: String,
        attachments: Vec<Attachment>,
        snippet: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (pane_id, session_id, host_name, connection_id, terminal_ctx) =
            self.focused_pane_entity().map_or_else(
                || (None, None, tr("无活跃终端").to_owned(), None, String::new()),
                |pane| {
                    let view = pane.read(cx);
                    (
                        Some(view.pane_id.clone()),
                        (view.status == TerminalSessionStatus::Active)
                            .then(|| view.session_id.clone()),
                        view.display_title(),
                        view.connection_id.clone(),
                        if self.copilot.include_terminal {
                            view.ai_context()
                        } else {
                            String::new()
                        },
                    )
                },
            );
        let store = ConfigStore::default_store();
        let config = store.load_readonly();
        let conn_info = connection_id
            .as_deref()
            .and_then(|id| config.state.connections.iter().find(|c| c.id == id));
        let production = conn_info.is_some_and(|c| c.marks.production);
        let conn_group = conn_info.map(|c| c.group.as_str());
        let switches: Vec<SwitchActionInfo> = connection_id
            .as_deref()
            .map(|id| available_switch_actions(&config, id))
            .unwrap_or_default();

        let agent_enabled = self.copilot.policy_mode != AiPolicyMode::ReadOnly;
        let mut instructions = String::new();
        if agent_enabled {
            instructions.push_str(
                "You are an autonomous DevOps troubleshooting agent. Prefer read-only inspection first. When you need to inspect or act on the server, invoke tools (or return JSON {\"reply\":\"...\",\"tool_call\":{...}}). Never request or print passwords. ",
            );
            if self.copilot.allow_privilege_escalation && !switches.is_empty() {
                instructions.push_str("Available desktop-isolated switch_user actions (passwords are held securely by the desktop, never ask user for passwords): ");
                for sw in &switches {
                    instructions.push_str(&format!(
                        "[id={}, name={}, target={}, via={}, default={}] ",
                        sw.id, sw.name, sw.target_user, sw.strategy_display, sw.is_default
                    ));
                }
                instructions.push_str(
                    "If a command fails with Permission denied or requires root/privileged access, pass the matching `switch_action_id` in `exec_command`. ",
                );
            }
            if production {
                instructions.push_str(
                    "WARNING: This host is marked PRODUCTION. Always verify safely before any mutation and explain rollback steps. ",
                );
            }
        } else {
            instructions.push_str(
                "Read-only Q&A mode: explain and suggest commands in Markdown; do not invoke mutating tools. ",
            );
        }

        if let Some(skill_id) = &self.copilot.skill {
            if let Some(builtin) = BUILTIN_SKILLS.iter().find(|s| s.id == skill_id) {
                instructions.push_str(builtin.instructions);
                instructions.push(' ');
            } else if let Some(item) = config
                .state
                .custom_ai_skills
                .iter()
                .find(|item| item["id"].as_str() == Some(skill_id.as_str()))
            {
                instructions.push_str(
                    &item["instructions"]
                        .as_str()
                        .unwrap_or_default()
                        .chars()
                        .take(1500)
                        .collect::<String>(),
                );
                instructions.push(' ');
            }
        }

        let (mut context, hit_titles) = build_context(
            &prompt,
            terminal_ctx,
            connection_id.as_deref(),
            conn_group,
            self.copilot.include_memory,
            &config,
        );
        if let Some(s) = snippet {
            context.push_str(&format!("\nUser-selected terminal snippet:\n{s}"));
        }
        if !hit_titles.is_empty() {
            self.copilot.hit_knowledge = hit_titles;
        }

        let goal = redact(&prompt);
        let request = ChatRequest {
            history: self
                .copilot
                .transcript
                .iter()
                .rev()
                .take(16)
                .cloned()
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
                .collect(),
            prompt,
            context,
            instructions,
            attachments,
            enable_tools: agent_enabled,
            allow_privilege_escalation: self.copilot.allow_privilege_escalation
                && !switches.is_empty(),
            has_ssh_connection: connection_id.is_some(),
        };

        let result = store
            .load_ai_provider()
            .and_then(|provider| start_chat_stream(provider, request));
        match result {
            Ok((abort, rx)) => {
                self.copilot.job = Some(abort);
                self.copilot.streaming_reply = Some(String::new());
                cx.spawn_in(window, async move |this, cx| {
                    while let Ok(event) = rx.recv().await {
                        match event {
                            StreamEvent::Delta(chunk) => {
                                let _ = this.update(cx, |ws, cx| {
                                    if let Some(buf) = ws.copilot.streaming_reply.as_mut() {
                                        buf.push_str(&chunk);
                                    }
                                    let scroll = &ws.copilot.scroll.handle;
                                    if scroll.max_offset().y + scroll.offset().y <= px(48.0) {
                                        scroll.scroll_to_bottom();
                                    }
                                    cx.notify();
                                });
                            }
                            StreamEvent::Done(Reply {
                                mut text,
                                commands,
                                mut tool_calls,
                            }) => {
                                let _ = this.update_in(cx, |ws, window, cx| {
                                    ws.copilot.job = None;
                                    ws.copilot.streaming_reply = None;
                                    // In agent mode without native tool_calls:
                                    // - a single suggested command becomes an inline ReAct tool call
                                    // - a multi-step command plan populates the interactive Task checklist
                                    if agent_enabled && tool_calls.is_empty() && !commands.is_empty()
                                    {
                                        if commands.len() == 1 {
                                            if let Some(first) = commands.first() {
                                                tool_calls.push(AiToolCall::ExecCommand {
                                                    command: first.command.clone(),
                                                    switch_action_id: None,
                                                    reason: first.description.clone(),
                                                });
                                            }
                                        } else if session_id.is_some() {
                                            ws.copilot.task = Some(Task::new(
                                                goal.clone(),
                                                pane_id.clone(),
                                                session_id.clone(),
                                                commands,
                                            ));
                                            ws.save_ai_task(cx);
                                        }
                                    } else if !agent_enabled {
                                        for command in &commands {
                                            code::append_suggestion(&mut text, command);
                                        }
                                    }
                                    if !text.trim().is_empty() {
                                        ws.copilot.transcript.push(Message {
                                            role: "assistant".into(),
                                            content: text,
                                        });
                                    }
                                    if agent_enabled && let Some(call) = tool_calls.into_iter().next()
                                    {
                                        ws.begin_tool_call(
                                            call,
                                            connection_id.clone(),
                                            host_name.clone(),
                                            production,
                                            switches.clone(),
                                            window,
                                            cx,
                                        );
                                    }
                                    ws.copilot.scroll.handle.scroll_to_bottom();
                                    cx.notify();
                                });
                                break;
                            }
                            StreamEvent::Error(err) => {
                                let _ = this.update(cx, |ws, cx| {
                                    ws.copilot.job = None;
                                    ws.copilot.streaming_reply = None;
                                    ws.copilot.error = Some(ai_error(err, cx));
                                    ws.copilot.scroll.handle.scroll_to_bottom();
                                    cx.notify();
                                });
                                break;
                            }
                        }
                    }
                })
                .detach();
            }
            Err(err) => self.copilot.error = Some(ai_error(err.to_string(), cx)),
        }
        cx.notify();
    }

    fn attach_ai_image(&mut self, cx: &mut Context<Self>) {
        let options = PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some(tr("选择 PNG、JPEG、GIF 或 WebP 图片").into()),
        };
        let selection = cx.prompt_for_paths(options);
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = selection.await else {
                return;
            };
            let images = cx
                .background_executor()
                .spawn(async move {
                    paths
                        .into_iter()
                        .take(4)
                        .map(|path| read_image(&path))
                        .collect::<Result<Vec<_>, _>>()
                })
                .await;
            let _ = this.update(cx, |workspace, cx| {
                match images {
                    Ok(mut images) => {
                        images.truncate(4usize.saturating_sub(workspace.copilot.attachments.len()));
                        workspace.copilot.attachments.extend(images);
                    }
                    Err(err) => workspace.copilot.error = Some(ai_error(err, cx)),
                }
                cx.notify();
            });
        })
        .detach();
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

    pub(super) fn focus_ai_input(&self, window: &mut Window, cx: &mut Context<Self>) {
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
        let (session_title, connection_id, session_active, has_selection) =
            self.focused_pane_entity().map_or_else(
                || (tr("无活跃终端").to_owned(), None, false, false),
                |pane| {
                    let view = pane.read(cx);
                    (
                        view.display_title(),
                        view.connection_id.clone(),
                        view.status == TerminalSessionStatus::Active,
                        view.selected_ai_snippet().is_some(),
                    )
                },
            );
        let config = ConfigStore::default_store().load_readonly();
        let conn = connection_id
            .as_deref()
            .and_then(|id| config.state.connections.iter().find(|c| c.id == id));
        let production = conn.is_some_and(|c| c.marks.production);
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

        let working = state.job.is_some();
        let streaming_text = state.streaming_reply.as_deref().unwrap_or_default();
        let empty = state.transcript.is_empty()
            && state.traces.is_empty()
            && state.pending_action.is_none()
            && state.task.is_none()
            && !working;
        let (provider_hint, saving, images_enabled, custom_skills) = {
            let providers = cx.global::<AiProviders>();
            let hint = providers.local_unavailable().then(|| {
                if providers.scanning {
                    tr("正在检测本地 CLI…")
                } else {
                    tr("请重新检测本地 CLI，或在 AI 设置中填写命令")
                }
            });
            (
                hint,
                providers.saving,
                providers.supports_images(),
                providers.skills.clone(),
            )
        };
        let input_value = state.input.read(cx).value().to_string();
        let show_slash_menu = input_value.trim() == "/";
        let can_send = !saving
            && provider_hint.is_none()
            && !input_value.trim().is_empty()
            && state.pending_action.is_none();

        // Keep existing KunTerminal ModelPicker popup with width following AI panel width!
        let provider_menu = state
            .model_picker
            .render(&self.app, theme, working, width, cx);

        // Plus (+) dropdown: attach image, attach terminal selection, or mount a skill
        let plus_menu = icon_button("ai-plus", IconName::Plus, tr("添加附件或技能"))
            .disabled(working)
            .dropdown_menu_with_anchor(Anchor::BottomLeft, {
                let ws = cx.weak_entity();
                let custom_skills = custom_skills.clone();
                move |mut menu, _, _| {
                    if images_enabled {
                        let ws_img = ws.clone();
                        menu = menu.item(
                            PopupMenuItem::new(tr("添加图片")).on_click(move |_, _, cx| {
                                let _ = ws_img.update(cx, |v, cx| v.attach_ai_image(cx));
                            }),
                        );
                    }
                    let ws_sel = ws.clone();
                    menu = menu.item(
                        PopupMenuItem::new(tr("附带终端选中文本")).on_click(move |_, _, cx| {
                            let _ = ws_sel.update(cx, |v, cx| v.attach_terminal_selection(cx));
                        }),
                    );
                    for skill in BUILTIN_SKILLS {
                        let ws_s = ws.clone();
                        let id = skill.id.to_owned();
                        menu = menu.item(
                            PopupMenuItem::new(format!("{} · {}", skill.slash, tr(skill.name)))
                                .on_click(move |_, _, cx| {
                                    let _ = ws_s.update(cx, |v, cx| {
                                        v.copilot.skill = Some(id.clone());
                                        cx.notify();
                                    });
                                }),
                        );
                    }
                    for (id, name) in &custom_skills {
                        let ws_c = ws.clone();
                        let id = id.clone();
                        menu = menu.item(PopupMenuItem::new(name.clone()).on_click(
                            move |_, _, cx| {
                                let _ = ws_c.update(cx, |v, cx| {
                                    v.copilot.skill = Some(id.clone());
                                    cx.notify();
                                });
                            },
                        ));
                    }
                    menu
                }
            });

        // Shield Popover: Mode (ReadOnly/Strict/Standard/Open) + Channel (Background SSH / PTY) + Escalation toggle
        let shield_theme = theme.clone();
        let shield_ws = cx.weak_entity();
        let cur_policy = state.policy_mode;
        let cur_channel = state.channel;
        let cur_priv = state.allow_privilege_escalation;
        let cur_prod_guard = state.production_guard;
        let shield_tooltip = format!(
            "{} · {}",
            policy_short_label(cur_policy),
            channel_short_label(cur_channel)
        );
        let shield_popover = Popover::new("ai-shield-popover")
            .appearance(false)
            .anchor(Anchor::BottomLeft)
            .offset(px(6.0))
            .trigger(
                icon_button("ai-shield", IconName::ShieldAlert, tr("执行模式与通道"))
                    .tooltip(shield_tooltip)
                    .when(cur_priv && cur_policy != AiPolicyMode::ReadOnly, |b| {
                        b.text_color(theme.accent_text())
                    }),
            )
            .content(move |_, _, _| {
                let t = &shield_theme;
                let modes = [
                    (AiPolicyMode::ReadOnly, tr("只读问答")),
                    (AiPolicyMode::Strict, tr("严格代理")),
                    (AiPolicyMode::Standard, tr("标准代理")),
                    (AiPolicyMode::Open, tr("放开代理")),
                ];
                let pop_w = px((width - 24.0).clamp(276.0, 360.0));
                div()
                    .w(pop_w)
                    .p(px(10.0))
                    .rounded(px(10.0))
                    .bg(t.surface)
                    .border_1()
                    .border_color(t.line)
                    .shadow_lg()
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::BOLD)
                            .text_color(t.secondary_text())
                            .child(tr("执行模式与通道（复用 MCP 内核）")),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap(px(5.0))
                            .children(modes.into_iter().map(|(mode, label)| {
                                let ws = shield_ws.clone();
                                toggle_button(
                                    SharedString::from(format!("ai-mode-{mode:?}")),
                                    label,
                                    cur_policy == mode,
                                    t,
                                )
                                .on_click(move |_, _, cx| {
                                    let _ = ws.update(cx, |v, cx| {
                                        v.copilot.policy_mode = mode;
                                        cx.notify();
                                    });
                                })
                            })),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(4.0))
                            .children(
                                [
                                    (
                                        AiExecutionChannel::BackgroundSsh,
                                        tr("后台 SSH / SFTP 通道（推荐）"),
                                        tr("独立通道执行命令、读写文件与安全提权，不污染前台终端"),
                                    ),
                                    (
                                        AiExecutionChannel::ForegroundPty,
                                        tr("当前前台终端通道（PTY）"),
                                        tr("复用当前终端目录与环境变量，命令直接在终端可见"),
                                    ),
                                ]
                                .into_iter()
                                .map(|(ch, label, desc)| {
                                    let ws = shield_ws.clone();
                                    let sel = cur_channel == ch;
                                    div()
                                        .id(SharedString::from(format!("ai-ch-{ch:?}")))
                                        .p(px(7.0))
                                        .rounded(px(7.0))
                                        .border_1()
                                        .border_color(if sel { t.primary } else { t.line_soft })
                                        .bg(if sel { t.primary_soft } else { t.canvas })
                                        .cursor_pointer()
                                        .on_click(move |_, _, cx| {
                                            let _ = ws.update(cx, |v, cx| {
                                                v.copilot.channel = ch;
                                                cx.notify();
                                            });
                                        })
                                        .child(
                                            div()
                                                .text_xs()
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(if sel {
                                                    t.accent_text()
                                                } else {
                                                    t.text
                                                })
                                                .child(label),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(10.5))
                                                .text_color(t.secondary_text())
                                                .child(desc),
                                        )
                                }),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(6.0))
                            .child(div().text_xs().child(tr("允许请求已保存的自主提权动作")))
                            .child(
                                toggle_button(
                                    "ai-toggle-priv",
                                    if cur_priv { tr("已开启") } else { tr("已关闭") },
                                    cur_priv,
                                    t,
                                )
                                .on_click({
                                    let ws = shield_ws.clone();
                                    move |_, _, cx| {
                                        let _ = ws.update(cx, |v, cx| {
                                            v.copilot.allow_privilege_escalation =
                                                !v.copilot.allow_privilege_escalation;
                                            cx.notify();
                                        });
                                    }
                                }),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(6.0))
                            .child(div().text_xs().child(tr("生产主机变更 / 提权强制确认")))
                            .child(
                                toggle_button(
                                    "ai-toggle-prod",
                                    if cur_prod_guard {
                                        tr("已开启")
                                    } else {
                                        tr("已关闭")
                                    },
                                    cur_prod_guard,
                                    t,
                                )
                                .on_click({
                                    let ws = shield_ws.clone();
                                    move |_, _, cx| {
                                        let _ = ws.update(cx, |v, cx| {
                                            v.copilot.production_guard =
                                                !v.copilot.production_guard;
                                            cx.notify();
                                        });
                                    }
                                }),
                            ),
                    )
            });

        // Context Ring Popover: manage terminal scrollback, host memory, switch metadata, compact history
        let ctx_theme = theme.clone();
        let ctx_ws = cx.weak_entity();
        let inc_term = state.include_terminal;
        let inc_mem = state.include_memory;
        let msg_count = state.transcript.len();
        let sw_summary = switches
            .first()
            .map(|s| format!("{} ({})", s.name, s.strategy_display));
        let context_popover = Popover::new("ai-context-popover")
            .appearance(false)
            .anchor(Anchor::BottomRight)
            .offset(px(6.0))
            .trigger(
                icon_button("ai-context-ring", IconName::CircleDashed, tr("上下文")).tooltip(
                    format!("{} · {} {}", tr("上下文"), msg_count, tr("条消息")),
                ),
            )
            .content(move |_, _, _| {
                let t = &ctx_theme;
                let pop_w = px((width - 24.0).clamp(260.0, 340.0));
                div()
                    .w(pop_w)
                    .p(px(10.0))
                    .rounded(px(10.0))
                    .bg(t.surface)
                    .border_1()
                    .border_color(t.line)
                    .shadow_lg()
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::BOLD)
                            .text_color(t.secondary_text())
                            .child(format!(
                                "{} · {} {}",
                                tr("当前附带上下文"),
                                msg_count,
                                tr("条消息")
                            )),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(div().text_xs().child(tr("附带终端最近 120 行输出")))
                            .child(
                                toggle_button(
                                    "ai-ctx-term",
                                    if inc_term { tr("开启") } else { tr("关闭") },
                                    inc_term,
                                    t,
                                )
                                .on_click({
                                    let ws = ctx_ws.clone();
                                    move |_, _, cx| {
                                        let _ = ws.update(cx, |v, cx| {
                                            v.copilot.include_terminal =
                                                !v.copilot.include_terminal;
                                            cx.notify();
                                        });
                                    }
                                }),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(div().text_xs().child(tr("自动注入当前主机记忆")))
                            .child(
                                toggle_button(
                                    "ai-ctx-mem",
                                    if inc_mem { tr("开启") } else { tr("关闭") },
                                    inc_mem,
                                    t,
                                )
                                .on_click({
                                    let ws = ctx_ws.clone();
                                    move |_, _, cx| {
                                        let _ = ws.update(cx, |v, cx| {
                                            v.copilot.include_memory = !v.copilot.include_memory;
                                            cx.notify();
                                        });
                                    }
                                }),
                            ),
                    )
                    .when_some(sw_summary.clone(), |el, sw| {
                        el.child(
                            div()
                                .text_size(px(11.0))
                                .text_color(t.secondary_text())
                                .child(format!("{}：{sw}", tr("默认提权动作"))),
                        )
                    })
                    .when(msg_count > 4, |el| {
                        el.child(
                            div()
                                .pt(px(6.0))
                                .border_t_1()
                                .border_color(t.line_soft)
                                .flex()
                                .justify_end()
                                .child(
                                    compact_button("ai-compact", tr("压缩历史对话")).on_click({
                                        let ws = ctx_ws.clone();
                                        move |_, _, cx| {
                                            let _ =
                                                ws.update(cx, |v, cx| v.compact_ai_history(cx));
                                        }
                                    }),
                                ),
                        )
                    })
            });

        // Header sub-drawers (Host Memory Quick Peek / Per-Host Session History)
        let sub_drawer_el = match state.sub_drawer {
            Some(SubDrawer::Memory) => {
                let notes = host_memory
                    .as_ref()
                    .and_then(|m| m["facts"]["notes"].as_str())
                    .unwrap_or(tr("暂无主机记忆，可在 AI 设置 → 主机记忆中自动采集或添加。"));
                let os = host_memory
                    .as_ref()
                    .and_then(|m| m["facts"]["os"].as_str());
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
                                .justify_between()
                                .child(
                                    div()
                                        .text_xs()
                                        .font_weight(FontWeight::BOLD)
                                        .child(format!("{} · {session_title}", tr("主机记忆"))),
                                )
                                .child(
                                    micro_button("ai-open-mem-settings", tr("去设置")).on_click(
                                        cx.listener(|ws, _, window, cx| {
                                            let _ = ws.app.update(cx, |app, cx| {
                                                app.open_ai_settings(window, cx);
                                            });
                                        }),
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
            Some(SubDrawer::History) => {
                let scope = self.current_ai_scope(cx);
                let items = state.archives.get(&scope).cloned().unwrap_or_default();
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
                                .text_xs()
                                .font_weight(FontWeight::BOLD)
                                .child(format!("{} · {session_title}", tr("历史会话"))),
                        )
                        .when(items.is_empty(), |el| {
                            el.child(
                                div()
                                    .text_xs()
                                    .text_color(theme.secondary_text())
                                    .child(tr("当前主机暂无已归档的历史对话")),
                            )
                        })
                        .children(items.into_iter().take(6).enumerate().map(|(i, item)| {
                            let id = item.id;
                            div()
                                .id(("ai-hist", i))
                                .p(px(6.0))
                                .rounded(px(6.0))
                                .bg(theme.surface)
                                .border_1()
                                .border_color(theme.line_soft)
                                .cursor_pointer()
                                .on_click(cx.listener(move |ws, _, _, cx| {
                                    ws.restore_archived_chat(id, cx);
                                }))
                                .child(
                                    div()
                                        .text_xs()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .truncate()
                                        .child(item.title),
                                )
                                .child(
                                    div()
                                        .text_size(px(10.0))
                                        .text_color(theme.secondary_text())
                                        .child(item.meta),
                                )
                        }))
                        .into_any_element(),
                )
            }
            None => None,
        };

        // Attached chips inside top of composer card (only rendered when present)
        let has_chips = !state.attachments.is_empty()
            || state.skill.is_some()
            || state.attached_snippet.is_some();
        let active_skill_label = state.skill.as_deref().map(|id| {
            BUILTIN_SKILLS
                .iter()
                .find(|s| s.id == id)
                .map(|s| format!("{} · {}", s.slash, tr(s.name)))
                .or_else(|| {
                    custom_skills
                        .iter()
                        .find(|(cid, _)| cid == id)
                        .map(|(_, name)| name.clone())
                })
                .unwrap_or_else(|| id.to_owned())
        });

        let panel = div()
            .id("ai-copilot")
            .w(px(width))
            .h_full()
            .min_h_0()
            .flex_shrink_0()
            .flex()
            .flex_col()
            .bg(theme.surface)
            // Header
            .child(
                div()
                    .h(px(46.0))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .px(px(10.0))
                    .border_b_1()
                    .border_color(theme.line_soft)
                    .child(icon_tile(theme, IconName::Sparkles))
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(5.0))
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_weight(FontWeight::BOLD)
                                            .truncate()
                                            .child(tr("运维 AI 助手")),
                                    )
                                    .when(production, |el| {
                                        el.child(
                                            div()
                                                .px(px(4.0))
                                                .py(px(1.0))
                                                .rounded(px(4.0))
                                                .bg(theme.danger_soft)
                                                .text_color(theme.error_text())
                                                .text_size(px(9.5))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .child(tr("生产")),
                                        )
                                    }),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(5.0))
                                    .child(
                                        div()
                                            .min_w_0()
                                            .text_size(px(10.0))
                                            .text_color(theme.secondary_text())
                                            .truncate()
                                            .child(session_title.clone()),
                                    )
                                    .when(connection_id.is_some(), |el| {
                                        el.child(
                                            micro_button("ai-peek-memory", tr("记忆"))
                                                .on_click(cx.listener(|ws, _, _, cx| {
                                                    ws.copilot.sub_drawer = if ws.copilot.sub_drawer
                                                        == Some(SubDrawer::Memory)
                                                    {
                                                        None
                                                    } else {
                                                        Some(SubDrawer::Memory)
                                                    };
                                                    cx.notify();
                                                })),
                                        )
                                    }),
                            ),
                    )
                    .child(
                        icon_button("ai-new-chat", IconName::Plus, tr("新建对话")).on_click(
                            cx.listener(|ws, _, window, cx| ws.start_new_ai_chat(window, cx)),
                        ),
                    )
                    .child(
                        icon_button("ai-history", IconName::ClockArrowLeft, tr("历史会话"))
                            .selected(state.sub_drawer == Some(SubDrawer::History))
                            .on_click(cx.listener(|ws, _, _, cx| {
                                ws.copilot.sub_drawer =
                                    if ws.copilot.sub_drawer == Some(SubDrawer::History) {
                                        None
                                    } else {
                                        Some(SubDrawer::History)
                                    };
                                cx.notify();
                            })),
                    )
                    .child(
                        icon_button("ai-close", IconName::X, tr("收起 AI 助手")).on_click(
                            cx.listener(|workspace, _, window, cx| {
                                workspace.set_drawer(None, window, cx);
                            }),
                        ),
                    ),
            )
            .children(sub_drawer_el)
            // Transcript & Inline Agent Cards
            .child(
                div()
                    .id("ai-transcript")
                    .min_h_0()
                    .flex_1()
                    .overflow_y_scroll()
                    .track_scroll(&state.scroll.handle)
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .p(px(12.0))
                    .when(empty, |el| {
                        el.child(
                            div()
                                .flex_1()
                                .flex()
                                .flex_col()
                                .justify_center()
                                .items_center()
                                .gap(px(8.0))
                                .child(icon_tile(theme, IconName::Sparkles))
                                .child(
                                    div()
                                        .text_sm()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .child(tr("问问 AI 助手")),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(theme.secondary_text())
                                        .child(if !switches.is_empty() {
                                            format!(
                                                "{} · {}",
                                                tr("已关联终端输出与后台通道"),
                                                switches[0].strategy_display
                                            )
                                        } else {
                                            tr("可引用当前终端输出、后台排查或添加图片").to_owned()
                                        }),
                                )
                                .child(
                                    div()
                                        .w_full()
                                        .mt(px(6.0))
                                        .flex()
                                        .flex_col()
                                        .gap(px(6.0))
                                        .when(has_selection, |s| {
                                            s.child(starter_chip(
                                                "ai-starter-selection",
                                                tr("诊断终端选中的报错内容"),
                                                theme,
                                                cx.listener(|ws, _, window, cx| {
                                                    ws.attach_terminal_selection(cx);
                                                    ws.send_quick_prompt(
                                                        "帮我分析选中的终端报错并给出排查建议",
                                                        window,
                                                        cx,
                                                    );
                                                }),
                                            ))
                                        })
                                        .when(session_active, |s| {
                                            s.child(starter_chip(
                                                "ai-starter-health",
                                                tr("一键后台只读体检（CPU / 内存 / 磁盘）"),
                                                theme,
                                                cx.listener(|ws, _, window, cx| {
                                                    ws.send_quick_prompt(
                                                        "/health 对当前主机做一次只读健康体检",
                                                        window,
                                                        cx,
                                                    );
                                                }),
                                            ))
                                            .child(starter_chip(
                                                "ai-starter-logs",
                                                tr("分析当前终端最近报错与日志"),
                                                theme,
                                                cx.listener(|ws, _, window, cx| {
                                                    ws.send_quick_prompt(
                                                        "/logs 分析当前终端最近的错误输出并排查根因",
                                                        window,
                                                        cx,
                                                    );
                                                }),
                                            ))
                                            .child(starter_chip(
                                                "ai-starter-nginx",
                                                tr("使用 /nginx502 排查网关与上游故障"),
                                                theme,
                                                cx.listener(|ws, _, window, cx| {
                                                    ws.send_quick_prompt(
                                                        "/nginx502 排查 Nginx 502 及上游监听异常",
                                                        window,
                                                        cx,
                                                    );
                                                }),
                                            ))
                                        }),
                                ),
                        )
                    })
                    .when(!state.hit_knowledge.is_empty(), |el| {
                        el.child(
                            div()
                                .flex_shrink_0()
                                .flex()
                                .flex_wrap()
                                .gap(px(4.0))
                                .children(state.hit_knowledge.iter().map(|title| {
                                    div()
                                        .px(px(6.0))
                                        .py(px(2.0))
                                        .rounded(px(4.0))
                                        .bg(theme.primary_soft)
                                        .text_color(theme.accent_text())
                                        .text_size(px(10.0))
                                        .child(format!("{}：{title}", tr("引用知识")))
                                })),
                        )
                    })
                    .children(state.transcript.iter().enumerate().map(|(index, message)| {
                        render_message(index, message, theme, &state.extensions)
                    }))
                    .children(self.render_agent_traces(theme, cx))
                    .children(self.render_pending_tool_card(theme, cx))
                    .children(self.render_memory_proposal(theme, cx))
                    .children(self.render_ai_task(theme, cx))
                    .when(working && !streaming_text.is_empty(), |el| {
                        el.child(render_message(
                            9999,
                            &Message {
                                role: "assistant".into(),
                                content: streaming_text.to_owned(),
                            },
                            theme,
                            &state.extensions,
                        ))
                    })
                    .when(working && streaming_text.is_empty(), |el| {
                        el.child(waiting::indicator(theme))
                    }),
            )
            // Airy Composer Dock (Image #1 clean rounded card!)
            .child(
                div()
                    .flex_shrink_0()
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .px(px(10.0))
                    .pt(px(6.0))
                    .pb(px(10.0))
                    .bg(theme.surface)
                    .when(show_slash_menu, |el| {
                        el.child(
                            div()
                                .p(px(6.0))
                                .rounded(px(10.0))
                                .border_1()
                                .border_color(theme.line)
                                .bg(theme.surface)
                                .shadow_md()
                                .flex()
                                .flex_col()
                                .gap(px(2.0))
                                .child(
                                    div()
                                        .px(px(6.0))
                                        .py(px(3.0))
                                        .text_size(px(10.5))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme.secondary_text())
                                        .child(tr("选择运维技能（/）")),
                                )
                                .children(BUILTIN_SKILLS.iter().take(6).enumerate().map(
                                    |(i, skill)| {
                                        let id = skill.id.to_owned();
                                        div()
                                            .id(("ai-slash-item", i))
                                            .px(px(7.0))
                                            .py(px(5.0))
                                            .rounded(px(6.0))
                                            .cursor_pointer()
                                            .hover(|s| s.bg(theme.primary_soft))
                                            .on_click(cx.listener(move |ws, _, window, cx| {
                                                ws.copilot.skill = Some(id.clone());
                                                ws.copilot
                                                    .input
                                                    .update(cx, |inp, cx| inp.set_value("", window, cx));
                                                cx.focus_view(&ws.copilot.input, window);
                                                cx.notify();
                                            }))
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .gap(px(6.0))
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .child(format!(
                                                        "{} · {}",
                                                        skill.slash,
                                                        tr(skill.name)
                                                    )),
                                            )
                                            .child(
                                                div()
                                                    .text_size(px(10.0))
                                                    .text_color(theme.secondary_text())
                                                    .child(tr(skill.permission_hint)),
                                            )
                                    },
                                )),
                        )
                    })
                    .when_some(provider_hint, |el, hint| {
                        el.child(
                            div()
                                .text_xs()
                                .text_color(theme.secondary_text())
                                .child(hint),
                        )
                    })
                    .when_some(state.error.as_deref(), |el, message| {
                        el.child(enter_feedback(
                            div()
                                .flex()
                                .items_start()
                                .gap(px(6.0))
                                .p(px(7.0))
                                .rounded(px(7.0))
                                .bg(theme.danger_soft)
                                .text_color(theme.error_text())
                                .text_xs()
                                .child(
                                    Icon::new(IconName::CircleAlert)
                                        .size(px(14.0))
                                        .flex_shrink_0(),
                                )
                                .child(div().min_w_0().flex_1().child(crate::i18n::error(message)))
                                .child(
                                    small_icon_button(
                                        "ai-dismiss-error",
                                        IconName::X,
                                        tr("关闭提示"),
                                    )
                                    .on_click(cx.listener(
                                        |workspace, _, _, cx| {
                                            workspace.copilot.error = None;
                                            cx.notify();
                                        },
                                    )),
                                ),
                            "ai-error-enter",
                            cx,
                        ))
                    })
                    // Spacious rounded composer card (Image #1 style)
                    .child(
                        div()
                            .min_w_0()
                            .px(px(10.0))
                            .pt(px(9.0))
                            .pb(px(7.0))
                            .border_1()
                            .border_color(theme.line)
                            .rounded(px(14.0))
                            .bg(theme.canvas)
                            .flex()
                            .flex_col()
                            .gap(px(6.0))
                            .when(has_chips, |el| {
                                el.child(
                                    div()
                                        .flex()
                                        .gap(px(4.0))
                                        .flex_wrap()
                                        .when_some(active_skill_label, |row, lbl| {
                                            row.child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .gap(px(4.0))
                                                    .pl(px(7.0))
                                                    .pr(px(3.0))
                                                    .py(px(1.0))
                                                    .rounded_full()
                                                    .bg(theme.primary_soft)
                                                    .text_color(theme.accent_text())
                                                    .text_size(px(10.5))
                                                    .child(lbl)
                                                    .child(
                                                        small_icon_button(
                                                            "ai-clear-skill",
                                                            IconName::X,
                                                            tr("移除技能"),
                                                        )
                                                        .on_click(cx.listener(|ws, _, _, cx| {
                                                            ws.copilot.skill = None;
                                                            cx.notify();
                                                        })),
                                                    ),
                                            )
                                        })
                                        .when(state.attached_snippet.is_some(), |row| {
                                            row.child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .gap(px(4.0))
                                                    .pl(px(7.0))
                                                    .pr(px(3.0))
                                                    .py(px(1.0))
                                                    .rounded_full()
                                                    .bg(theme.surface)
                                                    .border_1()
                                                    .border_color(theme.line)
                                                    .text_size(px(10.5))
                                                    .child(tr("终端选中片段"))
                                                    .child(
                                                        small_icon_button(
                                                            "ai-clear-snippet",
                                                            IconName::X,
                                                            tr("移除片段"),
                                                        )
                                                        .on_click(cx.listener(|ws, _, _, cx| {
                                                            ws.copilot.attached_snippet = None;
                                                            cx.notify();
                                                        })),
                                                    ),
                                            )
                                        })
                                        .children(state.attachments.iter().enumerate().map(
                                            |(index, attachment)| {
                                                div()
                                                    .max_w(px(160.0))
                                                    .flex()
                                                    .items_center()
                                                    .gap(px(4.0))
                                                    .pl(px(6.0))
                                                    .pr(px(2.0))
                                                    .bg(theme.surface)
                                                    .rounded_full()
                                                    .border_1()
                                                    .border_color(theme.line)
                                                    .child(
                                                        Icon::new(IconName::Image)
                                                            .size(px(11.0))
                                                            .text_color(theme.accent_text()),
                                                    )
                                                    .child(
                                                        div()
                                                            .min_w_0()
                                                            .flex_1()
                                                            .text_size(px(10.0))
                                                            .truncate()
                                                            .child(attachment.name.clone()),
                                                    )
                                                    .child(
                                                        small_icon_button(
                                                            SharedString::from(format!(
                                                                "ai-remove-{index}"
                                                            )),
                                                            IconName::X,
                                                            tr("移除图片"),
                                                        )
                                                        .on_click(cx.listener(
                                                            move |workspace, _, _, cx| {
                                                                if index
                                                                    < workspace
                                                                        .copilot
                                                                        .attachments
                                                                        .len()
                                                                {
                                                                    workspace
                                                                        .copilot
                                                                        .attachments
                                                                        .remove(index);
                                                                    cx.notify();
                                                                }
                                                            },
                                                        )),
                                                    )
                                            },
                                        )),
                                )
                            })
                            .child(
                                Textarea::new(&state.input)
                                    .appearance(false)
                                    .aria_label(tr("AI 消息"))
                                    .text_size(px(13.0)),
                            )
                            // Bottom toolbar: Left [+ 🛡] ... Right [ModelPicker (panel width) ○ ↑]
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(3.0))
                                    .child(plus_menu)
                                    .child(shield_popover)
                                    .child(div().flex_1().min_w(px(4.0)))
                                    .child(provider_menu)
                                    .child(context_popover)
                                    .child(if working {
                                        icon_button("ai-stop", IconName::Square, tr("停止生成"))
                                            .rounded_full()
                                            .danger()
                                            .on_click(cx.listener(|workspace, _, _, cx| {
                                                if let Some(job) = workspace.copilot.job.take() {
                                                    job.abort();
                                                }
                                                workspace.copilot.streaming_reply = None;
                                                cx.notify();
                                            }))
                                    } else {
                                        icon_button("ai-send", IconName::ArrowUp, tr("发送 · Enter"))
                                            .rounded_full()
                                            .primary()
                                            .disabled(!can_send)
                                            .when_some(provider_hint, |button, hint| {
                                                button.tooltip(hint)
                                            })
                                            .on_click(cx.listener(|workspace, _, window, cx| {
                                                workspace.send_ai_message(window, cx)
                                            }))
                                    }),
                            ),
                    ),
            );
        if animate_enter {
            enter_panel(panel, "ai-panel-enter", cx)
        } else {
            panel.into_any_element()
        }
    }
}

fn starter_chip(
    id: &'static str,
    label: &'static str,
    theme: &KunTheme,
    on_click: impl Fn(&gpui_kit::ClickEvent, &mut Window, &mut gpui_kit::App) + 'static,
) -> impl IntoElement {
    div()
        .id(id)
        .w_full()
        .px(px(10.0))
        .py(px(7.0))
        .rounded(px(8.0))
        .border_1()
        .border_color(theme.line)
        .bg(theme.canvas)
        .cursor_pointer()
        .hover(|s| s.bg(theme.primary_soft).border_color(theme.primary))
        .text_xs()
        .text_color(theme.text)
        .child(label)
        .on_click(on_click)
}

fn policy_short_label(mode: AiPolicyMode) -> &'static str {
    match mode {
        AiPolicyMode::ReadOnly => tr("只读问答"),
        AiPolicyMode::Strict => tr("严格代理"),
        AiPolicyMode::Standard => tr("标准代理"),
        AiPolicyMode::Open => tr("放开代理"),
    }
}

fn channel_short_label(ch: AiExecutionChannel) -> &'static str {
    match ch {
        AiExecutionChannel::BackgroundSsh => tr("后台 SSH 通道"),
        AiExecutionChannel::ForegroundPty => tr("当前终端通道"),
    }
}

fn render_message(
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
    div()
        .flex_shrink_0()
        .w_full()
        .flex()
        .items_start()
        .gap(px(6.0))
        .when(user, |el| el.justify_end())
        .when(!user, |el| el.child(icon_tile(theme, IconName::Bot)))
        .child(
            div()
                .min_w_0()
                .max_w_full()
                .px(px(9.0))
                .py(px(7.0))
                .rounded(px(8.0))
                .border_1()
                .border_color(theme.line_soft)
                .bg(if user {
                    theme.primary_soft
                } else {
                    theme.canvas
                })
                .text_size(px(13.0))
                .child(content),
        )
}

fn build_context(
    prompt: &str,
    terminal: String,
    connection_id: Option<&str>,
    connection_group: Option<&str>,
    include_memory: bool,
    config: &kun_core::ConfigLoadResult,
) -> (String, Vec<String>) {
    let mut context = terminal;
    if include_memory
        && let Some(id) = connection_id
        && let Some(memory) = config
            .state
            .ai_server_memories
            .iter()
            .find(|value| value["connectionId"].as_str() == Some(id))
    {
        context.push_str(&format!(
            "\nHost notes: {}",
            memory["facts"]
                .to_string()
                .chars()
                .take(1400)
                .collect::<String>()
        ));
    }
    let hits = match_knowledge_docs(
        prompt,
        connection_id,
        connection_group,
        &config.state.ai_knowledge_documents,
    );
    let mut hit_titles = Vec::new();
    for hit in hits.into_iter().take(4) {
        if !hit.title.is_empty() {
            hit_titles.push(hit.title.to_owned());
        }
        context.push_str(&format!(
            "\nKnowledge ({}): {}",
            hit.title,
            hit.content.chars().take(1200).collect::<String>()
        ));
    }
    (redact(&context), hit_titles)
}

fn read_image(path: &Path) -> Result<Attachment, String> {
    let input = File::open(path).map_err(|err| err.to_string())?;
    let mut bytes = Vec::new();
    input
        .take(IMAGE_LIMIT as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|err| err.to_string())?;
    if bytes.len() > IMAGE_LIMIT {
        return Err("单张图片不能超过 5 MiB。".into());
    }
    let mime = if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        "image/png"
    } else if bytes.starts_with(b"\xff\xd8\xff") {
        "image/jpeg"
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        "image/gif"
    } else if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") {
        "image/webp"
    } else {
        return Err("请选择 PNG、JPEG、GIF 或 WebP 图片。".into());
    };
    Ok(Attachment {
        name: path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| "image".into()),
        data_url: format!(
            "data:{mime};base64,{}",
            base64::engine::general_purpose::STANDARD.encode(bytes)
        ),
    })
}
