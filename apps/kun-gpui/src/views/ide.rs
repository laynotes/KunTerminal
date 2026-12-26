mod identity;

use gpui_kit::assets::IconName;
use gpui_kit::base::{FocusTrapElement, TestSupportExt};
use gpui_kit::component::button::ButtonVariants;
use gpui_kit::component::input::{Editor, Input, InputContentType};
use gpui_kit::component::menu::{ContextMenuExt, DropdownMenu, PopupMenuItem};
use gpui_kit::component::popover::Popover;
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Disableable, Icon, Selectable, Sizable};
use gpui_kit::{
    Anchor, AnyElement, App, AppContext, Context, CursorStyle, DragMoveEvent, FontWeight,
    KeyDownEvent, Role, SharedString, WeakEntity, Window, div, prelude::*, px, relative,
};
use kun_core::sftp::{EntryKind, RemotePath};
use kun_proto::Connection;

use crate::app::KunTerminalApp;
use crate::app::connections::is_ftp;
use crate::app::ide::{
    IdeAction, IdeAiSource, IdeDocument, IdePrompt, IdePromptKind, IdeQuestion, IdeState,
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
                        Editor::new(&doc.editor)
                            .appearance(false)
                            .h(relative(1.0))
                            .into_any_element()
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
            .child(
                div()
                    .id("ide-tree")
                    .min_h_0()
                    .flex_1()
                    .overflow_y_scrollbar()
                    .p(px(4.0))
                    .children(render_folder(root, state, app, theme, 0)),
            )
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
                .id(("ide-tab", doc.editor.entity_id()))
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
        .child({
            let app = app.clone();
            let editor = doc.editor.clone();
            let theme = theme.clone();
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
                })
        })
        .child(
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
                                .tooltip(move |window, cx| Tooltip::new(toggle_tip).build(window, cx))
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

fn render_folder(
    path: &RemotePath,
    state: &IdeState,
    app: &WeakEntity<KunTerminalApp>,
    theme: &KunTheme,
    depth: usize,
) -> Option<AnyElement> {
    let folder = state
        .folders
        .iter()
        .find(|folder| folder.directory.path == *path && folder.open)?;
    if folder.directory.entries.is_empty() && depth == 0 {
        return Some(
            div()
                .p(px(8.0))
                .text_xs()
                .text_color(theme.secondary_text())
                .child(tr("目录为空"))
                .into_any_element(),
        );
    }
    Some(
        div()
            .flex()
            .flex_col()
            .children(folder.directory.entries.iter().map(|entry| {
                let path = entry.path.clone();
                let title = entry.name.clone();
                let is_dir = entry.kind == EntryKind::Directory;
                let expanded = is_dir
                    && state
                        .folders
                        .iter()
                        .any(|node| node.directory.path == path && node.open);
                let selected = state.active.as_ref() == Some(&path);
                let loading = state.loading.contains(&path);
                let click = if is_dir {
                    IdeAction::Toggle(path.clone())
                } else {
                    IdeAction::Open(path.clone(), title.clone())
                };
                let click_app = app.clone();
                let menu_app = app.clone();
                let browse = path.clone();
                div()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .id(SharedString::from(path.to_string()))
                            .h(px(26.0))
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap(px(5.0))
                            .pr(px(6.0))
                            .pl(px(4.0 + depth.min(12) as f32 * 14.0))
                            .rounded(px(4.0))
                            .cursor_pointer()
                            .when(selected, |el| {
                                el.bg(theme.primary_soft).text_color(theme.accent_text())
                            })
                            .when(!selected, |el| el.hover(|el| el.bg(theme.surface_hover)))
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
                                    dispatch(
                                        &click_app,
                                        IdeAction::Browse(browse.clone()),
                                        window,
                                        cx,
                                    );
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
                                            IdeAction::Prompt(IdePromptKind::NewFolder(
                                                path.clone(),
                                            )),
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
                                        IdeAction::Prompt(IdePromptKind::Rename(
                                            path.clone(),
                                            title.clone(),
                                        )),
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
                    .when(expanded, |el| {
                        el.children(render_folder(&path, state, app, theme, depth + 1))
                    })
            }))
            .into_any_element(),
    )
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
