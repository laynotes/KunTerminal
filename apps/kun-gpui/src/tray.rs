#![cfg(target_os = "windows")]

use std::cell::RefCell;

use gpui_kit::{App, Global, Image, ImageFormat, MenuItem};
use kun_tray::{Icon, Tray};

use crate::{Quit, TrayOpenWindow};

/// Keeps the native tray handle alive for the lifetime of the UI process.
struct TrayState(RefCell<Option<Tray>>);

impl Global for TrayState {}

// Tightly cropped 32px artwork: the app icon's 10% transparent margin made
// the tray glyph look ~20% smaller than neighboring icons once Windows
// scaled it into a 16px (SM_CXSMICON) tray slot. This copy keeps 1px margin.
const TRAY_ICON_PNG: &[u8] = include_bytes!("../assets/tray-icon.png");

pub(crate) fn install(cx: &mut App) {
    let image = Image::from_bytes(ImageFormat::Png, TRAY_ICON_PNG.to_vec());
    let icon = match Icon::from_gpui(&image, cx).build() {
        Ok(icon) => icon,
        Err(err) => {
            eprintln!("KunTerminal: failed to build tray icon: {err}");
            return;
        }
    };
    let tray = Tray::builder()
        .icon(icon)
        .tooltip("KunTerminal")
        .on_activate_with(|_token, cx| crate::show_main_window(cx))
        .menu(|_cx| {
            vec![
                MenuItem::action(crate::i18n::tr("窗口").to_owned(), TrayOpenWindow),
                MenuItem::separator(),
                MenuItem::action(crate::i18n::tr("退出").to_owned(), Quit),
            ]
        })
        .build(cx);
    match tray {
        Ok(tray) => cx.set_global(TrayState(RefCell::new(Some(tray)))),
        Err(err) => eprintln!("KunTerminal: failed to install tray icon: {err}"),
    }
}

pub(crate) fn close(cx: &mut App) {
    let Some(state) = cx.try_global::<TrayState>() else {
        return;
    };
    let tray = state.0.borrow_mut().take();
    if let Some(tray) = tray {
        let _ = tray.close(cx);
    }
}
