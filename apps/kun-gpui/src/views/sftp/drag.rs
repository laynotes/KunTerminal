use std::sync::Arc;

use gpui_kit::assets::IconName;
use gpui_kit::component::Icon;
use gpui_kit::{
    App, Context, EntityId, ExternalPaths, FontWeight, WeakEntity, Window, div, prelude::*, px,
};

use crate::app::KunTerminalApp;
use crate::app::sftp::{BrowsePath, SftpAction, Side, TransferFile, TransferSource};
use crate::theme::KunTheme;

use super::dispatch;

struct FileDrag {
    owner: EntityId,
    side: Side,
    files: Arc<[TransferFile]>,
}

struct Preview {
    label: String,
    theme: KunTheme,
}

impl Render for Preview {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .w(px(216.0))
            .h(px(34.0))
            .px(px(10.0))
            .flex()
            .items_center()
            .gap(px(8.0))
            .bg(self.theme.surface)
            .border_1()
            .border_color(self.theme.primary)
            .rounded(px(6.0))
            .shadow_lg()
            .text_xs()
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(self.theme.text)
            .child(
                Icon::new(IconName::Files)
                    .size(px(14.0))
                    .text_color(self.theme.accent_text()),
            )
            .child(div().min_w_0().truncate().child(self.label.clone()))
    }
}

pub(super) fn source<E: StatefulInteractiveElement>(
    element: E,
    side: Side,
    files: Arc<[TransferFile]>,
    theme: &KunTheme,
    app: &WeakEntity<KunTerminalApp>,
) -> E {
    let theme = theme.clone();
    element.on_drag(
        FileDrag {
            owner: app.entity_id(),
            side,
            files,
        },
        move |drag, _, _, cx| {
            let label = if let [file] = drag.files.as_ref() {
                file.name.clone()
            } else {
                format!("{} {}", drag.files.len(), crate::i18n::tr("个项目"))
            };
            cx.stop_propagation();
            cx.new(|_| Preview {
                label,
                theme: theme.clone(),
            })
        },
    )
}

pub(super) fn target<E: InteractiveElement>(
    element: E,
    side: Side,
    ready: bool,
    theme: &KunTheme,
    app: &WeakEntity<KunTerminalApp>,
) -> E {
    let owner = app.entity_id();
    let app_internal = app.clone();
    let app_external = app.clone();
    let (outline, background) = (theme.primary, theme.primary_soft);
    element
        .can_drop(move |payload, _, _| {
            ready
                && (payload
                    .downcast_ref::<FileDrag>()
                    .is_some_and(|drag| drag.owner == owner && drag.side != side)
                    || payload.is::<ExternalPaths>())
        })
        .drag_over::<FileDrag>(move |style, drag, _, _| {
            if ready && drag.owner == owner && drag.side != side {
                style.border_1().border_color(outline).bg(background)
            } else {
                style
            }
        })
        .drag_over::<ExternalPaths>(move |style, _, _, _| {
            if ready {
                style.border_1().border_color(outline).bg(background)
            } else {
                style
            }
        })
        .on_drop(move |drag: &FileDrag, window, cx| {
            dispatch(
                &app_internal,
                SftpAction::TransferFiles(side, drag.files.clone()),
                window,
                cx,
            );
        })
        .on_drop(move |paths: &ExternalPaths, window, cx| {
            external_drop(&app_external, side, paths, window, cx);
        })
}

fn external_drop(
    app: &WeakEntity<KunTerminalApp>,
    target: Side,
    paths: &ExternalPaths,
    window: &mut Window,
    cx: &mut App,
) {
    let files = paths
        .paths()
        .iter()
        .filter_map(|path| {
            let name = path.file_name()?.to_string_lossy().into_owned();
            Some(TransferFile {
                name,
                source: TransferSource::new(target.other(), BrowsePath::Local(path.clone())),
                kind: kun_core::sftp::EntryKind::Other,
                bytes: None,
            })
        })
        .collect();
    dispatch(app, SftpAction::TransferFiles(target, files), window, cx);
}
