//! Reply context lives outside the text editor, including while switching hosts.
use super::{AiPanel, model::Turn};
use crate::{i18n::tr, theme::KunTheme, views::controls::small_icon_button};
use gpui_kit::{
    AnyElement, Context, Window, assets::IconName, base::TestSupportExt, div, prelude::*, px,
};
use std::borrow::Cow;
use uuid::Uuid;

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub(super) struct Supplement {
    pub text: String,
    pub quotes: Vec<String>,
    // Like the original editor attachment, excerpts stay in memory only.
    #[serde(skip)]
    pub file: Option<super::ide::FileContext>,
}

fn append_message(out: &mut String, quotes: &[String], text: &str) {
    for quote in quotes {
        for line in quote.lines() {
            out.push_str("> ");
            out.push_str(line);
            out.push('\n');
        }
        out.push('\n');
    }
    out.push_str(text);
}

impl Turn {
    pub(super) fn files(&self) -> impl Iterator<Item = &super::ide::FileContext> {
        self.file_context
            .iter()
            .chain(self.supplements.iter().filter_map(|s| s.file.as_ref()))
    }

    // Keep the model's existing Markdown quoting and keyword matching. UI and
    // persistence use separate fields, so typed '>' lines remain literal text.
    pub(super) fn model_prompt(&self) -> Cow<'_, str> {
        if self.quotes.is_empty() && self.supplements.is_empty() {
            return Cow::Borrowed(&self.user_prompt);
        }
        let mut prompt = String::new();
        append_message(&mut prompt, &self.quotes, &self.user_prompt);
        for message in &self.supplements {
            prompt.push_str("\n\nSupplementary user instruction:\n");
            append_message(&mut prompt, &message.quotes, &message.text);
        }
        Cow::Owned(prompt)
    }
}

impl AiPanel {
    pub(super) fn quote_user_turn(
        &mut self,
        id: Uuid,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(prompt) = self
            .copilot
            .turns
            .iter()
            .find(|t| t.id == id)
            .map(|turn| turn.user_prompt.clone())
        {
            self.quote_text(&prompt, window, cx);
        }
    }

    pub(super) fn quote_text(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        if !text.trim().is_empty() && !self.copilot.quotes.iter().any(|q| q == text) {
            self.copilot.quotes.push(text.to_owned());
        }
        self.focus_ai_input(window, cx);
        cx.notify();
    }

    pub(super) fn quote_strips(
        &self,
        quotes: &[String],
        draft: bool,
        theme: &KunTheme,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        if quotes.is_empty() {
            return None;
        }
        let kind = if draft {
            "ai-draft-quote"
        } else {
            "ai-sent-quote"
        };
        let rows = quotes.iter().enumerate().map(|(index, quote)| {
            let text = quote.lines().collect::<Vec<_>>().join(" ");
            div()
                .id((kind, index))
                .test_support()
                .relative()
                .flex()
                .items_center()
                .min_w_0()
                .max_w_full()
                .flex_shrink_0()
                .bg(theme.accent_text().opacity(0.08))
                .rounded(px(6.))
                .pl(px(12.))
                .pr(px(if draft { 5. } else { 10. }))
                .py(px(5.))
                .gap(px(7.))
                .child(
                    div()
                        .absolute()
                        .left_0()
                        .top(px(5.))
                        .bottom(px(5.))
                        .w(px(2.5))
                        .rounded_full()
                        .bg(theme.accent_text().opacity(0.66)),
                )
                .child(
                    div()
                        .min_w_0()
                        .text_size(px(12.5))
                        .line_height(px(19.))
                        .text_color(theme.secondary_text())
                        .line_clamp(2)
                        .child(text),
                )
                .when(draft, |row| {
                    row.child(
                        small_icon_button(("ai-remove-quote", index), IconName::X, tr("移除引用"))
                            .size(px(21.))
                            .flex_shrink_0()
                            .text_color(theme.secondary_text())
                            .tint(theme.surface_hover, theme.accent_text())
                            .on_click(cx.listener(move |panel, _, window, cx| {
                                if index < panel.copilot.quotes.len() {
                                    panel.copilot.quotes.remove(index);
                                }
                                panel.focus_ai_input(window, cx);
                                cx.notify();
                            })),
                    )
                })
        });
        Some(
            div()
                .id("ai-quotes")
                .flex()
                .flex_col()
                .items_start()
                .gap(px(4.))
                .min_w_0()
                .max_w(px(422.))
                .when(draft, |el| el.max_h(px(108.)).overflow_y_scroll())
                .children(rows)
                .into_any_element(),
        )
    }
}
