use super::{Center, Duration, Mirror, PUBLIC_KEY, Probe, t, update};
use crate::theme::KunTheme;
use crate::views::controls::compact_button;
use gpui_kit::base::TestSupportExt;
use gpui_kit::component::button::ButtonVariants;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{Disableable, Sizable};
use gpui_kit::{
    AnyElement, App, Context, Entity, Focusable, KeyDownEvent, Role, Window, div, prelude::*, px,
};

// Drafts belong to the settings window. Only saved mirrors are shared.
#[derive(Default)]
pub(super) struct Editor {
    draft: Option<Draft>,
    next_test: u64,
}

struct Draft {
    replacing: Option<String>,
    input: Entity<InputState>,
    // Bind feedback to the submitted text. Input changes can arrive after a click.
    feedback: Option<(String, Feedback)>,
}

enum Feedback {
    Invalid(String),
    Testing(u64),
    Tested {
        id: String,
        name: String,
        result: Result<Duration, String>,
    },
}

impl Draft {
    fn reject(
        &mut self,
        url: String,
        message: String,
        window: &mut Window,
        cx: &mut Context<Editor>,
    ) {
        self.feedback = Some((url, Feedback::Invalid(message)));
        cx.focus_view(&self.input, window);
        cx.notify();
    }
}

pub(super) fn editor(window: &mut Window, cx: &mut App) -> Entity<Editor> {
    window.use_keyed_state("update-mirror-editor", cx, |_, _| Editor::default())
}

pub(super) fn open(
    editor: &Entity<Editor>,
    mirror: Option<&Mirror>,
    window: &mut Window,
    cx: &mut App,
) {
    editor.update(cx, |editor, cx| {
        let input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("https://proxy.example.com/")
                .default_value(mirror.map(|m| m.base.to_string()).unwrap_or_default())
        });
        cx.subscribe_in(
            &input,
            window,
            |editor, field, event: &InputEvent, window, cx| {
                let Some(draft) = editor.draft.as_mut().filter(|draft| &draft.input == field)
                else {
                    return;
                };
                match event {
                    InputEvent::PressEnter { .. } => editor.save(window, cx),
                    InputEvent::Change
                        if draft.feedback.as_ref().is_some_and(|(submitted, _)| {
                            field.read(cx).value().as_str() != submitted
                        }) =>
                    {
                        draft.feedback = None;
                        cx.notify();
                    }
                    _ => {}
                }
            },
        )
        .detach();
        cx.focus_view(&input, window);
        if mirror.is_some() {
            input.update(cx, |input, cx| input.select_all(window, cx));
        }
        editor.draft = Some(Draft {
            replacing: mirror.map(|m| m.id.to_string()),
            input,
            feedback: None,
        });
        cx.notify();
    });
}

impl Editor {
    pub(super) fn editing(&self, id: &str) -> bool {
        self.draft.as_ref().and_then(|d| d.replacing.as_deref()) == Some(id)
    }

    fn test(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        check: impl FnOnce(&Mirror) -> Result<Duration, String> + Send + 'static,
    ) {
        let Some(draft) = &mut self.draft else { return };
        let url = draft.input.read(cx).value().to_string();
        if matches!(&draft.feedback, Some((submitted, Feedback::Testing(_))) if *submitted == url) {
            return;
        }
        let mirror = match Mirror::custom(&url) {
            Ok(mirror) => mirror,
            Err(message) => return draft.reject(url, message, window, cx),
        };
        self.next_test += 1;
        let token = self.next_test;
        draft.feedback = Some((url, Feedback::Testing(token)));
        cx.notify();
        let job = cx.background_spawn(async move {
            let result = check(&mirror);
            Feedback::Tested {
                id: mirror.id.into_owned(),
                name: mirror.name.into_owned(),
                result,
            }
        });
        cx.spawn(async move |editor, cx| {
            let result = job.await;
            let _ = editor.update(cx, |editor, cx| {
                let Some(draft) = &mut editor.draft else {
                    return;
                };
                if let Some((submitted, feedback)) = &mut draft.feedback
                    && matches!(feedback, Feedback::Testing(active) if *active == token)
                {
                    if draft.input.read(cx).value().as_str() == submitted {
                        *feedback = result;
                    } else {
                        draft.feedback = None;
                    }
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(draft) = self.draft.as_mut() else {
            return;
        };
        let url = draft.input.read(cx).value().to_string();
        match cx
            .global_mut::<Center>()
            .save_mirror(draft.replacing.as_deref(), &url)
        {
            Ok(()) => {
                // Only a saved address can publish its result to the shared list.
                if let Some((tested, Feedback::Tested { id, result, .. })) = draft.feedback.take()
                    && tested == url
                {
                    let probes = &mut cx.global_mut::<Center>().probes;
                    if !matches!(probes.get(&id), Some(Probe::Running(_))) {
                        probes.insert(id, Probe::Finished(result));
                    }
                }
                self.dismiss(window, cx);
                cx.refresh_windows();
            }
            Err(message) => draft.reject(url, message, window, cx),
        }
    }

    fn dismiss(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(draft) = self.draft.take() {
            if draft.input.read(cx).focus_handle(cx).is_focused(window) {
                window.blur(cx);
            }
            cx.notify();
        }
    }
}

pub(super) fn close(editor: &Entity<Editor>, window: &mut Window, cx: &mut App) {
    editor.update(cx, |editor, cx| editor.dismiss(window, cx));
}

pub(super) fn render(editor: &Entity<Editor>, theme: &KunTheme, cx: &App) -> Option<AnyElement> {
    let draft = editor.read(cx).draft.as_ref()?;
    let save = if draft.replacing.is_some() {
        t("保存", "Save")
    } else {
        t("添加", "Add")
    };
    let escape = editor.clone();
    let test = editor.clone();
    let submit = editor.clone();
    let cancel = editor.clone();
    let field = div().flex_1().min_w(px(154.)).child(
        Input::new(&draft.input)
            .id("update-mirror-url")
            .small()
            .aria_label(t("镜像地址", "Mirror URL")),
    );
    let feedback = draft
        .feedback
        .as_ref()
        .filter(|(submitted, _)| draft.input.read(cx).value().as_str() == submitted);
    let testing = matches!(feedback, Some((_, Feedback::Testing(_))));
    let buttons = div()
        .flex()
        .flex_wrap()
        .justify_end()
        .items_center()
        .gap(px(6.))
        .child(
            compact_button(
                "update-mirror-test-draft",
                if testing {
                    t("测试中…", "Testing…")
                } else {
                    t("测试连接", "Test connection")
                },
            )
            .outline()
            .disabled(testing)
            .on_click(move |_, window, cx| {
                test.update(cx, |editor, cx| {
                    editor.test(window, cx, |mirror| {
                        update::test_source(PUBLIC_KEY, Some(mirror))
                    })
                })
            }),
        )
        .child(
            compact_button("update-mirror-cancel", t("取消", "Cancel"))
                .ghost()
                .on_click(move |_, window, cx| close(&cancel, window, cx)),
        )
        .child(
            compact_button("update-mirror-save", save)
                .primary()
                .on_click(move |_, window, cx| {
                    submit.update(cx, |editor, cx| editor.save(window, cx))
                }),
        );
    let hint = t(
        "请输入 HTTPS 镜像前缀。下载时会在地址后拼接完整的 GitHub 链接。",
        "Enter an HTTPS mirror prefix. The full GitHub URL is appended to it.",
    );
    Some(
        div()
            .w_full()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(6.))
            .p(px(10.))
            .rounded(px(6.))
            .bg(theme.canvas)
            .capture_key_down(move |event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    close(&escape, window, cx);
                    cx.stop_propagation();
                }
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_end()
                    .flex_wrap()
                    .gap(px(8.))
                    .child(field)
                    .child(buttons),
            )
            .when_some(feedback, |form, (_, feedback)| {
                let (id, color, label) = match feedback {
                    Feedback::Testing(_) => return form,
                    Feedback::Invalid(message) => (
                        "update-mirror-error",
                        theme.error_text(),
                        crate::i18n::error(message),
                    ),
                    Feedback::Tested {
                        name,
                        result: Err(message),
                        ..
                    } => (
                        "update-mirror-error",
                        theme.error_text(),
                        crate::i18n::error(message).replace("GitHub", name),
                    ),
                    Feedback::Tested {
                        result: Ok(elapsed),
                        ..
                    } => (
                        "update-mirror-draft-success",
                        theme.accent_text(),
                        format!(
                            "{} · {} ms",
                            t(
                                "连接成功，更新清单签名有效",
                                "Connected. Manifest signature verified"
                            ),
                            elapsed.as_millis()
                        ),
                    ),
                };
                form.child(
                    div()
                        .id(id)
                        .test_support()
                        .role(Role::Status)
                        .aria_label(label.clone())
                        .whitespace_normal()
                        .text_color(color)
                        .child(label),
                )
            })
            .child(
                div()
                    .whitespace_normal()
                    .text_color(theme.secondary_text())
                    .child(hint),
            )
            .into_any_element(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::{AppContext, TestAppContext};

    #[gpui_kit::test]
    fn draft_probe_only_publishes_the_current_result_on_save(cx: &mut TestAppContext) {
        let root = tempfile::tempdir().unwrap();
        cx.update(|cx| {
            gpui_kit::init(cx);
            cx.set_global(Center::new(root.path()));
        });
        let cx = cx.add_empty_window();
        let editor = cx.update(|window, cx| {
            let editor = cx.new(|_| Editor::default());
            open(&editor, None, window, cx);
            editor.update(cx, |editor, cx| {
                let input = editor.draft.as_ref().unwrap().input.clone();
                input.update(cx, |state, cx| {
                    state.set_value("https://first.example", window, cx)
                });
                editor.test(window, cx, |_| Ok(Duration::from_millis(1)));
                editor.test(window, cx, |_| panic!("duplicate test"));
                input.update(cx, |state, cx| {
                    state.set_value("https://second.example/", window, cx)
                });
            });
            editor
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            assert!(editor.read(cx).draft.as_ref().unwrap().feedback.is_none());
            editor.update(cx, |editor, cx| {
                editor.test(window, cx, |_| Err("late failure".into()));
            });
            close(&editor, window, cx);
            open(&editor, None, window, cx);
            editor.update(cx, |editor, cx| {
                editor
                    .draft
                    .as_ref()
                    .unwrap()
                    .input
                    .update(cx, |state, cx| {
                        state.set_value("https://second.example/", window, cx)
                    });
                editor.test(window, cx, |mirror| {
                    assert_eq!(mirror.base, "https://second.example");
                    Ok(Duration::from_millis(125))
                });
            });
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            let center = cx.global::<Center>();
            assert!(center.probes.is_empty());
            assert!(center.prefs.custom_mirrors.is_empty());
            assert!(!center.path.exists());
            editor.update(cx, |editor, cx| editor.save(window, cx));
            let center = cx.global::<Center>();
            assert_eq!(center.prefs.custom_mirrors, ["https://second.example"]);
            assert!(matches!(
                center.probes.get("custom:https://second.example"),
                Some(Probe::Finished(Ok(elapsed))) if elapsed.as_millis() == 125
            ));
        });
    }
}
