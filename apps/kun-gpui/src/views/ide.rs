mod identity;

use std::sync::Arc;

use gpui_kit::Focusable;
use gpui_kit::assets::IconName;
use gpui_kit::base::{FocusTrapElement, TestSupportExt, TextSelection};
use gpui_kit::component::button::ButtonVariants;
use gpui_kit::component::input::{Copy as CopyAction, Cut, Editor, Input, InputContentType, Paste};
use gpui_kit::component::menu::{ContextMenuExt, DropdownMenu, PopupMenuItem};
use gpui_kit::component::popover::Popover;
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::text::{MarkdownExtensions, TextView, TextViewStyle};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Disableable, Icon, Selectable, Sizable};
use gpui_kit::{
    Anchor, AnyElement, App, AppContext, ClipboardItem, Context, CursorStyle, DragMoveEvent,
    FontWeight, ImageSource, KeyDownEvent, ListSizingBehavior, Role, SharedString, StyleRefinement,
    WeakEntity, Window, div, img, prelude::*, px, relative, rems, uniform_list,
};
use kun_core::sftp::{EntryKind, RemotePath};
use kun_proto::Connection;

use crate::app::KunTerminalApp;
use crate::app::connections::is_ftp;
use crate::app::ide::{
    IdeAction, IdeAiSource, IdeDocument, IdeDocumentKind, IdePrompt, IdePromptKind, IdeQuestion,
    IdeState,
};
use crate::i18n::tr;
use crate::terminal_view::TerminalSessionStatus;
use crate::terminal_workspace::ai::{AiHost, AiPanel};
use crate::theme::KunTheme;
use crate::views::connections::marks;

use super::controls::{
    Button, action_button, compact_button, enter_backdrop, enter_feedback, enter_popover,
    icon_button, micro_button, small_icon_button,
};

const TERMINAL_MAX_SHARE: f32 = 0.60;

// SVG stays a text file: the image crate cannot decode it, and xml highlighting fits.
const IMAGE_EXTENSIONS: &[&str] = &[
    "png", "jpg", "jpeg", "gif", "webp", "bmp", "tif", "tiff", "ico",
];

pub(crate) fn is_image_name(name: &str) -> bool {
    name.rsplit_once('.').is_some_and(|(_, extension)| {
        IMAGE_EXTENSIONS.contains(&extension.to_ascii_lowercase().as_str())
    })
}

pub(crate) fn is_markdown_name(name: &str) -> bool {
    name.rsplit_once('.').is_some_and(|(_, extension)| {
        matches!(extension.to_ascii_lowercase().as_str(), "md" | "markdown")
    })
}

pub(crate) struct IdeImage {
    pub image: Arc<gpui_kit::RenderImage>,
    pub width: u32,
    pub height: u32,
}

impl IdeImage {
    pub(crate) fn new(bytes: &[u8]) -> Option<Self> {
        // 4096 edge keeps full-screen zoom usable without unbounded memory.
        let image = crate::terminal_workspace::ai::pictures::decode(bytes, 4096)?;
        let size = image.size(0);
        Some(Self {
            width: size.width.0 as u32,
            height: size.height.0 as u32,
            image,
        })
    }
}

#[derive(Clone)]
enum Resize {
    Explorer,
    Terminal,
    Ai,
}

struct DividerPreview;

impl Render for DividerPreview {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

// Keep the saved preference when temporarily resizing the window. If the
// editor toolbar no longer fits, float over the editor until space returns.
fn ai_sidebar_size(preferred: f32, available: f32, explorer: f32) -> (f32, bool) {
    let docked_max = available - explorer - 4. - 370.;
    let overlay = docked_max < 340.;
    let max = if overlay { available - 4. } else { docked_max };
    let width = preferred.round().clamp(340., 600.).min(max.max(1.));
    (width, overlay)
}

pub fn render_ide_view(
    state: &IdeState,
    profiles: &[Connection],
    panel: gpui_kit::Entity<AiPanel>,
    theme: &KunTheme,
    window: &mut Window,
    cx: &mut Context<KunTerminalApp>,
) -> AnyElement {
    let app = cx.weak_entity();
    let active = state
        .documents
        .iter()
        .find(|doc| state.active.as_ref() == Some(&doc.path));
    let typing_in_terminal = state
        .terminal
        .as_ref()
        .filter(|_| !state.layout.terminal_collapsed)
        .map(|terminal| terminal.read(cx).focus_handle.clone());
    let dialog = state.prompt.is_some();
    let explorer_width = if state.layout.explorer_collapsed {
        36.
    } else {
        state.layout.explorer_width + 4.
    };
    let ai_open = !state.layout.ai_collapsed;
    let ai_focus = panel.read(cx).focus.clone();
    let sidebar = ai_open.then(|| {
        let available = f32::from(window.viewport_size().width) - crate::app::SIDEBAR_WIDTH;
        let (width, overlay) = ai_sidebar_size(state.layout.ai_width, available, explorer_width);
        let host = AiHost::for_ide(state, cx);
        panel.update(cx, |panel, cx| {
            panel.mount(host, width, theme, true, window, cx)
        });
        div()
            .id("ide-ai-sidebar")
            .w(px(width + 4.))
            .h_full()
            .flex_shrink_0()
            .flex()
            .overflow_hidden()
            .occlude()
            .when(overlay, |el| el.absolute().right_0().top_0().shadow_lg())
            .child(divider("ide-ai-divider", Resize::Ai, theme))
            .child(div().flex_1().min_w_0().h_full().child(panel))
            .test_support()
    });

    div()
        .id("ide-workspace")
        .size_full()
        .relative()
        .flex()
        .overflow_hidden()
        .bg(theme.canvas)
        .text_color(theme.text)
        .capture_key_down({
            let app = app.clone();
            let current = state.active.clone();
            move |event: &KeyDownEvent, window, cx| {
                let key = &event.keystroke;
                if dialog {
                    if key.key == "escape" {
                        cx.stop_propagation();
                        dispatch(&app, IdeAction::Cancel, window, cx);
                    }
                    return;
                }
                if (ai_open && ai_focus.contains_focused(window, cx))
                    || typing_in_terminal
                        .as_ref()
                        .is_some_and(|focus| focus.is_focused(window))
                {
                    return;
                }
                if !(key.modifiers.platform
                    || (!cfg!(target_os = "macos") && key.modifiers.control))
                    || key.modifiers.alt
                {
                    return;
                }
                let action = match key.key.as_str() {
                    "s" => Some(IdeAction::Save),
                    "w" => current.clone().map(IdeAction::Close),
                    _ => None,
                };
                if let Some(action) = action {
                    cx.stop_propagation();
                    dispatch(&app, action, window, cx);
                }
            }
        })
        .on_drag_move(
            cx.listener(move |app, event: &DragMoveEvent<Resize>, window, cx| {
                if matches!(event.drag(cx), Resize::Ai) {
                    let width = f32::from(event.bounds.right() - event.event.position.x);
                    let (width, _) =
                        ai_sidebar_size(width, event.bounds.size.width.into(), explorer_width);
                    app.handle_ide_action(IdeAction::ResizeAi(width), window, cx);
                } else if matches!(event.drag(cx), Resize::Explorer) {
                    let width: f32 = (event.event.position.x - event.bounds.left()).into();
                    let available: f32 = (event.bounds.size.width * 0.48).into();
                    app.handle_ide_action(
                        IdeAction::ResizeExplorer(
                            width.clamp(180.0, available.clamp(180.0, 460.0)),
                        ),
                        window,
                        cx,
                    );
                }
            }),
        )
        .child(explorer(state, profiles, theme, &app, cx))
        .when(!state.layout.explorer_collapsed, |el| {
            el.child(divider("ide-explorer-divider", Resize::Explorer, theme))
        })
        .child(
            div()
                .id("ide-editor-workspace")
                .flex_1()
                .min_w_0()
                .min_h_0()
                .flex()
                .flex_col()
                .on_drag_move(
                    cx.listener(|app, event: &DragMoveEvent<Resize>, window, cx| {
                        if matches!(event.drag(cx), Resize::Terminal) {
                            let height: f32 =
                                (event.bounds.bottom() - event.event.position.y - px(32.0)).into();
                            let available: f32 =
                                (event.bounds.size.height * TERMINAL_MAX_SHARE - px(36.0)).into();
                            app.handle_ide_action(
                                IdeAction::ResizeTerminal(
                                    height.clamp(120.0, available.max(120.0)),
                                ),
                                window,
                                cx,
                            );
                        }
                    }),
                )
                .children((!state.documents.is_empty()).then(|| tabs(state, theme, &app, cx)))
                .children(active.map(|doc| editor_toolbar(doc, state.busy, theme, &app, cx)))
                .when_some(state.message.as_ref(), |el, feedback| {
                    el.child(enter_feedback(
                        div()
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .px(px(10.0))
                            .py(px(5.0))
                            .text_xs()
                            .bg(if feedback.success {
                                theme.primary_soft
                            } else {
                                theme.danger_soft
                            })
                            .text_color(if feedback.success {
                                theme.accent_text()
                            } else {
                                theme.error_text()
                            })
                            .child(
                                Icon::new(if feedback.success {
                                    IconName::CircleCheck
                                } else {
                                    IconName::CircleAlert
                                })
                                .size(px(14.0))
                                .flex_shrink_0(),
                            )
                            .child(div().min_w_0().flex_1().child(feedback.message.text())),
                        "ide-feedback-enter",
                        cx,
                    ))
                })
                .child(div().flex_1().min_h_0().min_w_0().overflow_hidden().child(
                    if let Some(doc) = active {
                        document_body(doc, theme, &app, cx)
                    } else {
                        empty_editor(state, theme)
                    },
                ))
                .child(terminal_panel(state, theme, &app, cx)),
        )
        .children(sidebar)
        .children(
            state
                .prompt
                .as_ref()
                .map(|prompt| render_prompt(prompt, theme, &app, cx)),
        )
        .into_any_element()
}

// flattened rows rendered by uniform_list; height matches the original 26px row
const TREE_ROW_HEIGHT: f32 = 26.0;

#[derive(Clone)]
enum TreeRow {
    Empty {
        root: RemotePath,
    },
    Entry {
        path: RemotePath,
        name: String,
        is_dir: bool,
        depth: usize,
        expanded: bool,
        loading: bool,
    },
}

fn visible_tree_rows(state: &IdeState) -> Vec<TreeRow> {
    let mut rows = Vec::new();
    if let Some(root) = state.root.as_ref() {
        flatten_folder(root, state, 0, &mut rows);
    }
    rows
}

fn flatten_folder(path: &RemotePath, state: &IdeState, depth: usize, rows: &mut Vec<TreeRow>) {
    let Some(folder) = state
        .folders
        .iter()
        .find(|folder| folder.directory.path == *path && folder.open)
    else {
        return;
    };
    if folder.directory.entries.is_empty() && depth == 0 {
        rows.push(TreeRow::Empty { root: path.clone() });
        return;
    }
    for entry in &folder.directory.entries {
        let is_dir = entry.kind == EntryKind::Directory;
        let expanded = is_dir
            && state
                .folders
                .iter()
                .any(|node| node.directory.path == entry.path && node.open);
        let loading = state.loading.contains(&entry.path);
        rows.push(TreeRow::Entry {
            path: entry.path.clone(),
            name: entry.name.clone(),
            is_dir,
            depth,
            expanded,
            loading,
        });
        if expanded {
            flatten_folder(&entry.path, state, depth + 1, rows);
        }
    }
}

fn tree_row(row: TreeRow, app: &WeakEntity<KunTerminalApp>, theme: &KunTheme) -> AnyElement {
    let (path, name, is_dir, depth, expanded, loading) = match row {
        TreeRow::Entry {
            path,
            name,
            is_dir,
            depth,
            expanded,
            loading,
        } => (path, name, is_dir, depth, expanded, loading),
        TreeRow::Empty { root } => {
            let menu_app = app.clone();
            return div()
                .h(px(TREE_ROW_HEIGHT))
                .w_full()
                .p(px(8.0))
                .text_xs()
                .text_color(theme.secondary_text())
                .child(tr("目录为空"))
                .context_menu(move |menu, _, _| {
                    menu.item(menu_item(
                        tr("新建文件"),
                        IconName::FilePlus,
                        IdeAction::Prompt(IdePromptKind::NewFile(root.clone())),
                        &menu_app,
                    ))
                    .item(menu_item(
                        tr("新建目录"),
                        IconName::FolderPlus,
                        IdeAction::Prompt(IdePromptKind::NewFolder(root.clone())),
                        &menu_app,
                    ))
                })
                .into_any_element();
        }
    };
    let title = name;
    let click = if is_dir {
        IdeAction::Toggle(path.clone())
    } else {
        IdeAction::Open(path.clone(), title.clone())
    };
    let click_app = app.clone();
    let menu_app = app.clone();
    let browse = path.clone();
    div()
        .w_full()
        .h(px(TREE_ROW_HEIGHT))
        .flex()
        .flex_col()
        .child(
            div()
                .id(SharedString::from(path.to_string()))
                .h(px(TREE_ROW_HEIGHT))
                .min_w_0()
                .flex()
                .items_center()
                .gap(px(5.0))
                .pr(px(6.0))
                .pl(px(4.0 + depth.min(12) as f32 * 14.0))
                .rounded(px(4.0))
                .cursor_pointer()
                .hover(|el| el.bg(theme.surface_hover))
                .child(
                    div()
                        .w(px(13.0))
                        .flex_shrink_0()
                        .children(loading.then(|| Spinner::new().with_size(px(12.0))))
                        .when(is_dir && !loading, |el| {
                            el.child(
                                Icon::new(if expanded {
                                    IconName::ChevronDown
                                } else {
                                    IconName::ChevronRight
                                })
                                .size(px(13.0))
                                .text_color(theme.secondary_text()),
                            )
                        }),
                )
                .child(
                    Icon::new(if is_dir {
                        if expanded {
                            IconName::FolderOpen
                        } else {
                            IconName::Folder
                        }
                    } else {
                        file_icon(&title)
                    })
                    .size(px(14.0))
                    .flex_shrink_0()
                    .text_color(
                        if is_dir || file_icon(&title) != IconName::FileText {
                            theme.accent_text()
                        } else {
                            theme.secondary_text()
                        },
                    ),
                )
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .truncate()
                        .text_xs()
                        .child(title.clone()),
                )
                .on_click(move |event, window, cx| {
                    if is_dir && event.click_count() > 1 {
                        dispatch(&click_app, IdeAction::Browse(browse.clone()), window, cx);
                    } else {
                        dispatch(&click_app, click.clone(), window, cx);
                    }
                })
                .context_menu({
                    let path = path.clone();
                    move |menu, _, _| {
                        menu.when(is_dir, |menu| {
                            menu.item(menu_item(
                                tr("新建文件"),
                                IconName::FilePlus,
                                IdeAction::Prompt(IdePromptKind::NewFile(path.clone())),
                                &menu_app,
                            ))
                            .item(menu_item(
                                tr("新建目录"),
                                IconName::FolderPlus,
                                IdeAction::Prompt(IdePromptKind::NewFolder(path.clone())),
                                &menu_app,
                            ))
                            .separator()
                        })
                        .item(menu_item(
                            tr("复制路径"),
                            IconName::Copy,
                            IdeAction::CopyPath(path.clone()),
                            &menu_app,
                        ))
                        .item(menu_item(
                            tr("重命名"),
                            IconName::Pencil,
                            IdeAction::Prompt(IdePromptKind::Rename(path.clone(), title.clone())),
                            &menu_app,
                        ))
                        .item(
                            menu_item(
                                tr("删除…"),
                                IconName::Trash,
                                IdeAction::Prompt(IdePromptKind::Delete(
                                    path.clone(),
                                    title.clone(),
                                )),
                                &menu_app,
                            )
                            .danger(),
                        )
                    }
                }),
        )
        .into_any_element()
}

fn explorer(
    state: &IdeState,
    profiles: &[Connection],
    theme: &KunTheme,
    app: &WeakEntity<KunTerminalApp>,
    _cx: &App,
) -> AnyElement {
    if state.layout.explorer_collapsed {
        return div()
            .w(px(36.0))
            .h_full()
            .flex_shrink_0()
            .flex()
            .flex_col()
            .items_center()
            .pt(px(6.0))
            .bg(theme.sidebar)
            .border_r_1()
            .border_color(theme.line)
            .child(dispatch_button(
                icon_button("ide-expand-explorer", IconName::PanelLeft, tr("展开文件树")),
                IdeAction::ToggleExplorer,
                app,
            ))
            .into_any_element();
    }

    let profile_label = state
        .profile
        .as_ref()
        .map(|profile| profile.name.clone())
        .unwrap_or_else(|| tr("选择服务器连接…").into());
    let profile_list: Vec<_> = marks::ordered(profiles)
        .into_iter()
        .filter(|profile| !is_ftp(profile))
        .map(|profile| {
            (
                profile.id.clone(),
                profile.name.clone(),
                format!("{}@{}:{}", profile.username, profile.host, profile.port),
                profile.group.clone(),
            )
        })
        .collect();
    let selected = state.profile.as_ref().map(|profile| profile.id.clone());
    let search = state.host_search.clone();
    let chooser = Popover::new("ide-profile-picker")
        .trigger(
            compact_button("ide-profile", profile_label)
                .ghost()
                .w_full()
                .dropdown_caret(true)
                .icon(IconName::Server)
                .disabled(state.busy),
        )
        .content({
            let app = app.clone();
            let theme = theme.clone();
            move |_, _, cx| {
                let pop = cx.weak_entity();
                let query = search
                    .as_ref()
                    .map(|input| input.read(cx).value().trim().to_lowercase())
                    .unwrap_or_default();
                let matching = profile_list
                    .iter()
                    .filter(|(_, name, address, group)| {
                        query.is_empty()
                            || [name, address, group]
                                .into_iter()
                                .any(|value| value.to_lowercase().contains(&query))
                    })
                    .collect::<Vec<_>>();
                enter_popover(
                    div()
                        .w(px(240.0))
                        .p(px(6.0))
                        .flex()
                        .flex_col()
                        .gap(px(5.0))
                        .children(
                            search.as_ref().map(|input| {
                                Input::new(input).small().aria_label(tr("搜索服务器"))
                            }),
                        )
                        .child(
                            div()
                                .id("ide-profile-list")
                                .max_h(px(250.0))
                                .overflow_y_scrollbar()
                                .when(matching.is_empty(), |el| {
                                    el.child(
                                        div()
                                            .p(px(8.0))
                                            .text_xs()
                                            .text_color(theme.secondary_text())
                                            .child(if profile_list.is_empty() {
                                                tr("暂无 SSH 连接")
                                            } else {
                                                tr("没有匹配的服务器")
                                            }),
                                    )
                                })
                                .children(matching.into_iter().map(|(id, label, address, _)| {
                                    let action = IdeAction::Connect(id.clone());
                                    let is_selected = selected.as_ref() == Some(id);
                                    let app = app.clone();
                                    let pop = pop.clone();
                                    let hover = theme.surface_hover;
                                    let foreground = theme.secondary_text();
                                    div()
                                        .id(SharedString::from(id.clone()))
                                        .flex()
                                        .items_center()
                                        .gap(px(8.0))
                                        .px(px(8.0))
                                        .py(px(6.0))
                                        .rounded(px(6.0))
                                        .cursor_pointer()
                                        .when(is_selected, |el| el.bg(theme.primary_soft))
                                        .hover(move |el| el.bg(hover))
                                        .child(
                                            div().size(px(6.0)).rounded_full().flex_shrink_0().bg(
                                                if is_selected {
                                                    theme.accent_text()
                                                } else {
                                                    theme.muted
                                                },
                                            ),
                                        )
                                        .child(
                                            div()
                                                .min_w_0()
                                                .flex_1()
                                                .flex()
                                                .flex_col()
                                                .child(
                                                    div()
                                                        .text_xs()
                                                        .font_weight(FontWeight::SEMIBOLD)
                                                        .truncate()
                                                        .child(label.clone()),
                                                )
                                                .child(
                                                    div()
                                                        .text_size(px(10.0))
                                                        .font_family("monospace")
                                                        .text_color(foreground)
                                                        .truncate()
                                                        .child(address.clone()),
                                                ),
                                        )
                                        .on_click(move |_, window, cx| {
                                            let _ =
                                                pop.update(cx, |pop, cx| pop.dismiss(window, cx));
                                            dispatch(&app, action.clone(), window, cx);
                                        })
                                })),
                        ),
                    "ide-profile-popover-enter",
                    cx,
                )
            }
        });

    div()
        .w(px(state.layout.explorer_width))
        .h_full()
        .flex_shrink_0()
        .flex()
        .flex_col()
        .bg(theme.surface)
        .border_r_1()
        .border_color(theme.line)
        .child(
            div()
                .h(px(40.0))
                .flex_shrink_0()
                .flex()
                .items_center()
                .gap(px(4.0))
                .px(px(6.0))
                .border_b_1()
                .border_color(theme.line)
                .child(div().min_w_0().flex_1().child(chooser))
                .when_some(state.root.as_ref(), |el, root| {
                    el.child(
                        dispatch_button(
                            icon_button("ide-refresh", IconName::RefreshCw, tr("刷新文件树")),
                            IdeAction::Refresh(root.clone()),
                            app,
                        )
                        .disabled(state.busy),
                    )
                })
                .child(dispatch_button(
                    icon_button(
                        "ide-collapse-explorer",
                        IconName::PanelLeft,
                        tr("折叠文件树"),
                    ),
                    IdeAction::ToggleExplorer,
                    app,
                )),
        )
        .when_some(state.root.as_ref(), |el, root| {
            let root_menu = {
                let app = app.clone();
                let root = root.clone();
                icon_button("ide-new-entry", IconName::Plus, tr("新建文件或目录"))
                    .disabled(state.busy)
                    .dropdown_menu(move |menu, _, _| {
                        menu.item(menu_item(
                            tr("新建文件"),
                            IconName::FilePlus,
                            IdeAction::Prompt(IdePromptKind::NewFile(root.clone())),
                            &app,
                        ))
                        .item(menu_item(
                            tr("新建目录"),
                            IconName::FolderPlus,
                            IdeAction::Prompt(IdePromptKind::NewFolder(root.clone())),
                            &app,
                        ))
                    })
            };
            el.child(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .gap(px(3.0))
                    .px(px(6.0))
                    .py(px(4.0))
                    .border_b_1()
                    .border_color(theme.line_soft)
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .child(breadcrumbs(root, state, theme, app)),
                    )
                    .child(
                        dispatch_button(
                            icon_button("ide-edit-path", IconName::Pencil, tr("输入目录路径")),
                            IdeAction::Prompt(IdePromptKind::Navigate),
                            app,
                        )
                        .disabled(state.busy),
                    ),
            )
            .child(
                div()
                    .h(px(31.0))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .gap(px(3.0))
                    .px(px(8.0))
                    .bg(theme.canvas)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(10.0))
                            .font_weight(FontWeight::BOLD)
                            .text_color(theme.secondary_text())
                            .child(tr("文件资源管理器")),
                    )
                    .child(identity::user_menu(state, None, theme, app))
                    .child(root_menu),
            )
            .child({
                let rows = std::sync::Arc::new(visible_tree_rows(state));
                let count = rows.len();
                let row_app = app.clone();
                let row_theme = theme.clone();
                let menu_app = app.clone();
                let root = state.root.clone();
                let empty = root.clone().unwrap_or_else(|| RemotePath::from("/"));
                let list = uniform_list("ide-tree", count, move |range, _, _| {
                    range
                        .map(|index| {
                            tree_row(
                                rows.get(index).cloned().unwrap_or_else(|| TreeRow::Empty {
                                    root: empty.clone(),
                                }),
                                &row_app,
                                &row_theme,
                            )
                        })
                        .collect::<Vec<_>>()
                })
                .with_sizing_behavior(ListSizingBehavior::Auto)
                .track_scroll(&state.tree_scroll)
                .w_full()
                .size_full()
                .p(px(4.0));
                let wrap = div().w_full().flex_1().min_h_0().child(list);
                if let Some(root) = root {
                    wrap.context_menu(move |menu, _, _| {
                        menu.item(menu_item(
                            tr("新建文件"),
                            IconName::FilePlus,
                            IdeAction::Prompt(IdePromptKind::NewFile(root.clone())),
                            &menu_app,
                        ))
                        .item(menu_item(
                            tr("新建目录"),
                            IconName::FolderPlus,
                            IdeAction::Prompt(IdePromptKind::NewFolder(root.clone())),
                            &menu_app,
                        ))
                    })
                    .into_any_element()
                } else {
                    wrap.into_any_element()
                }
            })
        })
        .into_any_element()
}

fn breadcrumbs(
    root: &RemotePath,
    state: &IdeState,
    theme: &KunTheme,
    app: &WeakEntity<KunTerminalApp>,
) -> impl IntoElement {
    let mut current = RemotePath::from("/");
    let mut items = vec![("/".to_owned(), current.clone())];
    for segment in root
        .as_bytes()
        .split(|byte| *byte == b'/')
        .filter(|bytes| !bytes.is_empty())
    {
        current = current.join(segment);
        items.push((
            String::from_utf8_lossy(segment).into_owned(),
            current.clone(),
        ));
    }
    div()
        .id("ide-breadcrumbs")
        .min_w_0()
        .flex()
        .items_center()
        .gap(px(1.0))
        .overflow_x_scroll()
        .children(items.into_iter().enumerate().map(|(index, (label, path))| {
            div()
                .flex_shrink_0()
                .flex()
                .items_center()
                .when(index > 0, |el| {
                    el.child(
                        Icon::new(IconName::ChevronRight)
                            .size(px(11.0))
                            .text_color(theme.secondary_text()),
                    )
                })
                .child(
                    dispatch_button(
                        micro_button(SharedString::from(format!("ide-crumb-{index}")), label)
                            .ghost(),
                        IdeAction::Browse(path),
                        app,
                    )
                    .disabled(state.busy),
                )
        }))
}

fn tabs(
    state: &IdeState,
    theme: &KunTheme,
    app: &WeakEntity<KunTerminalApp>,
    cx: &App,
) -> impl IntoElement {
    div()
        .id("ide-tabs")
        .role(Role::TabList)
        .tab_group()
        .h(px(36.0))
        .flex_shrink_0()
        .flex()
        .items_stretch()
        .overflow_x_scroll()
        .track_scroll(&state.tab_scroll)
        .border_b_1()
        .border_color(theme.line)
        .bg(theme.canvas)
        .children(state.documents.iter().map(|doc| {
            let current = state.active.as_ref() == Some(&doc.path);
            let dirty = doc.dirty(cx);
            let path = doc.path.clone();
            let path_label = path.to_string();
            let focus = IdeAction::Focus(path.clone());
            let focus_app = app.clone();
            let close = IdeAction::Close(path.clone());
            let close_app = app.clone();
            let menu_app = app.clone();
            div()
                .id(SharedString::from(format!("ide-tab-{path}")))
                .group("ide-tab")
                .role(Role::Tab)
                .aria_label(doc.name.clone())
                .aria_selected(current)
                .tab_index(0)
                .cursor_pointer()
                .relative()
                .flex_shrink_0()
                .min_w(px(100.0))
                .max_w(px(200.0))
                .flex()
                .items_center()
                .gap(px(6.0))
                .pl(px(10.0))
                .pr(px(5.0))
                .border_r_1()
                .border_color(theme.line)
                .bg(if current { theme.surface } else { theme.canvas })
                .text_color(if current {
                    theme.text
                } else {
                    theme.secondary_text()
                })
                .when(!current, |el| {
                    el.hover(|el| el.bg(theme.surface_hover).text_color(theme.text))
                })
                .active(|el| el.bg(theme.primary_soft))
                .focus_visible(|el| el.bg(theme.primary_soft).text_color(theme.accent_text()))
                .on_click(move |_, window, cx| dispatch(&focus_app, focus.clone(), window, cx))
                .when(current, |el| {
                    el.child(
                        div()
                            .absolute()
                            .top_0()
                            .left_0()
                            .w_full()
                            .h(px(2.0))
                            .bg(theme.primary),
                    )
                })
                .child(
                    Icon::new(file_icon(&doc.name))
                        .size(px(14.0))
                        .flex_shrink_0(),
                )
                .child(
                    div()
                        .id("ide-tab-name")
                        .min_w_0()
                        .flex_grow(1.0)
                        .text_sm()
                        .truncate()
                        .tooltip(move |window, cx| {
                            Tooltip::new(path_label.clone()).build(window, cx)
                        })
                        .child(doc.name.clone()),
                )
                .when(dirty && !current, |el| {
                    el.child(
                        div()
                            .size(px(8.0))
                            .flex_shrink_0()
                            .rounded_full()
                            .bg(theme.warning),
                    )
                })
                .child(
                    small_icon_button("ide-tab-close", IconName::X, crate::i18n::tr("关闭标签"))
                        .when(!doc.saving, |button| {
                            button.text_color(theme.secondary_text())
                        })
                        .when(!current && !dirty, |button| {
                            button
                                .opacity(0.0)
                                .group_hover("ide-tab", |el| el.opacity(1.0))
                                .focus_visible(|el| el.opacity(1.0))
                        })
                        .disabled(doc.saving)
                        .on_click(move |_, window, cx| {
                            cx.stop_propagation();
                            dispatch(&close_app, close.clone(), window, cx);
                        }),
                )
                .context_menu(move |menu, _, _| {
                    menu.item(menu_item(
                        tr("重新读取"),
                        IconName::RefreshCw,
                        IdeAction::Reload(path.clone()),
                        &menu_app,
                    ))
                    .separator()
                    .item(menu_item(
                        tr("关闭"),
                        IconName::X,
                        IdeAction::Close(path.clone()),
                        &menu_app,
                    ))
                    .item(menu_item(
                        tr("关闭其他"),
                        IconName::PanelRightClose,
                        IdeAction::CloseOthers(path.clone()),
                        &menu_app,
                    ))
                    .item(menu_item(
                        tr("关闭全部"),
                        IconName::PanelsTopLeft,
                        IdeAction::CloseAll,
                        &menu_app,
                    ))
                })
        }))
}

fn ai_attachment_item(
    source: IdeAiSource,
    theme: &KunTheme,
    app: WeakEntity<KunTerminalApp>,
) -> PopupMenuItem {
    let (id, label) = if source.has_selection() {
        ("ide-attach-selection", tr("附加选区"))
    } else {
        ("ide-attach-file", tr("附加文件片段"))
    };
    let limit = tr("最多 8 KiB");
    let muted = theme.secondary_text();
    let background = theme.canvas;
    // The limit belongs to the same clickable item as the label.
    PopupMenuItem::element(move |_, _| {
        div()
            .flex_1()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .child(div().id(id).flex_shrink_0().child(label).test_support())
            .child(
                div()
                    .id("ide-attach-limit")
                    .text_color(muted)
                    .flex_shrink_0()
                    .rounded(px(4.0))
                    .px(px(5.0))
                    .py(px(1.0))
                    .text_size(px(10.5))
                    .bg(background)
                    .child(limit)
                    .test_support(),
            )
    })
    .icon(Icon::new(IconName::FileCode))
    .accessibility_label(format!("{label} · {limit}"))
    .on_click(move |_, window, cx| {
        dispatch(
            &app,
            IdeAction::AskAi(source.clone(), IdeQuestion::Attach),
            window,
            cx,
        )
    })
}

fn editor_toolbar(
    doc: &IdeDocument,
    busy: bool,
    theme: &KunTheme,
    app: &WeakEntity<KunTerminalApp>,
    cx: &App,
) -> impl IntoElement {
    let dirty = doc.dirty(cx);
    div()
        .h(px(34.0))
        .flex_shrink_0()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(6.0))
        .px(px(9.0))
        .bg(theme.surface)
        .border_b_1()
        .border_color(theme.line_soft)
        .child(
            div()
                .min_w_0()
                .flex_1()
                .truncate()
                .font_family("monospace")
                .text_size(px(11.0))
                .text_color(theme.secondary_text())
                .child(doc.path.to_string()),
        )
        .when(dirty && !doc.saving, |el| {
            el.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(4.0))
                    .text_size(px(11.0))
                    .text_color(theme.warning_text())
                    .child(div().size(px(6.0)).rounded_full().bg(theme.warning))
                    .child(tr("未保存")),
            )
        })
        .when_some(doc.editor.clone(), |el, editor| {
            let app = app.clone();
            let editor = editor.clone();
            let theme = theme.clone();
            el.child(
                micro_button("ide-ask-ai", tr("问 AI"))
                    .ghost()
                    .icon(IconName::Sparkles)
                    .tint(theme.primary_soft, theme.accent_text())
                    .dropdown_caret(true)
                    .disabled(busy || doc.saving)
                    .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, window, cx| {
                        let source = IdeAiSource::capture(&editor, cx);
                        let mut menu = menu
                            .accessibility_label(tr("问 AI"))
                            .min_w(window.rem_size() * 14.5)
                            .item(ai_attachment_item(source.clone(), &theme, app.clone()))
                            .separator();
                        for (intent, label, icon) in [
                            (IdeQuestion::Explain, tr("解释"), IconName::FileText),
                            (IdeQuestion::Diagnose, tr("查错"), IconName::Search),
                            (IdeQuestion::Suggest, tr("生成修改"), IconName::Pencil),
                        ] {
                            menu = menu.item(menu_item(
                                label,
                                icon,
                                IdeAction::AskAi(source.clone(), intent),
                                &app,
                            ));
                        }
                        menu
                    }),
            )
        })
        .when(doc.kind == IdeDocumentKind::Markdown, |el| {
            let path = doc.path.clone();
            let label = if doc.preview {
                tr("查看源码")
            } else {
                tr("预览")
            };
            el.child(
                dispatch_button(
                    micro_button("ide-markdown-toggle", label)
                        .ghost()
                        .icon(if doc.preview {
                            IconName::FileCode
                        } else {
                            IconName::Eye
                        }),
                    IdeAction::TogglePreview(path),
                    app,
                )
                .disabled(busy),
            )
        })
        .when(doc.kind != IdeDocumentKind::Image, |el| {
            el.child(
                dispatch_button(
                    micro_button(
                        "ide-save",
                        if doc.saving {
                            tr("保存中")
                        } else {
                            tr("保存")
                        },
                    )
                    .icon(IconName::Save)
                    .loading(doc.saving)
                    .tooltip(tr("保存到远端 · ⌘S / Ctrl+S"))
                    .when(dirty, |el| el.primary()),
                    IdeAction::Save,
                    app,
                )
                .disabled(busy || !dirty),
            )
        })
}

fn document_body(
    doc: &IdeDocument,
    theme: &KunTheme,
    app: &WeakEntity<KunTerminalApp>,
    cx: &mut App,
) -> AnyElement {
    match doc.kind {
        IdeDocumentKind::Image => image_preview(doc, theme),
        IdeDocumentKind::Markdown if doc.preview => markdown_preview(doc, theme, app, cx),
        _ => doc
            .editor
            .as_ref()
            .map(|editor| {
                // Use the app's themed PopupMenu instead of the OS NativeMenu.
                editor.update(cx, |state, _| state.set_context_menu_enabled(false));
                let menu_editor = editor.clone();
                let app_copy = app.clone();
                div()
                    .id("ide-editor-context")
                    .test_support()
                    .size_full()
                    .context_menu(move |menu, _, cx| {
                        let state = menu_editor.read(cx);
                        let source = IdeAiSource::capture(&menu_editor, cx);
                        let has_selection = source.has_selection();
                        let focus = state.focus_handle(cx);
                        let caps = state.context_menu_capabilities();
                        let can_copy = caps.is_copyable();
                        let can_edit = caps.is_editable();

                        let cut_focus = focus.clone();
                        let copy_focus = focus.clone();
                        let paste_focus = focus.clone();
                        let select_editor = menu_editor.clone();
                        let send_app = app_copy.clone();

                        menu.min_w(px(160.))
                            .item(
                                PopupMenuItem::new(tr("AI助手"))
                                    .icon(Icon::new(IconName::Sparkles))
                                    .disabled(!has_selection)
                                    .on_click(move |_, window, cx| {
                                        dispatch(
                                            &send_app,
                                            IdeAction::AskAi(source.clone(), IdeQuestion::Attach),
                                            window,
                                            cx,
                                        );
                                    }),
                            )
                            .separator()
                            .item(
                                PopupMenuItem::new(tr("剪切"))
                                    .icon(Icon::new(IconName::Scissors))
                                    .disabled(!can_edit || !can_copy)
                                    .on_click(move |_, window, cx| {
                                        cut_focus.dispatch_action(&Cut, window, cx);
                                    }),
                            )
                            .item(
                                PopupMenuItem::new(tr("复制"))
                                    .icon(Icon::new(IconName::Copy))
                                    .disabled(!can_copy)
                                    .on_click(move |_, window, cx| {
                                        copy_focus.dispatch_action(&CopyAction, window, cx);
                                    }),
                            )
                            .item(
                                PopupMenuItem::new(tr("粘贴"))
                                    .icon(Icon::new(IconName::ClipboardPaste))
                                    .disabled(!can_edit)
                                    .on_click(move |_, window, cx| {
                                        paste_focus.dispatch_action(&Paste, window, cx);
                                    }),
                            )
                            .separator()
                            .item(
                                PopupMenuItem::new(tr("全选"))
                                    .icon(Icon::new(IconName::Check))
                                    .on_click(move |_, window, cx| {
                                        select_editor
                                            .update(cx, |editor, cx| editor.select_all(window, cx));
                                    }),
                            )
                    })
                    .child(Editor::new(editor).appearance(false).h(relative(1.0)))
                    .into_any_element()
            })
            .unwrap_or_else(|| empty_editor_none(theme)),
    }
}

fn empty_editor_none(theme: &KunTheme) -> AnyElement {
    div().size_full().bg(theme.canvas).into_any_element()
}

fn markdown_preview(
    doc: &IdeDocument,
    theme: &KunTheme,
    app: &WeakEntity<KunTerminalApp>,
    cx: &mut App,
) -> AnyElement {
    let source = doc
        .editor
        .as_ref()
        .map(|editor| editor.read(cx).value().to_string())
        .unwrap_or_default();
    let prepared = normalize_markdown_blocks(&source);
    if let Some(state) = doc.preview_text.as_ref() {
        state.update(cx, |state, cx| state.set_text(&prepared, cx));
    }
    let view = match doc.preview_text.as_ref() {
        Some(state) => TextView::new(state),
        None => TextView::markdown("ide-markdown-preview-fallback", prepared.clone()),
    };
    let style = TextViewStyle::default()
        .paragraph_gap(rems(0.5))
        .heading_font_size(|level, _| {
            px(match level {
                1 => 22.,
                2 => 18.,
                3 => 16.,
                4 => 14.5,
                _ => 13.5,
            })
        })
        .code_block(
            StyleRefinement::default()
                .bg(theme.surface)
                .border_1()
                .border_color(theme.line_soft)
                .rounded(px(6.))
                .p(px(10.)),
        )
        .table(
            StyleRefinement::default()
                .bg(theme.surface)
                .border_color(theme.line_soft),
        )
        .table_head(
            StyleRefinement::default()
                .bg(theme.canvas)
                .text_color(theme.secondary_text())
                .font_weight(FontWeight::SEMIBOLD),
        )
        .table_cell(StyleRefinement::default().px(px(10.)).py(px(6.)));
    let inner = view
        .selectable(true)
        .scrollable(true)
        .w_full()
        .h_full()
        .px(px(16.))
        .pt(px(14.))
        .pb(px(24.))
        .style(style)
        .text_size(px(14.))
        .line_height(px(22.))
        .text_color(theme.text)
        .inline_code_style(
            StyleRefinement::default()
                .bg(theme.muted_soft)
                .text_color(theme.text)
                .rounded(px(4.))
                .px(px(4.)),
        )
        .list_style(StyleRefinement::default().text_color(theme.text))
        .blockquote_style(
            StyleRefinement::default()
                .bg(theme.surface)
                .py(px(6.))
                .pr(px(12.))
                .border_l_2()
                .border_color(theme.primary.opacity(0.55)),
        )
        .markdown_extensions(MarkdownExtensions::default().raw_html(false))
        .image_source(|_| ImageSource::Custom(Arc::new(|_, _| None)))
        .link(|_, _| None);
    let container = div()
        .id("ide-markdown-preview")
        .test_support()
        .size_full()
        .bg(theme.canvas)
        .child(inner);
    if let Some(preview_state) = doc.preview_text.clone() {
        let select_state = preview_state.clone();
        let path = doc.path.clone();
        let send_app = app.clone();
        container
            .context_menu(move |menu, window, cx| {
                // Snapshot the selection before menu focus moves; clicking a
                // menu item can clear a window selection.
                let selected = TextSelection::selected_text(window, cx).trim().to_owned();
                let has_selection = !selected.is_empty();
                let send_shared = SharedString::from(selected.clone());
                let send_app = send_app.clone();
                let path = path.clone();
                menu.min_w(px(160.))
                    .item(
                        PopupMenuItem::new(tr("复制"))
                            .icon(Icon::new(IconName::Copy))
                            .disabled(!has_selection)
                            .on_click(move |_, _, cx| {
                                if !selected.is_empty() {
                                    cx.write_to_clipboard(ClipboardItem::new_string(
                                        selected.clone(),
                                    ));
                                }
                            }),
                    )
                    .item(
                        PopupMenuItem::new(tr("AI助手"))
                            .icon(Icon::new(IconName::Sparkles))
                            .disabled(!has_selection)
                            .on_click(move |_, window, cx| {
                                let _ = send_app.update(cx, |app, cx| {
                                    app.attach_ide_text_snippet(&path, &send_shared, window, cx);
                                });
                            }),
                    )
                    .separator()
                    .item(
                        PopupMenuItem::new(tr("全选"))
                            .icon(Icon::new(IconName::Check))
                            .on_click({
                                let select_state = select_state.clone();
                                move |_, _, cx| {
                                    select_state.update(cx, |state, cx| state.select_all(cx));
                                }
                            }),
                    )
            })
            .into_any_element()
    } else {
        container.into_any_element()
    }
}

fn is_ordered_list_marker(t: &str) -> bool {
    let digits = t.bytes().take_while(|b| b.is_ascii_digit()).count();
    digits > 0 && (t[digits..].starts_with(". ") || t[digits..].starts_with(") "))
}

fn is_special_markdown_line(line: &str) -> bool {
    let t = line.trim_start();
    t.starts_with('#')
        || t.starts_with('>')
        || t.starts_with('|')
        || t.starts_with("- ")
        || t.starts_with("* ")
        || t.starts_with("+ ")
        || is_ordered_list_marker(t)
}

fn is_markdown_fence(line: &str) -> bool {
    let t = line.trim_start();
    t.starts_with("```") || t.starts_with("~~~")
}

fn is_tree_line(line: &str) -> bool {
    line.contains('├') || line.contains('└') || line.contains("│ ") || line.contains("──")
}

fn is_command_like_line(line: &str) -> bool {
    let t = line.trim_start();
    if t.starts_with("./") || t.starts_with("$ ") {
        return true;
    }
    const CMDS: [&str; 28] = [
        "cd ", "go ", "npm ", "npx ", "pnpm ", "yarn ", "cargo ", "git ", "sudo ", "bash ", "sh ",
        "zsh ", "mkdir ", "cp ", "mv ", "chmod ", "curl ", "wget ", "pip ", "python ", "python3 ",
        "docker ", "kubectl ", "apt ", "apt-get ", "brew ", "wails ", "wails3 ",
    ];
    CMDS.iter().any(|p| t.starts_with(p))
}

fn line_candidate(line: &str) -> bool {
    if line.trim().is_empty() || is_special_markdown_line(line) {
        return false;
    }
    let leading = line.len() - line.trim_start().len();
    is_tree_line(line) || is_command_like_line(line) || leading >= 4 || line.starts_with('\t')
}

/// GFM reflows adjacent non-blank plain lines into one paragraph, which flattens
/// unfenced shell snippets and directory trees into a single line. Wrap those
/// runs in fences (skipping real code fences, lists, headings and tables) so the
/// renderer keeps line breaks and indentation.
pub(crate) fn normalize_markdown_blocks(source: &str) -> String {
    let lines: Vec<&str> = source.split('\n').collect();
    let mut out = String::with_capacity(source.len() + 64);
    let mut in_fence = false;
    let mut prev_nonblank_is_list = false;
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i];
        if is_markdown_fence(line) {
            in_fence = !in_fence;
            out.push_str(line);
            out.push('\n');
            prev_nonblank_is_list = false;
            i += 1;
            continue;
        }
        if in_fence || !line_candidate(line) {
            out.push_str(line);
            out.push('\n');
            if !line.trim().is_empty() {
                prev_nonblank_is_list = is_special_markdown_line(line) && {
                    let t = line.trim_start();
                    t.starts_with("- ")
                        || t.starts_with("* ")
                        || t.starts_with("+ ")
                        || is_ordered_list_marker(t)
                };
            }
            i += 1;
            continue;
        }
        let start_i = i;
        let mut end = i;
        while end < lines.len() && line_candidate(lines[end]) {
            end += 1;
        }
        let run_len = end - start_i;
        let first_is_tree = is_tree_line(lines[start_i]);
        if !prev_nonblank_is_list && (run_len >= 2 || first_is_tree) {
            // Pull a path/header line directly above a tree (e.g. `KunTerminal/`) into the block.
            let mut block_start = start_i;
            if first_is_tree && start_i > 0 {
                let prev = lines[start_i - 1];
                let pt = prev.trim();
                if !pt.is_empty()
                    && !is_special_markdown_line(prev)
                    && !is_markdown_fence(prev)
                    && !pt.ends_with(['。', '：', ':', '.', '！', '？', '!', '?'])
                {
                    // Only when the previous line was already written to `out` on its own line.
                    // Remove that just-written line and re-emit inside the fence.
                    let trimmed_out = out.trim_end_matches('\n');
                    if let Some(pos) = trimmed_out.rfind('\n') {
                        let last_line = &trimmed_out[pos + 1..];
                        if last_line == prev {
                            out.truncate(pos + 1);
                            block_start = start_i - 1;
                        }
                    }
                }
            }
            out.push_str("```text\n");
            for l in &lines[block_start..end] {
                out.push_str(l);
                out.push('\n');
            }
            out.push_str("```\n");
            prev_nonblank_is_list = false;
            i = end;
            continue;
        }
        out.push_str(line);
        out.push('\n');
        i += 1;
    }
    out
}

fn image_preview(doc: &IdeDocument, theme: &KunTheme) -> AnyElement {
    let Some(image) = doc.image.as_ref() else {
        return empty_editor_none(theme);
    };
    div()
        .size_full()
        .flex()
        .flex_col()
        .bg(theme.canvas)
        .child(
            div()
                .flex_1()
                .min_h_0()
                .w_full()
                .flex()
                .items_center()
                .justify_center()
                .p(px(16.))
                .child(
                    img(image.image.clone())
                        .object_fit(gpui_kit::ObjectFit::Contain)
                        .size_full(),
                ),
        )
        .child(
            div()
                .flex_shrink_0()
                .px(px(10.))
                .py(px(4.))
                .text_xs()
                .text_color(theme.secondary_text())
                .child(format!("{} × {}", image.width, image.height)),
        )
        .into_any_element()
}

fn empty_editor(state: &IdeState, theme: &KunTheme) -> AnyElement {
    div()
        .size_full()
        .flex()
        .flex_col()
        .justify_center()
        .items_center()
        .gap(px(8.0))
        .bg(theme.canvas)
        .child(
            Icon::new(IconName::FileCode)
                .size(px(38.0))
                .text_color(theme.secondary_text()),
        )
        .child(
            div()
                .text_sm()
                .font_weight(FontWeight::SEMIBOLD)
                .child(if state.busy {
                    tr("正在读取远端内容…")
                } else {
                    tr("打开一个文件开始编辑")
                }),
        )
        .child(div().text_xs().text_color(theme.secondary_text()).child(
            if state.profile.is_some() {
                tr("从左侧文件树打开文本文件")
            } else {
                tr("先从左侧选择 SSH 主机")
            },
        ))
        .into_any_element()
}

fn terminal_panel(
    state: &IdeState,
    theme: &KunTheme,
    app: &WeakEntity<KunTerminalApp>,
    cx: &App,
) -> impl IntoElement {
    let terminal = state.terminal.clone();
    let connected = terminal
        .as_ref()
        .is_some_and(|terminal| terminal.read(cx).status == TerminalSessionStatus::Active);
    let expanded = terminal.is_some() && !state.layout.terminal_collapsed;
    let can_toggle = connected || (!state.busy && state.profile.is_some());
    let toggle_tip = if connected {
        if expanded {
            tr("收起终端")
        } else {
            tr("展开终端")
        }
    } else {
        tr("打开终端")
    };
    let toggle_app = app.clone();
    let hover = theme.surface_hover;
    div()
        .flex_shrink_0()
        .flex()
        .flex_col()
        .when(expanded, |el| {
            el.max_h(relative(TERMINAL_MAX_SHARE)).child(divider(
                "ide-terminal-divider",
                Resize::Terminal,
                theme,
            ))
        })
        .child(
            div()
                .h(px(32.0))
                .flex_shrink_0()
                .flex()
                .items_center()
                .gap(px(3.0))
                .pr(px(6.0))
                .bg(theme.canvas)
                .border_t_1()
                .border_color(theme.line)
                .child(
                    div()
                        .id("ide-terminal-header")
                        .min_w_0()
                        .flex_1()
                        .h_full()
                        .px(px(6.0))
                        .flex()
                        .items_center()
                        .gap(px(3.0))
                        .when(can_toggle, |el| {
                            el.role(Role::Button)
                                .aria_label(toggle_tip)
                                .cursor_pointer()
                                .hover(move |style| style.bg(hover))
                                .tooltip(move |window, cx| {
                                    Tooltip::new(toggle_tip).build(window, cx)
                                })
                                .on_click(move |_, window, cx| {
                                    dispatch(&toggle_app, IdeAction::Terminal, window, cx)
                                })
                        })
                        .child(
                            Icon::new(IconName::Terminal)
                                .size(px(14.0))
                                .flex_shrink_0()
                                .text_color(theme.secondary_text()),
                        )
                        .child(
                            div()
                                .flex_shrink_0()
                                .text_xs()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(tr("终端")),
                        )
                        .when_some(state.profile.as_ref(), |el, profile| {
                            el.child(
                                div()
                                    .min_w_0()
                                    .flex_1()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.0))
                                    .child(div().size(px(6.0)).rounded_full().flex_shrink_0().bg(
                                        if connected {
                                            theme.accent_text()
                                        } else {
                                            theme.muted
                                        },
                                    ))
                                    .child(
                                        div()
                                            .truncate()
                                            .text_size(px(11.0))
                                            .font_family("monospace")
                                            .text_color(theme.secondary_text())
                                            .child(profile.host.clone()),
                                    ),
                            )
                        })
                        .test_support(),
                )
                .when_some(terminal.as_ref().filter(|_| connected), |el, terminal| {
                    let view = terminal.read(cx);
                    el.child(identity::user_menu(state, Some(view), theme, app))
                        .when_some(
                            state.file_switch.as_ref().filter(|action| {
                                view.reported_user() != Some(action.target_user.as_str())
                                    && !matches!(view.shell_os.as_str(), "windows" | "macos")
                            }),
                            |el, action| {
                                let tip = tr("同步文件树用户");
                                el.child(
                                    dispatch_button(
                                        small_icon_button(
                                            "ide-sync-user",
                                            IconName::UserCheck,
                                            tip,
                                        )
                                        .tooltip(format!("{tip}  ·  {}", action.target_user)),
                                        IdeAction::SwitchTerminal(
                                            view.session_id.clone(),
                                            action.clone(),
                                        ),
                                        app,
                                    )
                                    .disabled(state.busy),
                                )
                            },
                        )
                        .child(
                            dispatch_button(
                                icon_button(
                                    "ide-sync-directory",
                                    IconName::FolderSync,
                                    tr("同步文件树目录到终端"),
                                ),
                                IdeAction::SyncDirectory(view.session_id.clone()),
                                app,
                            )
                            .disabled(
                                state.busy || state.root.is_none() || view.shell_os == "windows",
                            ),
                        )
                })
                .child(
                    dispatch_button(
                        icon_button(
                            "ide-toggle-terminal",
                            if connected {
                                if expanded {
                                    IconName::ChevronDown
                                } else {
                                    IconName::ChevronUp
                                }
                            } else {
                                IconName::Plus
                            },
                            toggle_tip,
                        ),
                        IdeAction::Terminal,
                        app,
                    )
                    .disabled(!can_toggle),
                )
                .when(terminal.is_some(), |el| {
                    el.child(dispatch_button(
                        icon_button("ide-close-terminal", IconName::X, tr("结束 IDE 终端会话")),
                        IdeAction::CloseTerminal,
                        app,
                    ))
                })
                .child(dispatch_button(
                    icon_button(
                        "ide-toggle-ai",
                        IconName::Bot,
                        if state.layout.ai_collapsed {
                            tr("AI 助手")
                        } else {
                            tr("收起 AI 助手")
                        },
                    )
                    .selected(!state.layout.ai_collapsed),
                    IdeAction::ToggleAi,
                    app,
                )),
        )
        .children(terminal.filter(|_| expanded).map(|terminal| {
            enter_feedback(
                div()
                    .h(px(state.layout.terminal_height))
                    .min_h_0()
                    .min_w_0()
                    .border_t_1()
                    .border_color(theme.line_soft)
                    .child(terminal),
                "ide-terminal-enter",
                cx,
            )
        }))
}

fn render_prompt(
    prompt: &IdePrompt,
    theme: &KunTheme,
    app: &WeakEntity<KunTerminalApp>,
    cx: &App,
) -> AnyElement {
    let deleting = matches!(prompt.kind, IdePromptKind::Delete(..));
    let (title, icon) = match &prompt.kind {
        IdePromptKind::NewFile(_) => (tr("新建文件"), IconName::FilePlus),
        IdePromptKind::NewFolder(_) => (tr("新建目录"), IconName::FolderPlus),
        IdePromptKind::Rename(..) => (tr("重命名"), IconName::Pencil),
        IdePromptKind::Delete(..) => (tr("删除远端文件"), IconName::Trash),
        IdePromptKind::Navigate => (tr("打开目录"), IconName::FolderOpen),
        IdePromptKind::User => (tr("切换远端文件用户"), IconName::User),
    };
    let can_apply = prompt
        .input
        .as_ref()
        .is_none_or(|input| !input.read(cx).value().trim().is_empty());
    div()
        .id("ide-dialog-overlay")
        .absolute()
        .inset_0()
        .occlude()
        .bg(theme.overlay)
        .p(px(24.0))
        .flex()
        .items_center()
        .justify_center()
        .child(
            div()
                .id("ide-dialog")
                .role(Role::Dialog)
                .aria_label(title)
                .focus_trap("ide-dialog-focus", &prompt.focus)
                .w(px(420.0))
                .max_w_full()
                .flex()
                .flex_col()
                .overflow_hidden()
                .rounded(px(10.0))
                .border_1()
                .border_color(theme.line)
                .bg(theme.surface)
                .child(
                    div()
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .px(px(18.0))
                        .py(px(12.0))
                        .border_b_1()
                        .border_color(theme.line_soft)
                        .child(Icon::new(icon).size(px(16.0)).text_color(if deleting {
                            theme.error_text()
                        } else {
                            theme.accent_text()
                        }))
                        .child(
                            div()
                                .flex_1()
                                .text_sm()
                                .font_weight(FontWeight::BOLD)
                                .child(title),
                        )
                        .child(dispatch_button(
                            icon_button("ide-cancel-close", IconName::X, tr("关闭")),
                            IdeAction::Cancel,
                            app,
                        )),
                )
                .child(
                    div()
                        .p(px(18.0))
                        .flex()
                        .flex_col()
                        .gap(px(10.0))
                        .when(matches!(prompt.kind, IdePromptKind::User), |el| {
                            el.child(
                                div()
                                    .text_xs()
                                    .text_color(theme.secondary_text())
                                    .child(tr("使用服务器授权的用户进行文件操作。")),
                            )
                        })
                        .when_some(prompt.input.as_ref(), |el, input| {
                            el.child(Input::new(input).aria_label(title))
                        })
                        .when_some(prompt.password.as_ref(), |el, password| {
                            el.child(
                                Input::new(password)
                                    .aria_label(tr("sudo 口令（可选）"))
                                    .content_type(InputContentType::Password)
                                    .mask_toggle(),
                            )
                        })
                        .when_some(
                            match &prompt.kind {
                                IdePromptKind::Delete(_, name) => Some(name.clone()),
                                _ => None,
                            },
                            |el, name| {
                                el.child(div().text_sm().text_color(theme.error_text()).child(
                                    if crate::i18n::english() {
                                        format!("Permanently delete “{name}” and its contents?")
                                    } else {
                                        format!("永久删除「{name}」及其内容？")
                                    },
                                ))
                            },
                        ),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .px(px(18.0))
                        .py(px(12.0))
                        .border_t_1()
                        .border_color(theme.line_soft)
                        .flex()
                        .justify_end()
                        .gap(px(8.0))
                        .child(dispatch_button(
                            action_button("ide-cancel", tr("取消")),
                            IdeAction::Cancel,
                            app,
                        ))
                        .child(
                            dispatch_button(
                                action_button(
                                    "ide-confirm",
                                    if deleting { tr("删除") } else { tr("确定") },
                                )
                                .when(deleting, |el| el.danger())
                                .when(!deleting, |el| el.primary()),
                                IdeAction::Apply,
                                app,
                            )
                            .disabled(!can_apply),
                        ),
                )
                .map(|el| super::controls::enter_dialog(el, cx)),
        )
        .map(|el| enter_backdrop(el, "ide-dialog-overlay-enter", cx))
}

fn divider(id: &'static str, axis: Resize, theme: &KunTheme) -> impl IntoElement {
    div()
        .id(id)
        .flex_shrink_0()
        .bg(theme.line_soft)
        .hover(|el| el.bg(theme.primary))
        .when(matches!(axis, Resize::Explorer | Resize::Ai), |el| {
            el.w(px(4.0)).h_full().cursor(CursorStyle::ResizeLeftRight)
        })
        .when(matches!(axis, Resize::Terminal), |el| {
            el.h(px(4.0)).w_full().cursor(CursorStyle::ResizeUpDown)
        })
        .on_drag(axis, |_, _, _, cx| cx.new(|_| DividerPreview))
        .test_support()
}

fn file_icon(name: &str) -> IconName {
    if is_image_name(name) {
        return IconName::FileImage;
    }
    match name.rsplit('.').next() {
        Some("json" | "toml" | "yml" | "yaml" | "conf" | "ini" | "xml") => IconName::FileCog,
        Some("rs" | "go" | "py" | "js" | "jsx" | "ts" | "tsx" | "css" | "html" | "java") => {
            IconName::FileCode
        }
        Some("sh" | "bash" | "zsh") => IconName::FileTerminal,
        _ => IconName::FileText,
    }
}

fn menu_item(
    label: &'static str,
    icon: IconName,
    action: IdeAction,
    app: &WeakEntity<KunTerminalApp>,
) -> PopupMenuItem {
    let app = app.clone();
    PopupMenuItem::new(label)
        .icon(Icon::new(icon))
        .on_click(move |_, window, cx| dispatch(&app, action.clone(), window, cx))
}

fn dispatch_button(button: Button, action: IdeAction, app: &WeakEntity<KunTerminalApp>) -> Button {
    let app = app.clone();
    button.on_click(move |_, window, cx| dispatch(&app, action.clone(), window, cx))
}

fn dispatch(
    app: &WeakEntity<KunTerminalApp>,
    action: IdeAction,
    window: &mut Window,
    cx: &mut App,
) {
    let _ = app.update(cx, |app, cx| app.handle_ide_action(action, window, cx));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_markdown_and_image_files_by_extension() {
        assert!(is_image_name("logo.png"));
        assert!(is_image_name("PHOTO.JPEG"));
        assert!(is_image_name("anim.gif"));
        assert!(!is_image_name("notes.md"));
        assert!(!is_image_name("icon.svg"), "svg opens as xml text");
        assert!(!is_image_name("noextension"));
        assert!(!is_image_name("png"));
        assert!(is_markdown_name("README.md"));
        assert!(is_markdown_name("notes.MARKDOWN"));
        assert!(!is_markdown_name("main.rs"));
        assert!(!is_markdown_name("README"));
        assert!(!is_markdown_name("md"));
    }

    #[test]
    fn visible_tree_rows_flatten_open_folders_lazily() {
        use crate::app::ide::IdeFolder;
        use kun_core::sftp::Directory;
        let root = RemotePath::from("/work");
        let child = RemotePath::from("/work/src");
        let leaf = RemotePath::from("/work/src/main.rs");
        let mut state = IdeState::default();
        state.root = Some(root.clone());
        state.folders = vec![
            IdeFolder {
                directory: Directory {
                    path: root,
                    entries: vec![
                        kun_core::sftp::DirectoryEntry {
                            path: child.clone(),
                            name: "src".into(),
                            kind: EntryKind::Directory,
                            bytes: None,
                            modified: None,
                        },
                        kun_core::sftp::DirectoryEntry {
                            path: RemotePath::from("/work/README.md"),
                            name: "README.md".into(),
                            kind: EntryKind::File,
                            bytes: None,
                            modified: None,
                        },
                    ],
                },
                open: true,
            },
            IdeFolder {
                directory: Directory {
                    path: child,
                    entries: vec![kun_core::sftp::DirectoryEntry {
                        path: leaf,
                        name: "main.rs".into(),
                        kind: EntryKind::File,
                        bytes: None,
                        modified: None,
                    }],
                },
                open: true,
            },
        ];
        let rows = visible_tree_rows(&state);
        assert_eq!(rows.len(), 3);
        let described: Vec<_> = rows
            .iter()
            .map(|row| match row {
                TreeRow::Entry {
                    depth, expanded, ..
                } => (*depth, *expanded),
                TreeRow::Empty { .. } => (0, false),
            })
            .collect();
        assert_eq!(described, vec![(0, true), (1, false), (0, false)]);
        let mut collapsed = state;
        collapsed.folders[1].open = false;
        assert_eq!(visible_tree_rows(&collapsed).len(), 2);
    }

    #[test]
    fn markdown_normalizer_preserves_trees_and_command_runs_without_touching_fences_or_lists() {
        let src = "Prose line one\nprose line two.\n\nSSH 命令\ngo get a\ngo get b\n\n2. 目录结构\nKunTerminal/\n├── backend/ # Go\n└── frontend/\n\n1. 前端依赖 bash 运行\n    cd frontend\n    npm install\n\n```sh\ngo build\ngo run\n```\n\n- item a\n- item b\n";
        let out = normalize_markdown_blocks(src);
        // Plain prose stays a reflowable paragraph.
        assert!(out.contains("Prose line one\nprose line two.\n"));
        // Adjacent command lines are fenced as a block so newlines survive.
        assert!(out.contains("SSH 命令\n```text\ngo get a\ngo get b\n```\n"));
        // Directory tree including its root line keeps indentation and branches.
        assert!(out.contains(
            "2. 目录结构\n```text\nKunTerminal/\n├── backend/ # Go\n└── frontend/\n```\n"
        ));
        // Indented commands after a list lead-in are fenced with their list context removed of ambiguity.
        assert!(
            out.contains("1. 前端依赖 bash 运行\n    cd frontend\n    npm install\n")
                || out.contains("```text\n    cd frontend\n    npm install\n```")
        );
        // Existing code fence is untouched (no nested fences).
        assert!(out.contains("```sh\ngo build\ngo run\n```"));
        assert_eq!(out.matches("```").count(), 6);
        // Single command and list items are not fenced.
        assert!(!out.contains("```text\nls\n"));
    }

    #[test]
    fn image_preview_decodes_png_bytes_and_reports_size() {
        let mut bytes = Vec::new();
        image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
            4,
            2,
            image::Rgba([10, 20, 30, 255]),
        ))
        .write_to(
            &mut std::io::Cursor::new(&mut bytes),
            image::ImageFormat::Png,
        )
        .unwrap();
        let image = IdeImage::new(&bytes).unwrap();
        assert_eq!((image.width, image.height), (4, 2));
        assert!(IdeImage::new(b"not an image").is_none());
    }
}
