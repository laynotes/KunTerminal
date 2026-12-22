//! In-window title-bar menu bar for Windows and Linux.
//!
//! gpui-component's `AppMenuBar` paints disabled items with the theme's
//! `muted_foreground`, which in the app's palettes is almost the same colour
//! as enabled items, so unavailable commands do not read as disabled. This bar
//! keeps the same interaction model (click to open, hover to switch, focus
//! returns to whatever was focused before) but renders each command itself so
//! disabled entries fade the way native macOS menus do.

use gpui_kit::base::actions::{Cancel, SelectLeft, SelectRight};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};
use gpui_kit::component::{ActiveTheme as _, Selectable as _, Sizable as _};
use gpui_kit::{
    Anchor, AnyElement, App, AppContext as _, ClickEvent, Context, DismissEvent, Entity,
    FocusHandle, Focusable as _, KeyBinding, MouseButton, Render, Role, SharedString, Subscription,
    Window, anchored, deferred, div, prelude::*, px,
};

use super::actions::{MenuEntry, MenuSpec};

const CONTEXT: &str = "AppMenuBar";

/// Opacity applied to the label of a disabled menu item. Close to the faded
/// grey macOS uses for commands that cannot run on the current page.
pub(crate) const DISABLED_LABEL_OPACITY: f32 = 0.38;

fn label_color(foreground: gpui_kit::Hsla, disabled: bool) -> gpui_kit::Hsla {
    if disabled {
        foreground.opacity(DISABLED_LABEL_OPACITY)
    } else {
        foreground
    }
}

pub(crate) fn init(cx: &mut App) {
    struct KeysBound;
    impl gpui_kit::Global for KeysBound {}
    if cx.has_global::<KeysBound>() {
        return;
    }
    cx.set_global(KeysBound);
    cx.bind_keys([
        KeyBinding::new("escape", Cancel, Some(CONTEXT)),
        KeyBinding::new("left", SelectLeft, Some(CONTEXT)),
        KeyBinding::new("right", SelectRight, Some(CONTEXT)),
    ]);
}

pub(crate) struct AppMenuBar {
    menus: Vec<MenuSpec>,
    selected_index: Option<usize>,
    action_context: Option<FocusHandle>,
    /// The open popup and the menu index it was built for.
    popup: Option<(usize, Entity<PopupMenu>)>,
    popup_subscription: Option<Subscription>,
}

impl AppMenuBar {
    pub(crate) fn new(cx: &mut App) -> Entity<Self> {
        cx.new(|_| Self {
            menus: Vec::new(),
            selected_index: None,
            action_context: None,
            popup: None,
            popup_subscription: None,
        })
    }

    /// Replaces the menus shown by the bar. An open popup keeps its selection;
    /// when the action it ran reloads the menus, the popup's own dismiss closes
    /// it right after the action returns.
    pub(crate) fn set_menus(&mut self, menus: Vec<MenuSpec>, cx: &mut Context<Self>) {
        self.menus = menus;
        cx.notify();
    }

    fn selected_index(&self) -> Option<usize> {
        self.selected_index
    }

    fn set_selected_index(
        &mut self,
        ix: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.selected_index.is_none() && ix.is_some() {
            self.action_context = window.focused(cx);
        } else if ix.is_none() {
            self.popup_subscription.take();
            self.popup.take();
            if let Some(handle) = self.action_context.take() {
                handle.focus(window, cx);
            }
        }

        self.selected_index = ix;
        cx.notify();
    }

    fn toggle(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let new_ix = if self.selected_index == Some(ix) {
            None
        } else {
            Some(ix)
        };
        self.set_selected_index(new_ix, window, cx);
    }

    fn on_move_left(&mut self, _: &SelectLeft, window: &mut Window, cx: &mut Context<Self>) {
        let Some(selected) = self.selected_index else {
            return;
        };
        if self.menus.is_empty() {
            return;
        }
        let new_ix = if selected == 0 {
            self.menus.len() - 1
        } else {
            selected - 1
        };
        self.set_selected_index(Some(new_ix), window, cx);
    }

    fn on_move_right(&mut self, _: &SelectRight, window: &mut Window, cx: &mut Context<Self>) {
        let Some(selected) = self.selected_index else {
            return;
        };
        if self.menus.is_empty() {
            return;
        }
        let new_ix = if selected + 1 >= self.menus.len() {
            0
        } else {
            selected + 1
        };
        self.set_selected_index(Some(new_ix), window, cx);
    }

    fn on_cancel(&mut self, _: &Cancel, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_index.is_some() {
            self.set_selected_index(None, window, cx);
        }
    }

    fn on_menu_hover(
        &mut self,
        ix: usize,
        hovered: &bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !*hovered || self.selected_index.is_none() || self.selected_index == Some(ix) {
            return;
        }
        self.set_selected_index(Some(ix), window, cx);
    }

    fn on_popup_dismiss(
        &mut self,
        _: &Entity<PopupMenu>,
        _: &DismissEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // The popup already restored focus to the action context unless the
        // command moved focus somewhere else (e.g. opened a dialog), in which
        // case that focus must be left alone.
        self.popup_subscription.take();
        self.popup.take();
        self.action_context.take();
        self.selected_index = None;
        cx.notify();
    }

    fn build_popup(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Entity<PopupMenu> {
        let Some(ix) = self.selected_index else {
            unreachable!("a popup is only built while a menu is selected");
        };
        if let Some((open_ix, popup)) = &self.popup {
            if *open_ix == ix {
                return popup.clone();
            }
        }
        self.popup_subscription.take();
        self.popup.take();

        let spec = self.menus[ix].clone();
        let action_context = self.action_context.clone();
        let popup = PopupMenu::build(window, cx, |menu, _window, _cx| {
            let menu = menu.accessibility_label(spec.name.clone());
            let menu = match action_context {
                Some(handle) => menu.action_context(handle),
                None => menu,
            };
            let mut menu = menu;
            for entry in spec.entries {
                match entry {
                    MenuEntry::Separator => menu = menu.separator(),
                    MenuEntry::Action {
                        label,
                        command,
                        disabled,
                        checked,
                    } => {
                        let render_label = label.clone();
                        menu = menu.item(
                            PopupMenuItem::element(move |_window, cx| {
                                let color = label_color(cx.theme().popover_foreground, disabled);
                                div()
                                    .flex_1()
                                    .min_w(px(0.))
                                    .truncate()
                                    .text_color(color)
                                    .child(render_label.clone())
                            })
                            .action(command.boxed())
                            .checked(checked)
                            .disabled(disabled),
                        );
                    }
                    #[cfg(target_os = "macos")]
                    MenuEntry::OsAction { .. } | MenuEntry::OsSubmenu { .. } => {}
                }
            }
            menu
        });

        let focus_handle = popup.read(cx).focus_handle(cx);
        if !focus_handle.contains_focused(window, cx) {
            focus_handle.focus(window, cx);
        }
        self.popup_subscription = Some(cx.subscribe_in(&popup, window, Self::on_popup_dismiss));
        self.popup = Some((ix, popup.clone()));
        popup
    }

    fn render_menu(
        &mut self,
        ix: usize,
        name: SharedString,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let is_open = self.selected_index() == Some(ix);
        let popup = is_open.then(|| self.build_popup(window, cx));
        let entity = cx.entity();

        div()
            .id(("app-menu-group", ix))
            .relative()
            .child(
                Button::new(("app-menu", ix))
                    .small()
                    .py_0p5()
                    .compact()
                    .ghost()
                    .label(name)
                    .open(is_open)
                    .on_mouse_down(
                        MouseButton::Left,
                        window.listener_for(&entity, move |this: &mut Self, _, window, cx| {
                            // Stop propagation to avoid dragging the window.
                            window.prevent_default();
                            cx.stop_propagation();
                            this.toggle(ix, window, cx);
                        }),
                    )
                    .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                        // Mouse presses are handled on mouse down; only a
                        // keyboard activation toggles here.
                        if !matches!(event, ClickEvent::Mouse(_)) {
                            this.toggle(ix, window, cx);
                        }
                    })),
            )
            .on_hover(cx.listener(move |this, hovered, window, cx| {
                this.on_menu_hover(ix, hovered, window, cx)
            }))
            .when(is_open, |this| {
                this.child(deferred(
                    anchored()
                        .anchor(Anchor::TopLeft)
                        .snap_to_window_with_margin(px(8.0))
                        .child(
                            div()
                                .size_full()
                                .occlude()
                                .top_1()
                                .child(popup.expect("an open menu has a popup")),
                        ),
                ))
            })
            .into_any_element()
    }
}

impl Render for AppMenuBar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let labels: Vec<(usize, SharedString)> = self
            .menus
            .iter()
            .enumerate()
            .map(|(ix, menu)| (ix, menu.name.clone()))
            .collect();
        let mut menus = Vec::with_capacity(labels.len());
        for (ix, name) in labels {
            menus.push(self.render_menu(ix, name, window, cx));
        }

        div().relative().size_full().child(
            div()
                .id("app-menu-bar")
                .role(Role::MenuBar)
                .key_context(CONTEXT)
                .on_action(cx.listener(Self::on_move_left))
                .on_action(cx.listener(Self::on_move_right))
                .on_action(cx.listener(Self::on_cancel))
                .size_full()
                .flex()
                .items_center()
                .gap_x_1()
                .children(menus),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::hsla;

    #[gpui_kit::test]
    fn disabled_labels_fade_the_foreground(_: &mut gpui_kit::TestAppContext) {
        let foreground = hsla(0.6, 0.2, 0.3, 1.0);
        assert_eq!(label_color(foreground, false), foreground);
        let disabled = label_color(foreground, true);
        assert_eq!(disabled.a, DISABLED_LABEL_OPACITY);
        assert_eq!(disabled.h, foreground.h);
        assert_eq!(disabled.s, foreground.s);
        assert_eq!(disabled.l, foreground.l);
    }
}
