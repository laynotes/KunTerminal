use super::*;
use crate::app::MainTab;
use crate::persistence::DesktopRuntime;
use crate::views::settings::SettingsTab;
use gpui_kit::test::TestWindowExt;
use gpui_kit::{
    Bounds, Pixels, ScrollDelta, TestAppContext, VisualTestContext, base::Root, point, size,
};
use kun_core::ConfigStore;
use kun_proto::Connection;

fn open_ai_settings<'a>(
    cx: &'a mut TestAppContext,
    store: &ConfigStore,
    width: f32,
    height: f32,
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
    cx.simulate_resize(size(px(width), px(height)));
    cx.run_until_parked();
    (holder.unwrap(), cx)
}

fn draw(window: &mut Window, cx: &mut App) {
    window.render_frame(cx);
    window.simulate_next_frame(cx);
    window.render_frame(cx);
}

fn assert_inside(container: Bounds<Pixels>, inner: Bounds<Pixels>, label: &str) {
    assert!(
        inner.left() >= container.left() - px(0.5)
            && inner.right() <= container.right() + px(0.5)
            && inner.top() >= container.top() - px(0.5)
            && inner.bottom() <= container.bottom() + px(0.5),
        "{label}: {inner:?} outside {container:?}"
    );
}

fn assert_same_bounds(a: Bounds<Pixels>, b: Bounds<Pixels>, label: &str) {
    assert!(
        (a.left() - b.left()).abs() <= px(0.5)
            && (a.top() - b.top()).abs() <= px(0.5)
            && (a.right() - b.right()).abs() <= px(0.5)
            && (a.bottom() - b.bottom()).abs() <= px(0.5),
        "{label}: {a:?} != {b:?}"
    );
}

#[gpui_kit::test]
fn knowledge_header_buttons_stay_inside_left_card_in_zh_and_en(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let store = ConfigStore::at(dir.path().join("config.json"));
    let (_, cx) = open_ai_settings(cx, &store, 1050., 840.);

    for lang in ["zh", "en"] {
        cx.update(|window, cx| {
            crate::i18n::set_language(lang, cx);
            draw(window, cx);
            window.click("ai-settings-knowledge", cx);
            draw(window, cx);
        });
        for (w, h) in [(1050., 840.), (900., 600.)] {
            cx.simulate_resize(size(px(w), px(h)));
            cx.update(|window, cx| {
                draw(window, cx);
                let card = window.find("ai-assets-list-card").bounds();
                let import_btn = window.find("ai-import-md");
                let add_btn = window.find("ai-add-asset");
                assert!(import_btn.visible(), "{lang} {w}x{h}: import button hidden");
                assert!(add_btn.visible(), "{lang} {w}x{h}: add button hidden");
                assert_inside(card, import_btn.bounds(), &format!("{lang} {w}x{h} import"));
                assert_inside(card, add_btn.bounds(), &format!("{lang} {w}x{h} add"));
                assert!(
                    import_btn.bounds().right() <= add_btn.bounds().left() + px(0.5),
                    "{lang} {w}x{h}: buttons overlap ({:?} vs {:?})",
                    import_btn.bounds(),
                    add_btn.bounds()
                );
            });
        }
    }
    cx.update(|_, cx| {
        crate::i18n::set_language("zh", cx);
    });
}

#[gpui_kit::test]
fn host_memory_scrolls_only_left_list_and_matches_card_heights(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let store = ConfigStore::at(dir.path().join("config.json"));
    let (app, cx) = open_ai_settings(cx, &store, 1050., 700.);
    cx.update(|window, cx| {
        app.update(cx, |app, _| {
            app.config_info.state.connections = (0..24)
                .map(|i| Connection {
                    id: format!("conn-{i}"),
                    name: format!("Host-{i}"),
                    host: format!("10.0.0.{}", i + 1),
                    port: 22,
                    protocol: "ssh".into(),
                    ..Default::default()
                })
                .collect();
        });
        draw(window, cx);
        window.click("ai-settings-memory", cx);
        draw(window, cx);

        let tabs_before = window.find("ai-settings-tabs").bounds();
        let header_before = window.find("ai-assets-list-header").bounds();
        let list_card = window.find("ai-assets-list-card").bounds();
        let detail_before = window.find("ai-assets-detail-card").bounds();
        assert!(
            (list_card.top() - detail_before.top()).abs() <= px(1.0)
                && (list_card.bottom() - detail_before.bottom()).abs() <= px(1.0),
            "left/right cards height mismatch: {list_card:?} vs {detail_before:?}"
        );
        assert!(
            list_card.bottom() <= px(700.0) + px(0.5),
            "card overflows viewport: {list_card:?}"
        );

        let first_before = window.find("ai-mem-host-conn-0").bounds();
        window.scroll(
            "ai-mem-host-conn-0",
            ScrollDelta::Lines(point(0., -300.)),
            cx,
        );
        draw(window, cx);

        if let Some(first_after) = window.try_find("ai-mem-host-conn-0") {
            assert!(
                first_after.bounds().top() < first_before.top(),
                "host list did not scroll: {:?} vs {:?}",
                first_after.bounds(),
                first_before
            );
        }
        let last = window.find("ai-mem-host-conn-23");
        assert_inside(list_card, last.bounds(), "scrolled last host");
        assert_same_bounds(
            tabs_before,
            window.find("ai-settings-tabs").bounds(),
            "tabs moved",
        );
        assert_same_bounds(
            header_before,
            window.find("ai-assets-list-header").bounds(),
            "left header moved",
        );
        assert_same_bounds(
            detail_before,
            window.find("ai-assets-detail-card").bounds(),
            "detail card moved",
        );

        window.click("ai-mem-host-conn-23", cx);
        draw(window, cx);
        let detail_card = window.find("ai-assets-detail-card").bounds();
        assert_inside(
            detail_card,
            window.find("ai-assets-detail-header").bounds(),
            "detail header",
        );
        assert_inside(
            detail_card,
            window.find("ai-assets-detail-footer").bounds(),
            "detail footer",
        );
        assert_inside(
            detail_card,
            window.find("save-asset").bounds(),
            "save button",
        );
        assert_inside(
            detail_card,
            window.find("cancel-asset").bounds(),
            "cancel button",
        );
    });
}

#[gpui_kit::test]
fn skills_list_scrolls_independently_and_matches_card_heights(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let store = ConfigStore::at(dir.path().join("config.json"));
    let (app, cx) = open_ai_settings(cx, &store, 1050., 620.);
    cx.update(|window, cx| {
        app.update(cx, |app, _| {
            app.config_info.state.custom_ai_skills = (0..15)
                .map(|i| {
                    json!({
                        "id": format!("skill-{i}"),
                        "name": format!("Custom Skill {i}"),
                        "instructions": "echo ok",
                    })
                })
                .collect();
        });
        draw(window, cx);
        window.click("ai-settings-skills", cx);
        draw(window, cx);

        let tabs_before = window.find("ai-settings-tabs").bounds();
        let header_before = window.find("ai-assets-list-header").bounds();
        let list_card = window.find("ai-assets-list-card").bounds();
        let detail_before = window.find("ai-assets-detail-card").bounds();
        assert_inside(list_card, window.find("ai-add-asset").bounds(), "skill add");
        assert!(
            (list_card.top() - detail_before.top()).abs() <= px(1.0)
                && (list_card.bottom() - detail_before.bottom()).abs() <= px(1.0),
            "left/right cards height mismatch: {list_card:?} vs {detail_before:?}"
        );

        let first_id = SharedString::from(format!("ai-builtin-skill-{}", BUILTIN_SKILLS[0].id));
        let first_before = window.find(first_id.clone()).bounds();
        window.scroll(first_id.clone(), ScrollDelta::Lines(point(0., -300.)), cx);
        draw(window, cx);

        if let Some(first_after) = window.try_find(first_id) {
            assert!(
                first_after.bounds().top() < first_before.top(),
                "skills list did not scroll: {:?} vs {:?}",
                first_after.bounds(),
                first_before
            );
        }
        assert_inside(
            list_card,
            window.find("ai-entry-skill-14").bounds(),
            "last custom skill",
        );
        assert_same_bounds(
            tabs_before,
            window.find("ai-settings-tabs").bounds(),
            "tabs moved",
        );
        assert_same_bounds(
            header_before,
            window.find("ai-assets-list-header").bounds(),
            "left header moved",
        );
        assert_same_bounds(
            detail_before,
            window.find("ai-assets-detail-card").bounds(),
            "detail card moved",
        );
    });
}

#[gpui_kit::test]
fn channel_audit_scrolls_only_audit_list_keeping_policy_and_header_fixed(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let store = ConfigStore::at(dir.path().join("config.json"));
    let (app, cx) = open_ai_settings(cx, &store, 1050., 700.);
    cx.update(|window, cx| {
        app.update(cx, |app, _| {
            app.config_info.state.ai_audit_records = (0..30)
                .map(|i| {
                    json!({
                        "command": format!("echo check-{i}"),
                        "host": "prod-1",
                        "durationMs": 10 + i,
                        "createdAt": "2026-12-23T03:50:06Z",
                    })
                })
                .collect();
        });
        draw(window, cx);
        window.click("ai-settings-audit", cx);
        draw(window, cx);

        let tabs_before = window.find("ai-settings-tabs").bounds();
        let policy_before = window.find("ai-channel-policy-card").bounds();
        let audit_card = window.find("ai-audit-card").bounds();
        let audit_header_before = window.find("ai-audit-card-header").bounds();
        assert!(
            policy_before.bottom() <= px(700.0) + px(0.5),
            "policy card overflows viewport: {policy_before:?}"
        );
        assert!(
            audit_card.bottom() <= px(700.0) + px(0.5),
            "audit card overflows viewport: {audit_card:?}"
        );

        let row0_before = window.find("ai-audit-row-0").bounds();
        window.scroll("ai-audit-row-0", ScrollDelta::Lines(point(0., -300.)), cx);
        draw(window, cx);

        if let Some(row0_after) = window.try_find("ai-audit-row-0") {
            assert!(
                row0_after.bounds().top() < row0_before.top(),
                "audit list did not scroll: {:?} vs {:?}",
                row0_after.bounds(),
                row0_before
            );
        }
        assert_inside(
            audit_card,
            window.find("ai-audit-row-29").bounds(),
            "last audit row",
        );
        assert_same_bounds(
            tabs_before,
            window.find("ai-settings-tabs").bounds(),
            "tabs moved",
        );
        assert_same_bounds(
            policy_before,
            window.find("ai-channel-policy-card").bounds(),
            "policy card moved",
        );
        assert_same_bounds(
            audit_header_before,
            window.find("ai-audit-card-header").bounds(),
            "audit header moved",
        );
    });
}

#[gpui_kit::test]
fn provider_list_scrolls_inside_card_without_moving_tabs(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let store = ConfigStore::at(dir.path().join("config.json"));
    let providers: Vec<_> = (0..15)
        .map(|i| AiApiProvider {
            id: format!("p{i}"),
            name: format!("Provider {i}"),
            kind: "openai".into(),
            base_url: format!("https://api{i}.example.com/v1"),
            models: vec!["gpt-4o".into()],
            ..Default::default()
        })
        .collect();
    store
        .save_ai_provider(AIProviderSettings {
            mode: "openai".into(),
            active_provider_id: "p0".into(),
            openai_model: "gpt-4o".into(),
            providers,
            ..Default::default()
        })
        .unwrap();
    let (_, cx) = open_ai_settings(cx, &store, 1050., 620.);
    cx.update(|window, cx| {
        draw(window, cx);
        let tabs_before = window.find("ai-settings-tabs").bounds();
        let header_before = window.find("ai-provider-list-header").bounds();
        let card = window.find("ai-provider-card").bounds();
        let row0_before = window.find("ai-provider-row-p0").bounds();

        window.scroll(
            "ai-provider-row-p0",
            ScrollDelta::Lines(point(0., -300.)),
            cx,
        );
        draw(window, cx);

        if let Some(row0_after) = window.try_find("ai-provider-row-p0") {
            assert!(
                row0_after.bounds().top() < row0_before.top(),
                "provider list did not scroll: {:?} vs {:?}",
                row0_after.bounds(),
                row0_before
            );
        }
        assert_inside(
            card,
            window.find("ai-provider-row-p14").bounds(),
            "last provider row",
        );
        assert_same_bounds(
            tabs_before,
            window.find("ai-settings-tabs").bounds(),
            "tabs moved",
        );
        assert_same_bounds(
            header_before,
            window.find("ai-provider-list-header").bounds(),
            "provider header moved",
        );
    });
}
