use super::*;
use crate::terminal_workspace::ai::AiHost;
use gpui_kit::component::Rope;
use gpui_kit::{EntityId, SharedString};
use kun_core::ai::{redact, validate_ai_file_path};
use std::ops::Range;

const MAX_SNIPPET_BYTES: usize = 8 * 1024;

#[derive(Clone, Copy)]
pub(crate) enum IdeQuestion {
    Attach,
    Explain,
    Diagnose,
    Suggest,
}

impl IdeQuestion {
    fn prompt(self) -> &'static str {
        match self {
            Self::Attach => "",
            Self::Explain => tr("请结合行号解释这段代码或配置的作用。"),
            Self::Diagnose => tr("请检查这段代码或配置，按行号说明问题、影响和修复建议。"),
            Self::Suggest => tr("请根据这段代码或配置生成最小修改，并说明如何验证。"),
        }
    }
}

// Opening a popup can move focus away from the editor. Keep the exact
// selection advertised by the menu, never falling back to a file excerpt
// if the selection is cleared while the menu is open. Rope clones share data.
#[derive(Clone)]
pub(crate) struct IdeAiSource {
    editor: EntityId,
    text: Rope,
    ranges: Arc<[Range<usize>]>,
}

impl IdeAiSource {
    pub(crate) fn capture(editor: &Entity<EditorState>, cx: &App) -> Self {
        let state = editor.read(cx);
        let mut ranges: Vec<_> = state
            .selections()
            .into_iter()
            .map(|(range, _)| range)
            .filter(|range| !range.is_empty())
            .collect();
        ranges.sort_by_key(|range| range.start);
        Self {
            editor: editor.entity_id(),
            text: state.text().clone(),
            ranges: ranges.into(),
        }
    }

    pub(crate) fn has_selection(&self) -> bool {
        !self.ranges.is_empty()
    }
}

impl IdeDocument {
    /// Inspect whole source lines before slicing to avoid exposing a selected
    /// password without its key name.
    pub(super) fn ai_snippet(
        &self,
        source: &IdeAiSource,
        cx: &App,
    ) -> Result<(String, String), &'static str> {
        let denied = "此文件路径不支持作为 AI 附件。";
        let path = self.path.to_str().map_err(|_| denied)?;
        validate_ai_file_path(path).map_err(|_| denied)?;
        let entity = self.editor.as_ref().ok_or("此文件不支持作为 AI 附件。")?;
        let editor = entity.read(cx);
        if source.editor != entity.entity_id() || editor.text() != &source.text {
            return Err("文件内容已变化，请重新打开「问 AI」菜单。");
        }
        let text = editor.value();
        if text.is_empty() {
            return Err("当前文件为空，暂无内容可附加。");
        }
        let full = 0..text.len();
        let selections = if source.has_selection() {
            source.ranges.as_ref()
        } else {
            std::slice::from_ref(&full)
        };

        let mut snippet = format!("{}\n", redact(path));
        let mut first = None;
        let mut last = 0;
        let mut truncated = false;
        let mut private_key = false;
        let mut offset = 0;
        let mut selection = 0;
        let suffix = format!("\n… {}", tr("已截断"));
        'lines: for (index, line) in text.split_inclusive('\n').enumerate() {
            if selection == selections.len() {
                break;
            }
            let start = offset;
            offset += line.len();
            private_key |= line.contains("-----BEGIN ") && line.contains("PRIVATE KEY-----");
            let in_key = private_key;
            if line.contains("-----END ") && line.contains("PRIVATE KEY-----") {
                private_key = false;
            }
            if selections[selection].start >= offset {
                continue;
            }
            // Quoted JSON keys can hide a token assignment from a plain-text matcher.
            let hidden = in_key || redact(line) != line || {
                let plain = line.replace(['"', '\''], "");
                plain != line && redact(&plain) != plain
            };
            while let Some(range) = selections.get(selection).filter(|r| r.start < offset) {
                let from = range.start.max(start) - start;
                let to = range.end.min(offset) - start;
                let part = if hidden {
                    "[REDACTED]"
                } else {
                    line[from..to].trim_end_matches(['\r', '\n'])
                };
                let number = index + 1;
                let prefix = format!("{number} | ");
                let room = MAX_SNIPPET_BYTES
                    .saturating_sub(snippet.len() + prefix.len() + 1 + suffix.len());
                if room == 0 {
                    truncated = true;
                    break 'lines;
                }
                first.get_or_insert(number);
                last = number;
                snippet.push_str(&prefix);
                snippet.push_str(&part[..part.floor_char_boundary(room.min(part.len()))]);
                snippet.push('\n');
                if room < part.len() {
                    truncated = true;
                    break 'lines;
                }
                if range.end > offset {
                    continue 'lines;
                }
                selection += 1;
            }
        }
        let first = first.ok_or("当前文件为空，暂无内容可附加。")?;
        let mut label = format!("{} · L{first}", redact(&self.name));
        if last != first {
            label.push_str(&format!("–{last}"));
        }
        if truncated {
            label.push_str(&format!(" · {}", tr("已截断")));
            snippet.push_str(&suffix);
        }
        Ok((label, snippet))
    }

    pub(super) fn apply_reload(
        &mut self,
        original: &SharedString,
        text: String,
        window: &mut Window,
        cx: &mut App,
    ) -> bool {
        let Some(editor) = self.editor.as_ref() else {
            return false;
        };
        if self.saving || editor.read(cx).value() != *original {
            return false;
        }
        self.saved = text.clone();
        editor.update(cx, |editor, cx| editor.set_value(text, window, cx));
        true
    }
}

impl IdeState {
    pub(super) fn matches_ai_write(&self, connection_id: &str, action_id: Option<&str>) -> bool {
        self.profile.as_ref().is_some_and(|profile| {
            !connection_id.is_empty()
                && profile.id == connection_id
                && match &self.file_switch {
                    Some(action) => {
                        Some(action.id.as_str()) == action_id && self.user == action.target_user
                    }
                    None => action_id.is_none() && self.user == profile.username,
                }
        })
    }
}

impl KunTerminalApp {
    pub(super) fn ask_ide_ai(
        &mut self,
        source: IdeAiSource,
        question: IdeQuestion,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(doc) = self.ide.documents.iter().find(|doc| {
            self.ide.active.as_ref() == Some(&doc.path)
                && doc
                    .editor
                    .as_ref()
                    .is_some_and(|editor| editor.entity_id() == source.editor)
        }) else {
            return;
        };
        let (label, snippet) = match doc.ai_snippet(&source, cx) {
            Ok(attachment) => attachment,
            Err(message) => {
                self.ide.feedback(false, message, cx);
                return;
            }
        };
        let host = AiHost::for_ide(&self.ide, cx);
        let panel = self.terminal_workspace.read(cx).ai_panel.clone();
        if self.ide.layout.ai_collapsed {
            self.ide.layout.ai_collapsed = false;
            self.ide.reveal_active_tab();
            self.record_layout(cx);
        }
        panel.update(cx, |panel, cx| {
            panel.attach_ide_snippet(host, question.prompt(), label, snippet, window, cx);
        });
    }

    pub(crate) fn attach_ide_text_snippet(
        &mut self,
        path: &RemotePath,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let trimmed = text.trim();
        if trimmed.is_empty() || self.ide.prompt.is_some() {
            return;
        }
        let Some(doc) = self
            .ide
            .documents
            .iter()
            .find(|doc| &doc.path == path && self.ide.active.as_ref() == Some(&doc.path))
        else {
            return;
        };
        let Ok(path_str) = path.to_str() else {
            self.ide
                .feedback(false, "此文件路径不支持作为 AI 附件。", cx);
            return;
        };
        let snippet: String = format!("{}\n{}\n", redact(path_str), text.trim())
            .chars()
            .take(MAX_SNIPPET_BYTES)
            .collect();
        let label = redact(&doc.name);
        let host = AiHost::for_ide(&self.ide, cx);
        let panel = self.terminal_workspace.read(cx).ai_panel.clone();
        if self.ide.layout.ai_collapsed {
            self.ide.layout.ai_collapsed = false;
            self.ide.reveal_active_tab();
            self.record_layout(cx);
        }
        panel.update(cx, |panel, cx| {
            panel.attach_ide_snippet(host, "", label, snippet, window, cx);
        });
    }

    pub(crate) fn ide_ai_write_conflict(&self, connection_id: &str, path: &str, cx: &App) -> bool {
        self.ide
            .profile
            .as_ref()
            .is_some_and(|p| p.id == connection_id)
            && self
                .ide
                .documents
                .iter()
                .any(|doc| doc.path.as_bytes() == path.as_bytes() && (doc.saving || doc.dirty(cx)))
    }

    pub(crate) fn ide_ai_file_written(
        &mut self,
        connection_id: &str,
        switch_action_id: Option<&str>,
        path: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.ide.matches_ai_write(connection_id, switch_action_id)
            || validate_ai_file_path(path).is_err()
        {
            return;
        }
        let path = RemotePath::from(path);
        if !self.ide.pending_ai_writes.contains(&path) {
            self.ide.pending_ai_writes.push(path);
        }
        self.refresh_ide_ai_writes(window, cx);
        // Existing IDE operations notify when their busy/loading flags clear.
        // Retry then, without polling or interrupting a save in progress.
        if !self.ide.pending_ai_writes.is_empty() && self.ide.ai_refresh_observer.is_none() {
            self.ide.ai_refresh_observer =
                Some(cx.observe_in(&cx.entity(), window, |app, _, window, cx| {
                    app.refresh_ide_ai_writes(window, cx);
                }));
        }
        cx.notify();
    }

    fn refresh_ide_ai_writes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        while !self.ide.busy
            && let Some(index) = self
                .ide
                .pending_ai_writes
                .iter()
                .position(|path| !self.ide.loading.contains(&remote_parent(path)))
        {
            let path = self.ide.pending_ai_writes.remove(index);
            let parent = remote_parent(&path);
            if self
                .ide
                .folders
                .iter()
                .any(|folder| folder.directory.path == parent)
            {
                self.read_ide_folder(parent, false, window, cx);
            }
            if let Some(doc) = self.ide.documents.iter().find(|doc| doc.path == path) {
                if doc.dirty(cx) || doc.saving {
                    self.ide
                        .feedback(false, "AI 已更新远端文件，已保留编辑器中的本地修改。", cx);
                } else {
                    self.reload_ide_document(path, window, cx);
                }
            }
        }
        if self.ide.pending_ai_writes.is_empty() {
            self.ide.ai_refresh_observer = None;
        }
    }
}
