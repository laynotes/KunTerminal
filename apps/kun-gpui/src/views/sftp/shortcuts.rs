use std::path::PathBuf;

use gpui_kit::assets::IconName;
use gpui_kit::base::{Button as BaseButton, FocusTrapElement};
use gpui_kit::component::button::ButtonVariants;
use gpui_kit::component::input::Input;
use gpui_kit::component::popover::Popover;
use gpui_kit::component::{Disableable, Icon, Sizable};
use gpui_kit::{
    AnyElement, App, Context, Focusable, FontWeight, KeyDownEvent, Role, SharedString, WeakEntity,
    div, prelude::*, px,
};
use kun_core::sftp::RemotePath;

use crate::app::KunTerminalApp;
use crate::app::sftp::{
    BrowsePath, SftpAction, SftpUi, Side, shortcut_scope_description,
};
use crate::i18n::tr;
use crate::persistence::SftpScope;
use crate::theme::KunTheme;
use crate::views::controls::{
    action_button, enter_backdrop, enter_dialog, enter_popover, icon_button, micro_button,
    toggle_button,
};

use super::{MONO_FONT, checkbox, dispatch, toolbar_action};

const MENU_WIDTH: f32 = 336.0;

struct ShortcutItem {
    id: String,
    name: String,
    path: String,
    primary_path: String,
    searchable: String,
    pinned: bool,
}

pub(super) fn favorite_button(
    side: Side,
    state: &SftpUi,
    theme: &KunTheme,
    app: &WeakEntity<KunTerminalApp>,
) -> AnyElement {
    let favorite = state.current_shortcut(side).map(|shortcut| shortcut.id.clone());
    let is_favorite = favorite.is_some();
    let action = match favorite {
        Some(id) => SftpAction::EditShortcut(side, id),
        None => SftpAction::FavoriteCurrent(side),
    };
    let label = if is_favorite {
        tr("编辑此快捷目录")
    } else {
        tr("收藏当前目录")
    };
    let button = icon_button(
        SharedString::from(format!("sftp-favorite-{}", side.id())),
        if is_favorite {
            IconName::StarFill
        } else {
            IconName::Star
        },
        label,
    )
    .when(is_favorite, |el| el.text_color(theme.warning_text()));
    toolbar_action(button, action, app)
        .disabled(!state.can_browse(side))
        .into_any_element()
}

pub(super) fn pinned_buttons(
    side: Side,
    max_visible: usize,
    state: &SftpUi,
    theme: &KunTheme,
    app: &WeakEntity<KunTerminalApp>,
) -> Vec<AnyElement> {
    if max_visible == 0 {
        return Vec::new();
    }
    state
        .pinned_shortcuts_for_pane(side)
        .into_iter()
        .take(max_visible)
        .map(|shortcut| {
            let app = app.clone();
            let id = SharedString::from(format!("pinned-shortcut-{}", shortcut.id));
            let action = SftpAction::OpenShortcut(shortcut.id.clone());
            BaseButton::new(id)
                .accessibility_label(shortcut.name.clone())
                .h(px(26.0))
                .max_w(px(104.0))
                .px(px(7.0))
                .rounded(px(5.0))
                .flex()
                .items_center()
                .gap(px(4.0))
                .text_size(px(11.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.secondary_text())
                .cursor_pointer()
                .hover(|el| el.bg(theme.surface_hover).text_color(theme.text))
                .active(|el| el.bg(theme.primary_soft).text_color(theme.accent_text()))
                .on_click(move |_, window, cx| {
                    dispatch(&app, action.clone(), window, cx);
                })
                .child(
                    Icon::new(IconName::FolderOpen)
                        .size(px(13.0))
                        .flex_shrink_0()
                        .text_color(theme.accent_text()),
                )
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .child(shortcut.name.clone()),
                )
                .into_any_element()
        })
        .collect()
}

pub(super) fn toolbar_menu(
    side: Side,
    state: &SftpUi,
    theme: &KunTheme,
    app: &WeakEntity<KunTerminalApp>,
    cx: &App,
) -> AnyElement {
    let pane = state.pane(side);
    let pane_is_local = pane.is_local;
    let shortcuts: Vec<ShortcutItem> = state
        .shortcuts_for_pane(side)
        .into_iter()
        .map(|shortcut| {
            let path = if pane_is_local {
                shortcut.local_path.clone()
            } else {
                shortcut.remote_path.clone()
            };
            let primary_path = path.clone();
            let searchable = format!(
                "{} {} {}",
                shortcut.name, shortcut.local_path, shortcut.remote_path
            )
            .to_lowercase();
            ShortcutItem {
                id: shortcut.id.clone(),
                name: shortcut.name.clone(),
                path,
                primary_path,
                searchable,
                pinned: shortcut.pinned,
            }
        })
        .collect();
    let recent: Vec<String> = state
        .recent_for_pane(side)
        .into_iter()
        .map(|item| item.path.clone())
        .collect();
    let search = state.shortcut_search(side);
    let reset_search = search.clone();
    let search_focus = search.read(cx).focus_handle(cx);
    let theme_copy = theme.clone();
    let app = app.clone();
    let popover_id = SharedString::from(format!("sftp-shortcut-menu-{}", side.id()));

    Popover::new(popover_id)
        .appearance(false)
        .offset(px(6.0))
        .w(px(MENU_WIDTH))
        .p(px(4.0))
        .rounded(px(8.0))
        .border_1()
        .border_color(theme.line)
        .bg(theme.surface)
        .text_color(theme.text)
        .shadow_lg()
        .track_focus(&search_focus)
        .trigger(trigger(side, theme))
        .on_open_change(move |open, window, cx| {
            if !open {
                reset_search.update(cx, |input, cx| input.set_value("", window, cx));
            }
        })
        .content(move |_, _, cx| {
            let query = search.read(cx).value().trim().to_lowercase();
            let popover = cx.weak_entity();
            let theme = &theme_copy;
            let visible_shortcuts: Vec<_> = shortcuts
                .iter()
                .filter(|item| query.is_empty() || item.searchable.contains(&query))
                .collect();
            let visible_recent: Vec<_> = recent
                .iter()
                .filter(|path| {
                    !shortcuts
                        .iter()
                        .any(|shortcut| shortcut.primary_path == **path)
                        && (query.is_empty() || path.to_lowercase().contains(&query))
                })
                .collect();
            let has_shortcuts = !visible_shortcuts.is_empty();
            let has_recent = !visible_recent.is_empty();
            let mut list = div()
                .id("sftp-shortcut-options")
                .max_h(px(340.0))
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .gap(px(2.0));
            if has_shortcuts {
                list = list
                    .child(section_label(tr("我的收藏"), theme))
                    .children(visible_shortcuts.into_iter().map(|item| {
                        let open_app = app.clone();
                        let open_popover = popover.clone();
                        let edit_app = app.clone();
                        let edit_popover = popover.clone();
                        let id = item.id.clone();
                        let edit_id = item.id.clone();
                        div()
                            .flex()
                            .items_center()
                            .gap(px(2.0))
                            .child(
                                BaseButton::new(SharedString::from(format!(
                                    "shortcut-item-{}",
                                    item.id
                                )))
                                .accessibility_label(item.name.clone())
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .items_center()
                                .gap(px(8.0))
                                .px(px(10.0))
                                .py(px(8.0))
                                .rounded(px(6.0))
                                .hover(|el| el.bg(theme.surface_hover))
                                .active(|el| el.bg(theme.primary_soft))
                                .on_click(move |_, window, cx| {
                                    let _ = open_popover
                                        .update(cx, |popover, cx| popover.dismiss(window, cx));
                                    dispatch(
                                        &open_app,
                                        SftpAction::OpenShortcut(id.clone()),
                                        window,
                                        cx,
                                    );
                                })
                                .child(
                                    Icon::new(IconName::FolderOpen)
                                        .size(px(15.0))
                                        .flex_shrink_0()
                                        .text_color(theme.accent_text()),
                                )
                                .child(
                                    div()
                                        .min_w_0()
                                        .flex_1()
                                        .flex()
                                        .flex_col()
                                        .gap(px(2.0))
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap(px(4.0))
                                                .child(
                                                    div()
                                                        .min_w_0()
                                                        .truncate()
                                                        .text_size(px(12.0))
                                                        .font_weight(FontWeight::BOLD)
                                                        .child(item.name.clone()),
                                                )
                                                .when(item.pinned, |el| {
                                                    el.child(
                                                        Icon::new(IconName::Pin)
                                                            .size(px(11.0))
                                                            .text_color(theme.accent_text()),
                                                    )
                                                }),
                                        )
                                        .child(
                                            div()
                                                .truncate()
                                                .font_family(MONO_FONT)
                                                .text_size(px(11.0))
                                                .text_color(theme.secondary_text())
                                                .child(item.path.clone()),
                                        ),
                                ),
                            )
                            .child(
                                BaseButton::new(SharedString::from(format!(
                                    "edit-shortcut-{}",
                                    edit_id
                                )))
                                .accessibility_label(tr("编辑快捷目录"))
                                .size(px(24.0))
                                .rounded(px(5.0))
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_color(theme.secondary_text())
                                .cursor_pointer()
                                .hover(|el| {
                                    el.bg(theme.surface_hover).text_color(theme.text)
                                })
                                .active(|el| el.bg(theme.primary_soft))
                                .on_click(move |_, window, cx| {
                                    let _ = edit_popover.update(cx, |popover, cx| {
                                        popover.dismiss(window, cx)
                                    });
                                    dispatch(
                                        &edit_app,
                                        SftpAction::EditShortcut(side, edit_id.clone()),
                                        window,
                                        cx,
                                    );
                                })
                                .child(
                                    Icon::new(IconName::Pencil)
                                        .size(px(14.0))
                                        .text_color(theme.secondary_text()),
                                )
                                .into_any_element(),
                            )
                            .into_any_element()
                    }));
            }
            if has_recent {
                if has_shortcuts {
                    list = list.child(
                        div()
                            .my(px(4.0))
                            .h(px(1.0))
                            .bg(theme.line_soft),
                    );
                }
                list = list
                    .child(section_label(tr("最近访问"), theme))
                    .children(visible_recent.into_iter().map(|path| {
                        let app = app.clone();
                        let popover = popover.clone();
                        let path = path.clone();
                        let target = if pane_is_local {
                            BrowsePath::Local(PathBuf::from(path.clone()))
                        } else {
                            BrowsePath::Remote(RemotePath::from(path.clone()))
                        };
                        BaseButton::new(SharedString::from(format!(
                            "recent-directory-{}-{path}",
                            side.id()
                        )))
                        .accessibility_label(path.clone())
                        .w_full()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .px(px(10.0))
                        .py(px(8.0))
                        .rounded(px(6.0))
                        .hover(|el| el.bg(theme.surface_hover))
                        .active(|el| el.bg(theme.primary_soft))
                        .on_click(move |_, window, cx| {
                            let _ = popover
                                .update(cx, |popover, cx| popover.dismiss(window, cx));
                            dispatch(&app, SftpAction::Open(side, target.clone()), window, cx);
                        })
                        .child(
                            Icon::new(IconName::Clock)
                                .size(px(14.0))
                                .flex_shrink_0()
                                .text_color(theme.muted),
                        )
                        .child(
                            div()
                                .min_w_0()
                                .flex_1()
                                .truncate()
                                .font_family(MONO_FONT)
                                .text_size(px(11.0))
                                .child(path),
                        )
                        .into_any_element()
                    }));
            }
            if !has_shortcuts && !has_recent {
                let message = if query.is_empty() {
                    tr("暂无快捷目录")
                } else {
                    tr("未找到匹配的快捷目录")
                };
                let hint = if query.is_empty() {
                    tr("点击星标收藏当前目录，常用路径会显示在这里。")
                } else {
                    ""
                };
                list = list.child(
                    div()
                        .px(px(12.0))
                        .py(px(18.0))
                        .flex()
                        .flex_col()
                        .items_center()
                        .gap(px(4.0))
                        .text_size(px(12.0))
                        .text_color(theme.secondary_text())
                        .child(message)
                        .when(!hint.is_empty(), |el| {
                            el.child(
                                div()
                                    .text_size(px(11.0))
                                    .text_center()
                                    .child(hint),
                            )
                        }),
                );
            }

            let add_app = app.clone();
            let add_popover = popover.clone();
            enter_popover(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .child(
                        div()
                            .border_1()
                            .border_color(theme.line)
                            .rounded(px(6.0))
                            .bg(theme.canvas)
                            .child(
                                Input::new(&search)
                                    .appearance(false)
                                    .small()
                                    .aria_label(tr("搜索快捷目录"))
                                    .text_size(px(12.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.text)
                                    .prefix(
                                        Icon::new(IconName::Search)
                                            .size(px(14.0))
                                            .text_color(theme.muted),
                                    ),
                            ),
                    )
                    .child(list)
                    .child(
                        div()
                            .border_t_1()
                            .border_color(theme.line_soft)
                            .pt(px(4.0))
                            .child(
                                BaseButton::new(SharedString::from(format!(
                                    "add-shortcut-{}",
                                    side.id()
                                )))
                                .accessibility_label(tr("添加快捷目录"))
                                .w_full()
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .px(px(10.0))
                                .py(px(8.0))
                                .rounded(px(6.0))
                                .text_size(px(12.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.accent_text())
                                .cursor_pointer()
                                .hover(|el| el.bg(theme.primary_soft))
                                .active(|el| el.bg(theme.primary_soft))
                                .on_click(move |_, window, cx| {
                                    let _ = add_popover
                                        .update(cx, |popover, cx| popover.dismiss(window, cx));
                                    dispatch(
                                        &add_app,
                                        SftpAction::NewShortcut(side),
                                        window,
                                        cx,
                                    );
                                })
                                .child(
                                    Icon::new(IconName::Plus)
                                        .size(px(14.0))
                                        .text_color(theme.accent_text()),
                                )
                                .child(tr("添加快捷目录")),
                            ),
                    ),
                SharedString::from(format!("sftp-shortcut-menu-enter-{}", side.id())),
                cx,
            )
        })
        .into_any_element()
}

fn trigger(side: Side, theme: &KunTheme) -> BaseButton {
    BaseButton::new(SharedString::from(format!(
        "sftp-shortcut-trigger-{}",
        side.id()
    )))
    .accessibility_label(tr("快捷目录"))
    .h(px(26.0))
    .px(px(7.0))
    .rounded(px(5.0))
    .flex()
    .items_center()
    .gap(px(4.0))
    .text_size(px(11.0))
    .font_weight(FontWeight::SEMIBOLD)
    .text_color(theme.secondary_text())
    .cursor_pointer()
    .hover(|el| el.bg(theme.surface_hover).text_color(theme.text))
    .active(|el| el.bg(theme.primary_soft).text_color(theme.accent_text()))
    .child(
        Icon::new(IconName::Bookmark)
            .size(px(13.0))
            .text_color(theme.secondary_text()),
    )
    .child(tr("快捷目录"))
    .child(
        Icon::new(IconName::ChevronDown)
            .size(px(11.0))
            .text_color(theme.muted),
    )
}

fn section_label(label: &str, theme: &KunTheme) -> impl IntoElement {
    div()
        .px(px(10.0))
        .pt(px(6.0))
        .pb(px(2.0))
        .text_size(px(10.0))
        .font_weight(FontWeight::BOLD)
        .text_color(theme.muted_strong)
        .child(label.to_owned())
}

pub(crate) fn render_shortcut_editor(
    state: &SftpUi,
    theme: &KunTheme,
    cx: &Context<KunTerminalApp>,
) -> Option<AnyElement> {
    let editor = state.shortcut_editor.as_ref()?;
    let app = cx.weak_entity();
    let editing = editor.id.is_some();
    let title = if editing {
        tr("编辑快捷目录")
    } else {
        tr("添加快捷目录")
    };
    let local_value = editor.local_path.read(cx).value();
    let remote_value = editor.remote_path.read(cx).value();
    let has_remote = !remote_value.trim().is_empty();
    let ready = !local_value.trim().is_empty() || has_remote;
    let default_checked = editor.default_on_connect && has_remote;
    let scope_description = shortcut_scope_description(editor);
    let theme_copy = theme.clone();
    let field_label = |label: &'static str| {
        div()
            .text_size(px(11.0))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(theme_copy.secondary_text())
            .child(label)
    };

    Some(
        div()
            .id("shortcut-editor-overlay")
            .absolute()
            .inset_0()
            .occlude()
            .bg(theme.overlay)
            .flex()
            .items_center()
            .justify_center()
            .p(px(24.0))
            .child(
                div()
                    .id("shortcut-editor-dialog")
                    .role(Role::Dialog)
                    .aria_label(title)
                    .focus_trap("sftp-shortcut-focus", &editor.focus)
                    .w(px(500.0))
                    .max_w_full()
                    .max_h_full()
                    .flex()
                    .flex_col()
                    .border_1()
                    .border_color(theme.line)
                    .rounded(px(10.0))
                    .bg(theme.surface)
                    .overflow_hidden()
                    .capture_key_down(cx.listener(|app, event: &KeyDownEvent, window, cx| {
                        if event.keystroke.key == "escape" {
                            cx.stop_propagation();
                            app.handle_sftp_action(SftpAction::CancelShortcut, window, cx);
                        }
                    }))
                    .child(
                        div()
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .px(px(18.0))
                            .py(px(12.0))
                            .bg(theme.surface_strong)
                            .border_b_1()
                            .border_color(theme.line_soft)
                            .child(
                                Icon::new(IconName::Bookmark)
                                    .size(px(16.0))
                                    .text_color(theme.accent_text()),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .text_sm()
                                    .font_weight(FontWeight::BOLD)
                                    .child(title),
                            )
                            .child(toolbar_action(
                                icon_button("shortcut-editor-close", IconName::X, tr("关闭")),
                                SftpAction::CancelShortcut,
                                &app,
                            )),
                    )
                    .child(
                        div()
                            .id("shortcut-editor-body")
                            .min_h_0()
                            .overflow_y_scroll()
                            .flex()
                            .flex_col()
                            .gap(px(10.0))
                            .p(px(18.0))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(5.0))
                                    .child(field_label(tr("名称")))
                                    .child(
                                        Input::new(&editor.name)
                                            .aria_label(tr("快捷目录名称")),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(5.0))
                                    .child(field_label(tr("本地目录")))
                                    .child(
                                        Input::new(&editor.local_path)
                                            .aria_label(tr("本地目录"))
                                            .font_family(MONO_FONT),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(10.0))
                                            .text_color(theme.secondary_text())
                                            .child(tr("留空则不切换本地窗口")),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(5.0))
                                    .child(field_label(tr("远程目录")))
                                    .child(
                                        Input::new(&editor.remote_path)
                                            .aria_label(tr("远程目录"))
                                            .font_family(MONO_FONT),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(10.0))
                                            .text_color(theme.secondary_text())
                                            .child(tr("留空则仅保存本地目录")),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .flex_wrap()
                                    .gap(px(6.0))
                                    .child(toolbar_action(
                                        micro_button(
                                            "shortcut-use-left",
                                            tr("填入左侧当前目录"),
                                        )
                                        .outline(),
                                        SftpAction::UseShortcutPanePath(Side::Left),
                                        &app,
                                    ))
                                    .child(toolbar_action(
                                        micro_button(
                                            "shortcut-use-right",
                                            tr("填入右侧当前目录"),
                                        )
                                        .outline(),
                                        SftpAction::UseShortcutPanePath(Side::Right),
                                        &app,
                                    )),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(6.0))
                                    .child(field_label(tr("适用范围")))
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .flex_wrap()
                                            .gap(px(6.0))
                                            .child(
                                                toolbar_action(
                                                    toggle_button(
                                                        "shortcut-scope-server",
                                                        tr("当前服务器"),
                                                        editor.scope == SftpScope::Server,
                                                        theme,
                                                    ),
                                                    SftpAction::SetShortcutScope(
                                                        SftpScope::Server,
                                                    ),
                                                    &app,
                                                )
                                                .disabled(editor.server_id.trim().is_empty()),
                                            )
                                            .child(
                                                toolbar_action(
                                                    toggle_button(
                                                        "shortcut-scope-group",
                                                        tr("当前分组"),
                                                        editor.scope == SftpScope::Group,
                                                        theme,
                                                    ),
                                                    SftpAction::SetShortcutScope(
                                                        SftpScope::Group,
                                                    ),
                                                    &app,
                                                )
                                                .disabled(editor.group.trim().is_empty()),
                                            )
                                            .child(toolbar_action(
                                                toggle_button(
                                                    "shortcut-scope-global",
                                                    tr("所有远程服务器"),
                                                    editor.scope == SftpScope::Global,
                                                    theme,
                                                ),
                                                SftpAction::SetShortcutScope(SftpScope::Global),
                                                &app,
                                            )),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(10.0))
                                            .text_color(theme.secondary_text())
                                            .child(scope_description),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(10.0))
                                            .text_color(theme.secondary_text())
                                            .child(tr("本地目录在所有本地窗口可用。")),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .flex_wrap()
                                    .gap(px(14.0))
                                    .child(
                                        checkbox(
                                            "shortcut-pinned",
                                            editor.pinned,
                                            false,
                                            theme,
                                        )
                                        .text_size(px(12.0))
                                        .text_color(theme.text)
                                        .on_change({
                                            let app = app.clone();
                                            move |_, _, window, cx| {
                                                dispatch(
                                                    &app,
                                                    SftpAction::ToggleShortcutPinned,
                                                    window,
                                                    cx,
                                                );
                                            }
                                        })
                                        .child(tr("置顶到工具栏")),
                                    )
                                    .child(
                                        checkbox(
                                            "shortcut-default-on-connect",
                                            default_checked,
                                            !has_remote,
                                            theme,
                                        )
                                        .text_size(px(12.0))
                                        .text_color(if has_remote {
                                            theme.text
                                        } else {
                                            theme.muted
                                        })
                                        .on_change({
                                            let app = app.clone();
                                            move |_, _, window, cx| {
                                                dispatch(
                                                    &app,
                                                    SftpAction::ToggleShortcutDefault,
                                                    window,
                                                    cx,
                                                );
                                            }
                                        })
                                        .child(tr("连接后默认进入此目录")),
                                    ),
                            )
                            .when_some(editor.error, |el, error| {
                                el.child(
                                    div()
                                        .rounded(px(4.0))
                                        .p(px(7.0))
                                        .bg(theme.danger_soft)
                                        .text_xs()
                                        .text_color(theme.error_text())
                                        .child(error),
                                )
                            }),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .px(px(18.0))
                            .py(px(12.0))
                            .border_t_1()
                            .border_color(theme.line_soft)
                            .when_some(editor.id.clone(), |el, id| {
                                el.child(toolbar_action(
                                    action_button("shortcut-delete", tr("删除快捷目录"))
                                        .danger(),
                                    SftpAction::DeleteShortcut(id),
                                    &app,
                                ))
                            })
                            .child(div().flex_1())
                            .child(toolbar_action(
                                action_button("shortcut-cancel", tr("取消")),
                                SftpAction::CancelShortcut,
                                &app,
                            ))
                            .child(
                                toolbar_action(
                                    action_button(
                                        "shortcut-save",
                                        if editing { tr("保存") } else { tr("添加") },
                                    )
                                    .primary(),
                                    SftpAction::SaveShortcut,
                                    &app,
                                )
                                .disabled(!ready),
                            ),
                    )
                    .map(|el| enter_dialog(el, cx)),
            )
            .map(|el| enter_backdrop(el, "shortcut-editor-overlay-enter", cx)),
    )
}
