//! A single active drawer. Each tool owns its content, scroll offset and draft.
use super::*;
use crate::i18n::tr;
use gpui_kit::MouseButton;
use gpui_kit::base::TestSupportExt;
use gpui_kit::base::motion::{Presence, Transition};
use gpui_kit::component::ActiveTheme;
use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Drawer {
    Forwards,
    History,
    Commands,
    Ai,
}

impl Drawer {
    pub(super) const ALL: [Self; 4] = [Self::Forwards, Self::History, Self::Commands, Self::Ai];

    pub(super) fn button(self) -> &'static str {
        match self {
            Self::Forwards => "toggle-port-forward-btn",
            Self::History => "toggle-history-btn",
            Self::Commands => "toggle-commands-btn",
            Self::Ai => "toggle-ai-btn",
        }
    }

    pub(super) fn icon(self) -> IconName {
        match self {
            Self::Forwards => IconName::ArrowLeftRight,
            Self::History => IconName::ClockArrowLeft,
            Self::Commands => IconName::SquareTerminal,
            Self::Ai => IconName::Bot,
        }
    }

    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Forwards => tr("端口转发"),
            Self::History => history::title(),
            Self::Commands => tr("快捷命令"),
            Self::Ai => tr("AI 助手"),
        }
    }

    fn grip(self) -> &'static str {
        match self {
            Self::Forwards => "pf-resize",
            Self::History => "history-resize",
            Self::Commands => "commands-resize",
            Self::Ai => "ai-resize",
        }
    }

    fn min_width(self) -> f32 {
        match self {
            Self::Ai => 340.,
            Self::Forwards | Self::History | Self::Commands => 300.,
        }
    }

    fn preference(self, widths: &mut PanelWidths) -> &mut f32 {
        match self {
            Self::Forwards => &mut widths.forwards_width,
            Self::History => &mut widths.history_width,
            Self::Commands => &mut widths.commands_width,
            Self::Ai => &mut widths.ai_width,
        }
    }
}

pub(super) struct Resize(Drawer);

fn constrained_for(kind: Drawer, width: f32, available: f32) -> f32 {
    // Preserve the saved width when the window is temporarily smaller.
    let min_w = kind.min_width();
    width
        .round()
        .clamp(min_w, (available - 185.).clamp(min_w, 600.))
}

#[cfg(test)]
fn constrained(width: f32, available: f32) -> f32 {
    constrained_for(Drawer::Commands, width, available)
}

impl TerminalWorkspace {
    pub(super) fn forwards_visible(&self) -> bool {
        self.drawer == Some(Drawer::Forwards)
    }

    pub(crate) fn toggle_drawer(
        &mut self,
        target: Drawer,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let next = (self.drawer != Some(target)).then_some(target);
        self.set_drawer(next, window, cx);
    }

    pub(crate) fn open_drawer(
        &mut self,
        target: Drawer,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.set_drawer(Some(target), window, cx);
    }

    pub(crate) fn active_drawer(&self) -> Option<Drawer> {
        self.drawer
    }

    pub(super) fn set_drawer(
        &mut self,
        target: Option<Drawer>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.drawer = target;
        self.sync_port_forward_ticker(cx);
        match target {
            Some(Drawer::Commands) => self.focus_command_search(window, cx),
            Some(Drawer::History) => self.focus_history_search(window, cx),
            Some(Drawer::Ai) => self
                .ai_panel
                .update(cx, |panel, cx| panel.focus_ai_input(window, cx)),
            Some(Drawer::Forwards) => window.focus(&self.drawer_focus, cx),
            None => self.focus_active_terminal(window, cx),
        }
        cx.notify();
    }

    pub(super) fn resize_drawer(
        &mut self,
        event: &DragMoveEvent<Resize>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let kind = event.drag(cx).0;
        if self.drawer == Some(kind) {
            let width = f32::from(event.bounds.right() - event.event.position.x);
            *kind.preference(&mut self.widths) =
                constrained_for(kind, width, event.bounds.size.width.into());
            cx.notify();
        }
    }

    pub(super) fn drawer_elements(
        &self,
        available: f32,
        theme: &KunTheme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let mut items = Vec::new();
        for kind in Drawer::ALL {
            let open = self.drawer == Some(kind);
            let motion = cx.theme().motion_tokens();
            let transition = if open {
                Transition::new(Duration::from_millis(160)).easing(motion.easing_enter.clone())
            } else {
                Transition::new(motion.duration_fast).easing(motion.easing_exit.clone())
            };
            let presence = Presence::new(("drawer-presence", kind.grip()), open)
                .transition(transition)
                .sample(window, cx);
            if !open && (self.drawer.is_some() || !presence.should_render()) {
                continue;
            }
            let mut widths = self.widths;
            let width = constrained_for(kind, *kind.preference(&mut widths), available);
            let panel = match kind {
                Drawer::Commands => self.render_commands_panel(width, theme, open, cx),
                Drawer::Forwards => self.render_port_forward_panel(width, theme, open, window, cx),
                Drawer::Ai => {
                    let host = ai::AiHost::terminal(self.focused_pane_entity().as_ref(), cx);
                    self.ai_panel.update(cx, |panel, cx| {
                        panel.mount(host, width, theme, open, window, cx);
                    });
                    self.ai_panel.clone().into_any_element()
                }
                Drawer::History => self.render_history_panel(width, open, theme, cx),
            };
            if !open {
                let p = presence.progress;
                items.push(
                    div()
                        .absolute()
                        .top_0()
                        .bottom_0()
                        .right(px(-12. * (1. - p)))
                        .opacity(p)
                        .child(panel)
                        // The closing drawer must never accept another command.
                        .child(div().absolute().inset_0().occlude())
                        .into_any_element(),
                );
                continue;
            }
            // Center the hit area on the edge without reserving a gutter in the terminal.
            let active = theme.primary;
            let grip = div()
                .id(kind.grip())
                .absolute()
                .left(px(-2.))
                .top_0()
                .bottom_0()
                .w(px(5.))
                .occlude()
                .group("drawer-resize")
                .flex()
                .justify_center()
                .cursor(CursorStyle::ResizeLeftRight)
                .aria_label(tr("拖动调整侧栏宽度，双击还原"))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |ws, e: &gpui_kit::MouseDownEvent, _, cx| {
                        if e.click_count == 2 {
                            *kind.preference(&mut ws.widths) =
                                *kind.preference(&mut PanelWidths::default());
                            cx.notify();
                        }
                    }),
                )
                .on_drag(Resize(kind), |_, _, _, cx| cx.new(|_| SplitDragPreview))
                .child(
                    div()
                        .w(px(1.))
                        .h_full()
                        .bg(theme.line)
                        .group_hover("drawer-resize", move |el| el.bg(active).w(px(2.))),
                )
                .test_support();
            items.push(
                div()
                    .relative()
                    .track_focus(&self.drawer_focus)
                    .w(px(width))
                    .h_full()
                    .flex_shrink_0()
                    .when(kind != Drawer::Commands, |el| {
                        el.capture_key_down(cx.listener(|ws, e: &KeyDownEvent, window, cx| {
                            if e.keystroke.key == "escape"
                                && e.keystroke.modifiers == Default::default()
                            {
                                if ws.forwards_visible() && ws.dismiss_forward_delete() {
                                    cx.notify();
                                } else if ws.drawer != Some(Drawer::Ai)
                                    || !ws
                                        .ai_panel
                                        .update(cx, |panel, cx| panel.handle_ai_escape(cx))
                                {
                                    ws.set_drawer(None, window, cx);
                                }
                                cx.stop_propagation();
                            }
                        }))
                    })
                    .child(panel)
                    .child(grip)
                    .into_any_element(),
            );
        }
        items
    }
}

#[test]
fn narrow_window_does_not_replace_a_preferred_drawer_width() {
    let mut saved = PanelWidths::default();
    *Drawer::Commands.preference(&mut saved) = 580.;
    assert_eq!(constrained(saved.commands_width, 600.), 415.);
    assert_eq!(constrained(saved.commands_width, 1000.), 580.);
    assert_eq!(constrained(saved.ai_width, 1000.), 380.);
    assert_eq!(constrained(850., 1200.), 600.);
    assert_eq!(constrained(50., 560.), 300.);
    assert_eq!(constrained_for(Drawer::Ai, 50., 560.), 340.);
    assert_eq!(constrained_for(Drawer::Ai, saved.ai_width, 1000.), 380.);
}
