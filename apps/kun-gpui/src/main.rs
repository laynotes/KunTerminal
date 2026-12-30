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
#[cfg(target_os = "windows")]
mod tray;
mod update_install;
mod views;

use std::fs::{self, File, OpenOptions};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use app::KunTerminalApp;
use gpui_kit::assets::AllAssets;
use gpui_kit::{
    App, Bounds, QuitMode, TitlebarOptions, WindowBounds, WindowOptions, point, prelude::*, px,
    size,
};

gpui_kit::actions!(kun_app, [Quit, TrayOpenWindow]);

const UI_LOCK_FILE: &str = "ui.lock";
const UI_ACTIVATE_FILE: &str = "ui.activate";

fn main() {
    let mut args = std::env::args_os().skip(1);
    let mode = args.next();
    if mode.as_deref() == Some(std::ffi::OsStr::new("--mcp-stdio")) {
        // No UI activation, diagnostics, daemon token or saved profile access.
        let mut client_name: Option<String> = None;
        while let Some(arg) = args.next() {
            let text = arg.to_string_lossy();
            if matches!(text.as_ref(), "--client-name" | "--client" | "--name") {
                if let Some(val) = args.next() {
                    let s = val.to_string_lossy().trim().to_owned();
                    if !s.is_empty() {
                        client_name = Some(s);
                    }
                }
            } else if let Some(val) = text
                .strip_prefix("--client-name=")
                .or_else(|| text.strip_prefix("--client="))
                .or_else(|| text.strip_prefix("--name="))
            {
                let s = val.trim().to_owned();
                if !s.is_empty() {
                    client_name = Some(s);
                }
            }
        }
        if kun_core::mcp::serve_stdio_with_client(client_name).is_err() {
            std::process::exit(1);
        }
        return;
    }
    if mode.as_deref() == Some(std::ffi::OsStr::new("--core-daemon")) {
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
    let config_dir = kun_core::ConfigStore::default_store()
        .config_dir()
        .to_path_buf();
    diagnostics::install(&config_dir, false);
    let run_dir = config_dir.join("run");

    // Only one UI process runs per user profile. A second launch wakes the
    // resident instance instead of opening another UI over the same daemon.
    let _ui_lock = match acquire_ui_lock(&run_dir) {
        Ok(Some(lock)) => Some(lock),
        Ok(None) => return,
        Err(_) => None,
    };

    let desktop = persistence::DesktopRuntime::new();
    let resident = desktop.backend.is_daemon();
    let activate_path = run_dir.join(UI_ACTIVATE_FILE);
    let application = gpui_kit::application()
        .with_assets(AllAssets)
        // Resident mode must outlive its last window so the tray/Dock entry
        // can reopen it; in-process mode keeps the platform default (quit
        // when the last window closes on Windows/Linux, stay on macOS).
        .with_quit_mode(if resident {
            QuitMode::Explicit
        } else {
            QuitMode::Default
        });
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
        cx.on_action(KunTerminalApp::request_quit);
        cx.on_action(|_: &TrayOpenWindow, cx| show_main_window(cx));
        cx.on_app_quit(|cx| {
            app::mcp::stop(cx);
            let (backend, port_forwards, run_dir, daemon) = {
                let runtime = cx.global_mut::<persistence::DesktopRuntime>();
                runtime.quitting = true;
                let _ = runtime.flush();
                (
                    runtime.backend.clone(),
                    runtime.port_forwards.clone(),
                    runtime.config.config_dir().join("run"),
                    runtime.backend.is_daemon(),
                )
            };
            port_forwards.stop_all();
            if daemon {
                // Quitting closes every session. Stopping the daemon closes
                // all of its sessions; closing them individually is only a
                // fallback for older daemons that cannot be stopped remotely.
                if kun_core::daemon::DaemonBackend::shutdown(&run_dir).is_err() {
                    for session in backend.list_sessions() {
                        let _ = backend.close_session(&session.id);
                    }
                }
            } else {
                for session in backend.list_sessions() {
                    let _ = backend.close_session(&session.id);
                }
                // Stop any leftover daemon sharing this profile's run directory.
                let _ = kun_core::daemon::DaemonBackend::shutdown(&run_dir);
            }
            #[cfg(target_os = "windows")]
            tray::close(cx);
            diagnostics::finish();
            std::future::ready(())
        })
        .detach();
        cx.on_window_closed(|cx, window| {
            let keep = cx.windows().is_empty();
            let in_process = !cx
                .global::<persistence::DesktopRuntime>()
                .backend
                .is_daemon();
            #[cfg(not(target_os = "macos"))]
            let (run_dir, quitting) = {
                let runtime = cx.global::<persistence::DesktopRuntime>();
                (runtime.config.config_dir().join("run"), runtime.quitting)
            };
            cx.global_mut::<persistence::DesktopRuntime>()
                .closed(window, keep);
            if in_process {
                cx.defer(|cx| app::refresh_connected_profiles(cx));
            }
            #[cfg(not(target_os = "macos"))]
            if keep
                && !in_process
                && !quitting
                && !kun_core::daemon::DaemonBackend::status(&run_dir).running
            {
                // Exit instead of staying in the tray once the daemon has stopped.
                cx.defer(|cx| cx.quit());
            }
        })
        .detach();
        #[cfg(target_os = "windows")]
        if resident {
            tray::install(cx);
        }
        reopen_windows(cx);
        spawn_activation_watcher(cx, activate_path);
        cx.activate(true);
    });
}

fn acquire_ui_lock(run_dir: &Path) -> std::io::Result<Option<File>> {
    fs::create_dir_all(run_dir)?;
    let lock = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(run_dir.join(UI_LOCK_FILE))?;
    match lock.try_lock() {
        Ok(()) => {
            // A marker left by an earlier session must not wake this one.
            let _ = fs::remove_file(run_dir.join(UI_ACTIVATE_FILE));
            Ok(Some(lock))
        }
        Err(fs::TryLockError::WouldBlock) => {
            let stamp = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|elapsed| elapsed.as_nanos())
                .unwrap_or_default();
            let _ = fs::write(run_dir.join(UI_ACTIVATE_FILE), stamp.to_string());
            Ok(None)
        }
        Err(fs::TryLockError::Error(err)) => Err(err),
    }
}

fn spawn_activation_watcher(cx: &mut App, path: PathBuf) {
    cx.spawn(async move |cx| {
        let mut last = String::new();
        loop {
            cx.background_executor()
                .timer(Duration::from_millis(300))
                .await;
            let Ok(current) = fs::read_to_string(&path) else {
                continue;
            };
            if current.is_empty() || current == last {
                continue;
            }
            last = current;
            let _ = cx.update(|cx| show_main_window(cx));
        }
    })
    .detach();
}

/// Brings the existing windows forward, or restores the saved layout when
/// the app is resident without a window.
pub(crate) fn show_main_window(cx: &mut App) {
    let windows = cx.windows();
    if windows.is_empty() {
        reopen_windows(cx);
    } else {
        for handle in windows {
            let _ = handle.update(cx, |_, window, _| window.activate_window());
        }
    }
    cx.activate(true);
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

pub(crate) fn open_detached_pane_window(
    detached: terminal_workspace::DetachedPane,
    bounds: Option<persistence::SavedBounds>,
    cx: &mut App,
) {
    let bounds = bounds.map_or_else(
        || Bounds::centered(None, size(px(980.0), px(680.0)), cx),
        |bounds| {
            Bounds::new(
                point(px(bounds.x), px(bounds.y)),
                size(px(bounds.width.max(620.0)), px(bounds.height.max(400.0))),
            )
        },
    );
    let options = window_options(bounds);
    gpui_kit::open_window(options, cx, |window, cx| {
        cx.new(|cx| KunTerminalApp::new_detached(detached, window, cx))
    })
    .detach_and_log_err(cx);
}

fn window_options(bounds: Bounds<gpui_kit::Pixels>) -> WindowOptions {
    if cfg!(target_os = "macos") {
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
    }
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
    let options = window_options(bounds);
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn second_launch_signals_the_resident_instance() {
        let dir = tempfile::tempdir().unwrap();
        let activate = dir.path().join(UI_ACTIVATE_FILE);
        fs::write(&activate, "stale").unwrap();

        let first = acquire_ui_lock(dir.path())
            .unwrap()
            .expect("first instance acquires the lock");
        assert!(!activate.exists(), "stale wake-up marker is cleared");

        assert!(
            acquire_ui_lock(dir.path()).unwrap().is_none(),
            "a second launch must not acquire the lock"
        );
        assert!(!fs::read_to_string(&activate).unwrap().is_empty());

        drop(first);
        let third = acquire_ui_lock(dir.path()).unwrap();
        assert!(third.is_some(), "closing the lock releases the instance");
        assert!(!activate.exists());
    }
}
