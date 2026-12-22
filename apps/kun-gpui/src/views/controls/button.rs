//! Paint-only feedback for the shared controls. The native button remains
//! the sole hit target and still owns clicks, keyboard activation and focus.
use std::time::Duration;

use gpui_kit::base::motion::{Interpolate, Transition, TransitionState};
use gpui_kit::component::button::{
    Button as NativeButton, ButtonCustomVariant, ButtonVariant, ButtonVariants,
};
use gpui_kit::component::menu::DropdownMenu;
use gpui_kit::component::{
    ActiveTheme, Colorize as _, Disableable, Placement, Selectable, Sizable, Size,
};
use gpui_kit::{
    AnyElement, App, Bounds, ClickEvent, DispatchPhase, Element, ElementId, Entity,
    GlobalElementId, Hitbox, HitboxBehavior, Hsla, InspectorElementId, InteractiveElement,
    Interactivity, IntoElement, LayoutId, MouseButton, MouseExitEvent, MouseMoveEvent, Pixels,
    RenderOnce, SharedString, StyleRefinement, Styled, Transformation, Window, prelude::*, size,
};

use super::UiIcon;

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
            1.0 - self.press * 0.05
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
}

fn lerp_color(from: Hsla, to: Hsla, t: f32) -> Hsla {
    let t = t.clamp(0.0, 1.0);
    if from == to || t <= 0.0 {
        from
    } else if t >= 1.0 {
        to
    } else if from.a == 0.0 {
        to.opacity(to.a * t)
    } else {
        to.mix_oklab(from, t)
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

struct HoverObserver {
    child: AnyElement,
    state: Entity<Interaction>,
}

impl Element for HoverObserver {
    type RequestLayoutState = ();
    type PrepaintState = Hitbox;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        (self.child.request_layout(window, cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        self.child.prepaint(window, cx);
        window.insert_hitbox(bounds, HitboxBehavior::Normal)
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut Self::RequestLayoutState,
        hitbox: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        self.child.paint(window, cx);

        if self.state.read(cx).phase != Phase::Press {
            let hovered = !cx.has_active_drag() && hitbox.is_hovered(window);
            let next = if hovered { Phase::Hover } else { Phase::Rest };
            if self.state.read(cx).phase != next {
                let state = self.state.clone();
                window.defer(cx, move |_, cx| {
                    if state.read(cx).phase != Phase::Press {
                        set_phase(&state, next, cx);
                    }
                });
            }
        }

        let move_hitbox = hitbox.clone();
        let move_state = self.state.clone();
        window.on_mouse_event(move |_: &MouseMoveEvent, phase, window, cx| {
            if phase == DispatchPhase::Bubble && move_state.read(cx).phase != Phase::Press {
                let hovered = !cx.has_active_drag() && move_hitbox.is_hovered(window);
                set_phase(
                    &move_state,
                    if hovered { Phase::Hover } else { Phase::Rest },
                    cx,
                );
            }
        });

        let exit_state = self.state.clone();
        window.on_mouse_event(move |_: &MouseExitEvent, phase, _, cx| {
            if phase == DispatchPhase::Bubble && exit_state.read(cx).phase != Phase::Press {
                set_phase(&exit_state, Phase::Rest, cx);
            }
        });
    }
}

#[derive(IntoElement)]
pub(crate) struct Button {
    inner: NativeButton,
    icon: Option<UiIcon>,
    variant: ButtonVariant,
    disabled: bool,
    loading: bool,
    outline: bool,
    tint: Option<(Hsla, Hsla)>,
}

impl Button {
    pub(crate) fn new(inner: NativeButton) -> Self {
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

    pub(crate) fn icon(mut self, icon: impl Into<UiIcon>) -> Self {
        self.icon = Some(icon.into());
        self
    }

    pub(crate) fn child(mut self, child: impl IntoElement) -> Self {
        self.inner = self.inner.child(child);
        self
    }

    fn into_native(self, scale: f32) -> NativeButton {
        // Transform only the painted SVG. Text, layout, focus ring and hit
        // testing keep their original bounds for the entire interaction.
        self.inner.when_some(self.icon, |button, icon| {
            button.icon(icon.into_icon().when(scale != 1.0, |icon| {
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
        if self.disabled || self.loading || !window.is_window_active() {
            return self.into_native(1.0).into_any_element();
        }
        if self.is_selected() || self.is_open() {
            return self.into_native(1.0).cursor_pointer().into_any_element();
        }
        let Some(id) = self.inner.interactivity().element_id.clone() else {
            return self.into_native(1.0).into_any_element();
        };

        let theme = cx.theme();
        let (rest, hover, pressed, foreground, border) = match (self.variant, self.outline) {
            (ButtonVariant::Primary, _) => (
                theme.button_primary,
                theme.button_primary_hover,
                theme.button_primary_active,
                theme.button_primary_foreground,
                theme.primary,
            ),
            (ButtonVariant::Danger, _) => (
                theme.button_danger,
                theme.button_danger_hover,
                theme.button_danger_active,
                theme.button_danger_foreground,
                theme.button_danger,
            ),
            (ButtonVariant::Default, _) => (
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
            (ButtonVariant::Ghost, true) => (
                theme.input_background(),
                theme.button_hover,
                theme.button_active,
                theme.button_foreground,
                theme.input,
            ),
            (ButtonVariant::Ghost, false) => (
                theme.transparent,
                theme.button_hover,
                theme.button_active,
                theme.secondary_foreground,
                theme.transparent,
            ),
            _ => return self.into_native(1.0).into_any_element(),
        };
        let custom_bg = self
            .inner
            .style()
            .background
            .as_ref()
            .and_then(|fill| fill.color())
            .and_then(|bg| bg.as_solid());
        let rest = custom_bg.unwrap_or(rest);
        let foreground = self.inner.style().text.color.unwrap_or(foreground);
        let border = self.inner.style().border_color.unwrap_or(border);
        let (hover, highlight, pressed) = match self.tint {
            Some((surface, accent)) => (surface, accent, surface.blend(accent.opacity(0.16))),
            None => match custom_bg {
                Some(surface) => (
                    surface.blend(foreground.opacity(0.10)),
                    foreground,
                    surface.blend(foreground.opacity(0.18)),
                ),
                None => (hover, foreground, pressed),
            },
        };
        let state = window.with_id(id, |window| {
            window.use_keyed_state("button-feedback", cx, |_, _| Interaction::default())
        });
        let phase = state.read(cx).phase;
        let (duration, easing) = {
            let motion = cx.theme().motion_tokens();
            match phase {
                Phase::Press => (Duration::from_millis(60), motion.easing_enter.clone()),
                Phase::Hover | Phase::Rest => (motion.duration_fast, motion.easing_move.clone()),
            }
        };
        let feedback = state
            .read(cx)
            .transition
            .clone()
            .sample(
                phase.target(),
                Transition::new(duration).easing(easing),
                window,
                cx,
            )
            .value;
        let fg = lerp_color(foreground, highlight, feedback.hover);
        let surface = lerp_color(rest, hover, feedback.hover);
        let bg = lerp_color(surface, pressed, feedback.press);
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
        let bordered = self.variant == ButtonVariant::Default || self.outline;
        let child = self
            .into_native(feedback.icon_scale(cx.reduce_motion()))
            .custom(style)
            .when(bordered, |el| el.border_1().border_color(border))
            .bg(bg)
            .text_color(fg)
            .cursor_pointer()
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
            .into_any_element();
        HoverObserver { child, state: over }.into_any_element()
    }
}

#[cfg(test)]
mod tests;
