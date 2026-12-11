mod conflict;
mod drag;
mod endpoint;
mod transfer_queue;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui_kit::assets::IconName;
use gpui_kit::base::{Button, Checkbox, CheckboxState};
use gpui_kit::component::input::Input;
use gpui_kit::component::menu::{ContextMenuExt, PopupMenuItem};
use gpui_kit::component::{Icon, Sizable};
use gpui_kit::{
    AnyElement, App, Context, ElementId, FontWeight, Hsla, KeyDownEvent, PathBuilder, Pixels,
    SharedString, WeakEntity, Window, canvas, div, point, prelude::*, px, uniform_list,
};
use kun_core::sftp::{DirectoryEntry, EntryKind, RemotePath};
use kun_proto::Connection;

use crate::app::KunTerminalApp;
use crate::app::sftp::{
    FilePane, SftpAction, SftpUi, Side, SortColumn, TransferFile, TransferSource,
    display_local_path,
};
use crate::theme::{KunTheme, ThemeMode};

pub(crate) use conflict::render_transfer_conflict;

const MONO_FONT: &str = if cfg!(target_os = "macos") {
    "Menlo"
} else if cfg!(target_os = "windows") {
    "Consolas"
} else {
    "DejaVu Sans Mono"
};

pub(crate) fn render_sftp_view(
    profiles: &[Connection],
    state: &SftpUi,
    ssh_busy: bool,
    theme: &KunTheme,
    width: Pixels,
    cx: &Context<KunTerminalApp>,
) -> AnyElement {
    let app = cx.weak_entity();
    let split = width >= px(1024.0);
    let wide_heading = width >= px(1280.0);
    let content_width = width - px(56.0);
    let pane_width = if split {
        content_width / 2.0
    } else {
        content_width
    };
    let endpoint_width = if wide_heading {
        px(300.0)
    } else {
        (pane_width - px(25.0)).max(px(160.0))
    };
    let left_endpoint = endpoint::local(endpoint_width, state, theme, &app);
    let right_endpoint =
        endpoint::remote(endpoint_width, profiles, state, ssh_busy, theme, &app, cx);

    let local = Pane {
        side: Side::Local,
        files: &state.local,
        breadcrumbs: local_crumbs(&state.local_path()),
        endpoint: left_endpoint,
        to_source: |path: &PathBuf| TransferSource::Local(path.clone()),
    };
    let remote = Pane {
        side: Side::Remote,
        files: &state.remote,
        breadcrumbs: remote_crumbs(&state.remote_path()),
        endpoint: right_endpoint,
        to_source: |path: &RemotePath| TransferSource::Remote(path.clone()),
    };

    div()
        .size_full()
        .flex()
        .flex_col()
        .bg(theme.surface)
        .text_color(theme.text)
        .child(
            div()
                .flex_1()
                .min_h_0()
                .w_full()
                .flex()
                .overflow_hidden()
                .when(!split, |el| el.flex_col())
                .child(local.render(state, theme, &app, split, wide_heading, false))
                .child(remote.render(state, theme, &app, split, wide_heading, width >= px(1536.0))),
        )
        .children(transfer_queue::render(state, theme, &app))
        .into_any_element()
}

struct Pane<'a, P, F> {
    side: Side,
    files: &'a FilePane<P>,
    breadcrumbs: Vec<(String, SftpAction)>,
    endpoint: AnyElement,
    to_source: F,
}

impl<P: Clone + PartialEq + 'static, F: Fn(&P) -> TransferSource + Copy + 'static> Pane<'_, P, F> {
    fn render(
        self,
        state: &SftpUi,
        theme: &KunTheme,
        app: &WeakEntity<KunTerminalApp>,
        split: bool,
        wide_heading: bool,
        show_status: bool,
    ) -> AnyElement {
        let Self {
            side,
            files,
            breadcrumbs,
            endpoint,
            to_source,
        } = self;
        let local = side == Side::Local;
        let can_browse = state.can_browse(side);
        let picked = files.selected.len();
        let transfer_enabled = state.can_transfer() && picked != 0;
        let path_editor = if state.editing_address == Some(side) {
            editable_path(side, &files.address, theme, app)
        } else {
            render_crumbs(side, breadcrumbs, can_browse, theme, app)
        };

        let pane = div()
            .id(if local {
                "sftp-left-pane"
            } else {
                "sftp-right-pane"
            })
            .flex_1()
            .min_h_0()
            .min_w_0()
            .p(px(12.0))
            .flex()
            .flex_col()
            .bg(theme.surface)
            .border_color(theme.line)
            .when(local && split, |el| el.border_r_1())
            .when(local && !split, |el| el.border_b_1())
            .child(
                div()
                    .flex_shrink_0()
                    .mb(px(12.0))
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .flex()
                            .justify_between()
                            .gap(px(12.0))
                            .when(wide_heading, |el| el.items_center())
                            .when(!wide_heading, |el| el.flex_col())
                            .child(
                                div()
                                    .text_size(px(10.0))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(theme.secondary_text())
                                    .child(if local {
                                        "⇤  左侧端点"
                                    } else {
                                        "⇥  右侧端点"
                                    }),
                            )
                            .child(
                                div()
                                    .min_w_0()
                                    .flex()
                                    .items_center()
                                    .gap(px(8.0))
                                    .child(endpoint)
                                    .when(show_status, |el| {
                                        el.child(endpoint::status(state, theme))
                                    }),
                            ),
                    )
                    .child(div().mt(px(6.0)).min_w_0().child(path_editor)),
            )
            .child(
                div()
                    .h(px(28.0))
                    .mb(px(12.0))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        button("parent", SftpAction::Parent(side), app)
                            .h(px(28.0))
                            .px(px(6.0))
                            .rounded(px(2.0))
                            .text_size(px(12.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.secondary_text())
                            .hover(|el| el.bg(theme.surface_hover))
                            .accessibility_label("返回上级")
                            .disabled(!can_browse || !state.has_parent(side))
                            .child("◀ 上一级"),
                    )
                    .child(
                        checkbox("show-hidden", state.show_hidden, false, theme)
                            .h(px(28.0))
                            .px(px(8.0))
                            .gap(px(6.0))
                            .rounded(px(2.0))
                            .text_size(px(12.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.secondary_text())
                            .hover(|el| el.bg(theme.surface_hover))
                            .on_change({
                                let app = app.clone();
                                move |_, _, window, cx| {
                                    dispatch(&app, SftpAction::ToggleHidden, window, cx)
                                }
                            })
                            .child("显示隐藏文件"),
                    )
                    .child(div().flex_1())
                    .child(
                        button("transfer-selected", SftpAction::TransferSelected(side), app)
                            .h(px(28.0))
                            .px(px(12.0))
                            .rounded(px(2.0))
                            .text_size(px(12.0))
                            .font_weight(FontWeight::BOLD)
                            .disabled(!transfer_enabled)
                            .bg(if transfer_enabled {
                                theme.primary
                            } else {
                                theme.muted_soft
                            })
                            .text_color(if transfer_enabled {
                                theme.text_inverse
                            } else {
                                theme.muted
                            })
                            .hover(|el| el.bg(theme.primary_hover))
                            .when(transfer_enabled, |el| el.shadow_md())
                            .child(format!(
                                "{} ({picked})",
                                if local {
                                    "⇢ 传到右侧"
                                } else {
                                    "⇠ 传到左侧"
                                }
                            )),
                    ),
            )
            .when(!local, |el| {
                el.children(endpoint::failure(state, theme, app))
            })
            .child(file_table(files, side, state, theme, app, to_source));
        drag::target(pane, side, state.can_transfer(), theme, app).into_any_element()
    }
}

fn file_table<P: Clone + PartialEq + 'static>(
    files: &FilePane<P>,
    side: Side,
    state: &SftpUi,
    theme: &KunTheme,
    app: &WeakEntity<KunTerminalApp>,
    to_source: impl Fn(&P) -> TransferSource + 'static,
) -> AnyElement {
    let can_browse = state.can_browse(side);
    let list = match (&files.directory, files.visible_rows.is_empty()) {
        (Some(directory), false) => {
            let (directory, indices, selected) = (
                directory.clone(),
                files.visible_rows.clone(),
                files.selected.clone(),
            );
            let theme = theme.clone();
            let app = app.clone();
            let can_transfer = state.can_transfer();
            let total = indices.len();
            let selected_files: Arc<[TransferFile]> = files.selected_files(&to_source).into();
            uniform_list("sftp-file-rows", total, move |range, _, _| {
                range
                    .map(|position| {
                        let index = indices[position];
                        let entry = &directory.entries[index];
                        file_row(
                            index,
                            entry,
                            selected.contains(&entry.path),
                            position + 1 < total,
                            can_browse,
                            can_transfer,
                            to_source(&entry.path),
                            &selected_files,
                            &theme,
                            &app,
                        )
                    })
                    .collect::<Vec<_>>()
            })
            .track_scroll(&files.scroll)
            .flex_1()
            .min_h_0()
            .into_any_element()
        }
        _ => {
            let failure = files.error.as_deref();
            let message = if let Some(err) = failure {
                err
            } else if files.loading || (side == Side::Remote && state.connecting) {
                "正在读取目录…"
            } else if side == Side::Remote && state.connection.is_none() {
                "未选择右侧文件端点"
            } else if files
                .directory
                .as_ref()
                .is_some_and(|dir| !dir.entries.is_empty())
            {
                "未找到匹配的目录或文件。"
            } else {
                "目录为空。"
            };
            div()
                .w_full()
                .px(px(10.0))
                .py(px(32.0))
                .flex()
                .items_center()
                .justify_center()
                .gap(px(4.0))
                .text_size(px(11.0))
                .text_color(if failure.is_some() {
                    theme.error_text()
                } else {
                    theme.secondary_text()
                })
                .child(folder_icon(theme.muted))
                .child(message.to_owned())
                .into_any_element()
        }
    };

    div()
        .id("sftp-table")
        .flex_1()
        .min_h_0()
        .flex()
        .flex_col()
        .overflow_hidden()
        .bg(theme.surface)
        .border_1()
        .border_color(theme.line)
        .child(
            div()
                .h(px(37.0))
                .flex_shrink_0()
                .flex()
                .items_center()
                .bg(theme.canvas)
                .border_b_1()
                .border_color(theme.line)
                .text_size(px(11.0))
                .font_weight(FontWeight::BOLD)
                .text_color(theme.muted_strong)
                .child(fixed_cell(40.0).child("选"))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .px(px(10.0))
                        .truncate()
                        .child("文件实体名称"),
                )
                .child(fixed_cell(80.0).child("类型"))
                .child(sort_header(
                    "物理大小",
                    96.0,
                    SortColumn::Size,
                    side,
                    files.sort,
                    theme,
                    app,
                ))
                .child(sort_header(
                    "最后修改",
                    160.0,
                    SortColumn::Modified,
                    side,
                    files.sort,
                    theme,
                    app,
                )),
        )
        .when(!files.visible_rows.is_empty(), |el| {
            el.when_some(files.error.as_ref(), |el, message| {
                el.child(
                    div()
                        .px(px(10.0))
                        .py(px(6.0))
                        .flex_shrink_0()
                        .text_size(px(11.0))
                        .text_color(theme.error_text())
                        .child(message.clone()),
                )
            })
        })
        .child(list)
        .context_menu({
            let app = app.clone();
            move |menu, _, _| {
                menu.item(menu_item(
                    "刷新列表",
                    SftpAction::Refresh(side),
                    can_browse,
                    &app,
                ))
                .item(menu_item(
                    "编辑路径",
                    SftpAction::EditAddress(side),
                    can_browse,
                    &app,
                ))
            }
        })
        .into_any_element()
}

fn fixed_cell(width: f32) -> gpui_kit::Div {
    div().w(px(width)).px(px(10.0)).flex_shrink_0()
}

fn sort_header(
    label: &'static str,
    width: f32,
    column: SortColumn,
    side: Side,
    ordering: Option<(SortColumn, bool)>,
    theme: &KunTheme,
    app: &WeakEntity<KunTerminalApp>,
) -> Button {
    let suffix = match ordering {
        Some((current, true)) if current == column => " ↓",
        Some((current, false)) if current == column => " ↑",
        _ => "",
    };
    button(label, SftpAction::Sort(side, column), app)
        .w(px(width))
        .h_full()
        .flex_shrink_0()
        .justify_start()
        .px(px(10.0))
        .text_size(px(11.0))
        .font_weight(FontWeight::BOLD)
        .hover(|el| el.text_color(theme.accent_text()))
        .child(format!("{label}{suffix}"))
}

fn file_row<P>(
    index: usize,
    entry: &DirectoryEntry<P>,
    selected: bool,
    separator: bool,
    can_browse: bool,
    can_transfer: bool,
    source: TransferSource,
    selected_files: &Arc<[TransferFile]>,
    theme: &KunTheme,
    app: &WeakEntity<KunTerminalApp>,
) -> AnyElement {
    let kind = entry.kind;
    let is_directory = kind == EntryKind::Directory;
    let can_open = can_browse && matches!(kind, EntryKind::Directory | EntryKind::Symlink);
    let is_transferable = kind != EntryKind::Other;
    let selection = source.clone();
    let open = match &source {
        TransferSource::Local(path) => SftpAction::OpenLocal(path.clone()),
        TransferSource::Remote(path) => SftpAction::OpenRemote(path.clone()),
    };
    let open_row = open.clone();
    let open_app = app.clone();
    let side = source.side();
    let file_type = match kind {
        EntryKind::Directory => "目录",
        EntryKind::File => "文件",
        EntryKind::Symlink => "软链接",
        EntryKind::Other => "其他",
    };
    let file_icon = if is_directory {
        folder_icon(theme.primary).into_any_element()
    } else {
        Icon::new(if kind == EntryKind::Symlink {
            IconName::Link
        } else {
            IconName::File
        })
        .size(px(14.0))
        .text_color(theme.muted)
        .into_any_element()
    };
    let modified = entry
        .modified
        .and_then(|time| jiff::Timestamp::try_from(time).ok())
        .map(|time| {
            time.to_zoned_datetime(jiff::tz::TimeZone::system())
                .strftime("%Y-%m-%d %H:%M")
                .to_string()
        })
        .unwrap_or_else(|| "—".to_string());
    let transfer_files = if selected {
        selected_files.clone()
    } else {
        Arc::from([TransferFile {
            source,
            name: entry.name.clone(),
            bytes: entry.bytes,
        }])
    };

    div()
        .id(SharedString::from(format!("file-{index}")))
        .h(px(38.5))
        .w_full()
        .flex()
        .items_center()
        .text_size(px(11.0))
        .font_family(MONO_FONT)
        .when(separator, |el| {
            el.border_b_1().border_color(theme.line_soft)
        })
        .when(selected, |el| el.bg(theme.primary_soft))
        .when(!selected, |el| el.hover(|el| el.bg(theme.surface_hover)))
        .when(can_open, |el| {
            el.cursor_pointer().on_click(move |event, window, cx| {
                if event.click_count() == 2 {
                    dispatch(&open_app, open_row.clone(), window, cx);
                }
            })
        })
        .child(
            div()
                .w(px(40.0))
                .flex_shrink_0()
                .flex()
                .items_center()
                .justify_center()
                .child(
                    checkbox("select", selected, !is_transferable || !can_browse, theme)
                        .accessibility_label(format!("选择 {}", entry.name))
                        .on_change({
                            let app = app.clone();
                            move |value, event, window, cx| {
                                if event.click_count() <= 1 {
                                    dispatch(
                                        &app,
                                        SftpAction::Select(
                                            selection.clone(),
                                            value == CheckboxState::Checked,
                                        ),
                                        window,
                                        cx,
                                    );
                                }
                            }
                        }),
                ),
        )
        .child(
            div()
                .px(px(10.0))
                .min_w_0()
                .flex_1()
                .flex()
                .items_center()
                .gap(px(8.0))
                .child(div().flex_shrink_0().child(file_icon))
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .font_weight(if is_directory {
                            FontWeight::BOLD
                        } else {
                            FontWeight::SEMIBOLD
                        })
                        .text_color(if is_directory {
                            theme.accent_text()
                        } else {
                            theme.text
                        })
                        .child(entry.name.clone()),
                ),
        )
        .child(
            fixed_cell(80.0)
                .text_color(theme.secondary_text())
                .child(file_type),
        )
        .child(
            fixed_cell(96.0)
                .text_color(theme.secondary_text())
                .child(entry.bytes.map(format_bytes).unwrap_or_else(|| "—".into())),
        )
        .child(
            fixed_cell(160.0)
                .truncate()
                .text_color(theme.secondary_text())
                .child(modified),
        )
        .when(is_transferable && can_browse, |el| {
            drag::source(el, side, transfer_files.clone(), theme, app)
        })
        .context_menu({
            let app = app.clone();
            move |menu, _, _| {
                menu.when(
                    matches!(kind, EntryKind::Directory | EntryKind::Symlink),
                    |menu| menu.item(menu_item("打开目录", open.clone(), can_open, &app)),
                )
                .when(is_transferable, |menu| {
                    let title = if side == Side::Local {
                        "传到右侧"
                    } else {
                        "传到左侧"
                    };
                    menu.item(menu_item(
                        &format!("{title} ({})", transfer_files.len()),
                        SftpAction::TransferFiles(transfer_files.clone()),
                        can_transfer,
                        &app,
                    ))
                })
                .item(menu_item(
                    "刷新列表",
                    SftpAction::Refresh(side),
                    can_browse,
                    &app,
                ))
            }
        })
        .into_any_element()
}

fn checkbox(id: impl Into<ElementId>, checked: bool, disabled: bool, theme: &KunTheme) -> Checkbox {
    Checkbox::new(id)
        .checked(checked)
        .disabled(disabled)
        .flex()
        .items_center()
        .rounded(px(2.0))
        .child(
            div()
                .size(px(13.0))
                .flex_shrink_0()
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(2.0))
                .border_1()
                .border_color(if checked { theme.primary } else { theme.muted })
                .bg(if checked {
                    theme.primary
                } else if theme.mode == ThemeMode::Dark {
                    theme.surface_strong
                } else {
                    theme.surface
                })
                .opacity(if disabled { 0.6 } else { 1.0 })
                .when(checked, |el| {
                    el.child(
                        Icon::new(IconName::Check)
                            .size(px(11.0))
                            .text_color(theme.text_inverse),
                    )
                }),
        )
}

fn editable_path(
    side: Side,
    address: &gpui_kit::Entity<gpui_kit::component::input::InputState>,
    theme: &KunTheme,
    app: &WeakEntity<KunTerminalApp>,
) -> AnyElement {
    let app = app.clone();
    div()
        .id("sftp-edit-path")
        .h(px(32.0))
        .w_full()
        .px(px(8.0))
        .rounded(px(2.0))
        .border_1()
        .border_color(theme.primary)
        .bg(theme.canvas)
        .flex()
        .items_center()
        .gap(px(8.0))
        .capture_key_down(move |event: &KeyDownEvent, window, cx| {
            if event.keystroke.key == "escape" {
                cx.stop_propagation();
                dispatch(&app, SftpAction::CancelAddress(side), window, cx);
            }
        })
        .child(folder_icon(theme.primary))
        .child(
            div().flex_1().min_w_0().child(
                Input::new(address)
                    .appearance(false)
                    .small()
                    .px(px(0.0))
                    .aria_label("目录路径")
                    .font_family(MONO_FONT)
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_size(px(12.0))
                    .text_color(theme.text),
            ),
        )
        .into_any_element()
}

fn render_crumbs(
    side: Side,
    crumbs: Vec<(String, SftpAction)>,
    can_browse: bool,
    theme: &KunTheme,
    app: &WeakEntity<KunTerminalApp>,
) -> AnyElement {
    let total = crumbs.len();
    div()
        .id("sftp-breadcrumbs")
        .h(px(32.0))
        .w_full()
        .min_w_0()
        .flex()
        .items_center()
        .gap(px(4.0))
        .overflow_x_scroll()
        .scrollbar_width(px(0.0))
        .children(
            crumbs
                .into_iter()
                .enumerate()
                .map(|(index, (name, action))| {
                    let action = if index + 1 == total {
                        SftpAction::EditAddress(side)
                    } else {
                        action
                    };
                    div()
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .gap(px(4.0))
                        .when(index != 0, |el| {
                            el.child(
                                Icon::new(IconName::ChevronRight)
                                    .size(px(12.0))
                                    .text_color(theme.muted),
                            )
                        })
                        .child(
                            button(SharedString::from(format!("crumb-{index}")), action, app)
                                .px(px(4.0))
                                .py(px(2.0))
                                .rounded(px(4.0))
                                .flex_shrink_0()
                                .gap(px(4.0))
                                .text_size(px(12.0))
                                .font_family(MONO_FONT)
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.muted_strong)
                                .disabled(!can_browse)
                                .hover(|el| {
                                    el.bg(theme.primary_soft).text_color(theme.accent_text())
                                })
                                .child(folder_icon(theme.primary))
                                .child(name),
                        )
                }),
        )
        .into_any_element()
}

fn local_crumbs(path: &Path) -> Vec<(String, SftpAction)> {
    let mut crumbs: Vec<_> = path
        .ancestors()
        .filter(|path| !path.as_os_str().is_empty())
        .map(|path| {
            let name = path.file_name().map_or_else(
                || display_local_path(path),
                |name| name.to_string_lossy().into_owned(),
            );
            (name, SftpAction::OpenLocal(path.to_path_buf()))
        })
        .collect();
    crumbs.reverse();
    crumbs
}

fn remote_crumbs(path: &RemotePath) -> Vec<(String, SftpAction)> {
    let mut current = if path.starts_with(b"/") {
        RemotePath::from("/")
    } else {
        RemotePath::default()
    };
    let mut crumbs = vec![(
        if current.is_empty() {
            ".".into()
        } else {
            "/".into()
        },
        SftpAction::OpenRemote(current.clone()),
    )];
    for part in path
        .as_bytes()
        .split(|byte| *byte == b'/')
        .filter(|part| !part.is_empty())
    {
        if part == b"." && current.is_empty() {
            continue;
        }
        current = current.join(part);
        crumbs.push((
            String::from_utf8_lossy(part).into_owned(),
            SftpAction::OpenRemote(current.clone()),
        ));
    }
    crumbs
}

fn folder_icon(color: Hsla) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            let mut path = PathBuilder::fill();
            let vertex = |x, y| point(bounds.origin.x + px(x), bounds.origin.y + px(y));
            path.move_to(vertex(1.3, 2.0));
            for (x, y) in [
                (5.3, 2.0),
                (7.0, 3.6),
                (12.7, 3.6),
                (13.6, 4.5),
                (13.6, 11.6),
                (12.8, 12.4),
                (1.3, 12.4),
                (0.5, 11.6),
                (0.5, 2.8),
            ] {
                path.line_to(vertex(x, y));
            }
            path.close();
            if let Ok(path) = path.build() {
                window.paint_path(path, color);
            }
        },
    )
    .size(px(14.0))
    .flex_shrink_0()
}

fn dispatch(
    app: &WeakEntity<KunTerminalApp>,
    action: SftpAction,
    window: &mut Window,
    cx: &mut App,
) {
    let _ = app.update(cx, |app, cx| app.handle_sftp_action(action, window, cx));
}

fn button(
    id: impl Into<ElementId>,
    action: SftpAction,
    app: &WeakEntity<KunTerminalApp>,
) -> Button {
    let app = app.clone();
    Button::new(id)
        .flex()
        .items_center()
        .justify_center()
        .on_click(move |_, window, cx| dispatch(&app, action.clone(), window, cx))
}

fn menu_item(
    title: &str,
    action: SftpAction,
    enabled: bool,
    app: &WeakEntity<KunTerminalApp>,
) -> PopupMenuItem {
    let app = app.clone();
    PopupMenuItem::new(title.to_owned())
        .disabled(!enabled)
        .on_click(move |_, window, cx| dispatch(&app, action.clone(), window, cx))
}

fn format_bytes(bytes: u64) -> String {
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    let mut value = bytes as f64;
    for unit in ["KB", "MB", "GB", "TB", "PB", "EB"] {
        value /= 1024.0;
        if value < 1024.0 || unit == "EB" {
            return format!("{value:.1} {unit}");
        }
    }
    unreachable!()
}
