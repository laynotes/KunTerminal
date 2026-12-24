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
            format!("see /tmp/untouched.png[{0} #1][{0} #2][{0} #3]", tr("图片"))
        );
        assert_eq!(state.attachments.len(), 3);
        assert!(state.attachments.iter().all(|a| {
            a.loaded
                .as_ref()
                .unwrap()
                .0
                .data_url
                .starts_with("data:image/png;base64,iVBOR")
        }));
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
                window,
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
            assert_eq!(
                p.copilot.input.read(cx).tokens()[0].token().id(),
                &p.copilot.attachments[0].id
            );
            assert!(p.paste_ai_images(
                &clipboard_image(ImageFormat::Png, image::ImageFormat::Png),
                window,
                cx
            ));
            p.start_new_ai_chat(window, cx);
        });
    });
    cx.run_until_parked();
    cx.update(|_, app| {
        let state = &panel.read(app).copilot;
        assert!(state.attachments.is_empty() && !state.loading_images());
        assert!(state.input.read(app).tokens().is_empty());
        assert!(state.input.read(app).value().is_empty());
    });
}

#[gpui_kit::test]
fn paste_reserves_numbers_at_the_caret_and_removal_preserves_typed_text(cx: &mut TestAppContext) {
    let (panel, cx) = mounted(cx);
    cx.update(|window, app| {
        window.input("A[图片 #1]B", app);
        window.press("left", app);
        for (format, codec) in [
            (ImageFormat::Png, image::ImageFormat::Png),
            (ImageFormat::Jpeg, image::ImageFormat::Jpeg),
        ] {
            app.write_to_clipboard(clipboard_image(format, codec));
            window.press(PASTE, app);
        }
    });
    cx.run_until_parked();
    cx.update(|window, app| {
        let state = &panel.read(app).copilot;
        let input = state.input.read(app);
        assert_eq!(input.tokens().len(), 2);
        assert_eq!(
            input.value().as_ref(),
            format!("A[图片 #1][{0} #1][{0} #2]B", tr("图片"))
        );
        for (index, ext) in ["png", "jpeg"].iter().enumerate() {
            let slot = &state.attachments[index];
            assert!(slot.loaded.as_ref().unwrap().0.name.ends_with(ext));
            assert_eq!(input.tokens()[index].token().id(), &slot.id);
        }
        window.click("ai-remove-0", app);
    });
    cx.run_until_parked();
    cx.update(|window, app| {
        let state = &panel.read(app).copilot;
        assert_eq!(state.attachments.len(), 1);
        assert!(
            state.attachments[0]
                .loaded
                .as_ref()
                .unwrap()
                .0
                .name
                .ends_with("jpeg")
        );
        assert_eq!(
            state.input.read(app).value().as_ref(),
            format!("A[图片 #1][{} #1]B", tr("图片"))
        );
        window.press("backspace", app);
    });
    cx.run_until_parked();
    cx.update(|_, app| {
        let state = &panel.read(app).copilot;
        assert!(state.attachments.is_empty());
        assert_eq!(state.input.read(app).value().as_ref(), "A[图片 #1]B");
    });
}

#[gpui_kit::test]
fn bad_image_releases_only_its_own_slot(cx: &mut TestAppContext) {
    let (panel, cx) = mounted(cx);
    cx.update(|window, app| {
        app.write_to_clipboard(ClipboardItem::new_image(&Image::from_bytes(
            ImageFormat::Png,
            b"\x89PNG\r\n\x1a\n".to_vec(),
        )));
        window.press(PASTE, app);
        app.write_to_clipboard(clipboard_image(ImageFormat::Png, image::ImageFormat::Png));
        window.press(PASTE, app);
    });
    cx.run_until_parked();
    cx.update(|_, app| {
        let state = &panel.read(app).copilot;
        assert!(state.error.is_some());
        assert!(!state.loading_images());
        assert_eq!(state.attachments.len(), 1);
        assert_eq!(
            state.input.read(app).value().as_ref(),
            format!("[{} #1]", tr("图片"))
        );
    });
}

#[gpui_kit::test]
fn inline_image_token_previews_after_quoting(cx: &mut TestAppContext) {
    let (panel, cx) = mounted(cx);
    cx.update(|window, app| {
        app.write_to_clipboard(clipboard_image(ImageFormat::Png, image::ImageFormat::Png));
        window.press(PASTE, app);
    });
    cx.run_until_parked();
    cx.update(|window, app| panel.update(app, |ws, cx| ws.quote_text("quoted", window, cx)));
    cx.run_until_parked();
    let bounds = cx.update(|window, app| {
        window.render_frame(app);
        let input = panel.read(app).copilot.input.read(app);
        assert_eq!(panel.read(app).copilot.quotes, ["quoted"]);
        assert!(!input.value().contains("quoted"));
        input.range_to_bounds(&input.tokens()[0].range()).unwrap()
    });
    cx.simulate_click(bounds.center(), Default::default());
    cx.run_until_parked();
    cx.update(|window, app| {
        window.render_frame(app);
        assert!(window.find("ai-image-preview").visible());
        window.press("escape", app);
    });
}

#[gpui_kit::test]
fn quotes_fit_narrow_and_wide_themes_without_consuming_the_draft(cx: &mut TestAppContext) {
    use crate::theme::ThemeSkin;
    let (panel, cx) = mounted(cx);
    cx.update(|window, app| {
        window.input("draft", app);
        panel.update(app, |panel, cx| {
            panel.quote_text("短句", window, cx);
            panel.quote_text(&"很长的中文引用内容".repeat(80), window, cx);
        });
    });
    for (index, skin) in ThemeSkin::ALL.into_iter().enumerate() {
        let width = [320., 720., 300.][index % 3];
        cx.simulate_resize(gpui_kit::size(px(width), px(660.)));
        cx.update(|window, app| {
            panel.update(app, |panel, cx| {
                panel.mount(
                    super::super::AiHost::terminal(None, cx),
                    width,
                    &KunTheme::for_skin(skin),
                    false,
                    window,
                    cx,
                );
                cx.notify();
            })
        });
        cx.run_until_parked();
        cx.update(|window, app| {
            window.render_frame(app);
            let short = window.find(("ai-draft-quote", 0usize)).bounds();
            let long = window.find(("ai-draft-quote", 1usize)).bounds();
            let remove = window.find(("ai-remove-quote", 1usize)).bounds();
            assert!(
                short.size.width < px(130.) && short.size.width < long.size.width,
                "{short:?} {long:?}"
            );
            assert!(
                long.size.width <= px(423.) && long.right() <= px(width),
                "{long:?}"
            );
            assert!(
                long.size.height <= px(49.) && remove.right() <= long.right(),
                "{long:?} {remove:?}"
            );
        });
    }
    cx.update(|window, app| {
        window.click(("ai-remove-quote", 1usize), app);
        let state = &panel.read(app).copilot;
        assert_eq!(state.quotes, ["短句"]);
        assert_eq!(state.input.read(app).value().as_ref(), "draft");
    });
}
