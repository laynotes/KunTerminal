mod tasks;

use std::fs::File;
use std::io::Read;
use std::path::Path;
use std::sync::Arc;

use base64::Engine;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::ButtonVariants;
use gpui_kit::component::input::{InputEvent, Textarea, TextareaState};
use gpui_kit::component::menu::{DropdownMenu, PopupMenuItem};
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::text::TextView;
use gpui_kit::component::{Disableable, Icon, Selectable, Sizable};
use gpui_kit::{
    Anchor, AnyElement, AppContext, Context, Entity, FontWeight, ImageSource, PathPromptOptions,
    ScrollHandle, SharedString, Window, div, prelude::*, px,
};
use kun_core::ConfigStore;
use kun_core::ai::{
    AGENTS, Attachment, ChatRequest, Message, PLAYBOOKS, Reply, redact, start_chat,
};

use super::TerminalWorkspace;
use crate::theme::KunTheme;
use crate::views::controls::{compact_button, icon_button, icon_tile};
use kun_proto::AIProviderSettings;
use tasks::Task;

const IMAGE_LIMIT: usize = 5 * 1024 * 1024;

pub(super) struct Copilot {
    input: Entity<TextareaState>,
    scroll: ScrollHandle,
    task_mode: bool,
    provider: AIProviderSettings,
    agent: usize,
    skill: Option<String>,
    playbook: Option<String>,
    transcript: Vec<Message>,
    attachments: Vec<Attachment>,
    job: Option<tokio::task::AbortHandle>,
    task: Option<Task>,
    error: Option<String>,
    custom_skills: Vec<(String, String)>,
}

impl Copilot {
    pub(super) fn new(window: &mut Window, cx: &mut Context<TerminalWorkspace>) -> Self {
        let input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("问问 AI…")
                .submit_on_enter(true)
                .auto_grow(3, 6)
        });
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
        Self {
            input,
            scroll: ScrollHandle::new(),
            task_mode: false,
            provider: AIProviderSettings::default(),
            transcript: Vec::new(),
            attachments: Vec::new(),
            job: None,
            task: None,
            error: None,
            agent: 0,
            skill: None,
            playbook: None,
            custom_skills: Vec::new(),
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
    pub(crate) fn refresh_ai_controls(&mut self) {
        let config = ConfigStore::default_store().load_readonly();
        self.copilot.provider = config.state.settings.ai;
        self.copilot.custom_skills = config
            .state
            .custom_ai_skills
            .into_iter()
            .filter_map(|item| Some((item["id"].as_str()?.into(), item["name"].as_str()?.into())))
            .collect();
    }
    fn send_ai_message(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let prompt = self.copilot.input.read(cx).value().trim().to_owned();
        if prompt.is_empty() || self.copilot.job.is_some() {
            return;
        }
        let task_mode = self.copilot.task_mode;
        if task_mode && self.copilot.task.as_ref().is_some_and(Task::pending) {
            self.copilot.error = Some("请先完成或取消当前任务。".into());
            cx.notify();
            return;
        }
        let (pane, session, connection, context) = self.focused_pane_entity().map_or_else(
            || (None, None, None, String::new()),
            |pane| {
                let view = pane.read(cx);
                (
                    Some(view.pane_id.clone()),
                    Some(view.session_id.clone()),
                    view.connection_id.clone(),
                    view.ai_context(),
                )
            },
        );
        if task_mode && session.is_none() {
            self.copilot.error = Some("选择终端会话后才能创建任务。".into());
            cx.notify();
            return;
        }
        let store = ConfigStore::default_store();
        let mut instructions = format!("Agent: {}. ", AGENTS[self.copilot.agent].1);
        if self.copilot.agent == 1 {
            instructions.push_str("Suggest only read-only commands. ");
        }
        if task_mode
            && let Some(id) = &self.copilot.playbook
            && let Some((_, text)) = PLAYBOOKS.iter().find(|(key, _)| key == id)
        {
            instructions.push_str(text);
        }
        if !task_mode {
            instructions.push_str(" This is a chat. Explain suggested terminal commands in Markdown; do not create a task.");
        }
        let config = store.load_readonly();
        if let Some(skill) = &self.copilot.skill {
            let builtins = [
                (
                    "logs",
                    "Analyze recent logs, look for recurring errors and explain likely causes.",
                ),
                (
                    "system",
                    "Inspect supported system status and service health via read-only commands.",
                ),
            ];
            if let Some((_, text)) = builtins.iter().find(|(id, _)| id == skill) {
                instructions.push_str(text);
            } else if let Some(item) = config
                .state
                .custom_ai_skills
                .iter()
                .find(|item| item["id"].as_str() == Some(skill.as_str()))
            {
                instructions.push_str(
                    &item["instructions"]
                        .as_str()
                        .unwrap_or_default()
                        .chars()
                        .take(1500)
                        .collect::<String>(),
                );
            }
        }
        let context = contextualize(&prompt, context, connection.as_deref(), &config);
        let result = store.load_ai_provider().and_then(|provider| {
            start_chat(
                provider,
                ChatRequest {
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
                    prompt: prompt.clone(),
                    context,
                    instructions,
                    attachments: self.copilot.attachments.clone(),
                },
            )
        });
        match result {
            Ok(job) => {
                self.copilot.job = Some(job.abort_handle());
                self.copilot.error = None;
                self.copilot.attachments.clear();
                self.copilot
                    .input
                    .update(cx, |input, cx| input.set_value("", window, cx));
                self.copilot.transcript.push(Message {
                    role: "user".into(),
                    content: redact(&prompt),
                });
                self.copilot.scroll.scroll_to_bottom();
                let goal = redact(&prompt);
                cx.spawn(async move |this, cx| {
                    let result = job.await;
                    let _ = this.update(cx, |workspace, cx| {
                        workspace.copilot.job = None;
                        match result {
                            Ok(Ok(Reply { mut text, commands })) => {
                                if !task_mode {
                                    for command in &commands {
                                        text.push_str(&format!(
                                            "\n\n{}\n\n```sh\n{}\n```",
                                            command.description,
                                            redact(&command.command)
                                        ));
                                    }
                                }
                                workspace.copilot.transcript.push(Message {
                                    role: "assistant".into(),
                                    content: text,
                                });
                                if task_mode && !commands.is_empty() {
                                    workspace.copilot.task =
                                        Some(Task::new(goal, pane, session, commands));
                                    workspace.save_ai_task(cx);
                                }
                            }
                            Ok(Err(err)) => workspace.copilot.error = Some(err.to_string()),
                            Err(err) if !err.is_cancelled() => {
                                workspace.copilot.error = Some(err.to_string())
                            }
                            Err(_) => {}
                        }
                        workspace.copilot.scroll.scroll_to_bottom();
                        cx.notify();
                    });
                })
                .detach();
            }
            Err(err) => self.copilot.error = Some(err.to_string()),
        }
        cx.notify();
    }

    fn attach_ai_image(&mut self, cx: &mut Context<Self>) {
        let options = PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some("选择 PNG、JPEG、GIF 或 WebP 图片".into()),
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
                    Err(err) => workspace.copilot.error = Some(err),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn set_task_mode(&mut self, task: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.copilot.task_mode = task;
        self.copilot.input.update(cx, |input, cx| {
            input.set_placeholder(
                if task {
                    "描述要排查的任务…"
                } else {
                    "问问 AI…"
                },
                window,
                cx,
            );
        });
        cx.focus_view(&self.copilot.input, window);
        cx.notify();
    }

    pub(super) fn focus_ai_input(&self, window: &mut Window, cx: &mut Context<Self>) {
        cx.focus_view(&self.copilot.input, window);
    }

    pub(super) fn render_ai_panel(&self, theme: &KunTheme, cx: &mut Context<Self>) -> AnyElement {
        let state = &self.copilot;
        let session = self
            .focused_pane_entity()
            .map(|pane| pane.read(cx).title.clone())
            .unwrap_or_else(|| "无活跃终端".into());
        let working = state.job.is_some();
        let task_pending = state.task.as_ref().is_some_and(Task::pending);
        let empty = state.transcript.is_empty() && !working;
        let task_blocked =
            state.task_mode && (task_pending || self.focused_pane_entity().is_none());
        let can_send = !state.input.read(cx).value().trim().is_empty() && !task_blocked;
        let provider = &state.provider;
        let model_label = if provider.mode == "openai" {
            if provider.openai_model.is_empty() {
                "配置 OpenAI".to_owned()
            } else {
                provider.openai_model.clone()
            }
        } else if provider.local_command.is_empty() {
            "配置本地 CLI".to_owned()
        } else {
            "本地 CLI".to_owned()
        };
        let settings_app = self.app.clone();
        let selected_agent = state.agent;
        let agent_menu = compact_button("ai-agent", agent_label(AGENTS[selected_agent]))
            .icon(IconName::Zap)
            .max_w(px(126.0))
            .disabled(working)
            .dropdown_menu_with_anchor(Anchor::BottomRight, {
                let workspace = cx.weak_entity();
                move |menu, _, _| {
                    AGENTS
                        .iter()
                        .enumerate()
                        .map(|(index, &agent)| {
                            let ws = workspace.clone();
                            menu_option(agent_label(agent), selected_agent == index).on_click(
                                move |_, _, cx| {
                                    let _ = ws.update(cx, |view, cx| {
                                        view.copilot.agent = index;
                                        cx.notify();
                                    });
                                },
                            )
                        })
                        .fold(menu, |menu, item| menu.item(item))
                }
            });
        let mut skills = vec![
            (String::new(), "无技能".to_owned()),
            ("logs".to_owned(), "日志诊断".to_owned()),
            ("system".to_owned(), "系统状态".to_owned()),
        ];
        skills.extend(state.custom_skills.iter().cloned());
        let skill_id = state.skill.clone().unwrap_or_default();
        let skill_name = skills
            .iter()
            .find(|(id, _)| *id == skill_id)
            .map(|(_, name)| name.as_str())
            .unwrap_or("技能");
        let skill_menu = icon_button("ai-skills", IconName::SlidersHorizontal, "选择技能")
            .selected(!skill_id.is_empty())
            .tooltip(format!("技能 · {skill_name}"))
            .disabled(working)
            .dropdown_menu_with_anchor(Anchor::BottomRight, {
                let workspace = cx.weak_entity();
                move |menu, _, _| {
                    skills
                        .iter()
                        .map(|(id, name)| {
                            let ws = workspace.clone();
                            let selected = skill_id == *id;
                            let id = id.clone();
                            menu_option(name.as_str(), selected).on_click(move |_, _, cx| {
                                let _ = ws.update(cx, |view, cx| {
                                    view.copilot.skill = (!id.is_empty()).then(|| id.clone());
                                    cx.notify();
                                });
                            })
                        })
                        .fold(menu, |menu, item| menu.item(item))
                }
            });
        let selected_playbook = state.playbook.clone();
        let label = PLAYBOOKS
            .iter()
            .find(|(id, _)| selected_playbook.as_deref() == Some(*id))
            .map(|(id, _)| playbook_name(id))
            .unwrap_or("排障模板");
        let playbook_menu = compact_button("ai-playbook", label)
            .icon(IconName::BookOpen)
            .disabled(working || task_pending)
            .dropdown_menu_with_anchor(Anchor::BottomLeft, {
                let workspace = cx.weak_entity();
                move |menu, _, _| {
                    let ws = workspace.clone();
                    let menu =
                        menu.item(menu_option("无模板", selected_playbook.is_none()).on_click(
                            move |_, _, cx| {
                                let _ = ws.update(cx, |view, cx| {
                                    view.copilot.playbook = None;
                                    cx.notify();
                                });
                            },
                        ));
                    PLAYBOOKS
                        .iter()
                        .map(|(id, _)| {
                            let ws = workspace.clone();
                            let id = *id;
                            menu_option(playbook_name(id), selected_playbook.as_deref() == Some(id))
                                .on_click(move |_, window, cx| {
                                    let _ = ws.update(cx, |view, cx| {
                                        view.copilot.playbook = Some(id.to_owned());
                                        let input = &view.copilot.input;
                                        if input.read(cx).value().trim().is_empty() {
                                            input.update(cx, |input, cx| {
                                                input.set_value(playbook_name(id), window, cx)
                                            });
                                        }
                                        cx.focus_view(input, window);
                                        cx.notify();
                                    });
                                })
                        })
                        .fold(menu, |menu, item| menu.item(item))
                }
            });

        div()
            .id("ai-copilot")
            .w(px(380.0))
            .h_full()
            .min_h_0()
            .flex_shrink_0()
            .flex()
            .flex_col()
            .bg(theme.surface)
            .border_l_1()
            .border_color(theme.line)
            .child(
                div()
                    .h(px(44.0))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .px(px(12.0))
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
                                    .text_xs()
                                    .font_weight(FontWeight::BOLD)
                                    .truncate()
                                    .child("DevOps AI Copilot"),
                            )
                            .child(
                                div()
                                    .text_size(px(10.0))
                                    .text_color(theme.secondary_text())
                                    .truncate()
                                    .child(session),
                            ),
                    )
                    .child(
                        icon_button("ai-close", IconName::X, "收起 AI Copilot").on_click(
                            cx.listener(|workspace, _, window, cx| {
                                workspace.is_ai_open = false;
                                workspace.focus_active_terminal(window, cx);
                                cx.notify();
                            }),
                        ),
                    ),
            )
            .child(
                div()
                    .id("ai-transcript")
                    .min_h_0()
                    .flex_1()
                    .overflow_y_scroll()
                    .track_scroll(&state.scroll)
                    .flex()
                    .flex_col()
                    .gap(px(12.0))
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
                                .child(icon_tile(theme, IconName::MessageSquare))
                                .child(
                                    div()
                                        .text_sm()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .child("问问 AI Copilot"),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(theme.secondary_text())
                                        .child("可引用当前终端内容或添加图片"),
                                ),
                        )
                    })
                    .children(
                        state
                            .transcript
                            .iter()
                            .enumerate()
                            .map(|(index, message)| render_message(index, message, theme)),
                    )
                    .children(self.render_ai_task(theme, cx))
                    .when(working, |el| {
                        el.child(
                            div()
                                .flex_shrink_0()
                                .flex()
                                .items_center()
                                .gap(px(7.0))
                                .text_xs()
                                .text_color(theme.secondary_text())
                                .child(Spinner::new().with_size(px(14.0)))
                                .child("正在生成回复…"),
                        )
                    }),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .flex()
                    .flex_col()
                    .gap(px(7.0))
                    .px(px(12.0))
                    .py(px(10.0))
                    .border_t_1()
                    .border_color(theme.line)
                    .bg(theme.surface)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(5.0))
                            .children(
                                [
                                    (false, "聊天", IconName::MessageSquare),
                                    (true, "任务", IconName::ListChecks),
                                ]
                                .into_iter()
                                .map(|(task, label, icon)| {
                                    compact_button(
                                        if task { "ai-task-mode" } else { "ai-chat-mode" },
                                        label,
                                    )
                                    .icon(icon)
                                    .selected(state.task_mode == task)
                                    .when(state.task_mode == task, |el| {
                                        el.bg(theme.primary_soft)
                                            .text_color(theme.accent_text())
                                            .border_color(theme.primary)
                                    })
                                    .on_click(cx.listener(
                                        move |workspace, _, window, cx| {
                                            workspace.set_task_mode(task, window, cx)
                                        },
                                    ))
                                }),
                            )
                            .when(state.task_mode, |el| el.child(playbook_menu)),
                    )
                    .when_some(state.error.clone(), |el, message| {
                        el.child(
                            div()
                                .flex()
                                .items_start()
                                .gap(px(6.0))
                                .p(px(7.0))
                                .rounded(px(5.0))
                                .bg(theme.danger_soft)
                                .text_color(theme.error_text())
                                .text_xs()
                                .child(
                                    Icon::new(IconName::CircleAlert)
                                        .size(px(14.0))
                                        .flex_shrink_0(),
                                )
                                .child(div().min_w_0().flex_1().child(message))
                                .child(
                                    icon_button("ai-dismiss-error", IconName::X, "关闭提示")
                                        .on_click(cx.listener(|workspace, _, _, cx| {
                                            workspace.copilot.error = None;
                                            cx.notify();
                                        })),
                                ),
                        )
                    })
                    .child(
                        div()
                            .min_w_0()
                            .p(px(8.0))
                            .border_1()
                            .border_color(theme.line)
                            .rounded(px(10.0))
                            .bg(theme.canvas)
                            .flex()
                            .flex_col()
                            .gap(px(7.0))
                            .when(!state.attachments.is_empty(), |el| {
                                el.child(div().flex().gap(px(4.0)).flex_wrap().children(
                                    state.attachments.iter().enumerate().map(
                                        |(index, attachment)| {
                                            div()
                                                .max_w(px(168.0))
                                                .flex()
                                                .items_center()
                                                .gap(px(4.0))
                                                .pl(px(5.0))
                                                .bg(theme.surface)
                                                .rounded(px(5.0))
                                                .border_1()
                                                .border_color(theme.line)
                                                .child(
                                                    Icon::new(IconName::Image)
                                                        .size(px(12.0))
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
                                                    icon_button(
                                                        SharedString::from(format!(
                                                            "ai-remove-{index}"
                                                        )),
                                                        IconName::X,
                                                        "移除图片",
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
                                    ),
                                ))
                            })
                            .child(
                                Textarea::new(&state.input)
                                    .appearance(false)
                                    .aria_label("AI 消息")
                                    .text_size(px(13.0)),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(5.0))
                                    .child(
                                        icon_button("ai-attach", IconName::Image, "添加图片")
                                            .disabled(
                                                working
                                                    || provider.mode != "openai"
                                                    || !provider.openai_multi_modal
                                                    || state.attachments.len() >= 4,
                                            )
                                            .on_click(cx.listener(|workspace, _, _, cx| {
                                                workspace.attach_ai_image(cx)
                                            })),
                                    )
                                    .child(
                                        compact_button("ai-provider", model_label)
                                            .max_w(px(110.0))
                                            .tooltip("打开 AI 设置")
                                            .on_click(move |_, window, cx| {
                                                let _ = settings_app.update(cx, |app, cx| {
                                                    app.open_ai_settings(window, cx)
                                                });
                                            }),
                                    )
                                    .child(div().flex_1())
                                    .child(skill_menu)
                                    .child(agent_menu)
                                    .child(if working {
                                        icon_button("ai-stop", IconName::Square, "停止生成")
                                            .danger()
                                            .on_click(cx.listener(|workspace, _, _, _| {
                                                if let Some(job) = &workspace.copilot.job {
                                                    job.abort();
                                                }
                                            }))
                                    } else {
                                        icon_button(
                                            "ai-send",
                                            IconName::Send,
                                            if state.task_mode {
                                                "创建任务"
                                            } else {
                                                "发送 · Enter"
                                            },
                                        )
                                        .primary()
                                        .disabled(!can_send)
                                        .on_click(
                                            cx.listener(|workspace, _, window, cx| {
                                                workspace.send_ai_message(window, cx)
                                            }),
                                        )
                                    }),
                            ),
                    ),
            )
            .into_any_element()
    }
}

fn render_message(index: usize, message: &Message, theme: &KunTheme) -> impl IntoElement {
    let user = message.role == "user";
    let content = TextView::markdown(
        SharedString::from(format!("ai-message-{index}")),
        message.content.clone(),
    )
    .selectable(true)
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
                .rounded(px(7.0))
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

fn agent_label((id, name): (&'static str, &'static str)) -> &'static str {
    match id {
        "terminal" => crate::i18n::tr("终端助手"),
        "readonly" => crate::i18n::tr("只读诊断"),
        "maintenance" => crate::i18n::tr("运维助手"),
        _ => name,
    }
}

fn menu_option(label: &str, selected: bool) -> PopupMenuItem {
    let item = PopupMenuItem::new(label.to_owned());
    if selected {
        item.icon(Icon::new(IconName::Check))
    } else {
        item
    }
}

fn playbook_name(id: &str) -> &'static str {
    match id {
        "java-startup-failed" => "Java 启动排查",
        "disk-full" => "磁盘空间排查",
        "port-conflict" => "端口冲突排查",
        "nginx-502" => "Nginx 502 排查",
        "mysql-connect-failed" => "MySQL 连接排查",
        "docker-container-abnormal" => "容器状态排查",
        _ => "排障模板",
    }
}

fn contextualize(
    prompt: &str,
    terminal: String,
    connection_id: Option<&str>,
    config: &kun_core::ConfigLoadResult,
) -> String {
    let mut context = terminal;
    if let Some(id) = connection_id {
        if let Some(memory) = config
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
    }
    let query = prompt.to_lowercase();
    let words: Vec<_> = query
        .split(|c: char| c.is_whitespace() || c.is_ascii_punctuation())
        .filter(|word| word.chars().count() >= 2)
        .collect();
    let mut matches: Vec<_> = config
        .state
        .ai_knowledge_documents
        .iter()
        .filter_map(|value| {
            let content = value["content"].as_str()?;
            let title = value["title"].as_str().unwrap_or_default();
            let text = format!("{title} {content}").to_lowercase();
            let score = words.iter().filter(|word| text.contains(**word)).count();
            (score > 0).then_some((score, title, content))
        })
        .collect();
    matches.sort_by_key(|(score, _, _)| std::cmp::Reverse(*score));
    for (_, title, content) in matches.into_iter().take(4) {
        context.push_str(&format!(
            "\nKnowledge ({title}): {}",
            content.chars().take(1200).collect::<String>()
        ));
    }
    redact(&context)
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
