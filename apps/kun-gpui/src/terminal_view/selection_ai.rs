use super::*;
use crate::i18n::tr;
use gpui_kit::assets::IconName;
use gpui_kit::base::TestSupportExt;
use gpui_kit::component::Icon;
use gpui_kit::{AnyElement, EventEmitter, Role};

pub(crate) struct AskAiSelection {
    pub session_id: String,
    pub text: String,
}

impl EventEmitter<AskAiSelection> for TerminalView {}

const WIDTH: Pixels = px(70.);
const HEIGHT: Pixels = px(24.);
const GAP: Pixels = px(4.);

impl TerminalView {
    pub(super) fn offer_selection(&mut self, selection: TerminalSelection, text: &str) {
        let text = text.trim();
        let length = text.chars().take(8).count();
        let multiline = selection.anchor.row != selection.head.row;
        // Keep the release-time text. Output can replace the selected cells
        // before a click, and the clipboard may have changed in another app.
        self.selection_offer =
            (length >= 8 || (multiline && length >= 2)).then(|| text.chars().take(4000).collect());
    }

    pub(super) fn dismiss_selection_offer(&mut self, cx: &mut Context<Self>) {
        if self.selection_offer.take().is_some() {
            cx.notify();
        }
    }

    pub(crate) fn ask_ai_selection(&mut self, cx: &mut Context<Self>) -> bool {
        if self.selection.is_none() || self.session_id.is_empty() {
            return false;
        }
        let Some(text) = self
            .selection_offer
            .take()
            .or_else(|| self.selected_ai_snippet())
        else {
            return false;
        };
        cx.emit(AskAiSelection {
            session_id: self.session_id.clone(),
            text: kun_core::ai::redact(&text),
        });
        cx.notify();
        true
    }

    fn selection_offer_origin(&self) -> Option<Point<Pixels>> {
        let bounds = self.last_bounds?;
        let selection = self.selection?;
        let (start, end) = selection.ordered();
        let width = bounds.size.width;
        let height = bounds.size.height;
        if width < WIDTH || height < HEIGHT {
            return None;
        }
        let head_x = self.cell_width * (selection.head.col as f32 + 0.5);
        let left = if head_x + WIDTH + GAP <= width {
            head_x + GAP
        } else {
            head_x - WIDTH - GAP
        };
        let above = self.line_height * start.row as f32 - HEIGHT - GAP;
        let below = self.line_height * (end.row + 1) as f32 + GAP;
        let top = if below + HEIGHT <= height && (above < px(0.) || selection.head.row > start.row)
        {
            below
        } else if above >= px(0.) {
            above
        } else {
            // A full-height selection leaves only space beside the pointer.
            self.line_height * selection.head.row as f32
        };
        Some(point(
            left.clamp(px(0.), width - WIDTH),
            top.clamp(px(0.), height - HEIGHT),
        ))
    }

    pub(super) fn render_selection_offer(
        &self,
        theme: &KunTheme,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        self.selection_offer.as_ref()?;
        let origin = self.selection_offer_origin()?;
        let label = tr("问 AI");
        let hover = theme.surface.blend(theme.primary.opacity(0.13));
        Some(
            div()
                .id("terminal-ask-ai")
                .role(Role::Button)
                .aria_label(label)
                .absolute()
                .left(origin.x)
                .top(origin.y)
                .w(WIDTH)
                .h(HEIGHT)
                .flex()
                .items_center()
                .justify_center()
                .gap(px(4.))
                .rounded_full()
                .border_1()
                .border_color(theme.primary.opacity(0.45))
                .bg(theme.surface)
                .shadow_sm()
                .text_color(theme.accent_text())
                .text_size(px(11.))
                .font_weight(FontWeight::SEMIBOLD)
                .cursor_pointer()
                .hover(move |style| style.bg(hover))
                .on_mouse_down_out(cx.listener(|view, _, _, cx| view.dismiss_selection_offer(cx)))
                // Do not start a second selection or move focus. Right clicks
                // still bubble to the terminal's ordinary paste handler.
                .on_mouse_down(MouseButton::Left, |_, window, cx| {
                    window.prevent_default();
                    cx.stop_propagation();
                })
                .on_click(cx.listener(|view, _, _, cx| {
                    cx.stop_propagation();
                    if view.selection_offer.is_some() {
                        view.ask_ai_selection(cx);
                    }
                }))
                .child(Icon::new(IconName::Sparkles).size(px(13.)))
                .child(label)
                .test_support()
                .into_any_element(),
        )
    }
}
