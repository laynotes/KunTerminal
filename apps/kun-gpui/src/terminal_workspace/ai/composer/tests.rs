use super::*;
use gpui_kit::{
    AppContext, ClipboardItem, Entity, Image, ImageFormat, TestAppContext, VisualTestContext,
    WeakEntity, base::Root, test::TestWindowExt,
};

fn mounted(cx: &mut TestAppContext) -> (Entity<AiPanel>, &mut VisualTestContext) {
    cx.update(|app| {
        gpui_kit::init(app);
        app.set_reduce_motion(true);
        let mut providers = AiProviders::default();
        providers.current.mode = "openai".into();
        providers.current.openai_multi_modal = true;
        providers.skills = (0..12)
            .map(|i| (format!("custom-{i}"), format!("Skill {i}")))
            .collect();
        app.set_global(providers);
    });
    let mut panel = None;
    let (_, cx) = cx.add_window_view(|window, cx| {
        let view = cx.new(|cx| AiPanel::new(WeakEntity::new_invalid(), window, cx));
        panel = Some(view.clone());
        Root::new(view, window, cx)
    });
    let panel = panel.unwrap();
    cx.run_until_parked();
    cx.update(|window, app| {
        panel.update(app, |panel, cx| panel.focus_ai_input(window, cx));
        window.render_frame(app);
    });
    (panel, cx)
}

#[gpui_kit::test]
fn arrows_change_selection_and_enter_attaches_without_submitting(cx: &mut TestAppContext) {
    let (panel, cx) = mounted(cx);
    cx.update(|window, app| window.input("inspect @", app));
    cx.run_until_parked();
    cx.update(|window, app| {
        assert_eq!(
            panel.read(app).copilot.autocomplete,
            Some(AutocompleteKind::At)
        );
        window.press("down", app);
        assert_eq!(panel.read(app).copilot.autocomplete_index, 1);
        window.press("down", app);
        window.press("up", app);
        assert_eq!(panel.read(app).copilot.autocomplete_index, 1);
        window.press("enter", app);
    });
    cx.run_until_parked();
    cx.update(|window, app| {
        let state = &panel.read(app).copilot;
        assert_eq!(state.context_chips.len(), 1);
        assert_eq!(
            state.context_chips[0].kind,
            ContextChipKind::TerminalSelection
        );
        assert!(state.turns.is_empty());
        assert_eq!(state.input.read(app).value().as_ref(), "inspect");
        assert!(state.autocomplete.is_none());
        window.input(" @", app);
    });
    cx.run_until_parked();
    cx.update(|window, app| {
        assert_eq!(panel.read(app).copilot.autocomplete_index, 0);
        window.press("escape", app);
        let state = &panel.read(app).copilot;
        assert!(state.autocomplete.is_none());
        assert_eq!(state.input.read(app).value().as_ref(), "inspect @");
    });
}

#[gpui_kit::test]
fn slash_keyboard_wrap_scroll_and_filter_follow_the_highlight(cx: &mut TestAppContext) {
    let (panel, cx) = mounted(cx);
    cx.update(|window, app| window.input("/", app));
    cx.run_until_parked();
    cx.update(|window, app| {
        window.press("up", app);
        let last = BUILTIN_SKILLS.len() + 12 - 1;
        assert_eq!(panel.read(app).copilot.autocomplete_index, last);
        let selected = window.find(("ai-auto-item", last)).bounds();
        let viewport = window.find("ai-completion-list").bounds();
        assert!(
            selected.top() >= viewport.top() && selected.bottom() <= viewport.bottom(),
            "selected {selected:?} outside {viewport:?}"
        );
        window.press("down", app);
        assert_eq!(panel.read(app).copilot.autocomplete_index, 0);
        window.press("up", app);
        window.input("skill", app);
    });
    cx.run_until_parked();
    cx.update(|window, app| {
        assert_eq!(panel.read(app).copilot.autocomplete_index, 0);
        window.press("up", app);
        window.press("enter", app);
        let state = &panel.read(app).copilot;
        assert_eq!(state.skill.as_deref(), Some("custom-11"));
        assert!(state.turns.is_empty());
        assert!(state.input.read(app).value().is_empty());
    });
}

const PASTE: &str = if cfg!(target_os = "macos") {
    "cmd-v"
} else {
    "ctrl-v"
};

fn clipboard_image(format: ImageFormat, encoded: image::ImageFormat) -> ClipboardItem {
    let mut bytes = std::io::Cursor::new(Vec::new());
    image::DynamicImage::new_rgb8(2, 2)
        .write_to(&mut bytes, encoded)
        .unwrap();
    ClipboardItem::new_image(&Image::from_bytes(format, bytes.into_inner()))
}

#[gpui_kit::test]
fn paste_keeps_plain_text_and_encodes_screenshots_in_the_draft(cx: &mut TestAppContext) {
    let (panel, cx) = mounted(cx);
    cx.update(|window, app| {
        app.write_to_clipboard(ClipboardItem::new_string("see /tmp/untouched.png".into()));
        window.press(PASTE, app);
    });
    cx.run_until_parked();
    for (format, encoded) in [
        (ImageFormat::Png, image::ImageFormat::Png),
        (ImageFormat::Tiff, image::ImageFormat::Tiff),
        (ImageFormat::Bmp, image::ImageFormat::Bmp),
    ] {
        cx.update(|window, app| {
            app.write_to_clipboard(clipboard_image(format, encoded));
            window.press(PASTE, app);
        });
        cx.run_until_parked();
    }
    cx.update(|_, app| {
        let state = &panel.read(app).copilot;
        assert!(!state.loading_images());
        assert_eq!(
            state.input.read(app).value().as_ref(),
            "see /tmp/untouched.png"
        );
        assert_eq!(state.attachments.len(), 3);
        assert!(
            state
                .attachments
                .iter()
                .all(|a| a.data_url.starts_with("data:image/png;base64,iVBOR"))
        );
        assert!(state.turns.is_empty());
    });
}

#[gpui_kit::test]
fn paste_checks_multimodal_support_and_counts_in_flight_images(cx: &mut TestAppContext) {
    let (panel, cx) = mounted(cx);
    cx.update(|window, app| {
        app.write_to_clipboard(clipboard_image(ImageFormat::Png, image::ImageFormat::Png));
        app.global_mut::<AiProviders>().current.openai_multi_modal = false;
        window.press(PASTE, app);
        let state = &panel.read(app).copilot;
        assert!(state.attachments.is_empty() && !state.loading_images());
        assert!(state.error.is_some());
        app.global_mut::<AiProviders>().current.openai_multi_modal = true;
        for _ in 0..5 {
            window.press(PASTE, app);
        }
    });
    cx.run_until_parked();
    cx.update(|_, app| {
        let state = &panel.read(app).copilot;
        assert_eq!(state.attachments.len(), 4);
        assert!(!state.loading_images());
    });
}

#[gpui_kit::test]
fn outstanding_clipboard_jobs_never_attach_to_a_different_chat(cx: &mut TestAppContext) {
    use super::super::AiHost;
    let (panel, cx) = mounted(cx);
    let host = |id: &str, app: &gpui_kit::App| {
        AiHost::ide(
            Some(&kun_proto::Connection {
                id: id.into(),
                ..Default::default()
            }),
            None,
            app,
        )
    };
    cx.update(|window, app| {
        panel.update(app, |p, cx| {
            p.bind_host(host("first", cx), window, cx);
            assert!(p.paste_ai_images(
                &clipboard_image(ImageFormat::Png, image::ImageFormat::Png),
                cx
            ));
            p.bind_host(host("second", cx), window, cx);
            assert!(!p.copilot.loading_images());
        });
    });
    cx.run_until_parked();
    cx.update(|window, app| {
        panel.update(app, |p, cx| {
            assert!(p.copilot.attachments.is_empty());
            p.bind_host(host("first", cx), window, cx);
            assert_eq!(p.copilot.attachments.len(), 1);
            assert!(p.paste_ai_images(
                &clipboard_image(ImageFormat::Png, image::ImageFormat::Png),
                cx
            ));
            p.start_new_ai_chat(window, cx);
        });
    });
    cx.run_until_parked();
    cx.update(|_, app| {
        let state = &panel.read(app).copilot;
        assert!(state.attachments.is_empty() && !state.loading_images());
    });
}
