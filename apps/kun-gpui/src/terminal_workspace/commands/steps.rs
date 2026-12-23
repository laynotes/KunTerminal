use super::*;
use crate::i18n::english;
use crate::terminal_view::{SwitchPlan, resolve_switch, valid_su_user, validate_step};
use crate::views::controls::toggle_button;
use gpui_kit::component::input::InputContentType;
use kun_proto::{CommandStep, SwitchStrategy, SwitchUserSpec};

#[cfg(test)]
pub(super) fn su_template() -> CustomCommand {
    CustomCommand {
        title: format!("{} capaa", tr("切换到")),
        steps: vec![
            CommandStep {
                send: "su - root".into(),
                ..Default::default()
            },
            CommandStep {
                wait_for: "Password:".into(),
                secret: true,
                ..Default::default()
            },
            CommandStep {
                wait_for: "#".into(),
                send: "su - capaa".into(),
                ..Default::default()
            },
        ],
        ..Default::default()
    }
}

pub(super) struct SwitchDraft {
    strategy: SwitchStrategy,
    target: Entity<InputState>,
    password: Entity<InputState>,
    keep_saved_password: bool,
    clear_saved_password: bool,
}

impl SwitchDraft {
    pub(super) fn new(
        saved: Option<&CustomCommand>,
        window: &mut Window,
        cx: &mut Context<TerminalWorkspace>,
    ) -> Self {
        let (strategy, user, keep_saved_password) = match saved.and_then(|cmd| {
            resolve_switch(cmd).map(|plan| {
                let has_saved = if let Some(spec) = &cmd.switch_user {
                    spec.has_password || !spec.password.is_empty()
                } else {
                    cmd.steps.iter().any(|s| s.secret && !s.id.is_empty())
                };
                (plan.strategy, plan.target, has_saved)
            })
        }) {
            Some(found) => found,
            None => (SwitchStrategy::DirectSu, "root".to_owned(), false),
        };
        let target = cx.new(|cx| InputState::new(window, cx).default_value(user));
        let password = cx.new(|cx| InputState::new(window, cx).masked(true));
        cx.subscribe_in(&target, window, |_, _, event, _, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        })
        .detach();
        cx.subscribe_in(&password, window, |_, _, event, _, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        })
        .detach();
        let draft = Self {
            strategy,
            target,
            password,
            keep_saved_password,
            clear_saved_password: false,
        };
        draft.refresh_placeholders(window, cx);
        draft
    }

    fn refresh_placeholders(&self, window: &mut Window, cx: &mut App) {
        let target_hint = match self.strategy {
            SwitchStrategy::ViaRootSu => "目标用户（如 capaa、deploy）",
            SwitchStrategy::DirectSu | SwitchStrategy::Sudo => "例如 root、deploy",
        };
        crate::i18n::placeholder(&self.target, target_hint, window, cx);
        let password_hint = if self.keep_saved_password && !self.clear_saved_password {
            "留空以保留已保存的密码"
        } else if self.strategy == SwitchStrategy::Sudo {
            "留空则按免密 (NOPASSWD) 执行"
        } else {
            "输入密码"
        };
        crate::i18n::placeholder(&self.password, password_hint, window, cx);
    }

    pub(super) fn set_strategy(
        &mut self,
        strategy: SwitchStrategy,
        window: &mut Window,
        cx: &mut Context<TerminalWorkspace>,
    ) {
        if self.strategy == strategy {
            return;
        }
        let current = self.target.read(cx).value().trim().to_owned();
        self.strategy = strategy;
        match strategy {
            SwitchStrategy::ViaRootSu => {
                self.clear_saved_password = false;
                if current == "root" {
                    self.target
                        .update(cx, |input, cx| input.set_value("", window, cx));
                    cx.focus_view(&self.target, window);
                }
            }
            SwitchStrategy::DirectSu => {
                self.clear_saved_password = false;
                if current.is_empty() {
                    self.target
                        .update(cx, |input, cx| input.set_value("root", window, cx));
                }
            }
            SwitchStrategy::Sudo => {
                if current.is_empty() {
                    self.target
                        .update(cx, |input, cx| input.set_value("root", window, cx));
                }
            }
        }
        self.refresh_placeholders(window, cx);
    }

    pub(super) fn default_title(&self, cx: &App) -> String {
        let target = self.target.read(cx).value();
        let target = target.trim();
        if target.is_empty() {
            tr("切换用户").to_owned()
        } else {
            format!("{} {target}", tr("切换到"))
        }
    }

    pub(super) fn read(&self, cx: &App) -> Result<SwitchUserSpec, &'static str> {
        let target = self.target.read(cx).value();
        let target = target.trim().to_owned();
        if !valid_su_user(&target) {
            return Err("请输入有效的目标用户名。");
        }
        if self.strategy == SwitchStrategy::ViaRootSu && target == "root" {
            return Err("经 root 中转时目标用户不能是 root，请改用「直接切换」。");
        }
        let password = self.password.read(cx).value().to_string();
        if password.chars().any(char::is_control) {
            return Err("密码不能包含换行或其他控制字符。");
        }
        let (password, has_password) = if !password.is_empty() {
            (password, true)
        } else if self.keep_saved_password && !self.clear_saved_password {
            (String::new(), true)
        } else if self.strategy == SwitchStrategy::Sudo {
            (String::new(), false)
        } else {
            return Err(match self.strategy {
                SwitchStrategy::ViaRootSu => "请输入 root 密码。",
                SwitchStrategy::DirectSu if target == "root" => "请输入 root 密码。",
                SwitchStrategy::DirectSu => "请输入目标用户密码。",
                SwitchStrategy::Sudo => unreachable!(),
            });
        };
        Ok(SwitchUserSpec {
            strategy: self.strategy,
            target_user: target,
            password,
            has_password,
        })
    }

    pub(super) fn render(
        &self,
        theme: &KunTheme,
        cx: &Context<TerminalWorkspace>,
    ) -> AnyElement {
        let target_raw = self.target.read(cx).value();
        let target = target_raw.trim();
        let password_typed = !self.password.read(cx).value().is_empty();
        let effective_has_password =
            password_typed || (self.keep_saved_password && !self.clear_saved_password);

        let strategy_btn = |strategy: SwitchStrategy, id: &'static str, label: &'static str| {
            toggle_button(id, tr(label), self.strategy == strategy, theme)
                .flex_1()
                .min_w_0()
                .px(px(4.))
                .on_click(cx.listener(move |this, _, window, cx| {
                    let Some(draft) = &mut this.command_panel.draft else {
                        return;
                    };
                    let Some(cmd) = draft.command.as_mut() else {
                        return;
                    };
                    cmd.switch.set_strategy(strategy, window, cx);
                    this.command_panel.error = None;
                    cx.notify();
                }))
        };

        let password_label = match self.strategy {
            SwitchStrategy::ViaRootSu => tr("root 密码").to_owned(),
            SwitchStrategy::DirectSu if target.is_empty() || target == "root" => {
                tr("root 密码").to_owned()
            }
            SwitchStrategy::DirectSu => {
                if english() {
                    format!("{target} password")
                } else {
                    format!("{target} 密码")
                }
            }
            SwitchStrategy::Sudo => tr("sudo 密码（免密可留空）").to_owned(),
        };

        let preview = if valid_su_user(target)
            && !(self.strategy == SwitchStrategy::ViaRootSu && target == "root")
        {
            SwitchPlan::new(self.strategy, target).display()
        } else {
            match self.strategy {
                SwitchStrategy::DirectSu => "su - <user>".to_owned(),
                SwitchStrategy::ViaRootSu => "su - root → su - <user>".to_owned(),
                SwitchStrategy::Sudo => "sudo -iu <user>".to_owned(),
            }
        };

        let helper = match self.strategy {
            SwitchStrategy::DirectSu if target == "root" || target.is_empty() => {
                tr("认证成功后，直接进入 root 登录 Shell。仅在可信 Linux 主机使用。")
            }
            SwitchStrategy::DirectSu => {
                tr("使用目标用户密码认证（当前已是 root 时自动免密）。仅在可信 Linux 主机使用。")
            }
            SwitchStrategy::ViaRootSu => {
                tr("root 认证成功后，服务器会继续切换到目标用户。仅在可信 Linux 主机使用。")
            }
            SwitchStrategy::Sudo if effective_has_password => {
                tr("优先尝试免密提权；若主机要求验证，则无回显输入上方密码。")
            }
            SwitchStrategy::Sudo => {
                tr("免密模式（NOPASSWD）；若主机要求密码将提示补充。")
            }
        };

        let show_root_chip = self.strategy != SwitchStrategy::ViaRootSu && target != "root";
        let show_sudo_clear = self.strategy == SwitchStrategy::Sudo
            && self.keep_saved_password
            && !password_typed;

        div()
            .flex()
            .flex_col()
            .pt(px(2.0))
            .gap(px(8.0))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_strong)
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(tr("切换方式")),
                    )
                    .child(
                        div()
                            .flex()
                            .gap(px(5.0))
                            .child(strategy_btn(
                                SwitchStrategy::DirectSu,
                                "switch-strategy-direct-su",
                                "直接切换",
                            ))
                            .child(strategy_btn(
                                SwitchStrategy::ViaRootSu,
                                "switch-strategy-via-root",
                                "经 root 中转",
                            ))
                            .child(strategy_btn(
                                SwitchStrategy::Sudo,
                                "switch-strategy-sudo",
                                "sudo",
                            )),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(6.0))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme.muted_strong)
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(tr("目标用户")),
                            )
                            .when(show_root_chip, |el| {
                                el.child(
                                    micro_button("switch-target-root", tr("设为 root"))
                                        .ghost()
                                        .h(px(18.0))
                                        .px(px(5.0))
                                        .text_color(theme.accent_text())
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            if let Some(cmd) =
                                                this.command_panel.command_draft_mut()
                                            {
                                                cmd.switch.target.update(cx, |input, cx| {
                                                    input.set_value("root", window, cx);
                                                });
                                                this.command_panel.error = None;
                                                cx.notify();
                                            }
                                        })),
                                )
                            }),
                    )
                    .child(
                        Input::new(&self.target)
                            .small()
                            .aria_label(tr("目标用户")),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(6.0))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme.muted_strong)
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(password_label.clone()),
                            )
                            .when(show_sudo_clear, |el| {
                                let label = if self.clear_saved_password {
                                    tr("保留已存密码")
                                } else {
                                    tr("改用免密")
                                };
                                el.child(
                                    micro_button("switch-sudo-passwordless", label)
                                        .ghost()
                                        .h(px(18.0))
                                        .px(px(5.0))
                                        .text_color(theme.accent_text())
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            if let Some(cmd) =
                                                this.command_panel.command_draft_mut()
                                            {
                                                cmd.switch.clear_saved_password =
                                                    !cmd.switch.clear_saved_password;
                                                cmd.switch.refresh_placeholders(window, cx);
                                                this.command_panel.error = None;
                                                cx.notify();
                                            }
                                        })),
                                )
                            }),
                    )
                    .child(
                        Input::new(&self.password)
                            .content_type(InputContentType::Password)
                            .prefix(
                                Icon::new(IconName::Lock)
                                    .size(px(13.))
                                    .text_color(theme.secondary_text()),
                            )
                            .small()
                            .aria_label(password_label),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(3.0))
                    .px(px(8.0))
                    .py(px(6.0))
                    .rounded(px(6.0))
                    .bg(theme.canvas)
                    .border_1()
                    .border_color(theme.line_soft)
                    .child(
                        div()
                            .text_xs()
                            .font_family("monospace")
                            .text_color(theme.text)
                            .truncate()
                            .child(preview),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.secondary_text())
                            .child(helper),
                    ),
            )
            .into_any_element()
    }
}

fn step_id(id: &str) -> String {
    if id.is_empty() {
        Uuid::new_v4().to_string()
    } else {
        id.to_owned()
    }
}

// Password steps have their own masked field and a fixed trigger. They cannot
// be toggled into plain text or copied into the ordinary command editor.
pub(super) struct StepDraft {
    pub(super) id: String,
    wait_for: Option<Entity<InputState>>,
    send: Entity<InputState>,
    keep_saved: bool,
}

impl StepDraft {
    pub(super) fn new(
        step: CommandStep,
        first: bool,
        window: &mut Window,
        cx: &mut Context<TerminalWorkspace>,
    ) -> Self {
        let wait_for = (!step.secret).then(|| {
            let input = cx.new(|cx| InputState::new(window, cx).default_value(step.wait_for));
            crate::i18n::placeholder(
                &input,
                if first {
                    "留空立即发送"
                } else {
                    "等待文本"
                },
                window,
                cx,
            );
            input
        });
        let keep_saved = step.secret && !step.id.is_empty();
        let send = cx.new(|cx| {
            let input = InputState::new(window, cx);
            if step.secret {
                input.masked(true)
            } else {
                input.default_value(step.send)
            }
        });
        crate::i18n::placeholder(
            &send,
            if keep_saved {
                "留空以保留已保存的密码"
            } else if step.secret {
                "输入密码"
            } else {
                "发送内容"
            },
            window,
            cx,
        );
        Self {
            id: step_id(&step.id),
            wait_for,
            send,
            keep_saved,
        }
    }

    pub(super) fn read(&self, index: usize, cx: &App) -> Result<CommandStep, &'static str> {
        let step = CommandStep {
            id: self.id.clone(),
            wait_for: self
                .wait_for
                .as_ref()
                .map(|input| input.read(cx).value().trim().to_owned())
                .unwrap_or_else(|| "Password:".to_owned()),
            send: self.send.read(cx).value().to_string(),
            secret: self.wait_for.is_none(),
        };
        validate_step(&step, index, self.keep_saved)?;
        Ok(step)
    }
}

impl TerminalWorkspace {
    pub(super) fn render_command_body(
        &self,
        draft: &CommandDraft,
        theme: &KunTheme,
        cx: &Context<Self>,
    ) -> AnyElement {
        let mode = |kind, id: &'static str, label: &'static str| {
            toggle_button(id, tr(label), draft.mode == kind, theme)
                .flex_1()
                .min_w_0()
                .px(px(4.))
                .on_click(cx.listener(move |this, _, window, cx| {
                    let Some(draft) = &mut this.command_panel.draft else {
                        return;
                    };
                    let Some(cmd) = draft.command.as_mut() else {
                        return;
                    };
                    if cmd.mode == kind {
                        return;
                    }
                    cmd.mode = kind;
                    cmd.scroll.request("mode".into());
                    if kind == CommandMode::Interactive && cmd.steps.is_empty() {
                        cmd.steps
                            .push(StepDraft::new(Default::default(), true, window, cx));
                    }
                    draft.refresh_title_hint(window, cx);
                    this.command_panel.error = None;
                    cx.notify();
                }))
        };
        let body = div().flex().flex_col().gap(px(7.0)).child(
            div()
                .flex()
                .gap(px(5.0))
                .child(mode(CommandMode::Plain, "command-plain", "普通命令"))
                .child(mode(
                    CommandMode::SwitchUser,
                    "command-switch-user",
                    "切换用户",
                ))
                .child(mode(
                    CommandMode::Interactive,
                    "command-interactive",
                    "多步交互",
                )),
        );
        if draft.mode == CommandMode::SwitchUser {
            return body.child(draft.switch.render(theme, cx)).into_any_element();
        }
        if draft.mode == CommandMode::Plain {
            return body
                .child(
                    Textarea::new(&draft.body)
                        .h(px(66.0))
                        .small()
                        .font_family("monospace")
                        .aria_label(tr("命令内容")),
                )
                .into_any_element();
        }
        let add = |secret: bool, id: &'static str, label: &'static str| {
            compact_button(id, tr(label))
                .icon(if secret {
                    IconName::Lock
                } else {
                    IconName::Plus
                })
                .on_click(cx.listener(move |this, _, window, cx| {
                    let Some(cmd) = this.command_panel.command_draft_mut() else {
                        return;
                    };
                    let step = StepDraft::new(
                        CommandStep {
                            secret,
                            ..Default::default()
                        },
                        false,
                        window,
                        cx,
                    );
                    cx.focus_view(step.wait_for.as_ref().unwrap_or(&step.send), window);
                    cmd.steps.push(step);
                    cmd.scroll.handle.scroll_to_bottom();
                    this.command_panel.error = None;
                    cx.notify();
                }))
        };
        body.child(
            div()
                .text_xs()
                .text_color(theme.secondary_text())
                .child(tr("每步自动回车。仅在可信主机上运行。")),
        )
        .children(draft.steps.iter().enumerate().map(|(index, step)| {
            let can_remove = index > 0
                || draft
                    .steps
                    .get(1)
                    .is_some_and(|next| next.wait_for.is_some());
            let id = step.id.clone();
            let caption = |text: &'static str| {
                div()
                    .w(px(if crate::i18n::english() { 64.0 } else { 34.0 }))
                    .flex_shrink_0()
                    .text_xs()
                    .text_color(theme.secondary_text())
                    .child(tr(text))
            };
            let wait = if let Some(input) = &step.wait_for {
                div()
                    .flex()
                    .items_center()
                    .child(caption("等待"))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(Input::new(input).small().aria_label(tr("等待文本"))),
                    )
                    .into_any_element()
            } else {
                div()
                    .flex()
                    .items_center()
                    .gap(px(5.0))
                    .text_xs()
                    .text_color(theme.accent_text())
                    .child(Icon::new(IconName::Lock).size(px(13.0)))
                    .child(tr("等待密码提示"))
                    .into_any_element()
            };
            let row = div()
                .flex()
                .flex_col()
                .gap(px(5.0))
                .p(px(7.0))
                .rounded(px(6.0))
                .border_1()
                .border_color(theme.line_soft)
                .bg(theme.surface)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .child(
                            div()
                                .w(px(16.0))
                                .text_xs()
                                .text_color(theme.secondary_text())
                                .child((index + 1).to_string()),
                        )
                        .child(div().flex_1().min_w_0().child(wait))
                        .child(
                            small_icon_button(
                                SharedString::from(format!("command-remove-{id}")),
                                IconName::Trash,
                                tr("删除步骤"),
                            )
                            .disabled(!can_remove)
                            .on_click(cx.listener(
                                move |this, _, _, cx| {
                                    if let Some(cmd) = this.command_panel.command_draft_mut() {
                                        cmd.steps.retain(|step| step.id != id);
                                        this.command_panel.error = None;
                                        cx.notify();
                                    }
                                },
                            )),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .pl(px(22.0))
                        .child(caption(if step.wait_for.is_none() {
                            "密码"
                        } else {
                            "发送"
                        }))
                        .child(
                            div().flex_1().min_w_0().child(
                                Input::new(&step.send)
                                    .small()
                                    .when(step.wait_for.is_none(), |input| {
                                        input.content_type(InputContentType::Password)
                                    })
                                    .aria_label(if step.wait_for.is_none() {
                                        tr("输入密码")
                                    } else {
                                        tr("发送内容")
                                    }),
                            ),
                        ),
                );
            draft.scroll.reveal_start(&step.id, row)
        }))
        .child(
            div()
                .flex()
                .gap(px(5.0))
                .child(add(false, "command-add-step", "添加步骤"))
                .child(add(true, "command-add-password", "添加密码步骤")),
        )
        .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::{
        ScrollDelta, TestAppContext, WeakEntity, base::Root, point, test::TestWindowExt,
    };
    use kun_terminal::{PtyError, PtyEvent, TerminalTransport};
    use std::{sync::Arc, time::Duration};

    fn command_draft(ws: &TerminalWorkspace) -> &CommandDraft {
        ws.command_panel
            .draft
            .as_ref()
            .unwrap()
            .command
            .as_ref()
            .unwrap()
    }

    fn switch_draft(ws: &TerminalWorkspace) -> &SwitchDraft {
        let cmd = command_draft(ws);
        assert_eq!(cmd.mode, CommandMode::SwitchUser);
        &cmd.switch
    }

    #[gpui_kit::test]
    fn save_template_and_run_the_card_in_the_focused_terminal(cx: &mut TestAppContext) {
        struct Sink(async_channel::Sender<Vec<u8>>);
        impl TerminalTransport for Sink {
            fn write(&self, data: &[u8]) -> Result<(), PtyError> {
                self.0.try_send(data.to_vec()).unwrap();
                Ok(())
            }
            fn resize(&self, _: u16, _: u16) -> Result<(), PtyError> {
                Ok(())
            }
            fn close(&self) {}
        }
        let dir = tempfile::tempdir().unwrap();
        let store = kun_core::ConfigStore::at(dir.path().join("config.json"));
        cx.update(|cx| {
            cx.set_global(DesktopRuntime::with_config(store.clone()));
            cx.set_global(crate::app::connections::ConnectedProfiles::default());
            gpui_kit::init(cx);
        });
        let (input, writes) = async_channel::unbounded();
        let (output, events) = async_channel::unbounded();
        let mut workspace = None;
        let (_, cx) = cx.add_window_view(|window, cx| {
            let view = cx.new(|cx| {
                let mut ws = TerminalWorkspace::new(
                    Arc::new(kun_core::InProcessBackend::new()),
                    crate::theme::ThemeMode::Light,
                    14.,
                    Default::default(),
                    WeakEntity::new_invalid(),
                    window,
                    cx,
                );
                let pane = ws.mount_pane(
                    "pane".into(),
                    kun_proto::SessionInfo {
                        id: "session".into(),
                        mode: "ssh".into(),
                        connection_id: "test".into(),
                        ..Default::default()
                    },
                    Arc::new(Sink(input)),
                    Some(events),
                    cx,
                );
                ws.insert_tab("pane".into(), pane, "Demo".into(), window, cx);
                ws.drawer = Some(crate::terminal_workspace::Drawer::Commands);
                ws.open_command_draft(Some(CustomCommand::default()), None, window, cx);
                ws
            });
            workspace = Some(view.clone());
            Root::new(view, window, cx)
        });
        let workspace = workspace.unwrap();
        cx.update(|window, cx| {
            window.render_frame(cx);
            window.click("command-switch-user", cx);
            window.render_frame(cx);
            assert!(window.find_all("command-add-step").is_empty());
            for id in [
                "command-plain",
                "command-switch-user",
                "command-interactive",
            ] {
                assert_eq!(window.find_all(id).len(), 1);
            }
            let fields = window.find_all("input-state");
            assert_eq!(fields.len(), 4);
            let password = fields.last().unwrap().bounds();
            let save = window.find("commands-save").bounds();
            assert!(password.bottom() <= save.top());
            assert!(
                save.top() - password.bottom() < px(120.),
                "password={password:?} save={save:?}"
            );
            workspace.update(cx, |ws, cx| {
                let switch = switch_draft(ws);
                assert_eq!(switch.strategy, SwitchStrategy::DirectSu);
                assert_eq!(switch.target.read(cx).value().as_ref(), "root");
                assert!(
                    switch
                        .password
                        .read(cx)
                        .context_menu_capabilities()
                        .is_masked()
                );
                assert_eq!(switch.read(cx).unwrap_err(), "请输入 root 密码。");
                switch
                    .password
                    .update(cx, |input, cx| input.set_value("test-only", window, cx));
            });
            window.click("command-plain", cx);
            window.render_frame(cx);
            let plain = command_draft(workspace.read(cx));
            assert!(plain.body.read(cx).value().is_empty());
            assert!(plain.steps.is_empty());
            window.click("command-interactive", cx);
            window.render_frame(cx);
            let steps = &command_draft(workspace.read(cx)).steps;
            assert_eq!(steps.len(), 1);
            assert!(steps[0].send.read(cx).value().is_empty());
            window.click("command-switch-user", cx);
            window.render_frame(cx);
            window.click("commands-save", cx);
        });
        let saved = store.load_readonly().state.commands.commands.remove(0);
        assert_eq!(saved.title, format!("{} root", tr("切换到")));
        assert_eq!(
            resolve_switch(&saved),
            Some(SwitchPlan::new(SwitchStrategy::DirectSu, "root"))
        );
        let saved_spec = saved.switch_user.as_ref().unwrap();
        assert!(saved_spec.password.is_empty());
        assert!(saved_spec.has_password);
        assert!(
            !std::fs::read_to_string(store.path())
                .unwrap()
                .contains("test-only")
        );
        cx.update(|window, cx| {
            window.render_frame(cx);
            let id = SharedString::from(format!("command-run-{}", saved.id));
            window.click(id, cx);
        });
        let command = String::from_utf8(writes.try_recv().unwrap()).unwrap();
        assert!(command.contains("/bin/su -l --session-command"));
        assert!(command.contains(" root "));
        assert!(!command.contains("test-only"));
        for prompt in ["Password: ", "\r\nroot@test # "] {
            assert!(writes.is_empty());
            output
                .try_send(PtyEvent::Data(prompt.as_bytes().into()))
                .unwrap();
            cx.run_until_parked();
            cx.executor().advance_clock(Duration::from_millis(200));
        }
        assert!(writes.is_empty());
        // Legacy 3-step commands (including old “出现#” waits) open in ViaRootSu
        // mode and preserve their encrypted password when migrated to switch_user.
        let mut legacy = su_template();
        legacy.id = "legacy-switch".into();
        legacy.steps[0].id = "legacy-root".into();
        legacy.steps[1].id = "legacy-secret".into();
        legacy.steps[1].send = "legacy-pw".into();
        legacy.steps[2].id = "legacy-target".into();
        legacy.steps[2].wait_for = "出现#".into();
        let persisted_legacy = store
            .update_commands(|state| state.commands.push(legacy))
            .unwrap()
            .commands
            .into_iter()
            .find(|c| c.id == "legacy-switch")
            .unwrap();
        cx.update(|window, cx| {
            workspace.update(cx, |ws, cx| {
                ws.open_command_draft(Some(persisted_legacy), None, window, cx);
                let switch = switch_draft(ws);
                assert_eq!(switch.strategy, SwitchStrategy::ViaRootSu);
                assert_eq!(switch.target.read(cx).value().as_ref(), "capaa");
                assert!(switch.password.read(cx).value().is_empty());
                switch
                    .target
                    .update(cx, |input, cx| input.set_value("bad; id", window, cx));
                assert_eq!(switch.read(cx).unwrap_err(), "请输入有效的目标用户名。");
                switch
                    .target
                    .update(cx, |input, cx| input.set_value("root", window, cx));
                assert_eq!(
                    switch.read(cx).unwrap_err(),
                    "经 root 中转时目标用户不能是 root，请改用「直接切换」。"
                );
                switch
                    .target
                    .update(cx, |input, cx| input.set_value("deploy", window, cx));
            });
            window.render_frame(cx);
            window.click("commands-save", cx);
        });
        let edited = store.read_command_with_secrets("legacy-switch").unwrap();
        assert_eq!(
            resolve_switch(&edited),
            Some(SwitchPlan::new(SwitchStrategy::ViaRootSu, "deploy"))
        );
        assert_eq!(edited.switch_user.as_ref().unwrap().password, "legacy-pw");
        assert!(edited.steps.is_empty());

        // Creating a passwordless sudo switch requires no password and toggles cleanly.
        cx.update(|window, cx| {
            workspace.update(cx, |ws, cx| {
                ws.open_command_draft(Some(CustomCommand::default()), None, window, cx);
            });
            window.render_frame(cx);
            window.click("command-switch-user", cx);
            window.render_frame(cx);
            window.click("switch-strategy-sudo", cx);
            window.render_frame(cx);
            workspace.update(cx, |ws, cx| {
                let switch = switch_draft(ws);
                assert_eq!(switch.strategy, SwitchStrategy::Sudo);
                let spec = switch.read(cx).unwrap();
                assert_eq!(spec.strategy, SwitchStrategy::Sudo);
                assert_eq!(spec.target_user, "root");
                assert!(!spec.has_password);
                assert!(spec.password.is_empty());
            });
            window.click("commands-save", cx);
        });
        let sudo_saved = store
            .load_readonly()
            .state
            .commands
            .commands
            .into_iter()
            .find(|c| {
                c.switch_user
                    .as_ref()
                    .is_some_and(|s| s.strategy == SwitchStrategy::Sudo)
            })
            .unwrap();
        assert!(!sudo_saved.switch_user.as_ref().unwrap().has_password);
        assert_eq!(
            resolve_switch(&sudo_saved).unwrap().display(),
            "sudo -i"
        );

        // Switching from DirectSu(root) to ViaRootSu clears root; clicking "设为 root"
        // in DirectSu restores root; editing saved sudo password can toggle to passwordless.
        cx.update(|window, cx| {
            workspace.update(cx, |ws, cx| {
                ws.open_command_draft(Some(CustomCommand::default()), None, window, cx);
            });
            window.render_frame(cx);
            window.click("command-switch-user", cx);
            window.render_frame(cx);
            window.click("switch-strategy-via-root", cx);
            window.render_frame(cx);
            workspace.update(cx, |ws, cx| {
                assert_eq!(switch_draft(ws).strategy, SwitchStrategy::ViaRootSu);
                assert!(switch_draft(ws).target.read(cx).value().is_empty());
            });
            window.click("switch-strategy-direct-su", cx);
            window.render_frame(cx);
            workspace.update(cx, |ws, cx| {
                assert_eq!(switch_draft(ws).target.read(cx).value().as_ref(), "root");
                switch_draft(ws)
                    .target
                    .update(cx, |input, cx| input.set_value("deploy", window, cx));
            });
            window.render_frame(cx);
            window.click("switch-target-root", cx);
            window.render_frame(cx);
            workspace.update(cx, |ws, cx| {
                assert_eq!(switch_draft(ws).target.read(cx).value().as_ref(), "root");
            });

            let saved_sudo_pw = CustomCommand {
                id: "sudo-pw".into(),
                title: "Sudo deploy".into(),
                switch_user: Some(SwitchUserSpec {
                    strategy: SwitchStrategy::Sudo,
                    target_user: "deploy".into(),
                    has_password: true,
                    ..Default::default()
                }),
                ..Default::default()
            };
            workspace.update(cx, |ws, cx| {
                ws.open_command_draft(Some(saved_sudo_pw), None, window, cx);
                assert!(switch_draft(ws).read(cx).unwrap().has_password);
            });
            window.render_frame(cx);
            window.click("switch-sudo-passwordless", cx);
            window.render_frame(cx);
            workspace.update(cx, |ws, cx| {
                assert!(!switch_draft(ws).read(cx).unwrap().has_password);
            });
        });
    }

    #[gpui_kit::test]
    fn editing_preserves_ids_and_keeps_passwords_out_of_plain_mode(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let mut workspace = None;
        let (_, cx) = cx.add_window_view(|window, cx| {
            let view = cx.new(|cx| {
                let mut view = TerminalWorkspace::new(
                    std::sync::Arc::new(kun_core::InProcessBackend::new()),
                    crate::theme::ThemeMode::Light,
                    14.,
                    Default::default(),
                    WeakEntity::new_invalid(),
                    window,
                    cx,
                );
                let mut command = su_template();
                command.id = "switch".into();
                command.steps[1].id = "saved".into();
                command.steps.resize(24, command.steps[2].clone());
                view.drawer = Some(crate::terminal_workspace::Drawer::Commands);
                view.open_command_draft(Some(command), None, window, cx);
                view
            });
            workspace = Some(view.clone());
            Root::new(view, window, cx)
        });
        let workspace = workspace.unwrap();
        cx.update(|window, cx| {
            window.render_frame(cx);
            let save = window.find("commands-save").bounds();
            assert!(save.bottom() <= window.fully_visible_bounds().bottom());
            window.scroll("command-plain", ScrollDelta::Lines(point(0., -300.)), cx);
            window.render_frame(cx);
            assert_eq!(save, window.find("commands-save").bounds());
            let add = window.find("command-add-step").bounds();
            assert!(add.bottom() <= save.top());
            for button in ["command-add-step", "command-add-password"] {
                window.click(button, cx);
                window.render_frame(cx);
                let bottom = window.find(button).bounds().bottom();
                assert!(bottom <= save.top(), "new step clipped the add button");
                assert_eq!(save, window.find("commands-save").bounds());
            }
            workspace.update(cx, |ws, _| {
                ws.command_panel
                    .command_draft_mut()
                    .unwrap()
                    .steps
                    .truncate(24);
            });
            window.render_frame(cx);
            window.scroll("command-add-step", ScrollDelta::Lines(point(0., 300.)), cx);
            window.render_frame(cx);
            workspace.update(cx, |ws, cx| {
                let draft = command_draft(ws);
                let saved = draft.read("Renamed", cx).unwrap();
                assert_eq!(saved.id, "switch");
                assert_eq!(saved.steps[1].id, "saved");
                assert!(saved.steps[1].send.is_empty());
                let password = &command_draft(ws).steps[1].send;
                assert!(password.read(cx).context_menu_capabilities().is_masked());
                password.update(cx, |input, cx| input.set_value("  example  ", window, cx));
                let updated = draft.read("Renamed", cx).unwrap();
                assert_eq!(updated.steps[1].send, "  example  ");
                assert!(updated.command.is_empty());
            });
            window.click("command-plain", cx);
            window.render_frame(cx);
            workspace.update(cx, |ws, cx| {
                let draft = command_draft(ws);
                assert_eq!(draft.mode, CommandMode::Plain);
                assert!(draft.body.read(cx).value().is_empty());
                draft
                    .body
                    .update(cx, |input, cx| input.set_value("whoami", window, cx));
                assert!(
                    command_draft(ws)
                        .read("Renamed", cx)
                        .unwrap()
                        .steps
                        .is_empty()
                );
            });
        });
    }

    #[test]
    fn su_template_requires_a_password_for_new_commands_only() {
        let mut steps = su_template().steps;
        assert_eq!(steps[0].send, "su - root");
        assert!(steps[0].wait_for.is_empty());
        assert!(steps[1].secret);
        assert!(validate_step(&steps[1], 1, false).is_err());
        assert!(validate_step(&steps[1], 1, true).is_ok());
        steps[1].send = "  pw  ".into();
        assert!(validate_step(&steps[1], 0, false).is_err());
        assert_eq!(steps[2].wait_for, "#");
        assert_eq!(steps[2].send, "su - capaa");
        assert!(
            steps
                .iter()
                .enumerate()
                .all(|(i, step)| validate_step(step, i, false).is_ok())
        );
    }
}
