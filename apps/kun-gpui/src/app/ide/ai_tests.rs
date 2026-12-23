use super::*;
use crate::app::{MainTab, ai_settings::AiProviders};
use crate::persistence::DesktopRuntime;
use gpui_kit::{TestAppContext, base::Root, point, px, size, test::TestWindowExt};
use kun_core::ConfigStore;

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
