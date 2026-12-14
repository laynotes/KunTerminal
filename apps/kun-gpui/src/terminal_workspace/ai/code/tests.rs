use std::sync::{Arc, Mutex};

use gpui_kit::{
    Entity, Render, TestAppContext, VisualTestContext, base::Root, test::TestWindowExt,
};
use kun_core::{InProcessBackend, ai::Message};
use kun_terminal::{PtyError, TerminalTransport};

use super::*;
use crate::terminal_view::TerminalView;
use crate::terminal_workspace::ai::render_message;
use crate::theme::{KunTheme, ThemeMode};

#[derive(Default)]
struct Sink(Mutex<Vec<u8>>);

impl TerminalTransport for Sink {
    fn write(&self, data: &[u8]) -> Result<(), PtyError> {
        self.0.lock().unwrap().extend_from_slice(data);
        Ok(())
    }
    fn resize(&self, _: u16, _: u16) -> Result<(), PtyError> {
        Ok(())
    }
    fn close(&self) {}
}

struct ReplyPanel {
    workspace: Entity<TerminalWorkspace>,
    message: Message,
}

impl Render for ReplyPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div().w(px(260.)).child(render_message(
            0,
            &self.message,
            &KunTheme::light(),
            &self.workspace.read(cx).copilot.extensions,
        ))
    }
}

fn reply<'a>(
    cx: &'a mut TestAppContext,
    content: &str,
) -> (Entity<TerminalView>, Arc<Sink>, &'a mut VisualTestContext) {
    cx.update(gpui_kit::init);
    let sink = Arc::new(Sink::default());
    let mut terminal = None;
    let (_, cx) = cx.add_window_view(|window, cx| {
        let workspace = cx.new(|cx| {
            TerminalWorkspace::new(
                Arc::new(InProcessBackend::new()),
                ThemeMode::Light,
                14.,
                Default::default(),
                WeakEntity::new_invalid(),
                window,
                cx,
            )
        });
        let pane = cx.new(|cx| {
            let mut view = TerminalView::new(
                "session-1".into(),
                "pane-1".into(),
                "Demo server",
                Some("profile".into()),
                sink.clone(),
                ThemeMode::Light,
                14.,
                cx,
            );
            view.status = TerminalSessionStatus::Active;
            view
        });
        workspace.update(cx, |ws, cx| {
            ws.insert_tab(
                "pane-1".into(),
                pane.clone(),
                "Demo server".into(),
                window,
                cx,
            );
        });
        terminal = Some(pane);
        let panel = cx.new(|_| ReplyPanel {
            workspace,
            message: Message {
                role: "assistant".into(),
                content: content.to_owned(),
            },
        });
        Root::new(panel, window, cx)
    });
    cx.run_until_parked();
    cx.update(|window, app| window.render_frame(app));
    (terminal.unwrap(), sink, cx)
}

#[gpui_kit::test]
fn markdown_cards_copy_only_the_selected_block(cx: &mut TestAppContext) {
    let (_, sink, cx) = reply(
        cx,
        "Example `inline`\n\n```sh\necho hello\n```\n\n```sql\nSELECT 1;\n```",
    );
    cx.update(|window, app| {
        let buttons = window.find_all("ai-code-copy");
        assert_eq!(buttons.len(), 2);
        let send = window.find("ai-code-send").bounds();
        let copy = buttons[0].bounds();
        assert!(copy.right() < send.left());
        assert!(send.right() <= px(260.));
        assert!(buttons[1].bounds().top() > send.bottom());
        use gpui_kit::MouseButton;
        use gpui_kit::test::TestEventExt;
        let at = buttons[1].bounds().center();
        window.pointer_down(at, MouseButton::Left, app);
        window.pointer_up(at, MouseButton::Left, app);
        assert_eq!(
            app.read_from_clipboard().unwrap().text().unwrap(),
            "SELECT 1;"
        );
    });
    assert!(sink.0.lock().unwrap().is_empty());
}

#[gpui_kit::test]
fn sending_requires_confirmation_for_the_same_terminal(cx: &mut TestAppContext) {
    let (pane, sink, cx) = reply(cx, "```sh\ntail -n 20 example.sql\n```");
    cx.update(|window, app| window.click("ai-code-send", app));
    assert!(sink.0.lock().unwrap().is_empty());
    let (title, command) = cx.pending_prompt().unwrap();
    assert!(title.contains("Demo server"));
    assert_eq!(command, "tail -n 20 example.sql");
    cx.simulate_prompt_answer(tr("取消"));
    cx.run_until_parked();
    assert!(sink.0.lock().unwrap().is_empty());
    cx.update(|window, app| window.click("ai-code-send", app));
    cx.simulate_prompt_answer(tr("执行"));
    cx.run_until_parked();
    assert_eq!(*sink.0.lock().unwrap(), b"tail -n 20 example.sql\r");
    sink.0.lock().unwrap().clear();
    cx.update(|window, app| {
        window.click("ai-code-send", app);
        pane.update(app, |view, _| view.session_id = "reconnected".into());
    });
    cx.simulate_prompt_answer(tr("执行"));
    cx.run_until_parked();
    assert!(sink.0.lock().unwrap().is_empty());
}

#[gpui_kit::test]
fn nested_fences_keep_the_entire_suggested_command_in_one_card(cx: &mut TestAppContext) {
    let command = "cat <<'END'\n```\nexample\n```\nEND";
    let mut text = "Markdown example".to_owned();
    append_suggestion(
        &mut text,
        &SuggestedCommand {
            command: command.into(),
            description: "Print code".into(),
        },
    );
    let (_, sink, cx) = reply(cx, &text);
    cx.update(|window, app| {
        assert_eq!(window.find_all("ai-code-copy").len(), 1);
        window.click("ai-code-copy", app);
        assert_eq!(app.read_from_clipboard().unwrap().text().unwrap(), command);
    });
    assert!(sink.0.lock().unwrap().is_empty());
}

#[gpui_kit::test]
fn redacted_commands_can_be_copied_but_not_executed(cx: &mut TestAppContext) {
    let mut text = String::new();
    append_suggestion(
        &mut text,
        &SuggestedCommand {
            command: "echo token=example-placeholder".into(),
            description: "Example".into(),
        },
    );
    assert!(!text.contains("example-placeholder"));
    let (_, sink, cx) = reply(cx, &text);
    cx.update(|window, app| {
        assert_eq!(window.find("ai-code-send").disabled(), Some(true));
        window.click("ai-code-send", app);
        window.click("ai-code-copy", app);
        assert_eq!(
            app.read_from_clipboard().unwrap().text().unwrap(),
            "echo token=[REDACTED]"
        );
    });
    assert!(!cx.has_pending_prompt());
    assert!(sink.0.lock().unwrap().is_empty());
}
