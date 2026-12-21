use super::*;
use crate::app::{MainTab, SettingsTab, ai_settings::AiProviders};
use base64::{Engine, engine::general_purpose::STANDARD};
use ed25519_dalek::{Signer, SigningKey};
use gpui_kit::{AppContext, TestAppContext, Window, base::Root, px, size, test::TestWindowExt};

// An isolated verification key for UI tests. No network or real release keys.
fn offer() -> Update {
    let key = SigningKey::from_bytes(&[57; 32]);
    let mut platforms = serde_json::Map::new();
    for (os, format, ext) in [
        ("macos-aarch64", "app-zip", "zip"),
        ("macos-x86_64", "app-zip", "zip"),
        ("windows-x86_64", "nsis", "exe"),
        ("linux-x86_64", "appimage", "AppImage"),
        ("linux-aarch64", "appimage", "AppImage"),
    ] {
        platforms.insert(os.into(),serde_json::json!({
            "url":format!("https://github.com/laynotes/KunTerminal/releases/download/v2.1.0/Test.{ext}"),
            "signature":STANDARD.encode(key.sign(b"test").to_bytes()),"format":format,"size":4,
            "sha256":"9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08"
        }));
    }
    let data=serde_json::to_vec(&serde_json::json!({
        "version":"2.1.0","pub_date":"2026-12-18T09:00:00Z","notes":"新工具说明","notes_en":"Translated release notes","platforms":platforms,
        "daemon_protocol":kun_core::daemon::PROTOCOL_VERSION
    })).unwrap();
    update::verify_manifest(
        &data,
        &STANDARD.encode(key.sign(&data).to_bytes()),
        "1.0.3",
        &STANDARD.encode(key.verifying_key().to_bytes()),
    )
    .unwrap()
    .unwrap()
}

#[test]
fn default_policy_skip_is_per_version_and_survives_restart() {
    let dir = tempfile::tempdir().unwrap();
    let mut state = Center::new(dir.path());
    assert!(state.prefs.due(0));
    assert!(!state.prefs.auto_download);
    assert!(!state.finish_check(Ok(Some(offer())), false));
    assert!(state.offer.is_some());
    state.skip();
    let mut state = Center::new(dir.path());
    assert_eq!(state.prefs.skipped.as_deref(), Some("2.1.0"));
    let at = state.prefs.last_check;
    assert!(!state.prefs.due(at + CHECK_INTERVAL - 1));
    assert!(state.prefs.due(at + CHECK_INTERVAL));
    assert!(!state.finish_check(Ok(Some(offer())), false));
    assert!(state.offer.is_none());
    state.configure(|prefs| prefs.auto_download = true);
    assert!(state.finish_check(Ok(Some(offer())), true));
    assert!(state.offer.is_some());
    assert!(state.prefs.skipped.is_none());
    state.configure(|prefs| prefs.auto_check = false);
    assert!(!Center::new(dir.path()).prefs.due(at + 2 * CHECK_INTERVAL));
    assert!(!dir.path().join("config.json").exists());
}

#[test]
fn mirror_preferences_default_by_language_override_and_persist_in_order() {
    let mut prefs = Preferences::default();
    assert!(prefs.mirrors_enabled_for(false));
    assert!(!prefs.mirrors_enabled_for(true));
    assert!(prefs.mirror_order.is_empty());
    prefs.use_mirrors = Some(true);
    assert!(prefs.mirrors_enabled_for(true));
    prefs.use_mirrors = Some(false);
    assert!(!prefs.mirrors_enabled_for(false));

    // Older updates.json files lack the mirror fields and keep working.
    let legacy: Preferences =
        serde_json::from_str(r#"{"auto_check":false,"last_check":7}"#).unwrap();
    assert!(!legacy.auto_check);
    assert_eq!(legacy.use_mirrors, None);
    assert!(legacy.mirror_order.is_empty());

    let mut prefs = Preferences::default();
    assert!(prefs.move_mirror(0, 1));
    let ids: Vec<&str> = update::mirrors::resolve_order(&prefs.mirror_order)
        .iter()
        .map(|mirror| mirror.id)
        .collect();
    assert_eq!(
        ids,
        ["ghfast-top", "gh-proxy-com", "gh-proxy-org"],
        "saved order persists as stable ids and keeps untouched mirrors"
    );
    assert!(!prefs.move_mirror(0, -1));
    assert!(!prefs.move_mirror(2, 1));
    assert!(!prefs.move_mirror(9, 1));

    let dir = tempfile::tempdir().unwrap();
    let mut state = Center::new(dir.path());
    assert!(state.configure(|p| p.use_mirrors = Some(true)));
    assert!(state.configure(|p| p.mirror_order = vec!["gh-proxy-org".into()]));
    let mut reloaded = Center::new(dir.path());
    assert_eq!(reloaded.prefs.use_mirrors, Some(true));
    assert_eq!(
        reloaded
            .active_mirrors()
            .iter()
            .map(|mirror| mirror.id)
            .collect::<Vec<_>>(),
        ["gh-proxy-org", "gh-proxy-com", "ghfast-top"]
    );
    reloaded.configure(|p| p.use_mirrors = Some(false));
    assert!(reloaded.active_mirrors().is_empty());
}

#[test]
fn cancelled_download_is_not_an_installable_package() {
    let dir = tempfile::tempdir().unwrap();
    let mut state = Center::new(dir.path());
    let cancelled = Arc::new(AtomicBool::new(false));
    state.activity = Activity::Downloading {
        bytes: 0,
        cancel: cancelled.clone(),
    };
    state.cancel();
    assert!(cancelled.load(Ordering::Acquire));
    assert!(state.package.is_none());
}

fn setup(cx: &mut TestAppContext) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    cx.update(|app| {
        app.set_global(DesktopRuntime::with_config(kun_core::ConfigStore::at(
            dir.path().join("config.json"),
        )));
        app.set_global(AiProviders::default());
        gpui_kit::init(app);
        app.set_reduce_motion(true);
    });
    dir
}

#[gpui_kit::test]
fn available_update_pops_bottom_right_and_dismisses_for_this_window(cx: &mut TestAppContext) {
    let _dir = setup(cx);
    let mut holder = None;
    let (_, cx) = cx.add_window_view(|window, cx| {
        let app = cx.new(|cx| {
            let mut view = KunTerminalApp::new(None, None, window, cx);
            view.current_tab = MainTab::Connections;
            view
        });
        holder = Some(app.clone());
        Root::new(app, window, cx)
    });
    let app = holder.unwrap();
    cx.simulate_resize(size(px(1100.), px(780.)));
    cx.run_until_parked();
    cx.update(|window, cx| {
        window.render_frame(cx);
        assert!(
            window.try_find("update-popup-close").is_none(),
            "no notification before an offer arrives"
        );
        cx.global_mut::<Center>().finish_check(Ok(Some(offer())), false);
        window.render_frame(cx);
        assert!(window.try_find("update-popup-close").is_some());
        assert!(window.try_find("update-notes-link").is_some());
        let action = window.find("update-download").bounds();
        let right_gap = window.viewport_size().width - action.right();
        let bottom_gap = window.viewport_size().height - action.bottom();
        assert!(
            (px(20.)..=px(48.)).contains(&right_gap),
            "unexpected gap from action to right edge: {right_gap:?}"
        );
        assert!(
            (px(20.)..=px(48.)).contains(&bottom_gap),
            "unexpected gap from action to bottom edge: {bottom_gap:?}"
        );
        window.click("update-popup-close", cx);
        window.render_frame(cx);
        assert!(
            window.try_find("update-popup-close").is_none(),
            "closing quiets this version for the window"
        );
        assert_eq!(app.read(cx).update_popup_dismissed.as_deref(), Some("2.1.0"));
        assert!(has_badge(cx), "the settings badge stays until skipped or installed");
    });
    // An explicit check reopens the notification even after dismissing it.
    cx.update(|window, cx| {
        app.update(cx, |app, cx| app.open_update_popup(cx));
        window.render_frame(cx);
        assert!(window.try_find("update-popup-close").is_some());
    });
}

#[gpui_kit::test]
fn badge_opens_update_settings_and_skip_dismisses_the_offer(cx: &mut TestAppContext) {
    let _dir = setup(cx);
    let mut holder = None;
    let (_, cx) = cx.add_window_view(|window, cx| {
        let app = cx.new(|cx| {
            let mut view = KunTerminalApp::new(None, None, window, cx);
            view.current_tab = MainTab::Connections;
            view
        });
        holder = Some(app.clone());
        Root::new(app, window, cx)
    });
    let app = holder.unwrap();
    cx.simulate_resize(size(px(1100.), px(780.)));
    cx.update(|window, cx| {
        window.render_frame(cx);
        cx.global_mut::<Center>()
            .finish_check(Ok(Some(offer())), false);
        window.render_frame(cx);
        assert!(has_badge(cx));
        window.click("sidebar-nav-4", cx);
        window.render_frame(cx);
        assert_eq!(app.read(cx).settings_tab, SettingsTab::About);
        assert!(window.try_find("update-download").is_some());
        window.click("update-skip", cx);
        window.render_frame(cx);
        assert!(!has_badge(cx));
        assert!(window.try_find("update-check").is_some());
        // Collapse the release notes first so the settings switches stay in the viewport.
        window.click("update-notes-toggle", cx);
        window.render_frame(cx);
        window.click("update-auto-check", cx);
        assert!(!cx.global::<Center>().prefs.auto_check);
    });
}

#[gpui_kit::test]
fn mirror_settings_switch_reorder_and_reset_persist(cx: &mut TestAppContext) {
    let dir = setup(cx);
    let (_, cx) = cx.add_window_view(|window, cx| {
        let view = cx.new(|cx| {
            let mut app = KunTerminalApp::new(None, None, window, cx);
            app.current_tab = MainTab::Settings;
            app.settings_tab = SettingsTab::About;
            app
        });
        Root::new(view, window, cx)
    });
    cx.simulate_resize(size(px(1280.), px(1400.)));
    cx.run_until_parked();
    cx.update(|window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("update-use-mirrors").is_some());
        assert!(window.try_find("update-mirror-down-gh-proxy-com").is_some());
        assert!(window.try_find("update-mirrors-reset").is_none());

        window.click("update-mirror-down-gh-proxy-com", cx);
        window.render_frame(cx);
        let state = cx.global::<Center>();
        assert_eq!(
            state.prefs.mirror_order,
            vec![
                "ghfast-top".to_owned(),
                "gh-proxy-com".to_owned(),
                "gh-proxy-org".to_owned()
            ]
        );
        assert!(window.try_find("update-mirrors-reset").is_some());
        let saved: Preferences = serde_json::from_slice(
            &std::fs::read(dir.path().join("updates.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(saved.mirror_order, state.prefs.mirror_order);

        window.click("update-mirrors-reset", cx);
        window.render_frame(cx);
        assert!(cx.global::<Center>().prefs.mirror_order.is_empty());
        assert!(window.try_find("update-mirrors-reset").is_none());

        window.click("update-use-mirrors", cx);
        window.render_frame(cx);
        assert_eq!(cx.global::<Center>().prefs.use_mirrors, Some(false));
        assert!(window.try_find("update-mirror-up-gh-proxy-com").is_none());
    });
}

#[gpui_kit::test]
fn install_rechecks_other_windows_and_never_quits_on_cancel(cx: &mut TestAppContext) {
    let _dir = setup(cx);
    let cx = cx.add_empty_window();
    let (a, b) = cx.update(|window, cx| {
        let mut new_window = || {
            cx.new(|cx| {
                let mut view = KunTerminalApp::new(None, None, window, cx);
                view.current_tab = MainTab::Settings;
                view
            })
        };
        let windows = (new_window(), new_window());
        let state = cx.global_mut::<Center>();
        state.finish_check(Ok(Some(offer())), false);
        let dir = tempfile::tempdir().unwrap();
        state.package = Some(Arc::new(Package {
            path: dir.path().join("not-an-installer"),
            _directory: dir,
        }));
        windows.1.update(cx, |app, _| app.ide.busy = true);
        Center::request_install(window, cx);
        assert!(!cx.global::<Center>().busy());
        assert!(
            cx.global::<Center>()
                .problem
                .as_deref()
                .unwrap()
                .contains("Cloud IDE")
        );
        windows.1.update(cx, |app, _| app.ide.busy = false);
        Center::request_install(window, cx);
        windows
    });
    assert!(cx.has_pending_prompt());
    cx.simulate_prompt_answer(t("稍后安装", "Later"));
    cx.run_until_parked();
    cx.update(|window, cx| {
        assert!(cx.global::<Center>().package.is_some());
        assert!(!cx.global::<Center>().busy());
        Center::request_install(window, cx);
        b.update(cx, |app, _| app.ide.busy = true);
    });
    cx.simulate_prompt_answer(t("继续安装", "Continue"));
    cx.run_until_parked();
    cx.update(|_, cx| {
        let state = cx.global::<Center>();
        assert!(!state.busy());
        assert!(state.problem.as_deref().unwrap().contains("Cloud IDE"));
        assert!(!cx.global::<DesktopRuntime>().quitting);
        assert_eq!(a.read(cx).current_tab, MainTab::Settings);
    });
}

#[gpui_kit::test]
fn update_actions_align_and_notes_follow_the_offered_version(cx: &mut TestAppContext) {
    let _dir = setup(cx);
    let (_, cx) = cx.add_window_view(|window, cx| {
        let view = cx.new(|cx| {
            let mut app = KunTerminalApp::new(None, None, window, cx);
            app.current_tab = MainTab::Settings;
            app.settings_tab = SettingsTab::About;
            app
        });
        Root::new(view, window, cx)
    });
    cx.simulate_resize(size(px(1280.), px(880.)));
    cx.run_until_parked();
    cx.update(|window, cx| {
        window.render_frame(cx);
        let history = window.find("update-history").bounds();
        let check = window.find("update-check").bounds();
        assert_eq!(history.size.height, check.size.height);
        assert_eq!(history.top(), check.top());
        assert!(history.right() < check.left());
        let right_gap = window.viewport_size().width - check.right();
        assert!(
            (px(28.)..=px(48.)).contains(&right_gap),
            "unexpected gap from check button to window edge: {right_gap:?}"
        );
        assert!(window.try_find("update-notes").is_some());
        window.click("update-notes-toggle", cx);
        window.render_frame(cx);
        assert!(window.try_find("update-notes").is_none());

        let center = cx.global_mut::<Center>();
        center.in_place = true;
        center.finish_check(Ok(Some(offer())), false);
        window.render_frame(cx);
        assert!(window.try_find("update-notes").is_some());
        assert_eq!(
            window.find("update-download").bounds().right(),
            check.right()
        );
        let cancel = Arc::new(AtomicBool::new(false));
        cx.global_mut::<Center>().activity = Activity::Downloading {
            bytes: 2,
            cancel: cancel.clone(),
        };
        window.render_frame(cx);
        assert_eq!(
            window.find("update-cancel").bounds().size.height,
            check.size.height
        );
        assert!(window.try_find("update-skip").is_none());
        window.click("update-cancel", cx);
        assert!(cancel.load(Ordering::Acquire));
        let state = cx.global_mut::<Center>();
        state.activity = Activity::Idle;
        let dir = tempfile::tempdir().unwrap();
        state.package = Some(Arc::new(Package {
            path: dir.path().join("test"),
            _directory: dir,
        }));
    });
    cx.simulate_resize(size(px(620.), px(480.)));
    cx.update(|window, cx| {
        window.render_frame(cx);
        let install = window.find("update-install").bounds();
        let history = window.find("update-history").bounds();
        assert!(
            install.right() <= px(620.) && install.left() > px(275.),
            "{install:?}"
        );
        assert!(
            history.right() <= install.left() || history.bottom() <= install.top(),
            "{history:?} {install:?}"
        );
        assert!(window.find("update-notes-toggle").bounds().top() >= install.bottom());
    });
}

#[gpui_kit::test]
fn release_notes_follow_the_interface_language(cx: &mut TestAppContext) {
    // Check the titles of the actual release files, which change each release.
    fn first_heading(notes: &str) -> &str {
        notes
            .lines()
            .map(|line| line.trim_start_matches('#').trim())
            .find(|line| !line.is_empty())
            .expect("release notes must not be empty")
    }
    let zh = first_heading(include_str!("../../../../../packaging/release-notes.md"));
    let en = first_heading(include_str!("../../../../../packaging/release-notes.en.md"));
    assert_ne!(zh, en);
    let previous = if crate::i18n::english() { "en" } else { "zh" };
    let _dir = setup(cx);
    let (_, cx) = cx.add_window_view(|window, cx| {
        let view = cx.new(|cx| {
            let mut app = KunTerminalApp::new(None, None, window, cx);
            app.current_tab = MainTab::Settings;
            app.settings_tab = SettingsTab::About;
            app
        });
        Root::new(view, window, cx)
    });
    cx.simulate_resize(size(px(1280.), px(1400.)));
    cx.run_until_parked();
    let painted = |window: &Window| {
        gpui_kit::base::test_support::texts(window)
            .into_iter()
            .map(|text| text.text().to_owned())
            .collect::<Vec<_>>()
            .join("\n")
    };

    cx.update(|_, cx| crate::i18n::set_language("zh", cx));
    cx.run_until_parked();
    cx.update(|window, cx| {
        window.render_frame(cx);
        let chinese = painted(window);
        assert!(chinese.contains(zh), "{chinese}");
        assert!(!chinese.contains(en), "{chinese}");
    });

    cx.update(|_, cx| crate::i18n::set_language("en", cx));
    cx.run_until_parked();
    cx.update(|window, cx| {
        window.render_frame(cx);
        let english = painted(window);
        assert!(english.contains(en), "{english}");
        assert!(!english.contains(zh), "{english}");

        cx.global_mut::<Center>().finish_check(Ok(Some(offer())), false);
        window.render_frame(cx);
        let offered_en = painted(window);
        assert!(
            offered_en.contains("Translated release notes"),
            "{offered_en}"
        );
        assert!(!offered_en.contains("新工具说明"), "{offered_en}");
    });

    cx.update(|_, cx| crate::i18n::set_language("zh", cx));
    cx.run_until_parked();
    cx.update(|window, cx| {
        window.render_frame(cx);
        let offered_zh = painted(window);
        assert!(offered_zh.contains("新工具说明"), "{offered_zh}");
        assert!(
            !offered_zh.contains("Translated release notes"),
            "{offered_zh}"
        );
    });
    cx.update(|_, cx| crate::i18n::set_language(previous, cx));
    cx.run_until_parked();
}
