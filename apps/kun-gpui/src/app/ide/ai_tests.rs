use super::*;
use crate::app::{MainTab, ai_settings::AiProviders};
use crate::persistence::DesktopRuntime;
use gpui_kit::{TestAppContext, base::Root, point, px, size, test::TestWindowExt};
use kun_core::ConfigStore;

fn document(text: &str, window: &mut Window, cx: &mut App) -> IdeDocument {
    let editor = cx.new(|cx| EditorState::new(window, cx).default_value(text.to_owned()));
    IdeDocument {
        path: RemotePath::from("/etc/site.conf"),
        name: "site.conf".into(),
        kind: IdeDocumentKind::Text,
        editor: Some(editor),
        saved: text.to_owned(),
        saving: false,
        preview: false,
        image: None,
        preview_text: None,
    }
}

impl IdeDocument {
    #[cfg(test)]
    fn test_editor(&self) -> &Entity<EditorState> {
        self.editor.as_ref().expect("text document")
    }
}

#[gpui_kit::test]
fn excerpts_capture_utf8_selections_and_scrub_secrets_before_slicing(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    cx.add_empty_window().update(|window, cx| {
        let text = "omit\n你好 world\npassword=unsafe\nother\n-----BEGIN OPENSSH PRIVATE KEY-----\nfragile\n-----END OPENSSH PRIVATE KEY-----\n";
        let mut doc = document(text, window, cx);
        let selection = |needle: &str| {
            let i = text.find(needle).unwrap();
            (i..i + needle.len(), false)
        };
        doc.test_editor().update(cx, |editor, cx| {
            editor.set_selections(vec![selection("unsafe"), selection("好 world\n"), selection("fragile")], cx);
        });
        let (label, excerpt) = doc.ai_snippet(&IdeAiSource::capture(&doc.test_editor(), cx), cx).unwrap();
        assert_eq!(label, "site.conf · L2–6");
        assert_eq!(excerpt, "/etc/site.conf\n2 | 好 world\n3 | [REDACTED]\n6 | [REDACTED]\n");
        doc.test_editor().update(cx, |editor, cx| {
            editor.set_value(format!("{{\"api_key\":\"unsafe\"}}\n{}", "好".repeat(5000)), window, cx);
        });
        let (label, excerpt) = doc.ai_snippet(&IdeAiSource::capture(&doc.test_editor(), cx), cx).unwrap();
        assert!(!excerpt.contains("unsafe"));
        assert!(label.contains(tr("已截断")));
        assert!(excerpt.contains("2 | 好"));
        assert!(excerpt.len() <= 8192);
        doc.path = RemotePath::from("/home/login/.ssh/id_ed25519");
        assert!(doc.ai_snippet(&IdeAiSource::capture(&doc.test_editor(), cx), cx).is_err());
    });
}

#[gpui_kit::test]
fn reload_requires_matching_identity_and_keeps_edits_made_during_read(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    cx.add_empty_window().update(|window, cx| {
        let mut ide = IdeState {
            profile: Some(Connection {
                id: "demo".into(),
                username: "login".into(),
                ..Default::default()
            }),
            user: "login".into(),
            ..Default::default()
        };
        assert!(ide.matches_ai_write("demo", None));
        assert!(!ide.matches_ai_write("another", None));
        ide.user = "root".into();
        assert!(!ide.matches_ai_write("demo", None));
        ide.file_switch = Some(SwitchActionInfo {
            id: "ops".into(),
            name: "Admin".into(),
            target_user: "root".into(),
            strategy_display: "sudo -i".into(),
            is_default: false,
        });
        assert!(ide.matches_ai_write("demo", Some("ops")));
        assert!(!ide.matches_ai_write("demo", Some("other")));
        assert!(!ide.matches_ai_write("demo", None));
        let mut doc = document("old", window, cx);
        let start = doc.test_editor().read(cx).value();
        assert!(doc.apply_reload(&start, "new".into(), window, cx));
        assert!(!doc.dirty(cx));
        let start = doc.test_editor().read(cx).value();
        doc.test_editor()
            .update(cx, |editor, cx| editor.set_value("edited", window, cx));
        assert!(!doc.apply_reload(&start, "remote".into(), window, cx));
        assert_eq!(doc.saved, "new");
        assert_eq!(doc.test_editor().read(cx).value().as_ref(), "edited");
    });
}

fn assert_attachment_menu(window: &Window, source: &'static str) {
    let trigger = window.find("ide-ask-ai").bounds();
    let menu = window.find("popup-menu").bounds();
    let label = window.find(source).bounds();
    let limit = window.find("ide-attach-limit").bounds();
    assert!(menu.left() >= px(0.) && menu.right() <= window.viewport_size().width);
    assert!((menu.right() - trigger.right()).abs() <= px(2.));
    assert!(menu.top() >= trigger.bottom() && menu.top() - trigger.bottom() <= px(10.));
    assert!(label.left() >= menu.left() + px(8.));
    assert!(
        label.right() + px(6.) <= limit.left(),
        "{label:?} {limit:?}"
    );
    assert!(limit.right() + px(6.) <= menu.right(), "{limit:?} {menu:?}");
    assert!((label.center().y - limit.center().y).abs() <= px(1.));
}

fn ai_editor(
    cx: &mut TestAppContext,
) -> (
    tempfile::TempDir,
    Entity<KunTerminalApp>,
    &mut gpui_kit::VisualTestContext,
) {
    let dir = tempfile::tempdir().unwrap();
    cx.update(|cx| {
        cx.set_global(DesktopRuntime::with_config(ConfigStore::at(
            dir.path().join("config.json"),
        )));
        cx.set_global(AiProviders::default());
        gpui_kit::init(cx);
        cx.set_reduce_motion(true);
    });
    let mut holder = None;
    let (_, cx) = cx.add_window_view(|window, cx| {
        let app = cx.new(|cx| {
            let mut app = KunTerminalApp::new(None, None, window, cx);
            app.current_tab = MainTab::Ide;
            app.ide.profile = Some(Connection {
                id: "demo".into(),
                name: "Sample".into(),
                username: "login".into(),
                ..Default::default()
            });
            app.ide.user = "login".into();
            let doc = document("port = 8080", window, cx);
            app.ide.active = Some(doc.path.clone());
            app.ide.documents.push(doc);
            app
        });
        holder = Some(app.clone());
        Root::new(app, window, cx)
    });
    (dir, holder.unwrap(), cx)
}

#[gpui_kit::test]
fn popup_keeps_the_advertised_selection_and_rejects_edits(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    cx.add_empty_window().update(|window, cx| {
        let doc = document("line one\nselected\nline three", window, cx);
        doc.test_editor()
            .update(cx, |editor, cx| editor.set_selected_range(9..17, cx));
        let snapshot = IdeAiSource::capture(&doc.test_editor(), cx);
        doc.test_editor()
            .update(cx, |editor, cx| editor.set_selected_range(0..0, cx));
        let (label, excerpt) = doc.ai_snippet(&snapshot, cx).unwrap();
        assert_eq!(label, "site.conf · L2");
        assert_eq!(excerpt, "/etc/site.conf\n2 | selected\n");
        doc.test_editor()
            .update(cx, |editor, cx| editor.set_value("changed", window, cx));
        assert!(doc.ai_snippet(&snapshot, cx).is_err());
    });
}

#[gpui_kit::test]
fn attach_row_accepts_mouse_and_keyboard_without_inserting_a_prompt(cx: &mut TestAppContext) {
    let (_dir, app, cx) = ai_editor(cx);
    cx.simulate_resize(size(px(1360.), px(800.)));
    cx.run_until_parked();
    cx.update(|window, cx| {
        let editor = app.read(cx).ide.documents[0].test_editor().clone();
        editor.update(cx, |editor, cx| {
            editor.set_value("skip\nsecond\nthird", window, cx);
            editor.focus(window, cx);
            editor.set_selected_range(5..11, cx);
        });
        window.render_frame(cx);
        window.click("ide-ask-ai", cx);
        window.render_frame(cx);
        assert_attachment_menu(window, "ide-attach-selection");
        window.click("ide-attach-selection", cx);
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        window.render_frame(cx);
        assert!(window.find_all("popup-menu").is_empty());
        assert!(window.find("ai-clear-file").visible());
        let panel = app.read(cx).terminal_workspace.read(cx).ai_panel.clone();
        assert!(panel.read(cx).focus.contains_focused(window, cx));
        assert_eq!(
            panel.read(cx).ide_draft_for_test(cx),
            (String::new(), Some("/etc/site.conf\n2 | second\n".into()))
        );
        window.input("keep my draft", cx);
        window.click("ai-preview-file", cx);
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        window.render_frame(cx);
        assert!(window.find("ai-file-preview").visible());
        window.click("ai-preview-file", cx);
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        window.render_frame(cx);
        assert!(window.find_all("ai-file-preview").is_empty());
        window.click("ai-clear-file", cx);
        let editor = app.read(cx).ide.documents[0].test_editor().clone();
        editor.update(cx, |editor, cx| editor.set_selected_range(0..0, cx));
        window.render_frame(cx);
        assert!(window.find_all("ai-clear-file").is_empty());
        let panel = app.read(cx).terminal_workspace.read(cx).ai_panel.clone();
        assert_eq!(
            panel.read(cx).ide_draft_for_test(cx),
            ("keep my draft".into(), None)
        );
        window.click("ide-ask-ai", cx);
        window.render_frame(cx);
        assert_attachment_menu(window, "ide-attach-file");
        window.press("down", cx);
        window.press("enter", cx);
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        window.render_frame(cx);
        assert!(window.find("ai-clear-file").visible());
        let panel = app.read(cx).terminal_workspace.read(cx).ai_panel.clone();
        assert_eq!(
            panel.read(cx).ide_draft_for_test(cx),
            (
                "keep my draft".into(),
                Some("/etc/site.conf\n1 | skip\n2 | second\n3 | third\n".into())
            )
        );
    });
}

#[gpui_kit::test]
fn ask_ai_targets_the_originating_editor_and_checks_write_conflicts(cx: &mut TestAppContext) {
    let (_dir, app, cx) = ai_editor(cx);
    cx.simulate_resize(size(px(750.), px(560.)));
    cx.run_until_parked();
    for language in ["zh", "en"] {
        cx.update(|window, cx| {
            crate::i18n::set_language(language, cx);
            window.render_frame(cx);
            window.click("ide-ask-ai", cx);
            window.render_frame(cx);
            assert_attachment_menu(window, "ide-attach-file");
            window.press("escape", cx);
        });
        cx.run_until_parked();
    }
    cx.update(|_, cx| crate::i18n::set_language("zh", cx));
    cx.simulate_resize(size(px(1360.), px(800.)));
    cx.run_until_parked();
    cx.update(|window, cx| {
        window.render_frame(cx);
        assert!(window.find("ide-ask-ai").visible());
        app.update(cx, |app, cx| {
            let stale =
                IdeAiSource::capture(&document("old", window, cx).test_editor().clone(), cx);
            app.handle_ide_action(IdeAction::AskAi(stale, IdeQuestion::Explain), window, cx);
            assert!(app.ide.layout.ai_collapsed);
            assert!(!app.ide_ai_write_conflict("demo", "/etc/site.conf", cx));
            let editor = app.ide.documents[0].test_editor().clone();
            editor.update(cx, |editor, cx| editor.set_value("edited", window, cx));
            assert!(app.ide_ai_write_conflict("demo", "/etc/site.conf", cx));
            assert!(!app.ide_ai_write_conflict("other", "/etc/site.conf", cx));
            assert!(!app.ide_ai_write_conflict("demo", "/etc/other.conf", cx));
            editor.update(cx, |editor, cx| editor.set_selected_range(1..5, cx));
        });
        window.render_frame(cx);
        window.click("ide-ask-ai", cx);
        window.render_frame(cx);
        assert!(window.find("popup-menu").visible());
        assert_attachment_menu(window, "ide-attach-selection");
        window.press("down", cx);
        window.press("down", cx);
        window.press("enter", cx);
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        window.render_frame(cx);
        assert!(window.find("ide-ai-sidebar").visible());
        assert!(window.find("ai-clear-file").visible());
        app.update(cx, |app, cx| {
            app.ide.busy = true;
            for _ in 0..2 {
                app.ide_ai_file_written("demo", None, "/etc/site.conf", window, cx);
            }
            assert_eq!(app.ide.pending_ai_writes.len(), 1);
            app.ide.busy = false;
            cx.notify();
        });
    });
    cx.run_until_parked();
    cx.update(|_, cx| {
        let ide = &app.read(cx).ide;
        assert!(ide.pending_ai_writes.is_empty());
        assert!(ide.ai_refresh_observer.is_none());
        assert!(ide.documents[0].dirty(cx));
        assert_eq!(
            ide.documents[0].test_editor().read(cx).value().as_ref(),
            "edited"
        );
    });
}

#[gpui_kit::test]
fn ide_ai_resizes_persists_and_closes_without_a_pty(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let store = ConfigStore::at(dir.path().join("config.json"));
    cx.update(|cx| {
        cx.set_global(DesktopRuntime::with_config(store));
        cx.set_global(AiProviders::default());
        gpui_kit::init(cx);
        cx.set_reduce_motion(true);
    });
    let mut holder = None;
    let (_, cx) = cx.add_window_view(|window, cx| {
        let app = cx.new(|cx| {
            let mut app = KunTerminalApp::new(None, None, window, cx);
            app.current_tab = MainTab::Ide;
            app.ide.profile = Some(Connection {
                id: "demo".into(),
                name: "Sample".into(),
                ..Default::default()
            });
            app
        });
        holder = Some(app.clone());
        Root::new(app, window, cx)
    });
    let app = holder.unwrap();
    cx.simulate_resize(size(px(1360.), px(800.)));
    cx.run_until_parked();
    let width = cx.update(|window, cx| {
        window.render_frame(cx);
        assert!(window.find_all("ide-ai-sidebar").is_empty());
        window.click("ide-toggle-ai", cx);
        window.render_frame(cx);
        assert_eq!(window.find("ide-ai-sidebar").bounds().size.width, px(404.));
        assert!(window.find("ai-peek-memory").visible());
        assert!(app.read(cx).ide.terminal.is_none());
        let grip = window.find("ide-ai-divider").bounds().center();
        window.drag(grip, point(grip.x - px(65.), grip.y), cx);
        window.render_frame(cx);
        let width = app.read(cx).ide.layout.ai_width;
        assert!(width > 450., "resized to {width}");
        let saved = cx.global::<DesktopRuntime>().windows().remove(0).panels;
        assert_eq!(saved.ide_ai_width, width);
        assert!(!saved.ide_ai_collapsed);
        assert_eq!(saved.ai_width, 380.);
        width
    });
    cx.simulate_resize(size(px(660.), px(500.)));
    cx.update(|window, cx| {
        window.render_frame(cx);
        let sidebar = window.find("ide-ai-sidebar").bounds();
        assert!(sidebar.right() <= window.viewport_size().width);
        assert!(window.find("ai-close").visible());
        window.click("ai-close", cx);
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        assert!(app.read(cx).ide.layout.ai_collapsed);
        window.render_frame(cx);
        assert!(window.find_all("ide-ai-sidebar").is_empty());
        assert!(
            cx.global::<DesktopRuntime>().windows()[0]
                .panels
                .ide_ai_collapsed
        );
    });
    cx.simulate_resize(size(px(1360.), px(800.)));
    cx.update(|window, cx| {
        window.render_frame(cx);
        window.click("ide-toggle-ai", cx);
        window.render_frame(cx);
        assert_eq!(
            window.find("ide-ai-sidebar").bounds().size.width,
            px(width + 4.)
        );
        window.press("escape", cx);
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        assert!(app.read(cx).ide.layout.ai_collapsed);
        window.render_frame(cx);
        assert!(window.find_all("ide-ai-sidebar").is_empty());
    });
}

#[gpui_kit::test]
fn editor_uses_themed_context_menu_for_copy_and_ai(cx: &mut TestAppContext) {
    use gpui_kit::MouseButton;
    use gpui_kit::test::TestEventExt;
    let (_dir, app, cx) = ai_editor(cx);
    cx.simulate_resize(size(px(1200.), px(800.)));
    cx.run_until_parked();
    cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            let editor = app.ide.documents[0].test_editor().clone();
            editor.update(cx, |editor, cx| {
                editor.set_selected_range(7..11, cx); // "8080"
            });
        });
        window.render_frame(cx);
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        window.render_frame(cx);
        let bounds = window.find("ide-editor-context").bounds();
        window.pointer_down(bounds.center(), MouseButton::Right, cx);
        window.pointer_up(bounds.center(), MouseButton::Right, cx);
    });
    cx.run_until_parked();
    let menu_visible = cx.update(|window, cx| {
        window.render_frame(cx);
        let visible = window.find_all("popup-menu").iter().any(|el| el.visible());
        if visible {
            window.press("down", cx);
            window.press("enter", cx);
        }
        visible
    });
    cx.run_until_parked();
    assert!(
        menu_visible,
        "themed context menu should open on right click"
    );
    let excerpt = cx.update(|_, cx| {
        let panel = app.read(cx).terminal_workspace.read(cx).ai_panel.clone();
        panel.read(cx).ide_draft_for_test(cx).1
    });
    assert_eq!(excerpt.as_deref(), Some("/etc/site.conf\n1 | 8080\n"));
    let draft = cx.update(|_, cx| {
        let panel = app.read(cx).terminal_workspace.read(cx).ai_panel.clone();
        panel.read(cx).ide_draft_for_test(cx).0
    });
    assert!(draft.is_empty());

    // Reopen and choose Copy to confirm FocusHandle action dispatch reaches the editor.
    cx.update(|window, cx| {
        window.render_frame(cx);
        let bounds = window.find("ide-editor-context").bounds();
        window.pointer_down(bounds.center(), MouseButton::Right, cx);
        window.pointer_up(bounds.center(), MouseButton::Right, cx);
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        window.render_frame(cx);
        window.press("down", cx); // AI
        window.press("down", cx); // Cut
        window.press("down", cx); // Copy
        window.press("enter", cx);
    });
    cx.run_until_parked();
    let copied = cx.update(|_, cx| {
        cx.read_from_clipboard()
            .and_then(|item| item.text())
            .unwrap_or_default()
    });
    assert_eq!(copied, "8080");
}

#[gpui_kit::test]
fn markdown_preview_right_click_copies_selection_and_sends_to_ai(cx: &mut TestAppContext) {
    use gpui_kit::MouseButton;
    use gpui_kit::component::text::TextViewState;
    use gpui_kit::test::TestEventExt;
    let (_dir, app, cx) = ai_editor(cx);
    cx.simulate_resize(size(px(1200.), px(800.)));
    let path = RemotePath::from("/README.md");
    let source = "# 标题\n\nalpha beta gamma\n\ndelta epsilon\n";
    let preview = cx.update(|window, cx| {
        let editor = cx.new(|cx| EditorState::new(window, cx).default_value(source.to_owned()));
        let prepared = crate::views::ide::normalize_markdown_blocks(source);
        let preview = cx.new(|cx| TextViewState::markdown(&prepared, cx));
        let p = preview.clone();
        app.update(cx, |app, _| {
            app.ide.documents.clear();
            app.ide.documents.push(IdeDocument {
                path: path.clone(),
                name: "README.md".into(),
                kind: IdeDocumentKind::Markdown,
                editor: Some(editor),
                saved: source.into(),
                saving: false,
                preview: true,
                image: None,
                preview_text: Some(preview.clone()),
            });
            app.ide.active = Some(path.clone());
        });
        window.render_frame(cx);
        p
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        preview.update(cx, |state, cx| state.select_all(cx));
        window.render_frame(cx);
    });
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    cx.update(|window, cx| {
        let bounds = window.find("ide-markdown-preview").bounds();
        window.pointer_down(bounds.center(), MouseButton::Right, cx);
        window.pointer_up(bounds.center(), MouseButton::Right, cx);
    });
    cx.run_until_parked();
    let menu_visible = cx.update(|window, cx| {
        window.render_frame(cx);
        let visible = window.find("popup-menu").visible();
        if visible {
            window.press("down", cx);
            window.press("enter", cx);
        }
        visible
    });
    assert!(menu_visible, "context menu should open on right click");
    cx.run_until_parked();
    cx.update(|_, cx| {
        let copied = cx
            .read_from_clipboard()
            .and_then(|item| item.text())
            .unwrap_or_default();
        assert!(copied.contains("alpha beta gamma"), "copied: {copied:?}");
    });

    // Selection snapshot for the preview AI action attaches the chosen text.
    cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            app.attach_ide_text_snippet(&path, "delta epsilon", window, cx);
        });
        window.render_frame(cx);
    });
    cx.run_until_parked();
    let ai_open_and_excerpt = cx.update(|window, cx| {
        window.render_frame(cx);
        let panel = app.read(cx).terminal_workspace.read(cx).ai_panel.clone();
        (
            !app.read(cx).ide.layout.ai_collapsed,
            panel.read(cx).ide_draft_for_test(cx).1,
        )
    });
    assert!(ai_open_and_excerpt.0);
    assert!(
        ai_open_and_excerpt
            .1
            .is_some_and(|e| e.contains("delta epsilon"))
    );
}
