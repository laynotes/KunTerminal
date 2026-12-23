//! Only explicit paste events in the AI textarea may add clipboard images.
//! Ordinary strings, including strings that look like paths, stay text.
use std::fs::File;
use std::io::{Cursor, Read};
use std::path::PathBuf;

use base64::Engine;
use gpui_kit::{ClipboardEntry, ClipboardItem, Context, ImageFormat, PathPromptOptions};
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
    fn pending_image_count(&self) -> usize {
        self.image_jobs
            .values()
            .filter(|(scope, _)| scope == &self.active_scope)
            .map(|(_, count)| count)
            .sum()
    }

    pub(in crate::terminal_workspace::ai) fn loading_images(&self) -> bool {
        self.pending_image_count() != 0
    }

    // Old dialogs or decoder jobs may finish after a new chat on the same host.
    pub(in crate::terminal_workspace::ai) fn reset_images(&mut self) {
        self.image_jobs
            .retain(|_, (scope, _)| scope != &self.active_scope);
        self.attachments.clear();
    }
}

impl AiPanel {
    pub(super) fn attach_ai_image(&mut self, cx: &mut Context<Self>) {
        let scope = self.copilot.active_scope.clone();
        let dialog = Uuid::new_v4();
        self.copilot.image_jobs.insert(dialog, (scope.clone(), 0));
        let selection = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some(tr("选择 PNG、JPEG、GIF 或 WebP 图片").into()),
        });
        cx.spawn(async move |this, cx| {
            let selected = selection.await;
            let _ = this.update(cx, |panel, cx| {
                if panel.copilot.image_jobs.remove(&dialog).is_some()
                    && panel.copilot.active_scope == scope
                    && let Ok(Ok(Some(paths))) = selected
                {
                    panel.add_images(paths.into_iter().map(Source::File).collect(), cx);
                }
            });
        })
        .detach();
    }

    pub(super) fn paste_ai_images(&mut self, item: &ClipboardItem, cx: &mut Context<Self>) -> bool {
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
        self.add_images(images, cx);
        true
    }

    fn add_images(&mut self, sources: Vec<Source>, cx: &mut Context<Self>) {
        let scope = self.copilot.active_scope.clone();
        let pending = self.copilot.pending_image_count();
        let count = sources.len();
        if !cx.global::<AiProviders>().supports_images() {
            self.copilot.error = Some(ai_error(
                tr("当前模型未开启图片输入，请启用多模态或切换模型。"),
                cx,
            ));
        } else if self.copilot.attachments.len() + pending + count > MAX_IMAGES {
            self.copilot.error = Some(ai_error(tr("每条消息最多附加 4 张图片。"), cx));
        } else if count > 0 {
            let job = Uuid::new_v4();
            self.copilot.image_jobs.insert(job, (scope, count));
            // Language is UI-thread local.
            let basename = tr("剪贴板图片");
            let images = cx.background_executor().spawn(async move {
                sources
                    .into_iter()
                    .map(|source| source.read(basename))
                    .collect::<Result<Vec<_>, String>>()
            });
            cx.spawn(async move |this, cx| {
                let result = images.await;
                let _ = this.update(cx, |panel, cx| {
                    let Some((scope, _)) = panel.copilot.image_jobs.remove(&job) else {
                        return;
                    };
                    if panel.copilot.active_scope != scope {
                        if let Ok(images) = result
                            && let Some(draft) = panel.copilot.saved_scopes.get_mut(&scope)
                        {
                            draft.attachments.extend(images);
                        }
                        return;
                    }
                    match result {
                        Ok(images) => panel.copilot.attachments.extend(images),
                        Err(err) => {
                            panel.copilot.error = Some(ai_error(crate::i18n::error(&err), cx))
                        }
                    }
                    cx.notify();
                });
            })
            .detach();
        }
        cx.notify();
    }
}

impl Source {
    fn read(self, basename: &str) -> Result<Attachment, String> {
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
        let encoded = base64::engine::general_purpose::STANDARD.encode(bytes);
        Ok(Attachment {
            name: name.unwrap_or_else(|| format!("{basename}.{suffix}")),
            data_url: format!("data:image/{suffix};base64,{encoded}"),
        })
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
