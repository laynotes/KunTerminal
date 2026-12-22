mod conflict;
mod drag;
mod endpoint;
mod operations;
mod shortcuts;
mod transfer_queue;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui_kit::assets::IconName;
use gpui_kit::base::{Button, Checkbox, CheckboxState};
use gpui_kit::component::button::ButtonVariants;
use gpui_kit::component::input::Input;
use gpui_kit::component::menu::{ContextMenuExt, PopupMenuItem};
use gpui_kit::component::popover::Popover;
use gpui_kit::component::{Disableable, Icon, Sizable};
use gpui_kit::{
    AnyElement, App, Context, ElementId, FontWeight, Hsla, KeyDownEvent, MouseButton, PathBuilder,
    Pixels, SharedString, WeakEntity, Window, canvas, div, point, prelude::*, px, uniform_list,
};
use kun_core::sftp::{DirectoryEntry, EntryKind, RemotePath, local_drives};
use kun_proto::Connection;

use super::controls::{
    Button as ToolbarButton, compact_button, enter_popover, icon_button, styled_checkbox,
};
use crate::app::KunTerminalApp;
use crate::app::sftp::{
    BrowsePath, FileOperation, FilePane, SftpAction, SftpUi, Side, SortColumn, TransferFile,
    TransferSource, display_local_path,
};
use crate::i18n::tr;
use crate::theme::KunTheme;

pub(crate) use conflict::render_transfer_conflict;
pub(crate) use operations::render_file_operation;
pub(crate) use shortcuts::render_shortcut_editor;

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
    let max_pinned = if pane_width >= px(840.0) {
        3
    } else if pane_width >= px(670.0) {
        2
    } else if pane_width >= px(550.0) {
        1
    } else {
        0
    };
    let make_pane = |side| {
        let pane = state.pane(side);
        let breadcrumbs = match pane.path() {
            BrowsePath::Local(path) => local_crumbs(side, &path),
            BrowsePath::Remote(path) => remote_crumbs(side, &path),
        };
        Pane {
            side,
            files: &pane.files,
            breadcrumbs,
            endpoint: endpoint::picker(
                side,
                endpoint_width,
                profiles,
                state,
                ssh_busy,
                theme,
                &app,
                cx,
            ),
            max_pinned,
            to_source: move |path: &BrowsePath| TransferSource::new(side, path.clone()),
        }
    };
    let local = make_pane(Side::Left);
    let remote = make_pane(Side::Right);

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
                .child(local.render(state, theme, &app, split, wide_heading, false, cx))
                .child(remote.render(
                    state,
                    theme,
                    &app,
                    split,
                    wide_heading,
                    width >= px(1536.0),
                    cx,
                )),
        )
        .children(transfer_queue::render(state, theme, &app))
        .into_any_element()
}

struct Pane<'a, P, F> {
    side: Side,
    files: &'a FilePane<P>,
    breadcrumbs: Vec<(String, SftpAction)>,
    endpoint: AnyElement,
    max_pinned: usize,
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
        cx: &App,
    ) -> AnyElement {
        let Self {
            side,
            files,
            breadcrumbs,
            endpoint,
            max_pinned,
            to_source,
        } = self;
        let local = side == Side::Left;
        let can_browse = state.can_browse(side);
        let picked = files.selected.len();
        let transfer_hint = transfer_disabled_reason(state, side, picked);
        let transfer_label = if local {
            tr("传到右侧")
        } else {
            tr("传到左侧")
        };
        let transfer_icon = if local {
            IconName::ArrowRight
        } else {
            IconName::ArrowLeft
        };
        let can_manage = state.can_manage_files(side);
        let can_delete = can_manage && picked != 0;
        let parent = TransferSource::new(side, state.pane(side).path());
        let terminal = terminal_action(state, side, &parent.path);
        // The drive switcher takes the place of the drive-root crumb, so it follows
        // the pane's own endpoint rather than its position: either side may browse
        // the local filesystem.
        let drive_switcher =
            if state.pane(side).is_local && can_browse && state.editing_address != Some(side) {
                let drives = local_drives();
                let current = match state.pane(side).path() {
                    BrowsePath::Local(path) => {
                        local_drive_letter(&path).map(|letter| format!("{letter}:"))
                    }
                    BrowsePath::Remote(_) => None,
                };
                match current {
                    Some(current) if drives.len() > 1 => {
                        Some(drive_picker(side, drives, current, theme, app))
                    }
                    _ => None,
                }
            } else {
                None
            };
        let path_editor = if state.editing_address == Some(side) {
            editable_path(side, &files.address, theme, app)
        } else {
            render_crumbs(side, breadcrumbs, drive_switcher, can_browse, theme, app)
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
                                    .flex()
                                    .items_center()
                                    .gap(px(5.0))
                                    .text_size(px(10.0))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(theme.secondary_text())
                                    .child(
                                        Icon::new(if local {
                                            IconName::PanelLeft
                                        } else {
                                            IconName::PanelRight
                                        })
                                        .size(px(12.0)),
                                    )
                                    .child(if local {
                                        crate::i18n::tr("左侧端点")
                                    } else {
                                        crate::i18n::tr("右侧端点")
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
                                        el.child(endpoint::status(side, state, theme))
                                    }),
                            ),
                    )
                    .child(
                        div()
                            .mt(px(6.0))
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .child(div().min_w_0().flex_1().child(path_editor))
                            .child(shortcuts::favorite_button(side, state, theme, app)),
                    ),
            )
            .child(
                div()
                    .min_h(px(28.0))
                    .mb(px(8.0))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .flex_wrap()
                    .gap(px(5.0))
                    .child(
                        toolbar_action(
                            icon_button("parent", IconName::ArrowUp, tr("返回上级")),
                            SftpAction::Parent(side),
                            app,
                        )
                        .disabled(!can_browse || !state.has_parent(side)),
                    )
                    .child(
                        checkbox("show-hidden", state.show_hidden, false, theme)
                            .h(px(26.0))
                            .px(px(3.0))
                            .gap(px(5.0))
                            .text_size(px(11.0))
                            .text_color(theme.secondary_text())
                            .on_change({
                                let app = app.clone();
                                move |_, _, window, cx| {
                                    dispatch(&app, SftpAction::ToggleHidden, window, cx)
                                }
                            })
                            .child(crate::i18n::tr("显示隐藏文件")),
                    )
                    .children(shortcuts::pinned_buttons(
                        side, max_pinned, state, theme, app,
                    ))
                    .child(shortcuts::toolbar_menu(side, state, theme, app, cx))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(11.0))
                            .text_color(theme.secondary_text())
                            .when(picked != 0, |el| el.children(transfer_hint)),
                    )
                    .when_some(terminal, |el, action| {
                        el.child(
                            toolbar_action(
                                icon_button(
                                    "sftp-open-terminal",
                                    IconName::Terminal,
                                    tr("在终端打开当前目录"),
                                ),
                                action,
                                app,
                            )
                            .disabled(!can_manage),
                        )
                    })
                    .child(
                        toolbar_action(
                            icon_button("new-folder", IconName::FolderPlus, tr("新建目录")),
                            SftpAction::FileOperation(FileOperation::Create(parent)),
                            app,
                        )
                        .disabled(!can_manage),
                    )
                    .child(
                        toolbar_action(
                            icon_button("delete-selected", IconName::Trash, tr("删除所选条目"))
                                .tint(theme.danger_soft, theme.error_text())
                                .when(can_delete, |el| el.text_color(theme.error_text())),
                            SftpAction::DeleteSelected(side),
                            app,
                        )
                        .disabled(!can_delete),
                    )
                    .child(
                        toolbar_action(
                            compact_button(
                                "transfer-selected",
                                format!("{transfer_label} ({picked})"),
                            )
                            .icon(transfer_icon)
                            .when(transfer_hint.is_none(), |el| el.primary())
                            .when_some(transfer_hint, |el, hint| el.tooltip(hint)),
                            SftpAction::TransferSelected(side),
                            app,
                        )
                        .disabled(transfer_hint.is_some()),
                    ),
            )
            .children(endpoint::failure(side, state, theme, app, cx))
            .child(file_table(files, side, state, theme, app, to_source));
        let activate_app = app.clone();
        let pane = pane.on_mouse_down(MouseButton::Left, move |_, window, cx| {
            dispatch(&activate_app, SftpAction::ActivatePane(side), window, cx);
        });
        drag::target(pane, side, state.can_send_to(side), theme, app).into_any_element()
    }
}

fn transfer_disabled_reason(state: &SftpUi, source: Side, picked: usize) -> Option<&'static str> {
    if picked == 0 {
        return Some(tr("请先选择文件或目录"));
    }
    if state.can_transfer() {
        return None;
    }
    if state.conflict().is_some() {
        return Some(tr("请先处理文件冲突"));
    }
    let side = if state.can_send_to(source) {
        source.other()
    } else {
        source
    };
    let pane = state.pane(side);
    Some(tr(if pane.connecting {
        "连接中..."
    } else if pane.files.loading {
        "正在读取目录…"
    } else if !pane.is_local && pane.remote.is_none() {
        match side {
            Side::Left => "请选择左侧端点",
            Side::Right => "请选择右侧端点",
        }
    } else {
        match side {
            Side::Left => "请刷新左侧目录",
            Side::Right => "请刷新右侧目录",
        }
    }))
}

fn terminal_action(state: &SftpUi, side: Side, path: &BrowsePath) -> Option<SftpAction> {
    let BrowsePath::Remote(path) = path else {
        return None;
    };
    let id = state.pane(side).terminal_profile()?;
    Some(SftpAction::OpenTerminal(side, id.to_owned(), path.clone()))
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
            let terminal_profile = state.pane(side).terminal_profile().map(str::to_owned);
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
                            terminal_profile.as_deref(),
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
            let failure = files.error.as_deref().map(crate::i18n::error);
            let message = if let Some(err) = failure.as_deref() {
                err
            } else if files.loading || state.pane(side).connecting {
                crate::i18n::tr("正在读取目录…")
            } else if !state.pane(side).is_local && state.pane(side).remote.is_none() {
                match side {
                    Side::Left => tr("请选择左侧端点"),
                    Side::Right => tr("未选择右侧文件端点"),
                }
            } else if files
                .directory
                .as_ref()
                .is_some_and(|dir| !dir.entries.is_empty())
            {
                crate::i18n::tr("未找到匹配的目录或文件。")
            } else {
                crate::i18n::tr("目录为空。")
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

    let visible_selectable = files.directory.as_ref().map_or(0, |directory| {
        files
            .visible_rows
            .iter()
            .filter(|&&index| directory.entries[index].kind != EntryKind::Other)
            .count()
    });
    let all_selected = visible_selectable > 0 && files.selected.len() == visible_selectable;
    let selection = if all_selected {
        CheckboxState::Checked
    } else if files.selected.is_empty() {
        CheckboxState::Unchecked
    } else {
        CheckboxState::Indeterminate
    };
    let select_app = app.clone();
    let new_parent = TransferSource::new(side, state.pane(side).path());
    let terminal = terminal_action(state, side, &new_parent.path);
    let can_manage = state.can_manage_files(side);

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
                .child(
                    fixed_cell(40.0)
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(
                            styled_checkbox(
                                "select-visible",
                                selection,
                                !can_browse || visible_selectable == 0,
                                theme,
                            )
                            .accessibility_label(tr("选择当前列表中的所有条目"))
                            .on_change(move |value, _, window, cx| {
                                dispatch(
                                    &select_app,
                                    SftpAction::SelectVisible(
                                        side,
                                        value == CheckboxState::Checked,
                                    ),
                                    window,
                                    cx,
                                );
                            }),
                        ),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .px(px(10.0))
                        .truncate()
                        .child(crate::i18n::tr("文件实体名称")),
                )
                .child(fixed_cell(80.0).child(crate::i18n::tr("类型")))
                .child(sort_header(
                    crate::i18n::tr("物理大小"),
                    96.0,
                    SortColumn::Size,
                    side,
                    files.sort,
                    theme,
                    app,
                ))
                .child(sort_header(
                    crate::i18n::tr("最后修改"),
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
                        .child(crate::i18n::error(message)),
                )
            })
        })
        .child(list)
        .context_menu({
            let app = app.clone();
            move |menu, _, _| {
                menu.item(menu_item(
                    tr("新建目录"),
                    IconName::FolderPlus,
                    SftpAction::FileOperation(FileOperation::Create(new_parent.clone())),
                    can_manage,
                    &app,
                ))
                .when_some(terminal.clone(), |menu, action| {
                    menu.item(menu_item(
                        tr("在终端打开当前目录"),
                        IconName::SquareTerminal,
                        action,
                        can_manage,
                        &app,
                    ))
                })
                .separator()
                .item(menu_item(
                    crate::i18n::tr("刷新列表"),
                    IconName::RefreshCw,
                    SftpAction::Refresh(side),
                    can_browse,
                    &app,
                ))
                .item(menu_item(
                    crate::i18n::tr("编辑路径"),
                    IconName::Pencil,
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
    terminal_profile: Option<&str>,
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
    let open = SftpAction::Open(source.side, source.path.clone());
    let terminal = match (&source.path, terminal_profile) {
        (BrowsePath::Remote(path), Some(id)) if is_directory => Some(SftpAction::OpenTerminal(
            source.side,
            id.to_owned(),
            path.clone(),
        )),
        _ => None,
    };
    let open_row = open.clone();
    let open_app = app.clone();
    let side = source.side();
    let file_type = match kind {
        EntryKind::Directory => crate::i18n::tr("目录"),
        EntryKind::File => crate::i18n::tr("文件"),
        EntryKind::Symlink => crate::i18n::tr("软链接"),
        EntryKind::Other => crate::i18n::tr("其他"),
    };
    let file_icon = if is_directory {
        folder_icon(theme.accent_text()).into_any_element()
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
    let file = TransferFile {
        source,
        name: entry.name.clone(),
        kind,
        bytes: entry.bytes,
    };
    let transfer_files = if selected {
        selected_files.clone()
    } else {
        Arc::from([file.clone()])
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
                        .accessibility_label(format!("{} {}", tr("选择"), entry.name))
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
            move |menu, window, cx| {
                if can_browse && !selected {
                    dispatch(
                        &app,
                        SftpAction::SelectForMenu(file.source.clone()),
                        window,
                        cx,
                    );
                }
                let delete = if transfer_files.len() > 1 {
                    format!("{} ({})", tr("删除…"), transfer_files.len())
                } else {
                    tr("删除…").to_owned()
                };
                menu.when(
                    matches!(kind, EntryKind::Directory | EntryKind::Symlink),
                    |menu| {
                        menu.item(menu_item(
                            crate::i18n::tr("打开目录"),
                            IconName::FolderOpen,
                            open.clone(),
                            can_open,
                            &app,
                        ))
                    },
                )
                .when_some(terminal.clone(), |menu, action| {
                    menu.item(menu_item(
                        tr("在终端打开此目录"),
                        IconName::SquareTerminal,
                        action,
                        can_open,
                        &app,
                    ))
                })
                .when(is_transferable, |menu| {
                    let (title, icon) = if side == Side::Left {
                        (crate::i18n::tr("传到右侧"), IconName::ArrowRight)
                    } else {
                        (crate::i18n::tr("传到左侧"), IconName::ArrowLeft)
                    };
                    menu.item(menu_item(
                        &format!("{title} ({})", transfer_files.len()),
                        icon,
                        SftpAction::TransferFiles(side.other(), transfer_files.clone()),
                        can_transfer,
                        &app,
                    ))
                })
                .item(menu_item(
                    crate::i18n::tr("重命名"),
                    IconName::Pencil,
                    SftpAction::FileOperation(FileOperation::Rename(file.clone())),
                    can_browse,
                    &app,
                ))
                .item(
                    menu_item(
                        &delete,
                        IconName::Trash,
                        SftpAction::FileOperation(FileOperation::Delete(transfer_files.clone())),
                        can_browse,
                        &app,
                    )
                    .danger(),
                )
                .item(menu_item(
                    crate::i18n::tr("刷新列表"),
                    IconName::RefreshCw,
                    SftpAction::Refresh(side),
                    can_browse,
                    &app,
                ))
            }
        })
        .into_any_element()
}

fn checkbox(id: impl Into<ElementId>, checked: bool, disabled: bool, theme: &KunTheme) -> Checkbox {
    styled_checkbox(
        id,
        if checked {
            CheckboxState::Checked
        } else {
            CheckboxState::Unchecked
        },
        disabled,
        theme,
    )
}

fn editable_path(
    side: Side,
    address: &gpui_kit::Entity<gpui_kit::component::input::InputState>,
    theme: &KunTheme,
    app: &WeakEntity<KunTerminalApp>,
) -> AnyElement {
    let outside_app = app.clone();
    let app = app.clone();
    div()
        .id("sftp-edit-path")
        .h(px(32.0))
        .w_full()
        .px(px(8.0))
        .rounded(px(6.0))
        .border_1()
        .border_color(theme.primary)
        .bg(theme.canvas)
        .flex()
        .items_center()
        .gap(px(8.0))
        .on_mouse_down_out(move |_, window, cx| {
            // Blank areas don't take focus, so an outside click may not produce a blur event.
            dispatch(&outside_app, SftpAction::CancelAddress(side), window, cx);
        })
        .capture_key_down(move |event: &KeyDownEvent, window, cx| {
            if event.keystroke.key == "escape" {
                cx.stop_propagation();
                dispatch(&app, SftpAction::CancelAddress(side), window, cx);
            }
        })
        .child(folder_icon(theme.accent_text()))
        .child(
            div().flex_1().min_w_0().child(
                Input::new(address)
                    .appearance(false)
                    .small()
                    .px(px(0.0))
                    .aria_label(crate::i18n::tr("目录路径"))
                    .font_family(MONO_FONT)
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_size(px(12.0))
                    .text_color(theme.text),
            ),
        )
        .into_any_element()
}

fn drive_picker(
    side: Side,
    drives: Vec<PathBuf>,
    current: String,
    theme: &KunTheme,
    app: &WeakEntity<KunTerminalApp>,
) -> AnyElement {
    let (popover_id, trigger_id) = match side {
        Side::Left => ("sftp-drive-switch-left", "sftp-drive-switch-left-trigger"),
        Side::Right => ("sftp-drive-switch-right", "sftp-drive-switch-right-trigger"),
    };
    let theme_copy = theme.clone();
    let app_copy = app.clone();

    Popover::new(popover_id)
        .appearance(false)
        .offset(px(6.0))
        .w(px(150.0))
        .p(px(4.0))
        .rounded(px(8.0))
        .border_1()
        .border_color(theme.line)
        .bg(theme.surface)
        .text_color(theme.text)
        .shadow_lg()
        .trigger(
            Button::new(trigger_id)
                .h(px(24.0))
                .px(px(6.0))
                .flex()
                .items_center()
                .gap(px(4.0))
                .rounded(px(6.0))
                .border_1()
                .border_color(theme.line)
                .bg(theme.surface)
                .text_color(theme.text)
                .text_size(px(11.0))
                .font_family(MONO_FONT)
                .font_weight(FontWeight::SEMIBOLD)
                .cursor_pointer()
                .hover(|el| el.bg(theme.surface_hover))
                .active(|el| el.bg(theme.primary_soft))
                .child(current)
                .child(
                    Icon::new(IconName::ChevronDown)
                        .size(px(12.0))
                        .text_color(theme.text),
                ),
        )
        .content(move |_, _, cx| {
            let popover = cx.weak_entity();
            let theme = &theme_copy;
            let mut items = div()
                .id(SharedString::from(format!("{popover_id}-options")))
                .flex()
                .flex_col();
            for drive in &drives {
                let id = display_local_path(drive);
                let title = id.clone();
                let target = drive.clone();
                let app = app_copy.clone();
                let popover = popover.clone();
                items = items.child(
                    Button::new(SharedString::from(format!("{popover_id}-option-{id}")))
                        .w_full()
                        .h(px(26.0))
                        .px(px(8.0))
                        .rounded(px(6.0))
                        .text_color(theme.text)
                        .text_size(px(11.0))
                        .font_family(MONO_FONT)
                        .cursor_pointer()
                        .hover(|el| el.bg(theme.surface_hover))
                        .active(|el| el.bg(theme.primary_soft).text_color(theme.accent_text()))
                        .on_click(move |_, window, cx| {
                            let _ = popover.update(cx, |popover, cx| popover.dismiss(window, cx));
                            dispatch(
                                &app,
                                SftpAction::Open(side, BrowsePath::Local(target.clone())),
                                window,
                                cx,
                            );
                        })
                        .child(title),
                );
            }
            enter_popover(items, SharedString::from(format!("{popover_id}-enter")), cx)
        })
        .into_any_element()
}

fn render_crumbs(
    side: Side,
    crumbs: Vec<(String, SftpAction)>,
    drive_switcher: Option<AnyElement>,
    can_browse: bool,
    theme: &KunTheme,
    app: &WeakEntity<KunTerminalApp>,
) -> AnyElement {
    let total = crumbs.len();
    // The switcher stands in for the drive-root crumb, so every remaining crumb
    // now follows a separator.
    let skip_root = drive_switcher.is_some();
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
        .children(drive_switcher)
        .children(
            crumbs
                .into_iter()
                .enumerate()
                .filter(|(index, _)| !(skip_root && *index == 0))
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
                        .when(skip_root || index != 0, |el| {
                            el.child(
                                Icon::new(IconName::ChevronRight)
                                    .size(px(12.0))
                                    .text_color(theme.muted),
                            )
                        })
                        .child(
                            button(SharedString::from(format!("crumb-{index}")), action, app)
                                .h(px(24.0))
                                .px(px(6.0))
                                .rounded(px(5.0))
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
                                .child(folder_icon(theme.accent_text()))
                                .child(name),
                        )
                }),
        )
        .into_any_element()
}

/// Reads the drive letter of a local Windows path, if it has one.
///
/// `list_local` canonicalizes paths, so Windows hands back verbatim paths such
/// as `\\?\C:\Users`; `display_local_path` strips that prefix first. UNC paths
/// have no drive letter and return `None`.
fn local_drive_letter(path: &Path) -> Option<char> {
    let display = display_local_path(path);
    let mut chars = display.chars();
    let letter = chars.next()?;
    (letter.is_ascii_alphabetic() && chars.next() == Some(':')).then(|| letter.to_ascii_uppercase())
}

fn local_crumbs(side: Side, path: &Path) -> Vec<(String, SftpAction)> {
    let mut crumbs: Vec<_> = path
        .ancestors()
        .filter(|path| !path.as_os_str().is_empty())
        .map(|path| {
            let name = path.file_name().map_or_else(
                || display_local_path(path),
                |name| name.to_string_lossy().into_owned(),
            );
            (
                name,
                SftpAction::Open(side, BrowsePath::Local(path.to_path_buf())),
            )
        })
        .collect();
    crumbs.reverse();
    crumbs
}

fn remote_crumbs(side: Side, path: &RemotePath) -> Vec<(String, SftpAction)> {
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
        SftpAction::Open(side, BrowsePath::Remote(current.clone())),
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
            SftpAction::Open(side, BrowsePath::Remote(current.clone())),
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

fn toolbar_action(
    button: ToolbarButton,
    action: SftpAction,
    app: &WeakEntity<KunTerminalApp>,
) -> ToolbarButton {
    let app = app.clone();
    button.on_click(move |_, window, cx| dispatch(&app, action.clone(), window, cx))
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
    icon: IconName,
    action: SftpAction,
    enabled: bool,
    app: &WeakEntity<KunTerminalApp>,
) -> PopupMenuItem {
    let app = app.clone();
    PopupMenuItem::new(title.to_owned())
        .icon(Icon::new(icon))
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_drive_letter_from_display_path() {
        assert_eq!(local_drive_letter(Path::new(r"C:/Users")), Some('C'));
        assert_eq!(local_drive_letter(Path::new(r"d:/data")), Some('D'));
    }

    #[test]
    fn ignores_paths_without_drive_letter() {
        assert_eq!(local_drive_letter(Path::new("/home/user")), None);
        assert_eq!(local_drive_letter(Path::new(r"\\server\share")), None);
        assert_eq!(local_drive_letter(Path::new("relative")), None);
        assert_eq!(local_drive_letter(Path::new("")), None);
    }

    #[cfg(windows)]
    #[test]
    fn reads_drive_letter_from_verbatim_path() {
        assert_eq!(local_drive_letter(Path::new(r"\\?\C:/Users")), Some('C'));
        assert_eq!(local_drive_letter(Path::new(r"\\?\UNC\server\share")), None);
    }
}
