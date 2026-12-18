//! Render assistant code as a selectable card. Keep the action row out of
//! the code's selection and let the Markdown parser handle fence boundaries.
use gpui_kit::assets::IconName;
use gpui_kit::base::SelectableText;
use gpui_kit::component::text::{MarkdownExtensions, MarkdownNode, markdown_ast};
use gpui_kit::component::{ActiveTheme, Disableable, WindowExt};
use gpui_kit::{
    App, ClipboardItem, Context, IntoElement, PromptLevel, SharedString, WeakEntity, Window, div,
    prelude::*, px,
};
use kun_core::ai::{SuggestedCommand, redact};

use super::{Task, TerminalWorkspace, ai_error};
use crate::i18n::tr;
use crate::terminal_view::TerminalSessionStatus;
use crate::views::controls::{notice_notification, small_icon_button};

const BLOCK: &str = "kun-ai-code";

pub(super) fn append_suggestion(text: &mut String, suggestion: &SuggestedCommand) {
    let code = redact(&suggestion.command);
    // A command may itself contain Markdown, e.g. a heredoc. Never let it
    // close the outer fence and leave a partially displayed command.
    let longest = code.split(|ch| ch != '`').map(str::len).max().unwrap_or(0);
    let fence = "`".repeat(3.max(longest + 1));
    let description = redact(&suggestion.description);
    text.push_str(&format!("\n\n{description}\n\n{fence}sh\n{code}\n{fence}"));
}

struct Snippet {
    language: SharedString,
    code: SharedString,
}

impl Snippet {
    fn shell(&self) -> bool {
        matches!(
            self.language.to_ascii_lowercase().as_str(),
            "sh" | "shell" | "bash" | "zsh" | "fish" | "powershell" | "pwsh" | "cmd" | "bat"
        )
    }

    fn can_send(&self) -> bool {
        self.shell()
            && !self.code.trim().is_empty()
            && self.code.len() <= 8192
            && !self.code.contains("[REDACTED")
            && !self
                .code
                .chars()
                .any(|c| c.is_control() && !matches!(c, '\n' | '\t'))
    }
}

pub(super) fn extensions(workspace: WeakEntity<TerminalWorkspace>) -> MarkdownExtensions {
    MarkdownExtensions::default()
        .block_parser(|node, context| {
            let markdown_ast::Node::Code(block) = node else {
                return None;
            };
            let snippet = Snippet {
                language: block.lang.clone().unwrap_or_default().into(),
                code: block.value.clone().into(),
            };
            let text = snippet.code.clone();
            Some(
                MarkdownNode::new(BLOCK, snippet)
                    .text(text)
                    .markdown(context.node_source(node).unwrap_or_default().to_owned()),
            )
        })
        .block_renderer(BLOCK, move |node, _, cx| {
            let snippet = node
                .data::<Snippet>()
                .expect("code block parser supplies a snippet");
            let offset = node.source_range().map_or(0, |range| range.start);
            let target = workspace
                .read_with(cx, |ws, cx| ws.chat_target(cx))
                .ok()
                .flatten();
            card(snippet, offset, target, workspace.clone(), cx)
        })
}

fn card(
    snippet: &Snippet,
    offset: usize,
    target: Option<String>,
    workspace: WeakEntity<TerminalWorkspace>,
    cx: &App,
) -> impl IntoElement + use<> {
    let copy = snippet.code.clone();
    let theme = cx.theme();
    div()
        .id(("ai-code", offset))
        .w_full()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(8.0))
        .p(px(9.0))
        .bg(theme.muted)
        .border_1()
        .border_color(theme.border)
        .rounded(px(6.0))
        .child(
            div()
                .id("source")
                .min_w_0()
                .w_full()
                .overflow_x_scroll()
                .whitespace_nowrap()
                .font_family("JetBrains Mono")
                .font_features(crate::terminal_fonts::grid_features())
                .text_size(px(13.0))
                .child(SelectableText::new("code", snippet.code.clone())),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(4.0))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(snippet.language.clone()),
                )
                .child(
                    small_icon_button("ai-code-copy", IconName::Copy, tr("复制"))
                        .tooltip(tr("复制代码"))
                        .text_color(theme.muted_foreground)
                        .tint(theme.button_hover, theme.foreground)
                        .disabled(copy.is_empty())
                        .on_click(move |_, window, cx| {
                            cx.stop_propagation();
                            cx.write_to_clipboard(ClipboardItem::new_string(copy.to_string()));
                            window.push_notification(
                                notice_notification(tr("代码已复制"), cx).id::<Snippet>(),
                                cx,
                            );
                        }),
                )
                .when(snippet.shell(), |bar| {
                    let code = snippet.code.clone();
                    let allowed = snippet.can_send();
                    let enabled = allowed && target.is_some();
                    let hint = if !allowed {
                        tr("此代码仅支持复制")
                    } else if target.is_none() {
                        tr("终端未连接或仍在等待上一条命令。")
                    } else {
                        tr("确认后在当前终端执行")
                    };
                    bar.child(
                        small_icon_button("ai-code-send", IconName::Play, tr("发送"))
                            .tooltip(hint)
                            .text_color(if enabled {
                                theme.primary
                            } else {
                                theme.muted_foreground
                            })
                            .tint(theme.primary.opacity(0.12), theme.primary)
                            .disabled(!enabled)
                            .on_click(move |_, window, cx| {
                                cx.stop_propagation();
                                let Some(session) = &target else { return };
                                let _ = workspace.update(cx, |ws, cx| {
                                    ws.confirm_chat_command(session, code.clone(), window, cx);
                                });
                            }),
                    )
                }),
        )
}

impl TerminalWorkspace {
    fn chat_target(&self, cx: &App) -> Option<String> {
        if self.copilot.task.as_ref().is_some_and(Task::pending) {
            return None;
        }
        let pane = self.focused_pane_entity()?;
        let view = pane.read(cx);
        (view.status == TerminalSessionStatus::Active).then(|| view.session_id.clone())
    }

    fn confirm_chat_command(
        &mut self,
        session: &str,
        code: SharedString,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(pane) = self.focused_pane_entity() else {
            return;
        };
        if self.chat_target(cx).as_deref() != Some(session) {
            self.copilot.error = Some(ai_error("原终端会话已关闭或更换。", cx));
            cx.notify();
            return;
        }
        let target = pane.read(cx).display_title();
        let title = format!("{} · {target}", tr("执行此命令？"));
        let answer = window.prompt(
            PromptLevel::Warning,
            &title,
            Some(&code),
            &[tr("取消"), tr("执行")],
            cx,
        );
        let session = session.to_owned();
        cx.spawn_in(window, async move |this, cx| {
            if answer.await.ok() == Some(1) {
                let _ = this.update_in(cx, |ws, window, cx| {
                    // Never redirect a pending confirmation to a different tab,
                    // split or reconnected SSH session.
                    if ws.chat_target(cx).as_ref() != Some(&session) {
                        ws.copilot.error = Some(ai_error("原终端会话已关闭或更换。", cx));
                        cx.notify();
                        return;
                    }
                    pane.update(cx, |view, cx| view.run_command_snippet(&code, cx));
                    ws.focus_active_terminal(window, cx);
                });
            }
        })
        .detach();
    }
}

#[cfg(test)]
mod tests;
