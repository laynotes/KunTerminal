//! Paint-only feedback for the shared controls. The native button remains
//! the sole hit target and still owns clicks, keyboard activation and focus.
use std::time::Duration;

use gpui_kit::assets::IconName;
use gpui_kit::base::motion::{Interpolate, Transition, TransitionState};
use gpui_kit::component::button::{
    Button as NativeButton, ButtonCustomVariant, ButtonVariant, ButtonVariants,
};
use gpui_kit::component::menu::DropdownMenu;
use gpui_kit::component::{ActiveTheme, Disableable, Icon, Placement, Selectable, Sizable, Size};
use gpui_kit::{
    App, ClickEvent, Entity, Hsla, InteractiveElement, Interactivity, IntoElement, MouseButton,
    RenderOnce, SharedString, StyleRefinement, Styled, Transformation, Window, prelude::*, size,
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Phase {
    #[default]
    Rest,
    Hover,
    Press,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Feedback {
    hover: f32,
    press: f32,
}

impl Feedback {
    fn icon_scale(self, reduced: bool) -> f32 {
        if reduced {
            1.0
        } else {
            1.0 - self.press * 0.10
        }
    }
}

impl Interpolate for Feedback {
    fn interpolate(&self, target: &Self, t: f32) -> Self {
        Self {
            hover: self.hover + (target.hover - self.hover) * t,
            press: self.press + (target.press - self.press) * t,
        }
    }
}

impl Phase {
    fn target(self) -> Feedback {
        Feedback {
            hover: if self == Self::Rest { 0.0 } else { 1.0 },
            press: if self == Self::Press { 1.0 } else { 0.0 },
        }
    }

    fn duration(self) -> Duration {
        Duration::from_millis(match self {
            Self::Press => 60,
            Self::Hover => 120,
            Self::Rest => 150,
        })
    }
}

#[derive(Default)]
struct Interaction {
    phase: Phase,
    transition: TransitionState<Feedback>,
}

fn set_phase(state: &Entity<Interaction>, next: Phase, cx: &mut App) {
    if state.read(cx).phase != next {
        state.update(cx, |state, cx| {
            state.phase = next;
            cx.notify();
        });
    }
}

#[derive(IntoElement)]
pub(crate) struct Button {
    inner: NativeButton,
    icon: Option<IconName>,
    variant: ButtonVariant,
    disabled: bool,
    loading: bool,
    outline: bool,
    tint: Option<(Hsla, Hsla)>,
}

impl Button {
    pub(super) fn new(inner: NativeButton) -> Self {
        Self {
            inner,
            icon: None,
            variant: ButtonVariant::Default,
            disabled: false,
            loading: false,
            outline: false,
            tint: None,
        }
    }

    pub(crate) fn tint(mut self, background: Hsla, foreground: Hsla) -> Self {
        self.tint = Some((background, foreground));
        self
    }

    pub(crate) fn icon(mut self, icon: IconName) -> Self {
        self.icon = Some(icon);
        self
    }

    fn into_native(self, scale: f32) -> NativeButton {
        // Transform only the painted SVG. Text, layout, focus ring and hit
        // testing keep their original bounds for the entire interaction.
        self.inner.when_some(self.icon, |button, icon| {
            button.icon(Icon::new(icon).when(scale != 1.0, |icon| {
                icon.transform(Transformation::scale(size(scale, scale)))
            }))
        })
    }

    pub(crate) fn outline(mut self) -> Self {
        self.outline = true;
        self.inner = self.inner.outline();
        self
    }

    pub(crate) fn loading(mut self, loading: bool) -> Self {
        self.loading = loading;
        self.inner = self.inner.loading(loading);
        self
    }

    pub(crate) fn dropdown_caret(mut self, show: bool) -> Self {
        self.inner = self.inner.dropdown_caret(show);
        self
    }

    pub(crate) fn toggled(mut self, toggled: bool) -> Self {
        self.inner = self.inner.toggled(toggled);
        self
    }

    pub(crate) fn aria_expanded(mut self, expanded: bool) -> Self {
        self.inner = self.inner.aria_expanded(expanded);
        self
    }

    pub(crate) fn tooltip(mut self, text: impl Into<SharedString>) -> Self {
        self.inner = self.inner.tooltip(text);
        self
    }

    pub(crate) fn tooltip_placement(mut self, placement: Placement) -> Self {
        self.inner = self.inner.tooltip_placement(placement);
        self
    }

    pub(crate) fn tooltip_show_delay(mut self, delay: Duration) -> Self {
        self.inner = self.inner.tooltip_show_delay(delay);
        self
    }

    pub(crate) fn on_click(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.inner = self.inner.on_click(handler);
        self
    }
}

impl Styled for Button {
    fn style(&mut self) -> &mut StyleRefinement {
        self.inner.style()
    }
}

impl InteractiveElement for Button {
    fn interactivity(&mut self) -> &mut Interactivity {
        self.inner.interactivity()
    }
}

impl DropdownMenu for Button {}

impl ButtonVariants for Button {
    fn with_variant(mut self, variant: ButtonVariant) -> Self {
        self.variant = variant;
        self.inner = self.inner.with_variant(variant);
        self
    }
}

impl Disableable for Button {
    fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self.inner = self.inner.disabled(disabled);
        self
    }
}

impl Sizable for Button {
    fn with_size(mut self, size: impl Into<Size>) -> Self {
        self.inner = self.inner.with_size(size);
        self
    }
}

impl Selectable for Button {
    fn selected(mut self, selected: bool) -> Self {
        self.inner = self.inner.selected(selected);
        self
    }

    fn is_selected(&self) -> bool {
        self.inner.is_selected()
    }

    fn open(mut self, open: bool) -> Self {
        self.inner = self.inner.open(open);
        self
    }

    fn is_open(&self) -> bool {
        self.inner.is_open()
    }
}

impl RenderOnce for Button {
    fn render(mut self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        if self.disabled
            || self.loading
            || self.is_selected()
            || self.is_open()
            || !window.is_window_active()
        {
            return self.into_native(1.0);
        }
        let Some(id) = self.inner.interactivity().element_id.clone() else {
            return self.into_native(1.0);
        };

        let theme = cx.theme();
        let (rest, hover, pressed, foreground, border) = match self.variant {
            ButtonVariant::Primary => (
                theme.button_primary,
                theme.button_primary_hover,
                theme.button_primary_active,
                theme.button_primary_foreground,
                theme.primary,
            ),
            ButtonVariant::Danger => (
                theme.button_danger,
                theme.button_danger_hover,
                theme.button_danger_active,
                theme.button_danger_foreground,
                theme.button_danger,
            ),
            ButtonVariant::Default => (
                if self.outline {
                    theme.input_background()
                } else {
                    theme.button
                },
                theme.button_hover,
                theme.button_active,
                theme.button_foreground,
                theme.input,
            ),
            ButtonVariant::Ghost => (
                theme.transparent,
                theme.button_hover,
                theme.button_active,
                theme.secondary_foreground,
                theme.transparent,
            ),
            _ => return self.into_native(1.0),
        };
        let foreground = self.inner.style().text.color.unwrap_or(foreground);
        let border = self.inner.style().border_color.unwrap_or(border);
        let (hover, highlight, pressed) = match self.tint {
            Some((surface, accent)) => (surface, accent, surface.blend(accent.opacity(0.16))),
            None => (hover, foreground, pressed),
        };
        let state = window.with_id(id, |window| {
            window.use_keyed_state("button-feedback", cx, |_, _| Interaction::default())
        });
        let phase = state.read(cx).phase;
        let feedback = state
            .read(cx)
            .transition
            .clone()
            .sample(
                phase.target(),
                Transition::new(phase.duration()),
                window,
                cx,
            )
            .value;
        let fg = foreground.blend(highlight.opacity(feedback.hover));
        let surface = if self.variant.is_ghost() {
            hover.opacity(feedback.hover)
        } else {
            rest.blend(hover.opacity(feedback.hover))
        };
        let bg = surface.blend(pressed.opacity(feedback.press));
        // Give GPUI the same sampled colors for all pointer states. Otherwise
        // its immediate hover/active layer would cover the transition.
        let style = ButtonCustomVariant::new(cx)
            .color(border)
            .foreground(fg)
            .hover(bg)
            .active(bg);
        let over = state.clone();
        let down = state.clone();
        let up = state.clone();
        let default_border = self.variant == ButtonVariant::Default;
        self.into_native(feedback.icon_scale(cx.reduce_motion()))
            .custom(style)
            .when(default_border, |el| el.border_1())
            .bg(bg)
            .text_color(fg)
            .cursor_pointer()
            .on_hover(move |hovered, _, cx| {
                if over.read(cx).phase != Phase::Press {
                    set_phase(&over, if *hovered { Phase::Hover } else { Phase::Rest }, cx);
                }
            })
            .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                set_phase(&down, Phase::Press, cx);
            })
            .capture_any_mouse_up(move |event, _, cx| {
                if event.button == MouseButton::Left && up.read(cx).phase == Phase::Press {
                    set_phase(&up, Phase::Hover, cx);
                }
            })
            .on_mouse_up_out(MouseButton::Left, move |_, _, cx| {
                if state.read(cx).phase == Phase::Press {
                    set_phase(&state, Phase::Rest, cx);
                }
            })
    }
}

#[cfg(test)]
mod tests;
