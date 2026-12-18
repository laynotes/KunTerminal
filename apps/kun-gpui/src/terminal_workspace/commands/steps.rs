use super::*;
use crate::terminal_view::{valid_su_user, validate_step};
use crate::views::controls::toggle_button;
use gpui_kit::component::input::InputContentType;
use kun_proto::CommandStep;

// Keep the stored step shape for existing command IDs and encrypted passwords.
// The switch executor treats these as a single action.
fn switch_steps(target: &str) -> Vec<CommandStep> {
    vec![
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
            send: format!("su - {target}"),
            ..Default::default()
        },
    ]
}

#[cfg(test)]
pub(super) fn su_template() -> CustomCommand {
    CustomCommand {
        title: format!("{} capaa", tr("切换到")),
        steps: switch_steps("capaa"),
        ..Default::default()
    }
}

pub(super) struct SwitchDraft {
    target: Entity<InputState>,
    password: StepDraft,
    root_id: String,
    target_id: String,
}

impl SwitchDraft {
    pub(super) fn new(
        saved: Option<(&str, &[CommandStep])>,
        window: &mut Window,
        cx: &mut Context<TerminalWorkspace>,
    ) -> Self {
        let (user, password, root_id, target_id) = match saved {
            Some((user, [root, secret, target])) => {
                (user, secret.clone(), root.id.as_str(), target.id.as_str())
            }
            _ => (
                "capaa",
                CommandStep {
                    secret: true,
                    ..Default::default()
                },
                "",
                "",
            ),
        };
        let target = cx.new(|cx| InputState::new(window, cx).default_value(user.to_owned()));
        crate::i18n::placeholder(&target, "目标用户", window, cx);
        Self {
            target,
            password: StepDraft::new(password, false, window, cx),
            root_id: step_id(root_id),
            target_id: step_id(target_id),
        }
    }

    pub(super) fn default_title(&self, cx: &App) -> String {
        format!("{} {}", tr("切换到"), self.target.read(cx).value().trim())
    }

    pub(super) fn read(&self, cx: &App) -> Result<Vec<CommandStep>, &'static str> {
        let target = self.target.read(cx).value();
        let target = target.trim();
        if !valid_su_user(target) {
            return Err("请输入有效的目标用户名。");
        }
        if !self.password.keep_saved && self.password.send.read(cx).value().is_empty() {
            return Err("请输入 root 密码。");
        }
        let mut steps = switch_steps(target);
        steps[0].id = self.root_id.clone();
        steps[1] = self.password.read(1, cx)?;
        steps[2].id = self.target_id.clone();
        Ok(steps)
    }

    pub(super) fn render(&self, theme: &KunTheme) -> AnyElement {
        let field = |label: &'static str, input: Input| {
            div()
                .flex()
                .flex_col()
                .gap(px(4.0))
                .child(
                    div()
                        .text_xs()
                        .text_color(theme.muted_strong)
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(tr(label)),
                )
                .child(input.small().aria_label(tr(label)))
        };
        div()
            .flex()
            .flex_col()
            .pt(px(2.0))
            .gap(px(8.0))
            .child(field("目标用户", Input::new(&self.target)))
            .child(field(
                "root 密码",
                Input::new(&self.password.send)
                    .content_type(InputContentType::Password)
                    .prefix(
                        Icon::new(IconName::Lock)
                            .size(px(13.))
                            .text_color(theme.secondary_text()),
                    ),
            ))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .text_xs()
                    .text_color(theme.secondary_text())
                    .child(tr("root 认证成功后，服务器会直接切换到目标用户。"))
                    .child(tr("仅在可信的 Linux 主机上使用。")),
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
            return body.child(draft.switch.render(theme)).into_any_element();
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
            assert_eq!(fields.len(), 5);
            let password = fields.last().unwrap().bounds();
            let save = window.find("commands-save").bounds();
            assert!(password.bottom() <= save.top());
            assert!(
                save.top() - password.bottom() < px(120.),
                "password={password:?} save={save:?}"
            );
            workspace.update(cx, |ws, cx| {
                let switch = switch_draft(ws);
                assert_eq!(switch.target.read(cx).value().as_ref(), "capaa");
                assert!(
                    switch
                        .password
                        .send
                        .read(cx)
                        .context_menu_capabilities()
                        .is_masked()
                );
                assert_eq!(switch.read(cx).unwrap_err(), "请输入 root 密码。");
                switch
                    .password
                    .send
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
        assert_eq!(saved.title, format!("{} capaa", tr("切换到")));
        assert_eq!(su_target(&saved), Some("capaa"));
        assert!(saved.steps[1].send.is_empty());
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
        assert!(command.contains(" capaa </dev/tty"));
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
        // Previous releases allowed the literal instruction “出现#” in the
        // last wait. Editing must preserve the password and command binding.
        let mut legacy = saved.clone();
        legacy.steps[2].wait_for = "出现#".into();
        cx.update(|window, cx| {
            workspace.update(cx, |ws, cx| {
                ws.open_command_draft(Some(legacy), None, window, cx);
                let switch = switch_draft(ws);
                assert!(switch.password.send.read(cx).value().is_empty());
                switch
                    .target
                    .update(cx, |input, cx| input.set_value("bad; id", window, cx));
                assert_eq!(switch.read(cx).unwrap_err(), "请输入有效的目标用户名。");
                switch
                    .target
                    .update(cx, |input, cx| input.set_value("deploy", window, cx));
            });
            window.render_frame(cx);
            window.click("commands-save", cx);
        });
        let edited = store.read_command_with_secrets(&saved.id).unwrap();
        assert_eq!(su_target(&edited), Some("deploy"));
        assert_eq!(edited.steps[1].send, "test-only");
        assert_eq!(edited.steps[2].wait_for, "#");
        assert!(
            edited
                .steps
                .iter()
                .zip(&saved.steps)
                .all(|(a, b)| a.id == b.id)
        );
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
