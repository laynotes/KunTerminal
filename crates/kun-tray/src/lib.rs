//! Native system tray integration designed specifically for GPUI.
//!
//! Tray menus use [`gpui::MenuItem`] directly and dispatch ordinary GPUI
//! actions. Create icons with [`Icon::from_rgba`] or [`Icon::from_gpui`], then attach
//! them with [`TrayBuilder::icon`].
//!
//! Vendored from `gpui-tray` 0.3.0 (Apache-2.0) and adapted to depend on
//! upstream `gpui = "=0.3.0"`, the crate re-exported by `gpui-kit` 1.0.0.

#[cfg(not(feature = "gpui"))]
compile_error!("enable the `gpui` feature");

mod backend;
mod error;
mod icon;
mod menu;
mod tray;

pub use error::{Error, Result};
pub use icon::{BitmapIconBuilder, Icon};
#[cfg(target_os = "macos")]
pub use icon::{SymbolIconBuilder, SymbolScale, SymbolWeight};
pub use tray::{Tray, TrayBuilder};
