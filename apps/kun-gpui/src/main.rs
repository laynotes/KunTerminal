#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod terminal_view;
mod terminal_workspace;
mod theme;
mod views;

use app::KunTerminalApp;
use gpui_kit::assets::AllAssets;
use gpui_kit::{
    App, Bounds, TitlebarOptions, WindowBounds, WindowOptions, point, prelude::*, px, size,
};

gpui_kit::actions!(kun_app, [Quit]);

fn main() {
    gpui_kit::application()
        .with_assets(AllAssets)
        .run(|cx: &mut App| {
            gpui_kit::init(cx);
            cx.bind_keys(terminal_view::key_bindings());
            cx.on_action(|_: &Quit, cx| cx.quit());
            cx.bind_keys([gpui_kit::KeyBinding::new("cmd-q", Quit, None)]);

            let bounds = Bounds::centered(None, size(px(1280.0), px(820.0)), cx);
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: Some(TitlebarOptions {
                    title: Some("KunTerminal".into()),
                    appears_transparent: true,
                    traffic_light_position: Some(point(px(14.0), px(12.0))),
                }),
                ..Default::default()
            };

            gpui_kit::open_window(options, cx, |window, cx| {
                cx.new(|cx| KunTerminalApp::new(window, cx))
            })
            .detach_and_log_err(cx);

            cx.activate(true);
        });
}
