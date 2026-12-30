use super::*;
use crate::app::{MainTab, SettingsTab, ai_settings::AiProviders};
use crate::views::confirm::ConfirmTestExt;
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
    assert_eq!(
        state.next_delay(0, FIRST_CHECK_DELAY),
        Some(Duration::from_secs(60))
    );
    assert!(!state.prefs.auto_download);
    assert!(!state.finish_check(Ok(Some(offer())), false));
    assert!(state.offer.is_some());
    state.skip();
    let mut state = Center::new(dir.path());
    assert_eq!(state.prefs.skipped.as_deref(), Some("2.1.0"));
    let at = state.prefs.last_check;
    assert_eq!(
        state.next_delay(at, Duration::from_secs(CHECK_INTERVAL)),
        Some(Duration::from_secs(7200))
    );
    assert!(!state.finish_check(Ok(Some(offer())), false));
    assert!(state.offer.is_none());
    state.configure(|prefs| prefs.auto_download = true);
    assert!(state.finish_check(Ok(Some(offer())), true));
    assert!(state.offer.is_some());
    assert!(state.prefs.skipped.is_none());
    state.configure(|prefs| prefs.auto_check = false);
    assert!(
        !Center::new(dir.path())
            .prefs
            .daily_delay(at + 2 * CHECK_INTERVAL)
            .is_zero()
    );
    assert!(!dir.path().join("config.json").exists());
}

#[test]
fn daily_checks_resume_at_the_original_deadline_across_restarts() {
    let dir = tempfile::tempdir().unwrap();
    let mut state = Center::new(dir.path());
    assert!(state.configure(|prefs| prefs.auto_check = false));
    assert!(state.prefs.daily_delay(now()).is_zero());
    assert!(!state.finish_check(Ok(None), true));
    let saved = state.prefs.last_check;
    let mut reopened = Center::new(dir.path());
    assert!(!reopened.prefs.auto_check);
    assert_eq!(
        reopened.prefs.daily_delay(saved + 86_399),
        Duration::from_secs(1)
    );
    assert!(reopened.prefs.daily_delay(saved + 86_400).is_zero());
    assert!(reopened.prefs.daily_delay(saved + 3 * 86_400).is_zero());
    assert!(reopened.prefs.daily_delay(saved - 1).is_zero());
    assert!(!reopened.finish_check(Err("offline".into()), false));
    let failed = Center::new(dir.path());
    assert_eq!(failed.prefs.last_check, saved);
    let attempt = failed.prefs.last_auto_failure;
    assert!(attempt >= saved);
    assert_eq!(
        failed.prefs.daily_delay(attempt),
        Duration::from_secs(86_400)
    );
    assert!(!reopened.finish_check(Ok(Some(offer())), false));
    assert_eq!(reopened.prefs.last_auto_failure, 0);
    reopened.configure(|prefs| prefs.auto_download = true);
    assert!(reopened.finish_check(Ok(Some(offer())), false));
}

#[test]
fn daily_check_failure_after_clock_rollback_does_not_retry_in_a_loop() {
    let dir = tempfile::tempdir().unwrap();
    let mut state = Center::new(dir.path());
    let future = now() + 7 * DAILY_INTERVAL;
    state.prefs.auto_check = false;
    state.prefs.last_check = future;
    assert!(state.prefs.daily_delay(now()).is_zero());
    assert!(!state.finish_check(Err("offline".into()), false));
    let mut restarted = Center::new(dir.path());
    let attempt = restarted.prefs.last_auto_failure;
    assert!(attempt != 0 && attempt < future);
    assert_eq!(restarted.prefs.last_check, future);
    assert_eq!(
        restarted.prefs.daily_delay(attempt + DAILY_INTERVAL - 1),
        Duration::from_secs(1)
    );
    assert!(
        restarted
            .prefs
            .daily_delay(attempt + DAILY_INTERVAL)
            .is_zero()
    );
    assert!(!restarted.finish_check(Ok(None), false));
    let prefs = &Center::new(dir.path()).prefs;
    assert_eq!(prefs.last_auto_failure, 0);
    assert!(prefs.last_check >= attempt && prefs.last_check < future);
    assert_eq!(
        prefs.daily_delay(prefs.last_check),
        Duration::from_secs(DAILY_INTERVAL)
    );
}

#[gpui_kit::test]
fn daily_check_waits_for_a_window_and_skips_concurrent_requests(cx: &mut TestAppContext) {
    let dir = setup(cx);
    let mut state = Center::new(dir.path());
    state.prefs.auto_check = false;
    assert_eq!(state.next_delay(now(), FIRST_CHECK_DELAY), None);
    let (_, cx) = cx.add_window_view(|window, cx| {
        let app = cx.new(|cx| {
            let mut view = KunTerminalApp::new(None, None, window, cx);
            view.current_tab = MainTab::Connections;
            view
        });
        state.windows.push(app.downgrade());
        Root::new(app, window, cx)
    });
    cx.update(|_, _| {
        assert_eq!(
            state.next_delay(now(), FIRST_CHECK_DELAY),
            Some(Duration::ZERO)
        );
        state.activity = Activity::Checking;
        assert_eq!(
            state.next_delay(now(), FIRST_CHECK_DELAY),
            Some(FIRST_CHECK_DELAY)
        );
        state.activity = Activity::Idle;
        state.prefs.last_check = 7;
        assert_eq!(
            state.next_delay(100, FIRST_CHECK_DELAY),
            Some(Duration::from_secs(86_307))
        );
        state.prefs.auto_check = true;
        assert_eq!(
            state.next_delay(100, FIRST_CHECK_DELAY),
            Some(FIRST_CHECK_DELAY)
        );
    });
}

fn active_ids(state: &Center) -> Vec<String> {
    state
        .active_sources()
        .iter()
        .map(|source| source.map_or("github", |m| m.id.as_ref()).to_owned())
        .collect()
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
    assert!(prefs.move_source(1, 1));
    assert_eq!(
        prefs.mirror_order,
        ["github", "gh-proxy-org", "gh-proxy-com"],
        "saved order persists as stable ids and keeps untouched mirrors"
    );
    assert!(!prefs.move_source(0, -1));
    assert!(!prefs.move_source(2, 1));
    assert!(!prefs.move_source(9, 1));

    let dir = tempfile::tempdir().unwrap();
    let mut state = Center::new(dir.path());
    assert!(state.configure(|p| p.use_mirrors = Some(true)));
    assert!(state.configure(|p| p.mirror_order = vec!["gh-proxy-org".into()]));
    let mut reloaded = Center::new(dir.path());
    assert_eq!(reloaded.prefs.use_mirrors, Some(true));
    assert_eq!(
        active_ids(&reloaded),
        ["github", "gh-proxy-org", "gh-proxy-com"],
        "legacy mirror-only orders keep GitHub first"
    );
    reloaded.configure(|p| p.use_mirrors = Some(false));
    assert_eq!(active_ids(&reloaded), ["github"]);
}

#[test]
fn cancelled_download_is_not_an_installable_package() {
    let dir = tempfile::tempdir().unwrap();
    let mut state = Center::new(dir.path());
    let cancelled = Arc::new(AtomicBool::new(false));
    state.activity = Activity::Downloading {
        progress: DownloadProgress {
            source: "GitHub".into(),
            bytes: 0,
            attempt: 1,
        },
        cancel: cancelled.clone(),
    };
    state.cancel();
    assert!(cancelled.load(Ordering::Acquire));
    // A successful worker result may already be queued when the user cancels.
    let package = tempfile::tempdir().unwrap();
    state.finish_download(
        Ok(Package {
            path: package.path().join("test"),
            _directory: package,
        }),
        DownloadResume::default(),
    );
    assert!(!state.busy());
    assert!(state.package.is_none());
    assert!(state.problem.is_none());
    assert!(state.resume.is_empty());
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
        cx.global_mut::<Center>()
            .finish_check(Ok(Some(offer())), false);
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
        assert_eq!(
            app.read(cx).update_popup_dismissed.as_deref(),
            Some("2.1.0")
        );
        assert!(
            has_badge(cx),
            "the settings badge stays until skipped or installed"
        );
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
        cx.global_mut::<Center>()
            .configure(|p| p.use_mirrors = Some(true));
        window.render_frame(cx);
        assert!(window.try_find("update-use-mirrors").is_some());
        assert!(window.try_find("update-mirror-down-gh-proxy-com").is_some());
        assert!(window.try_find("update-mirrors-reset").is_none());
        let center = cx.global_mut::<Center>();
        center.probes.insert(
            "github".into(),
            Probe::Finished(Err("连接 GitHub 超时，请检查网络或代理。".into())),
        );
        center.probes.insert(
            "gh-proxy-com".into(),
            Probe::Finished(Ok(Duration::from_millis(1186))),
        );
        window.render_frame(cx);
        let mut right_edges = Vec::new();
        for id in ["github", "gh-proxy-com"] {
            let name = window.find(format!("update-mirror-name-{id}")).bounds();
            let status = window.find(format!("update-mirror-status-{id}")).bounds();
            let up = window.find(format!("update-mirror-up-{id}")).bounds();
            assert!(name.right() < status.left() && status.right() <= up.left());
            assert!((name.center().y - status.center().y).abs() <= px(1.));
            assert!((up.center().y - status.center().y).abs() <= px(1.));
            assert!(up.left() - status.right() < px(18.));
            right_edges.push(status.right());
        }
        assert_eq!(right_edges[0], right_edges[1]);

        window.click("update-mirror-up-gh-proxy-com", cx);
        window.render_frame(cx);
        let promoted = ["gh-proxy-com", "github", "gh-proxy-org"];
        assert_eq!(active_ids(cx.global::<Center>()), promoted);
        assert_eq!(active_ids(&Center::new(dir.path())), promoted);
        assert!(
            window
                .find("update-mirror-name-gh-proxy-com")
                .bounds()
                .top()
                < window.find("update-mirror-name-github").bounds().top()
        );
        assert!(window.try_find("update-mirrors-reset").is_some());
        assert!(window.try_find("update-mirror-delete-github").is_none());

        window.click("update-use-mirrors", cx);
        window.render_frame(cx);
        assert_eq!(cx.global::<Center>().prefs.use_mirrors, Some(false));
        assert!(window.try_find("update-mirror-up-gh-proxy-com").is_none());
        assert_eq!(active_ids(&Center::new(dir.path())), ["github"]);
        window.click("update-use-mirrors", cx);
        window.render_frame(cx);
        assert_eq!(active_ids(cx.global::<Center>()), promoted);

        window.click("update-mirror-down-github", cx);
        window.render_frame(cx);
        assert_eq!(
            active_ids(cx.global::<Center>()),
            ["gh-proxy-com", "gh-proxy-org", "github"]
        );
        window.click("update-mirror-up-github", cx);
        window.render_frame(cx);
        assert_eq!(active_ids(cx.global::<Center>()), promoted);
        window.click("update-mirrors-reset", cx);
        window.render_frame(cx);
        assert!(cx.global::<Center>().prefs.mirror_order.is_empty());
        assert!(window.try_find("update-mirrors-reset").is_none());
        assert_eq!(
            active_ids(&Center::new(dir.path())),
            ["github", "gh-proxy-com", "gh-proxy-org"]
        );
    });
}

#[gpui_kit::test]
fn install_rechecks_other_windows_and_never_quits_on_cancel(cx: &mut TestAppContext) {
    let _dir = setup(cx);
    let cx = crate::views::confirm::test_window(cx);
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
    assert!(cx.has_confirm_dialog());
    cx.update(|window, _| {
        assert_eq!(window.find("cancel").label(), Some(t("稍后安装", "Later")));
        assert_eq!(window.find("ok").label(), Some(t("继续安装", "Continue")));
    });
    cx.answer_confirm(false);
    cx.run_until_parked();
    cx.update(|window, cx| {
        assert!(cx.global::<Center>().package.is_some());
        assert!(!cx.global::<Center>().busy());
        Center::request_install(window, cx);
        b.update(cx, |app, _| app.ide.busy = true);
    });
    cx.answer_confirm(true);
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
            progress: DownloadProgress {
                source: "GitHub".into(),
                bytes: 2,
                attempt: 1,
            },
            cancel: cancel.clone(),
        };
        window.render_frame(cx);
        assert_eq!(
            window.find("update-status").label(),
            Some("GitHub · 50% · 0.0 / 0.0 MB")
        );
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
fn download_progress_omits_retry_count_in_settings_and_popup(cx: &mut TestAppContext) {
    let previous = if crate::i18n::english() { "en" } else { "zh" };
    let _dir = setup(cx);
    let mut holder = None;
    let (_, cx) = cx.add_window_view(|window, cx| {
        let app = cx.new(|cx| {
            let mut app = KunTerminalApp::new(None, None, window, cx);
            app.current_tab = MainTab::Settings;
            app.settings_tab = SettingsTab::About;
            app
        });
        holder = Some(app.clone());
        Root::new(app, window, cx)
    });
    let app = holder.unwrap();
    cx.simulate_resize(size(px(620.), px(480.)));
    cx.update(|_, cx| {
        let mut release = offer();
        release.size = 24 * 1_048_576;
        let center = cx.global_mut::<Center>();
        center.finish_check(Ok(Some(release)), false);
        center.activity = Activity::Downloading {
            progress: DownloadProgress {
                source: "gh-proxy.com".into(),
                bytes: 8 * 1_048_576,
                attempt: 2,
            },
            cancel: Arc::new(AtomicBool::new(false)),
        };
    });
    for (tab, id) in [
        (MainTab::Settings, "update-status"),
        (MainTab::Connections, "update-popup-detail"),
    ] {
        cx.update(|_, cx| app.update(cx, |app, _| app.current_tab = tab));
        for language in ["en", "zh"] {
            cx.update(|_, cx| crate::i18n::set_language(language, cx));
            cx.run_until_parked();
            cx.update(|window, cx| {
                window.render_frame(cx);
                let detail = window.find(id);
                assert_eq!(detail.label(), Some("gh-proxy.com · 33% · 8.0 / 24.0 MB"));
                assert!(detail.bounds().right() <= window.viewport_size().width);
            });
        }
    }
    cx.update(|_, cx| crate::i18n::set_language(previous, cx));
}

#[gpui_kit::test]
fn update_failure_follows_language_in_settings_and_popup(cx: &mut TestAppContext) {
    const ZH: &str = "更新下载中断，请稍后重试。（已尝试 3 个加速镜像）";
    const EN: &str = "Update download interrupted. Please try again later. (Tried 3 mirrors)";
    let previous = if crate::i18n::english() { "en" } else { "zh" };
    let _dir = setup(cx);
    let mut holder = None;
    let (_, cx) = cx.add_window_view(|window, cx| {
        let app = cx.new(|cx| {
            let mut app = KunTerminalApp::new(None, None, window, cx);
            app.current_tab = MainTab::Settings;
            app.settings_tab = SettingsTab::About;
            app
        });
        holder = Some(app.clone());
        Root::new(app, window, cx)
    });
    let app = holder.unwrap();
    cx.simulate_resize(size(px(1100.), px(780.)));
    cx.update(|_, cx| {
        let center = cx.global_mut::<Center>();
        center.finish_check(Ok(Some(offer())), false);
        center.problem = Some(ZH.into());
    });
    for (tab, id) in [
        (MainTab::Settings, "update-status"),
        (MainTab::Connections, "update-popup-detail"),
    ] {
        cx.update(|_, cx| app.update(cx, |app, _| app.current_tab = tab));
        for (language, expected) in [("en", EN), ("zh", ZH)] {
            cx.update(|_, cx| crate::i18n::set_language(language, cx));
            cx.run_until_parked();
            cx.update(|window, cx| {
                window.render_frame(cx);
                assert_eq!(window.find(id).label(), Some(expected));
                assert_eq!(cx.global::<Center>().problem.as_deref(), Some(ZH));
            });
        }
    }
    cx.update(|_, cx| crate::i18n::set_language(previous, cx));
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

        cx.global_mut::<Center>()
            .finish_check(Ok(Some(offer())), false);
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

#[test]
fn removed_mirrors_stay_removed_across_reset_restart_and_late_results() {
    let dir = tempfile::tempdir().unwrap();
    let mut state = Center::new(dir.path());
    state.configure(|p| p.use_mirrors = Some(true));
    assert!(!state.remove_mirror("github"));
    state
        .save_mirror(None, "https://MyMirror.example.org:443/update/")
        .unwrap();
    let first = "custom:https://mymirror.example.org/update";
    assert!(
        state
            .save_mirror(None, "https://mymirror.example.org/update")
            .is_err()
    );
    assert!(state.save_mirror(None, "https://github.com").is_err());
    assert!(state.save_mirror(None, "http://example.org").is_err());
    assert!(state.configure(|p| {
        assert!(p.move_source(3, -1));
    }));
    assert_eq!(active_ids(&state)[2], first);
    state.probes.insert(first.into(), Probe::Running(1));
    state
        .save_mirror(Some(first), "https://new.example.net")
        .unwrap();
    let replacement = "custom:https://new.example.net";
    assert_eq!(active_ids(&state)[2], replacement);
    state.finish_probe(first, 1, Ok(Duration::from_millis(150)));
    assert!(!state.probes.contains_key(first));
    for builtin in update::mirrors::builtin() {
        assert!(state.remove_mirror(&builtin.id));
    }
    state.configure(|p| p.mirror_order.clear());
    let mut state = Center::new(dir.path());
    assert_eq!(active_ids(&state), ["github", replacement]);
    state.probes.insert(replacement.into(), Probe::Running(2));
    assert!(state.remove_mirror(replacement));
    assert_eq!(active_ids(&Center::new(dir.path())), ["github"]);
    state.save_mirror(None, "https://new.example.net").unwrap();
    state.probes.insert(replacement.into(), Probe::Running(3));
    state.finish_probe(replacement, 2, Err("late".into()));
    assert!(matches!(state.probes[replacement], Probe::Running(3)));
    state.configure(|p| p.removed_mirrors.clear());
    let state = Center::new(dir.path());
    let ids = active_ids(&state);
    assert_eq!(ids.len(), update::mirrors::builtin().len() + 2);
    assert_eq!(ids.last().unwrap(), replacement);
}

#[gpui_kit::test]
fn source_list_allows_custom_first_but_only_mirrors_can_be_removed(cx: &mut TestAppContext) {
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
    cx.simulate_resize(size(px(1200.), px(1800.)));
    cx.run_until_parked();
    cx.update(|window, cx| {
        cx.global_mut::<Center>()
            .configure(|p| p.use_mirrors = Some(true));
        window.render_frame(cx);
        assert!(
            window.find("update-mirror-name-github").bounds().top()
                < window
                    .find("update-mirror-name-gh-proxy-com")
                    .bounds()
                    .top()
        );
        assert!(window.try_find("update-mirror-delete-github").is_none());
        assert!(window.try_find("update-mirror-down-github").is_some());
        assert!(window.try_find("update-mirror-test-github").is_some());
        assert!(window.try_find("update-mirrors-test-all").is_some());
        assert_eq!(
            active_ids(cx.global::<Center>()),
            ["github", "gh-proxy-com", "gh-proxy-org"]
        );
        window.click("update-mirror-delete-gh-proxy-org", cx);
        window.render_frame(cx);
        assert!(window.try_find("update-mirror-test-gh-proxy-org").is_none());
        assert_eq!(
            active_ids(&Center::new(dir.path())),
            ["github", "gh-proxy-com"]
        );
        window.click("update-mirror-add", cx);
        window.render_frame(cx);
        window.input("https://mirror.example.org/", cx);
        window.click("update-mirror-save", cx);
        window.render_frame(cx);
        assert!(
            window
                .try_find("update-mirror-test-custom:https://mirror.example.org")
                .is_some()
        );
        for _ in 0..2 {
            window.click("update-mirror-up-custom:https://mirror.example.org", cx);
            window.render_frame(cx);
        }
        assert_eq!(
            active_ids(&Center::new(dir.path())),
            [
                "custom:https://mirror.example.org",
                "github",
                "gh-proxy-com"
            ]
        );
        window.click("update-mirror-edit-custom:https://mirror.example.org", cx);
        window.render_frame(cx);
        assert!(window.try_find("update-mirror-test-draft").is_some());
        window.input("https://new.example.org", cx);
        window.press("enter", cx);
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("update-mirror-error").is_none());
        let custom = "custom:https://new.example.org";
        assert_eq!(
            active_ids(&Center::new(dir.path())),
            [custom, "github", "gh-proxy-com"]
        );
        window.click("update-mirrors-reset", cx);
        window.render_frame(cx);
        assert_eq!(
            active_ids(&Center::new(dir.path())),
            ["github", "gh-proxy-com", custom]
        );
        window.click("update-mirror-delete-custom:https://new.example.org", cx);
        window.render_frame(cx);
        assert!(cx.global::<Center>().prefs.custom_mirrors.is_empty());
        window.click("update-mirrors-restore", cx);
        window.render_frame(cx);
        assert!(window.try_find("update-mirror-test-gh-proxy-org").is_some());
        assert_eq!(
            active_ids(cx.global::<Center>()),
            ["github", "gh-proxy-com", "gh-proxy-org"]
        );
        window.click("update-use-mirrors", cx);
        window.render_frame(cx);
        assert!(window.try_find("update-mirror-test-github").is_some());
        assert!(window.try_find("update-mirror-test-gh-proxy-org").is_none());
    });
}

#[gpui_kit::test]
fn source_probe_results_and_validation_follow_the_ui_language(cx: &mut TestAppContext) {
    let previous = if crate::i18n::english() { "en" } else { "zh" };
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
    cx.simulate_resize(size(px(680.), px(2000.)));
    cx.run_until_parked();
    cx.update(|window, cx| {
        let center = cx.global_mut::<Center>();
        center.configure(|p| p.use_mirrors = Some(true));
        center
            .save_mirror(None, "https://proxy.example.net/assets")
            .unwrap();
        center.probes.insert(
            "custom:https://proxy.example.net/assets".into(),
            Probe::Running(1),
        );
        center.finish_probe(
            "custom:https://proxy.example.net/assets",
            1,
            Ok(Duration::from_millis(2345)),
        );
        center
            .probes
            .insert("gh-proxy-org".into(), Probe::Running(2));
        center.finish_probe(
            "gh-proxy-org",
            2,
            Err("连接 GitHub 超时，请检查网络或代理。".into()),
        );
        window.render_frame(cx);
        window.click("update-notes-toggle", cx);
        window.render_frame(cx);
        window.click("update-mirror-add", cx);
        window.render_frame(cx);
        window.input("http://proxy.example.net", cx);
        window.click("update-mirror-test-draft", cx);
    });
    for (language, failure, invalid) in [
        (
            "en",
            "The connection to gh-proxy.org timed out. Check your network or proxy.",
            "Enter an HTTPS mirror URL without credentials, query parameters or fragments.",
        ),
        (
            "zh",
            "连接 gh-proxy.org 超时，请检查网络或代理。",
            "请输入有效的 HTTPS 镜像地址，不含账号、参数或片段。",
        ),
    ] {
        cx.update(|_, cx| crate::i18n::set_language(language, cx));
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.render_frame(cx);
            assert_eq!(window.find("update-mirror-error").label(), Some(invalid));
            assert_eq!(
                window.find("update-mirror-status-gh-proxy-org").label(),
                Some(failure)
            );
            assert_eq!(
                window
                    .find("update-mirror-status-custom:https://proxy.example.net/assets")
                    .label(),
                Some("2345 ms")
            );
            let test = window.find("update-mirror-test-custom:https://proxy.example.net/assets");
            assert!(test.bounds().right() <= window.viewport_size().width);
            let state = cx.global::<Center>();
            assert_eq!(
                state.prefs.custom_mirrors,
                ["https://proxy.example.net/assets"]
            );
            assert_eq!(state.prefs, Center::new(dir.path()).prefs);
            assert_eq!(state.probes.len(), 2);
            assert!(state.problem.is_none());
            assert!(!state.busy());
        });
    }
    cx.update(|window, cx| window.input("/changed", cx));
    cx.run_until_parked();
    cx.update(|window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("update-mirror-error").is_none());
        window.click("update-mirror-save", cx);
        window.render_frame(cx);
        assert!(window.try_find("update-mirror-error").is_some());
        window.press("escape", cx);
        window.render_frame(cx);
        assert!(window.try_find("update-mirror-save").is_none());
        assert!(window.try_find("update-mirror-test-draft").is_none());
        assert_eq!(Center::new(dir.path()).prefs.custom_mirrors.len(), 1);
        crate::i18n::set_language(previous, cx);
    });
}
