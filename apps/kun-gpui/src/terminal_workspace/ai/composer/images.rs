//! Only explicit paste events in the AI textarea may add clipboard images.
//! Ordinary strings, including strings that look like paths, stay text.
use std::fs::File;
use std::io::{Cursor, Read};
use std::path::PathBuf;
use std::sync::Arc;

use super::super::pictures::{self, DraftImage, Picture};
use base64::Engine;
use gpui_kit::component::input::{InlineToken, InputContent};
use gpui_kit::{
    ClipboardEntry, ClipboardItem, Context, ImageFormat, PathPromptOptions, RenderImage,
    SharedString, Window,
};
use kun_core::ai::Attachment;
use uuid::Uuid;

use super::super::{AiPanel, Copilot, ai_error};
use crate::app::ai_settings::AiProviders;
use crate::i18n::tr;

const MAX_IMAGES: usize = 4;
const IMAGE_LIMIT: usize = 5 * 1024 * 1024;
const TOO_LARGE: &str = "单张图片不能超过 5 MiB。";
const INVALID: &str = "无法读取剪贴板图片，请换用 PNG 或 JPEG。";

enum Source {
    File(PathBuf),
    Clipboard(ImageFormat, Vec<u8>),
}

impl Copilot {
    pub(in crate::terminal_workspace::ai) fn loading_images(&self) -> bool {
        self.attachments.iter().any(|image| image.loaded.is_none())
    }
}

fn token(id: SharedString, index: usize) -> InlineToken {
    let label = pictures::label(index);
    InlineToken::new(id, format!("[{label}]")).with_label(label)
}

// Edit only real tokens, never lookalike text typed or quoted by the user.
fn renumber(content: InputContent, images: &[DraftImage], cursor: usize) -> (InputContent, usize) {
    let mut new_cursor = cursor;
    let mut text = String::new();
    let mut tokens = vec![];
    let mut start = 0;
    for span in content.tokens() {
        let range = span.range();
        text.push_str(&content.text()[start..range.start]);
        if let Some(index) = images
            .iter()
            .position(|image| &image.id == span.token().id())
        {
            let replacement = token(images[index].id.clone(), index);
            let offset = text.len();
            text.push_str(replacement.text());
            tokens.push((offset..text.len(), replacement));
        }
        if range.end <= cursor {
            // Account for removals before the caret.
            new_cursor = cursor - range.end + text.len();
        }
        start = range.end;
    }
    text.push_str(&content.text()[start..]);
    let mut updated = InputContent::new(text);
    for (range, token) in tokens {
        // A combining mark typed next to a token may have joined its last
        // character. Keep the text if the editor can no longer mark that span.
        if let Ok(next) = updated.clone().with_token(range, token) {
            updated = next;
        }
    }
    (updated, new_cursor)
}

impl AiPanel {
    pub(in crate::terminal_workspace::ai) fn reset_images(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.copilot.image_dialog = None;
        self.copilot.attachments.clear();
        self.sync_image_tokens(window, cx);
    }

    pub(in crate::terminal_workspace::ai) fn remove_image(
        &mut self,
        id: &SharedString,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.copilot.attachments.retain(|image| &image.id != id);
        self.sync_image_tokens(window, cx);
        self.focus_ai_input(window, cx);
        cx.notify();
    }

    pub(in crate::terminal_workspace::ai) fn sync_image_tokens(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let state = &mut self.copilot;
        let tokens = state.input.read(cx).tokens();
        let before = state.attachments.len();
        state
            .attachments
            .retain(|image| tokens.iter().any(|span| span.token().id() == &image.id));
        if before == state.attachments.len() && tokens.len() == before {
            return;
        }
        state.input.update(cx, |input, cx| {
            let (content, cursor) = renumber(input.content(), &state.attachments, input.cursor());
            input.set_value(content, window, cx);
            input.set_selected_range(cursor..cursor, cx);
        });
    }

    pub(super) fn attach_ai_image(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let dialog = Uuid::new_v4();
        self.copilot.image_dialog = Some(dialog);
        let selection = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some(tr("选择 PNG、JPEG、GIF 或 WebP 图片").into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let selected = selection.await;
            let _ = this.update_in(cx, |panel, window, cx| {
                if panel.copilot.image_dialog != Some(dialog) {
                    return;
                }
                panel.copilot.image_dialog = None;
                if let Ok(Ok(Some(paths))) = selected {
                    panel.add_images(paths.into_iter().map(Source::File).collect(), window, cx);
                }
            });
        })
        .detach();
    }

    pub(super) fn paste_ai_images(
        &mut self,
        item: &ClipboardItem,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let mut images = Vec::new();
        for entry in &item.entries {
            match entry {
                ClipboardEntry::Image(img) => {
                    let limit = if matches!(img.format, ImageFormat::Tiff | ImageFormat::Bmp) {
                        64 * 1024 * 1024
                    } else {
                        IMAGE_LIMIT
                    };
                    if img.bytes.len() > limit {
                        self.copilot.error = Some(ai_error(tr(TOO_LARGE), cx));
                        cx.notify();
                        return true;
                    }
                    if images.len() >= MAX_IMAGES {
                        self.copilot.error = Some(ai_error(tr("每条消息最多附加 4 张图片。"), cx));
                        cx.notify();
                        return true;
                    }
                    images.push(Source::Clipboard(img.format, img.bytes.clone()));
                }
                ClipboardEntry::ExternalPaths(paths) => {
                    for path in paths.paths() {
                        let ext = path
                            .extension()
                            .and_then(|e| e.to_str())
                            .unwrap_or_default();
                        if !matches!(
                            ext.to_ascii_lowercase().as_str(),
                            "png" | "jpg" | "jpeg" | "gif" | "webp"
                        ) {
                            return false;
                        }
                        images.push(Source::File(path.clone()));
                    }
                }
                ClipboardEntry::String(_) => {}
            }
        }
        if images.is_empty() {
            return false;
        }
        self.add_images(images, window, cx);
        true
    }

    fn add_images(&mut self, sources: Vec<Source>, window: &mut Window, cx: &mut Context<Self>) {
        if !cx.global::<AiProviders>().supports_images() {
            self.copilot.error = Some(ai_error(
                tr("当前模型未开启图片输入，请启用多模态或切换模型。"),
                cx,
            ));
        } else if self.copilot.attachments.len() + sources.len() > MAX_IMAGES {
            self.copilot.error = Some(ai_error(tr("每条消息最多附加 4 张图片。"), cx));
        } else {
            // Reserve each number at the paste caret, before decoders can finish out of order.
            let basename = tr("剪贴板图片");
            for source in sources {
                let id = SharedString::from(Uuid::new_v4().to_string());
                let reference = token(id.clone(), self.copilot.attachments.len());
                if self
                    .copilot
                    .input
                    .update(cx, |input, cx| {
                        input.replace_with_token(reference, window, cx)
                    })
                    .is_err()
                {
                    self.copilot.error = Some(ai_error(tr("无法插入图片引用，请重试。"), cx));
                    break;
                }
                self.copilot.attachments.push(DraftImage {
                    id: id.clone(),
                    loaded: None,
                });
                let scope = self.copilot.active_scope.clone();
                let image = cx
                    .background_executor()
                    .spawn(async move { source.read(basename) });
                cx.spawn_in(window, async move |this, cx| {
                    let result = image.await;
                    let _ = this.update_in(cx, |panel, window, cx| {
                        panel.finish_image(&scope, &id, result, window, cx);
                    });
                })
                .detach();
            }
            self.focus_ai_input(window, cx);
        }
        cx.notify();
    }

    fn finish_image(
        &mut self,
        scope: &str,
        id: &SharedString,
        result: Result<(Attachment, Arc<RenderImage>), String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let state = &mut self.copilot;
        let active = state.active_scope == scope;
        let images = if active {
            &mut state.attachments
        } else if let Some(saved) = state.saved_scopes.get_mut(scope) {
            &mut saved.attachments
        } else {
            return;
        };
        let Some(index) = images.iter().position(|image| &image.id == id) else {
            return;
        };
        match result {
            Ok((attachment, thumb)) => {
                images[index].loaded = Some((attachment, Picture::Ready(thumb).into_view(cx)));
            }
            Err(err) => {
                images.remove(index);
                if active {
                    self.sync_image_tokens(window, cx);
                    self.copilot.error = Some(ai_error(crate::i18n::error(&err), cx));
                } else if let Some(saved) = state.saved_scopes.get_mut(scope) {
                    saved.draft = saved
                        .draft
                        .take()
                        .map(|content| renumber(content, &saved.attachments, 0).0);
                }
            }
        }
        cx.notify();
    }
}

impl Source {
    fn read(self, basename: &str) -> Result<(Attachment, Arc<RenderImage>), String> {
        let (name, bytes) = match self {
            Source::File(path) => {
                if !path.is_file() {
                    return Err("请选择 PNG、JPEG、GIF 或 WebP 图片。".into());
                }
                let mut bytes = Vec::new();
                File::open(&path)
                    .and_then(|file| file.take(IMAGE_LIMIT as u64 + 1).read_to_end(&mut bytes))
                    .map_err(|e| e.to_string())?;
                (
                    path.file_name().map(|n| n.to_string_lossy().into_owned()),
                    bytes,
                )
            }
            Source::Clipboard(format, bytes) => {
                // macOS applications can provide TIFF only, Windows can provide BMP.
                // Convert on the background executor and cap the final PNG as usual.
                let bytes = match format {
                    ImageFormat::Tiff => to_png(bytes, image::ImageFormat::Tiff)?,
                    ImageFormat::Bmp => to_png(bytes, image::ImageFormat::Bmp)?,
                    _ => bytes,
                };
                (None, bytes)
            }
        };
        if bytes.len() > IMAGE_LIMIT {
            return Err(TOO_LARGE.into());
        }
        let suffix = if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
            "png"
        } else if bytes.starts_with(b"\xff\xd8\xff") {
            "jpeg"
        } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
            "gif"
        } else if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") {
            "webp"
        } else {
            return Err("请选择 PNG、JPEG、GIF 或 WebP 图片。".into());
        };
        let thumb = pictures::decode(&bytes, 144).ok_or(INVALID)?;
        let encoded = base64::engine::general_purpose::STANDARD.encode(bytes);
        Ok((
            Attachment {
                name: name.unwrap_or_else(|| format!("{basename}.{suffix}")),
                data_url: format!("data:image/{suffix};base64,{encoded}"),
            },
            thumb,
        ))
    }
}

fn to_png(bytes: Vec<u8>, format: image::ImageFormat) -> Result<Vec<u8>, String> {
    let mut reader = image::ImageReader::with_format(Cursor::new(bytes), format);
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(16384);
    limits.max_image_height = Some(16384);
    limits.max_alloc = Some(128 * 1024 * 1024);
    reader.limits(limits);
    let decoded = reader.decode().map_err(|_| INVALID)?;
    let mut out = Cursor::new(Vec::new());
    decoded
        .write_to(&mut out, image::ImageFormat::Png)
        .map_err(|_| INVALID)?;
    Ok(out.into_inner())
}
