#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod brand;
mod diagnostics;
mod feedback;
mod i18n;
mod persistence;
mod terminal_fonts;
mod terminal_view;
mod terminal_workspace;
mod theme;
mod update_install;
mod views;

use app::KunTerminalApp;
use gpui_kit::assets::AllAssets;
use gpui_kit::{
    App, Bounds, TitlebarOptions, WindowBounds, WindowOptions, point, prelude::*, px, size,
};

gpui_kit::actions!(kun_app, [Quit]);

fn main() {
    let mut args = std::env::args_os().skip(1);
    if args.next().is_some_and(|arg| arg == "--core-daemon") {
        let dir = args
            .next()
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| {
                kun_core::ConfigStore::default_store()
                    .config_dir()
                    .join("run")
            });
        diagnostics::install(dir.parent().unwrap_or(&dir), true);
        if let Err(err) = kun_core::daemon::serve(&dir) {
            diagnostics::record(diagnostics::Kind::ServiceError);
            diagnostics::finish();
            eprintln!("{err}");
            std::process::exit(1);
        }
        diagnostics::finish();
        return;
    }
    diagnostics::install(kun_core::ConfigStore::default_store().config_dir(), false);
    let desktop = persistence::DesktopRuntime::new();
    let application = gpui_kit::application().with_assets(AllAssets);
    application.on_reopen(|cx| {
        if cx.has_global::<persistence::DesktopRuntime>() && cx.windows().is_empty() {
            reopen_windows(cx);
        }
    });
    application.run(move |cx: &mut App| {
        cx.set_global(desktop);
        gpui_kit::init(cx);
        terminal_fonts::register(cx.text_system());
        cx.bind_keys(terminal_view::key_bindings());
        cx.on_action(|_: &Quit, cx| cx.quit());
        cx.on_app_quit(|cx| {
            let (backend, port_forwards) = {
                let runtime = cx.global_mut::<persistence::DesktopRuntime>();
                runtime.quitting = true;
                let _ = runtime.flush();
                (
                    (!runtime.backend.is_daemon()).then(|| runtime.backend.clone()),
                    runtime.port_forwards.clone(),
                )
            };
            port_forwards.stop_all();
            if let Some(backend) = backend {
                for session in backend.list_sessions() {
                    let _ = backend.close_session(&session.id);
                }
            }
            diagnostics::finish();
            std::future::ready(())
        })
        .detach();
        cx.bind_keys([gpui_kit::KeyBinding::new(
            if cfg!(target_os = "macos") { "cmd-q" } else { "ctrl-q" },
            Quit,
            None,
        )]);

        cx.on_window_closed(|cx, window| {
            let keep = cx.windows().is_empty();
            let in_process = !cx.global::<persistence::DesktopRuntime>().backend.is_daemon();
            cx.global_mut::<persistence::DesktopRuntime>()
                .closed(window, keep);
            if in_process {
                cx.defer(|cx| app::refresh_connected_profiles(cx));
            }
        })
        .detach();
        reopen_windows(cx);
        cx.activate(true);
    });
}

fn reopen_windows(cx: &mut App) {
    let saved = cx.global::<persistence::DesktopRuntime>().windows();
    if saved.is_empty() {
        open_terminal_window(None, cx);
    } else {
        for layout in saved {
            open_window(None, Some(layout), cx);
        }
    }
}

pub(crate) fn open_terminal_window(connection: Option<String>, cx: &mut App) {
    open_window(connection, None, cx);
}

fn open_window(
    connection: Option<String>,
    restore: Option<persistence::SavedWindow>,
    cx: &mut App,
) {
    let bounds = restore.as_ref().and_then(|saved| saved.bounds).map_or_else(
        || Bounds::centered(None, size(px(1280.0), px(820.0)), cx),
        |bounds| {
            Bounds::new(
                point(px(bounds.x), px(bounds.y)),
                size(px(bounds.width.max(620.0)), px(bounds.height.max(400.0))),
            )
        },
    );
    let options = if cfg!(target_os = "macos") {
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(TitlebarOptions {
                title: Some("KunTerminal".into()),
                appears_transparent: true,
                traffic_light_position: Some(point(px(14.0), px(12.0))),
            }),
            ..Default::default()
        }
    } else {
        // The in-window TitleBar draws the menu bar and window controls.
        let mut options = gpui_kit::component::TitleBar::window_options();
        options.window_bounds = Some(WindowBounds::Windowed(bounds));
        if let Some(titlebar) = options.titlebar.as_mut() {
            titlebar.title = Some("KunTerminal".into());
        }
        options
    };
    gpui_kit::open_window(options, cx, |window, cx| {
        let app = cx.new(|cx| KunTerminalApp::new(connection, restore, window, cx));
        // A failed window initialization must not release the previous bundle.
        window.on_next_frame(|_, _| {
            static READY: std::sync::Once = std::sync::Once::new();
            READY.call_once(update_install::ready);
        });
        app
    })
    .detach_and_log_err(cx);
}
