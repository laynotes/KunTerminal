use super::super::{AiHost, model::TurnStatus};
use super::*;
use gpui_kit::{WeakEntity, base::Root, test::TestWindowExt};
use kun_core::ai::{AiExecutionChannel, Attachment};
use std::sync::Arc;

fn turn(prompt: &str) -> Turn {
    Turn::new_user_turn(
        prompt.into(),
        None,
        vec![],
        None,
        None,
        vec![],
        AiExecutionChannel::BackgroundSsh,
    )
}

#[gpui_kit::test]
fn queue_preserves_order_context_drafts_and_host_boundaries(cx: &mut gpui_kit::TestAppContext) {
    cx.update(|app| {
        gpui_kit::init(app);
        let mut providers = AiProviders::default();
        providers.current.mode = "openai".into();
        providers.current.openai_multi_modal = true;
        app.set_global(providers);
        app.set_reduce_motion(true);
    });
    let mut handle = None;
    let (_, cx) = cx.add_window_view(|window, cx| {
        let panel = cx.new(|cx| AiPanel::new(WeakEntity::new_invalid(), window, cx));
        handle = Some(panel.clone());
        Root::new(panel, window, cx)
    });
    let panel = handle.unwrap();
    let a = kun_proto::Connection {
        id: "a".to_owned(),
        ..Default::default()
    };
    let b = kun_proto::Connection {
        id: "b".to_owned(),
        ..Default::default()
    };
    cx.update(|window, app| {
        panel.update(app, |panel, cx| {
            panel.bind_host(AiHost::ide(Some(&a), None, cx), window, cx);
            let mut first = turn("original");
            first.attached_snippet = Some("selected".into());
            first.images = Arc::from([Attachment {
                name: "shot.png".into(),
                data_url: "mock".into(),
            }]);
            first.attached_images.push("shot.png".into());
            panel.copilot.turns.push(first);
            panel
                .copilot
                .input
                .update(cx, |input, cx| input.set_value("next", window, cx));
            panel.focus_ai_input(window, cx);
            cx.notify();
        });
        window.render_frame(app);
        assert!(window.find("ai-stop").visible() && window.find("ai-send").visible());
        window.press("enter", app);
    });
    cx.run_until_parked();
    cx.update(|window, app| {
        window.render_frame(app);
        assert!(window.find("ai-queue").visible());
        panel.update(app, |panel, cx| {
            assert_eq!(panel.copilot.turns.len(), 1);
            assert_eq!(panel.copilot.outbox.len(), 1);
            panel
                .copilot
                .input
                .update(cx, |input, cx| input.set_value("draft", window, cx));
        });
        window.render_frame(app);
        window.click(("ai-resend-user", 0usize), app);
        panel.update(app, |panel, cx| {
            assert_eq!(panel.copilot.outbox.len(), 2);
            assert!(panel.next_queued_message(false, cx).is_none());
            assert_eq!(panel.copilot.input.read(cx).value().as_ref(), "draft");
            panel.bind_host(AiHost::ide(Some(&b), None, cx), window, cx);
            assert!(panel.copilot.outbox.is_empty());
            panel.bind_host(AiHost::ide(Some(&a), None, cx), window, cx);
            panel.copilot.turns[0].status = TurnStatus::Completed;
            assert_eq!(
                panel.next_queued_message(false, cx).unwrap().user_prompt,
                "next"
            );
            panel.copilot.include_memory = !panel.copilot.include_memory;
            assert!(panel.next_queued_message(false, cx).is_none());
            let replay = panel.next_queued_message(true, cx).unwrap();
            assert_ne!(replay.id, panel.copilot.turns[0].id);
            assert_eq!(replay.attached_snippet.as_deref(), Some("selected"));
            assert_eq!(replay.images[0].data_url, "mock");
            assert!(replay.steps.is_empty() && replay.final_answer.is_none());
            assert_eq!(panel.copilot.input.read(cx).value().as_ref(), "draft");
        });
    });
}

#[gpui_kit::test]
fn a_queue_can_be_cancelled_and_a_chat_restored_without_sending(cx: &mut gpui_kit::TestAppContext) {
    cx.update(|app| {
        gpui_kit::init(app);
        app.set_global(AiProviders::default());
    });
    cx.add_empty_window().update(|window, app| {
        let panel = app.new(|cx| AiPanel::new(WeakEntity::new_invalid(), window, cx));
        panel.update(app, |panel, cx| {
            panel.copilot.turns.push(turn("first"));
            panel.submit_message(turn("second"), window, cx);
            panel.copilot.turns[0].status = TurnStatus::Failed;
            panel.start_new_ai_chat(window, cx);
            let archive = panel.copilot.archives[&panel.copilot.active_scope][0].id;
            assert!(panel.copilot.outbox.is_empty());
            panel.restore_archived_chat(archive, window, cx);
            assert_eq!(panel.copilot.outbox.len(), 1);
            assert!(panel.copilot.executions.is_empty());
            assert_eq!(panel.copilot.turns[0].status, TurnStatus::Failed);
        });
    });
}

#[gpui_kit::test]
fn switching_hosts_suspends_auto_advance_even_when_returning_before_completion(
    cx: &mut gpui_kit::TestAppContext,
) {
    use super::super::model::ActiveExecution;
    cx.update(|app| {
        gpui_kit::init(app);
        app.set_global(AiProviders::default());
    });
    cx.add_empty_window().update(|window, app| {
        let panel = app.new(|cx| AiPanel::new(WeakEntity::new_invalid(), window, cx));
        panel.update(app, |panel, cx| {
            let a = kun_proto::Connection {
                id: "first".into(),
                ..Default::default()
            };
            panel.bind_host(AiHost::ide(Some(&a), None, cx), window, cx);
            let first = turn("one");
            let id = first.id;
            let scope = panel.copilot.active_scope.clone();
            panel.copilot.turns.push(first);
            let execution = ActiveExecution::new(
                (&panel.copilot).into(),
                id,
                Some(a.id.clone()),
                "first".into(),
                false,
                vec![],
                None,
            );
            panel.copilot.executions.insert(scope.clone(), execution);
            panel.submit_message(turn("two"), window, cx);
            assert!(panel.copilot.executions[&scope].advance_queue);
            panel.bind_host(AiHost::terminal(None, cx), window, cx);
            panel.bind_host(AiHost::ide(Some(&a), None, cx), window, cx);
            assert!(!panel.copilot.executions[&scope].advance_queue);
            assert_eq!(panel.copilot.outbox.len(), 1);
            assert!(panel.abort_active_turn(cx));
            assert_eq!(panel.copilot.outbox.len(), 1);
            assert!(!panel.copilot.is_active_turn_running());
        });
    });
}

#[gpui_kit::test]
fn image_preview_works_before_and_after_queuing_the_message(cx: &mut gpui_kit::TestAppContext) {
    use gpui_kit::{ClipboardItem, Image, ImageFormat};
    cx.update(|app| {
        gpui_kit::init(app);
        let mut providers = AiProviders::default();
        providers.current.mode = "openai".into();
        providers.current.openai_multi_modal = true;
        app.set_global(providers);
        app.set_reduce_motion(true);
    });
    let mut handle = None;
    let (_, cx) = cx.add_window_view(|window, cx| {
        let panel = cx.new(|cx| AiPanel::new(WeakEntity::new_invalid(), window, cx));
        handle = Some(panel.clone());
        Root::new(panel, window, cx)
    });
    let panel = handle.unwrap();
    cx.update(|window, app| {
        panel.update(app, |panel, cx| {
            panel.copilot.turns.push(turn("busy"));
            let mut bytes = std::io::Cursor::new(Vec::new());
            image::DynamicImage::new_rgb8(100, 150)
                .write_to(&mut bytes, image::ImageFormat::Png)
                .unwrap();
            let clipboard =
                ClipboardItem::new_image(&Image::from_bytes(ImageFormat::Png, bytes.into_inner()));
            cx.write_to_clipboard(clipboard);
            panel.focus_ai_input(window, cx);
        });
        window.render_frame(app);
        window.press(
            if cfg!(target_os = "macos") {
                "cmd-v"
            } else {
                "ctrl-v"
            },
            app,
        );
    });
    cx.run_until_parked();
    cx.update(|window, app| {
        window.render_frame(app);
        window.click(("ai-draft-image", 0usize), app);
    });
    cx.run_until_parked();
    cx.update(|window, app| {
        window.render_frame(app);
        assert!(window.find("ai-image-preview").visible());
        assert!(window.find("ai-preview-ready").bounds().size.height > gpui_kit::px(80.));
        window.press("escape", app);
    });
    cx.run_until_parked();
    cx.update(|window, app| {
        window.render_frame(app);
        assert!(window.find_all("ai-image-preview").is_empty());
        panel.update(app, |panel, cx| {
            panel.send_ai_message(window, cx);
            panel.copilot.turns[0].status = TurnStatus::Completed;
            let mut sent = panel.next_queued_message(true, cx).unwrap();
            assert_eq!(sent.user_prompt, tr("请分析附图。"));
            assert_eq!(sent.images.len(), 1);
            assert_eq!(sent.thumbnails.len(), 1);
            sent.status = TurnStatus::Completed;
            panel.copilot.turns.push(sent);
            cx.notify();
        });
    });
    cx.run_until_parked();
    cx.update(|window, app| {
        window.render_frame(app);
        window.click("ai-sent-image-1-0", app);
    });
    cx.run_until_parked();
    cx.update(|window, app| {
        window.render_frame(app);
        assert!(window.find("ai-image-preview").visible());
        assert!(window.find("ai-preview-ready").bounds().size.height > gpui_kit::px(80.));
        window.press("escape", app);
    });
}
