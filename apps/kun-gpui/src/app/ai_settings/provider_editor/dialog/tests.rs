use super::*;
use crate::app::MainTab;
use crate::persistence::DesktopRuntime;
use crate::views::settings::SettingsTab;
use gpui_kit::test::TestWindowExt;
use gpui_kit::{TestAppContext, VisualTestContext, base::Root, size};
use kun_core::ConfigStore;

fn settings<'a>(
    cx: &'a mut TestAppContext,
    store: &ConfigStore,
) -> (Entity<KunTerminalApp>, &'a mut VisualTestContext) {
    cx.update(|cx| {
        cx.set_global(DesktopRuntime::with_config(store.clone()));
        let mut providers = AiProviders::default();
        providers.current = store.load_readonly().state.settings.ai;
        cx.set_global(providers);
        gpui_kit::init(cx);
    });
    let mut holder = None;
    let (_, cx) = cx.add_window_view(|window, cx| {
        let app = cx.new(|cx| {
            let mut app = KunTerminalApp::new(None, None, window, cx);
            app.current_tab = MainTab::Settings;
            app.settings_tab = SettingsTab::Ai;
            app.ai_settings.mode_openai = true;
            app
        });
        holder = Some(app.clone());
        cx.set_reduce_motion(true);
        Root::new(app, window, cx)
    });
    cx.simulate_resize(size(px(1050.), px(840.)));
    cx.run_until_parked();
    (holder.unwrap(), cx)
}

#[gpui_kit::test]
fn provider_dialog_cancels_drafts_then_saves_and_edits_a_provider(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let store = ConfigStore::at(dir.path().join("config.json"));
    let (app, cx) = settings(cx, &store);
    cx.update(|window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("ai-provider-row-default-openai").is_none());
        window.click("ai-add-provider", cx);
        window.render_frame(cx);
        assert_eq!(window.find("save-provider").disabled(), Some(true));
        assert_eq!(window.find("provider-active").checked(), Some(true));
        window.click("provider-active", cx);
        assert!(!app.read(cx).ai_settings.provider.as_ref().unwrap().active);
        let draft = app.read(cx).ai_settings.provider.as_ref().unwrap();
        let key = draft.key.clone();
        let model = draft.model.clone();
        key.update(cx, |input, cx| {
            input.replace_all("not-a-real-key", window, cx)
        });
        model.update(cx, |input, cx| input.replace_all("model-old", window, cx));
        window.click("provider-preset-deepseek", cx);
        let draft = app.read(cx).ai_settings.provider.as_ref().unwrap();
        assert_eq!(draft.base_url.read(cx).value(), "https://api.deepseek.com");
        assert!(draft.key.read(cx).value().is_empty());
        assert!(draft.model.read(cx).value().is_empty());
        window.click("provider-cancel", cx);
        assert!(app.read(cx).ai_settings.provider.is_none());
        assert!(!cx.global::<AiProviders>().has_configured_api());

        window.click("ai-add-provider", cx);
        window.click("provider-preset-ollama", cx);
        assert_eq!(window.find("provider-images").label(), Some(tr("多模态")));
        window.click("provider-images", cx);
        let model = app
            .read(cx)
            .ai_settings
            .provider
            .as_ref()
            .unwrap()
            .model
            .clone();
        model.update(cx, |input, cx| input.replace_all("model-local", window, cx));
        window.render_frame(cx);
        assert_ne!(window.find("save-provider").disabled(), Some(true));
        window.click("save-provider", cx);
    });
    cx.run_until_parked();
    let saved = store.load_readonly().state.settings.ai;
    assert_eq!(saved.providers.len(), 1);
    let id = &saved.providers[0].id;
    assert_eq!(&saved.active_provider_id, id);
    assert_eq!(saved.openai_model, "model-local");
    assert!(saved.providers[0].multi_modal);
    cx.update(|window, cx| {
        window.render_frame(cx);
        assert!(app.read(cx).ai_settings.provider.is_none());
        assert!(
            window
                .try_find(SharedString::from(format!("ai-provider-activate-{id}")))
                .is_none()
        );
        window.click(SharedString::from(format!("ai-provider-edit-{id}")), cx);
        window.render_frame(cx);
        assert_eq!(window.find("provider-active").disabled(), Some(true));
        assert!(window.try_find("provider-model-mode").is_some());
        window.click("provider-model-mode", cx);
        assert!(app.read(cx).ai_settings.provider.as_ref().unwrap().manual);
        window.press("escape", cx);
        assert!(app.read(cx).ai_settings.provider.is_none());
    });
}

#[gpui_kit::test]
fn provider_dialog_keeps_actions_visible_and_activates_a_saved_provider(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let store = ConfigStore::at(dir.path().join("config.json"));
    let provider = AiApiProvider {
        id: "local".into(),
        name: "Ollama".into(),
        kind: "ollama".into(),
        base_url: "http://localhost:11434/v1".into(),
        models: vec!["model-a".into()],
        ..Default::default()
    };
    store
        .save_ai_provider(AIProviderSettings {
            mode: "local".into(),
            active_provider_id: provider.id.clone(),
            providers: vec![provider],
            ..Default::default()
        })
        .unwrap();
    let (app, cx) = settings(cx, &store);
    cx.update(|window, cx| {
        window.render_frame(cx);
        // The last API selection is inactive while local CLI mode is in use.
        window.click("ai-provider-activate-local", cx);
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        assert!(cx.global::<AiProviders>().using_openai());
        assert_eq!(cx.global::<AiProviders>().current.openai_model, "model-a");
        window.click("ai-add-provider", cx);
        window.render_frame(cx);
        assert_eq!(window.find("provider-active").checked(), Some(false));
        window.click("provider-advanced", cx);
        window.click("provider-add-header", cx);
        assert_eq!(
            app.read(cx)
                .ai_settings
                .provider
                .as_ref()
                .unwrap()
                .headers
                .len(),
            1
        );
    });
    cx.simulate_resize(size(px(520.), px(390.)));
    cx.update(|window, cx| {
        window.render_frame(cx);
        let panel = window.find("provider-dialog").bounds();
        assert!(panel.size.width <= px(520.) && panel.size.height <= px(390.));
        for id in [
            "provider-close",
            "provider-test",
            "provider-cancel",
            "save-provider",
        ] {
            let button = window.find(id);
            let bounds = button.bounds();
            assert!(button.visible(), "{id} is clipped");
            assert!(bounds.left() >= panel.left() && bounds.right() <= panel.right());
            assert!(bounds.top() >= panel.top() && bounds.bottom() <= panel.bottom());
        }
        window.click("provider-close", cx);
        assert!(app.read(cx).ai_settings.provider.is_none());
    });
    assert_eq!(store.load_readonly().state.settings.ai.providers.len(), 1);
}

#[gpui_kit::test]
fn provider_dialog_never_copies_or_retargets_credentials(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let store = ConfigStore::at(dir.path().join("config.json"));
    store
        .save_ai_provider(AIProviderSettings {
            mode: "openai".into(),
            active_provider_id: "first".into(),
            openai_model: "model".into(),
            providers: vec![AiApiProvider {
                id: "first".into(),
                kind: "custom".into(),
                name: "First".into(),
                base_url: "https://one.invalid/v1".into(),
                models: vec!["model".into()],
                api_key: "test-only".into(),
                custom_headers: [("X-Org".into(), "private".into())].into(),
                timeout_seconds: 25,
                ..Default::default()
            }],
            ..Default::default()
        })
        .unwrap();
    let (app, cx) = settings(cx, &store);
    cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            app.duplicate_provider("first".into(), window, cx);
            let copy = app.ai_settings.provider.as_ref().unwrap();
            assert_ne!(copy.id, "first");
            assert!(!copy.active && copy.original.is_none());
            assert!(copy.key.read(cx).value().is_empty() && copy.headers.is_empty());
            assert_eq!(copy.timeout.read(cx).value(), "25");
            assert!(copy.entry(cx, false).is_err());
            app.dismiss_provider_dialog(window, cx);
            app.edit_provider("first".into(), window, cx);
            let draft = app.ai_settings.provider.as_ref().unwrap();
            assert!(draft.can_keep_key(cx));
            let entry = draft.entry(cx, true).unwrap();
            assert!(entry.api_key.is_empty());
            assert!(entry.custom_headers["X-Org"].is_empty());
            let mut resolved = resolve_request(&store, entry).unwrap();
            assert_eq!(resolved.api_key, "test-only");
            assert_eq!(resolved.custom_headers["X-Org"], "private");
            resolved.api_key.clear();
            resolved.base_url = "https://two.invalid".into();
            assert!(resolve_request(&store, resolved).is_err());
            draft
                .key
                .update(cx, |i, cx| i.replace_all("unsaved", window, cx));
            draft
                .base_url
                .update(cx, |i, cx| i.replace_all("https://two.invalid", window, cx));
        });
    });
    cx.run_until_parked();
    cx.update(|_, cx| {
        let draft = app.read(cx).ai_settings.provider.as_ref().unwrap();
        assert!(!draft.can_keep_key(cx));
        assert!(draft.headers.is_empty() && draft.models.is_empty());
        assert!(draft.key.read(cx).value().is_empty());
        assert!(draft.entry(cx, false).is_err());
    });
}

#[gpui_kit::test]
fn provider_dialog_ignores_stale_responses_and_keeps_tests_read_only(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let store = ConfigStore::at(dir.path().join("config.json"));
    let (app, cx) = settings(cx, &store);
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let probe = |kind| Probe {
        kind,
        id: Uuid::new_v4(),
        task: runtime.spawn(std::future::pending::<()>()).abort_handle(),
    };
    cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            app.new_provider_draft(window, cx);
            let pending = probe(ProbeKind::Fetch);
            let stale = pending.id;
            app.ai_settings.provider.as_mut().unwrap().request = Some(pending);
            app.apply_provider_preset(Brand::Ollama, window, cx);
            let draft = app.ai_settings.provider.as_mut().unwrap();
            assert!(draft.request.is_none());
            let next = probe(ProbeKind::Test);
            let id = next.id;
            draft.request = Some(next);
            draft.finish_request(stale, Ok(vec!["wrong".into()]), 20, window, cx);
            assert_eq!(draft.request.as_ref().unwrap().id, id);
            draft.finish_request(id, Ok(vec!["test-only".into()]), 13, window, cx);
            assert!(matches!(draft.feedback, Some(AiFeedback::Tested(_, 1, 13))));
            assert!(draft.models.is_empty() && draft.model.read(cx).value().is_empty());
            let next = probe(ProbeKind::Fetch);
            let id = next.id;
            draft.request = Some(next);
            draft.finish_request(id, Ok(vec!["alpha".into(), "beta".into()]), 12, window, cx);
            assert!(!draft.manual);
            assert_eq!(draft.model.read(cx).value(), "alpha");
            assert_eq!(
                draft.select.read(cx).selected_value().map(String::as_str),
                Some("alpha")
            );
            assert_eq!(draft.entry(cx, true).unwrap().models, ["alpha", "beta"]);
            assert!(!cx.global::<AiProviders>().has_configured_api());
        });
    });
    assert!(!store.path().exists());
}

#[gpui_kit::test]
fn provider_dialog_preserves_default_and_rejects_a_concurrent_key_edit(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let store = ConfigStore::at(dir.path().join("config.json"));
    let provider = AiApiProvider {
        id: "active".into(),
        kind: "custom".into(),
        name: "Private".into(),
        base_url: "https://one.invalid/v1".into(),
        api_key: "first-key".into(),
        custom_headers: [("X-Org".into(), "first-org".into())].into(),
        models: vec!["default".into(), "session".into()],
        multi_modal: true,
        ..Default::default()
    };
    store
        .save_ai_provider(AIProviderSettings {
            mode: "openai".into(),
            active_provider_id: provider.id.clone(),
            openai_model: "session".into(),
            providers: vec![provider],
            ..Default::default()
        })
        .unwrap();
    let (app, cx) = settings(cx, &store);
    cx.update(|window, cx| {
        app.update(cx, |app, cx| app.edit_provider("active".into(), window, cx));
        let draft = app.read(cx).ai_settings.provider.as_ref().unwrap();
        assert_eq!(draft.model.read(cx).value(), "default");
        let address = draft.base_url.clone();
        address.update(cx, |input, cx| {
            input.replace_all("https://one.invalid/v1/", window, cx)
        });
    });
    cx.run_until_parked();
    cx.update(|_, cx| {
        let draft = app.read(cx).ai_settings.provider.as_ref().unwrap();
        assert!(draft.images && draft.can_keep_key(cx));
        assert_eq!(draft.headers.len(), 1);
        let entry = draft.entry(cx, true).unwrap();
        let next = save_entry(
            cx.global::<AiProviders>(),
            draft.original.as_ref(),
            entry,
            true,
        )
        .unwrap();
        assert_eq!(next.openai_model, "session");
        assert_eq!(next.providers[0].models[0], "default");
        // Key-only changes do not alter the redacted fields.
        cx.global_mut::<AiProviders>()
            .edits
            .insert("active".into(), 1);
    });
    cx.run_until_parked();
    cx.update(|_, cx| {
        let draft = app.read(cx).ai_settings.provider.as_ref().unwrap();
        assert!(draft.entry(cx, false).is_err());
        assert!(draft.entry(cx, true).is_err());
    });
}

#[gpui_kit::test]
fn model_window_commits_only_on_provider_save_and_follows_model_changes(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let store = ConfigStore::at(dir.path().join("config.json"));
    store
        .update_ai_context(|s| s.set_model_window("Model-A", Some(64_000)))
        .unwrap();
    let (app, cx) = settings(cx, &store);
    cx.update(|window, cx| {
        assert_eq!(context_settings(cx).model_window("model-a"), Some(64_000));
        window.render_frame(cx);
        window.click("ai-add-provider", cx);
        window.click("provider-preset-ollama", cx);
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        let draft = app.read(cx).ai_settings.provider.as_ref().unwrap();
        let model = draft.model.clone();
        model.update(cx, |field, cx| field.replace_all("model-a", window, cx));
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        let tokens = app
            .read(cx)
            .ai_settings
            .provider
            .as_ref()
            .unwrap()
            .window_tokens
            .clone();
        window.render_frame(cx);
        assert_eq!(tokens.read(cx).value().as_ref(), "64000");
        tokens.update(cx, |field, cx| field.replace_all("200000", window, cx));
        window.click("provider-cancel", cx);
        assert_eq!(context_settings(cx).model_window("model-a"), Some(64_000));
        window.click("ai-add-provider", cx);
        window.click("provider-preset-ollama", cx);
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        let draft = app.read(cx).ai_settings.provider.as_ref().unwrap();
        let model = draft.model.clone();
        model.update(cx, |field, cx| field.replace_all("model-a", window, cx));
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        let draft = app.read(cx).ai_settings.provider.as_ref().unwrap();
        assert_eq!(draft.window_tokens.read(cx).value().as_ref(), "64000");
        let model = draft.model.clone();
        model.update(cx, |field, cx| field.replace_all("model-b", window, cx));
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        let tokens = app
            .read(cx)
            .ai_settings
            .provider
            .as_ref()
            .unwrap()
            .window_tokens
            .clone();
        window.render_frame(cx);
        assert!(tokens.read(cx).value().is_empty());
        tokens.update(cx, |field, cx| field.replace_all("-1", window, cx));
        window.render_frame(cx);
        assert_eq!(window.find("save-provider").disabled(), Some(true));
        tokens.update(cx, |field, cx| field.replace_all("32000", window, cx));
        window.render_frame(cx);
        window.click("save-provider", cx);
    });
    cx.run_until_parked();
    cx.update(|_, cx| {
        assert_eq!(context_settings(cx), store.load_ai_context());
        assert_eq!(context_settings(cx).model_window("model-a"), Some(64_000));
        assert_eq!(context_settings(cx).model_window("model-b"), Some(32_000));
    });
}

#[gpui_kit::test]
fn model_window_slider_ticks_and_reset_update_draft_value(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let store = ConfigStore::at(dir.path().join("config.json"));
    let (app, cx) = settings(cx, &store);
    cx.update(|window, cx| {
        window.render_frame(cx);
        window.click("ai-add-provider", cx);
        window.click("provider-preset-ollama", cx);
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        let model = app.read(cx).ai_settings.provider.as_ref().unwrap().model.clone();
        model.update(cx, |field, cx| field.replace_all("custom-model", window, cx));
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        window.render_frame(cx);
        window.click("provider-window-stop-1", cx);
        window.render_frame(cx);
        let value = app
            .read(cx)
            .ai_settings
            .provider
            .as_ref()
            .unwrap()
            .window_tokens
            .read(cx)
            .value()
            .to_string();
        assert_eq!(value, "128000");

        window.click("provider-window-stop-6", cx);
        window.render_frame(cx);
        let value = app
            .read(cx)
            .ai_settings
            .provider
            .as_ref()
            .unwrap()
            .window_tokens
            .read(cx)
            .value()
            .to_string();
        assert_eq!(value, "1000000");

        window.click("provider-window-reset", cx);
        window.render_frame(cx);
        let value = app
            .read(cx)
            .ai_settings
            .provider
            .as_ref()
            .unwrap()
            .window_tokens
            .read(cx)
            .value()
            .to_string();
        assert!(value.is_empty());
    });
}
