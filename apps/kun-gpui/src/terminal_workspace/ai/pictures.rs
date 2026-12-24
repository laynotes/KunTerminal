//! In-memory image tiles and previews. Only attachment names go into persisted history.
use std::io::Cursor;
use std::sync::Arc;

use base64::Engine;
use gpui_kit::assets::IconName;
use gpui_kit::base::TestSupportExt;
use gpui_kit::component::WindowExt;
use gpui_kit::{
    AnyElement, App, AppContext, Context, Entity, FontWeight, Render, RenderImage, SharedString,
    Window, div, img, prelude::*, px,
};
use image::ImageDecoder;
use kun_core::ai::Attachment;
use uuid::Uuid;

use super::AiPanel;
use crate::i18n::tr;
use crate::theme::KunTheme;
use crate::views::controls::small_icon_button;

pub(super) struct DraftImage {
    pub id: SharedString,
    pub loaded: Option<(Attachment, Entity<Picture>)>,
}

pub(super) enum Picture {
    Loading,
    Ready(Arc<RenderImage>),
    Failed,
}

impl Picture {
    pub(super) fn into_view(self, cx: &mut App) -> Entity<Self> {
        cx.new(|cx: &mut Context<Self>| {
            cx.on_release(|view, cx| {
                if let Self::Ready(image) = view {
                    cx.drop_image(image.clone(), None);
                }
            })
            .detach();
            self
        })
    }
}

impl Render for Picture {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let container = div().size_full().flex().items_center().justify_center();
        match self {
            Self::Loading => container.child(tr("正在处理图片…")).into_any_element(),
            Self::Ready(image) => container
                .id("ai-preview-ready")
                .test_support()
                .child(img(image.clone()).size_full())
                .into_any_element(),
            Self::Failed => container.child(tr("图片预览失败")).into_any_element(),
        }
    }
}

// Decode one frame off the UI thread, bounded independently of the encoded file size.
pub(super) fn decode(bytes: &[u8], edge: u32) -> Option<Arc<RenderImage>> {
    let mut reader = image::ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(16384);
    limits.max_image_height = Some(16384);
    limits.max_alloc = Some(128 * 1024 * 1024);
    reader.limits(limits);
    let mut decoder = reader.into_decoder().ok()?;
    if decoder.total_bytes() > 128 * 1024 * 1024 {
        return None;
    }
    let orientation = decoder.orientation().ok()?;
    let mut image = image::DynamicImage::from_decoder(decoder).ok()?;
    image.apply_orientation(orientation);
    if image.width().max(image.height()) > edge {
        image = image.thumbnail(edge, edge);
    }
    let mut bgra = image.into_rgba8();
    for pixel in bgra.pixels_mut() {
        pixel.0.swap(0, 2);
    }
    Some(Arc::new(RenderImage::new(vec![image::Frame::new(bgra)])))
}

pub(super) fn label(index: usize) -> String {
    format!("{} #{}", tr("图片"), index + 1)
}

fn preview(index: usize, attachment: &Attachment, window: &mut Window, cx: &mut App) {
    let Some((_, encoded)) = attachment.data_url.split_once(',') else {
        return;
    };
    let encoded = encoded.to_owned();
    let title = format!("{} · {}", label(index), attachment.name);
    let view = Picture::Loading.into_view(cx);
    view.update(cx, |_, cx| {
        let task = cx.background_executor().spawn(async move {
            let bytes = base64::engine::general_purpose::STANDARD
                .decode(encoded)
                .ok()?;
            decode(&bytes, 2560)
        });
        cx.spawn(async move |this, cx| {
            let image = task.await;
            let _ = this.update(cx, |view, cx| {
                *view = image.map(Picture::Ready).unwrap_or(Picture::Failed);
                cx.notify();
            });
        })
        .detach();
    });
    window.open_dialog(cx, move |dialog, window, _| {
        let viewport = window.viewport_size();
        dialog
            .centered()
            .w((viewport.width * 0.90).min(px(1280.)))
            .title(title.clone())
            .close_button(true)
            .overlay_closable(true)
            .child(
                div()
                    .id("ai-image-preview")
                    .test_support()
                    .w_full()
                    .h((viewport.height * 0.72).min(px(960.)))
                    .child(view.clone()),
            )
    });
}

fn tile(
    index: usize,
    image: Option<&Entity<Picture>>,
    theme: &KunTheme,
    cx: &App,
) -> impl IntoElement + use<> {
    let pixels = image.and_then(|view| match view.read(cx) {
        Picture::Ready(image) => Some(image.clone()),
        _ => None,
    });
    div()
        .relative()
        .size(px(56.))
        .overflow_hidden()
        .rounded(px(8.))
        .border_1()
        .border_color(theme.line)
        .bg(theme.surface)
        .hover(|s| s.border_color(theme.primary))
        .when_some(pixels, |el, data| {
            el.cursor_pointer().child(img(data).size_full())
        })
        .child(
            div()
                .absolute()
                .left(px(2.))
                .bottom(px(2.))
                .rounded(px(5.))
                .px(px(4.))
                .py(px(1.))
                .bg(theme.surface.opacity(0.94))
                .text_color(theme.text)
                .font_weight(FontWeight::SEMIBOLD)
                .text_size(px(10.5))
                .child(format!("#{}", index + 1)),
        )
}

impl AiPanel {
    pub(super) fn preview_draft_image(
        &self,
        id: &SharedString,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some((index, image)) = self
            .copilot
            .attachments
            .iter()
            .enumerate()
            .find(|(_, image)| &image.id == id)
            && let Some((attachment, _)) = &image.loaded
        {
            preview(index, attachment, window, cx);
        }
    }

    pub(super) fn draft_thumbnail(
        &self,
        index: usize,
        image: &DraftImage,
        theme: &KunTheme,
        cx: &Context<Self>,
    ) -> AnyElement {
        let id = image.id.clone();
        let remove = id.clone();
        let thumb = image.loaded.as_ref().map(|(_, image)| image);
        div()
            .relative()
            .flex_shrink_0()
            .pt(px(4.))
            .pr(px(4.))
            .child(
                div()
                    .id(("ai-draft-image", index))
                    .test_support()
                    .aria_label(label(index))
                    .on_click(cx.listener(move |panel, _, window, cx| {
                        panel.preview_draft_image(&id, window, cx)
                    }))
                    .child(tile(index, thumb, theme, cx)),
            )
            .child(
                div()
                    .absolute()
                    .right(px(0.))
                    .top(px(0.))
                    .rounded_full()
                    .bg(theme.surface)
                    .border_1()
                    .border_color(theme.line)
                    .child(
                        small_icon_button(
                            SharedString::from(format!("ai-remove-{index}")),
                            IconName::X,
                            tr("移除图片"),
                        )
                        .size(px(17.))
                        .rounded_full()
                        .on_click(cx.listener(
                            move |panel, _, window, cx| {
                                cx.stop_propagation();
                                panel.remove_image(&remove, window, cx);
                            },
                        )),
                    ),
            )
            .into_any_element()
    }

    pub(super) fn sent_thumbnail(
        &self,
        turn_idx: usize,
        turn_id: Uuid,
        index: usize,
        thumb: &Entity<Picture>,
        theme: &KunTheme,
        cx: &Context<Self>,
    ) -> AnyElement {
        div()
            .id(SharedString::from(format!(
                "ai-sent-image-{turn_idx}-{index}"
            )))
            .test_support()
            .aria_label(label(index))
            .flex_shrink_0()
            .on_click(cx.listener(move |panel, _, window, cx| {
                if let Some(attachment) = panel
                    .copilot
                    .turns
                    .iter()
                    .find(|t| t.id == turn_id)
                    .and_then(|t| t.images.get(index))
                {
                    preview(index, attachment, window, cx);
                }
            }))
            .child(tile(index, Some(thumb), theme, cx))
            .into_any_element()
    }
}
