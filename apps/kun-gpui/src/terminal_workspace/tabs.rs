//! Tab presentation never changes a connection, pane id or terminal title.
mod list;
mod reopen;

use super::*;
use crate::i18n::{english, tr};
use gpui_kit::base::TestSupportExt;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::PopupMenu;
use gpui_kit::{AppContext, ClickEvent, EntityId, Hsla, rgb};

fn t(zh: &'static str, en: &'static str) -> &'static str {
    if english() { en } else { zh }
}

pub(super) struct TabTools {
    pub(super) empty_focus: gpui_kit::FocusHandle,
    edit: Option<(String, Entity<InputState>)>,
    search: Entity<InputState>,
    selected: usize,
    scroll: ScrollHandle,
    closed: Vec<TerminalTab>,
}

impl TabTools {
    pub(super) fn new(window: &mut Window, cx: &mut Context<TerminalWorkspace>) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx));
        cx.subscribe(&search, |ws, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                ws.tab_tools.selected = 0;
                ws.tab_tools.scroll.scroll_to_item(0);
                cx.notify();
            }
        })
        .detach();
        Self {
            empty_focus: cx.focus_handle(),
            edit: None,
            search,
            selected: 0,
            scroll: ScrollHandle::new(),
            closed: Vec::new(),
        }
    }

    pub(super) fn remember(&mut self, mut tab: TerminalTab) {
        if self.edit.as_ref().is_some_and(|(id, _)| id == &tab.id) {
            self.edit = None;
        }
        for id in tab.layout.pane_ids() {
            if let Some(LayoutNode::Pane { session_id, .. }) = tab.layout.pane_mut(&id) {
                *session_id = None;
            }
        }
        // Closed tabs are kept for this window only, without buffers or credentials.
        if self.closed.len() >= 10 {
            self.closed.remove(0);
        }
        self.closed.push(tab);
    }

    pub(super) fn can_reopen(&self) -> bool {
        !self.closed.is_empty()
    }

    pub(super) fn last_closed_title(&self) -> Option<String> {
        let tab = self.closed.last()?;
        let raw = if !tab.options.alias.trim().is_empty() {
            tab.options.alias.trim()
        } else if !tab.title.trim().is_empty() {
            tab.title.trim()
        } else {
            tr("本地终端")
        };
        let mut chars = raw.chars();
        let prefix: String = chars.by_ref().take(24).collect();
        if chars.next().is_some() {
            Some(format!("{prefix}…"))
        } else {
            Some(prefix)
        }
    }
}

impl TabColor {
    pub(crate) const COLORS: [Self; 6] = [
        Self::Default,
        Self::Blue,
        Self::Teal,
        Self::Amber,
        Self::Pink,
        Self::Purple,
    ];

    pub(crate) fn color(self) -> Option<Hsla> {
        Some(
            rgb(match self {
                Self::Default => return None,
                Self::Blue => 0x3983ef,
                Self::Teal => 0x0ea78b,
                Self::Amber => 0xe99521,
                Self::Pink => 0xe4588a,
                Self::Purple => 0x9266e8,
            })
            .into(),
        )
    }

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Default => tr("默认"),
            Self::Blue => t("蓝色", "Blue"),
            Self::Teal => t("青绿", "Teal"),
            Self::Amber => t("琥珀", "Amber"),
            Self::Pink => t("玫红", "Pink"),
            Self::Purple => t("紫色", "Purple"),
        }
    }
}

pub(super) struct TabDrag {
    pub(super) owner: EntityId,
    pub(super) id: String,
    pub(super) pinned: bool,
    pub(super) title: String,
}
struct TabPreview {
    title: String,
    theme: KunTheme,
}

impl Render for TabPreview {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .max_w(px(210.))
            .px(px(10.))
            .py(px(6.))
            .rounded(px(6.))
            .shadow_md()
            .border_1()
            .border_color(self.theme.primary)
            .bg(self.theme.surface)
            .text_xs()
            .text_color(self.theme.text)
            .truncate()
            .child(self.title.clone())
    }
}

impl TerminalTab {
    fn title(&self, local: bool) -> String {
        if self.options.alias.is_empty() {
            terminal_title(&self.title, local)
        } else {
            self.options.alias.clone()
        }
    }
}

impl TerminalWorkspace {
    fn tab_local(&self, tab: &TerminalTab, cx: &App) -> bool {
        tab.layout.pane_ids().iter().all(|id| {
            self.panes
                .get(id)
                .is_some_and(|p| p.read(cx).connection_id.is_none())
        })
    }

    fn tab_details(&self, tab: &TerminalTab, cx: &App) -> String {
        let mut details = Vec::new();
        for id in tab.layout.pane_ids() {
            let Some(view) = self.panes.get(&id).map(|v| v.read(cx)) else {
                continue;
            };
            let mut label = view.display_title();
            if let Some(session) = self.recovery.session(&id).filter(|s| !s.host.is_empty()) {
                let host = if session.host.contains(':') {
                    format!("[{}]", session.host)
                } else {
                    session.host.clone()
                };
                let endpoint = format!("{}@{host}", session.username);
                if endpoint != label {
                    label.push_str(&format!(" · {endpoint}"));
                }
                if session.ssh_port > 0 {
                    label.push_str(&format!(":{}", session.ssh_port));
                }
            }
            if let Some(reason) = &view.exit_reason {
                label.push_str(&format!(
                    " · {}",
                    crate::terminal_view::session_ended(reason, false)
                ));
            }
            if !details.contains(&label) {
                details.push(label);
            }
        }
        details.join("\n")
    }

    pub(super) fn rename_tab(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let tab = &self.tabs[index];
        let id = tab.id.clone();
        let name = tab.title(self.tab_local(tab, cx));
        let input = cx.new(|cx| InputState::new(window, cx).default_value(name));
        crate::i18n::placeholder(&input, "默认", window, cx);
        cx.subscribe_in(
            &input,
            window,
            |ws, field, event: &InputEvent, window, cx| {
                if !ws
                    .tab_tools
                    .edit
                    .as_ref()
                    .is_some_and(|(_, input)| input == field)
                {
                    return;
                }
                match event {
                    InputEvent::PressEnter { .. } => ws.end_rename(true, true, window, cx),
                    InputEvent::Blur => ws.end_rename(true, false, window, cx),
                    _ => {}
                }
            },
        )
        .detach();
        self.select_tab(Some(id.clone()), cx);
        self.tab_scroll.scroll_to_item(index);
        self.tab_tools.edit = Some((id, input.clone()));
        cx.focus_view(&input, window);
        input.update(cx, |state, cx| state.select_all(window, cx));
        cx.notify();
    }

    fn end_rename(
        &mut self,
        save: bool,
        refocus: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((id, input)) = self.tab_tools.edit.take() else {
            return;
        };
        if save && let Some(tab) = self.tabs.iter_mut().find(|tab| tab.id == id) {
            tab.options.alias = input
                .read(cx)
                .value()
                .trim()
                .chars()
                .filter(|c| !c.is_control())
                .take(100)
                .collect();
        }
        if refocus {
            self.focus_active_terminal(window, cx);
        }
        cx.notify();
    }

    pub(super) fn follow_active_tab(&self) {
        if let Some(index) = self
            .tabs
            .iter()
            .position(|tab| Some(&tab.id) == self.active_tab_id.as_ref())
        {
            self.tab_scroll.scroll_to_item(index);
        }
    }

    pub(super) fn toggle_pin(&mut self, index: usize, cx: &mut Context<Self>) {
        let mut tab = self.tabs.remove(index);
        tab.options.pinned = !tab.options.pinned;
        let boundary = self.tabs.partition_point(|tab| tab.options.pinned);
        self.tabs.insert(boundary, tab);
        self.follow_active_tab();
        cx.notify();
    }

    fn move_tab(&mut self, source: &str, target: &str, cx: &mut Context<Self>) {
        let Some(from) = self.tabs.iter().position(|t| t.id == source) else {
            return;
        };
        let Some(to) = self.tabs.iter().position(|t| t.id == target) else {
            return;
        };
        if from == to || self.tabs[from].options.pinned != self.tabs[to].options.pinned {
            return;
        }
        let tab = self.tabs.remove(from);
        self.tabs.insert(to, tab);
        self.follow_active_tab();
        cx.notify();
    }

    pub(super) fn capture_tab_shortcut(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let key = &event.keystroke;
        let mods = key.modifiers;
        let shortcut = if cfg!(target_os = "macos") {
            mods.platform && !mods.control
        } else {
            mods.control && !mods.platform
        };
        if shortcut && key.key == "t" && mods.shift && !mods.alt {
            // Capture before the terminal can encode Ctrl+Shift+T as a control byte.
            if !event.is_held {
                self.reopen_tab(window, cx);
            }
            cx.stop_propagation();
        }
    }

    pub(super) fn reconnect_tab(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let tab = &self.tabs[index];
        let pane_id = tab.focused_pane_id.clone();
        let Some(view) = self.panes.get(&pane_id).map(|pane| pane.read(cx)) else {
            return;
        };
        let Some(connection) = view.connection_id.clone() else {
            return;
        };
        if view.status != TerminalSessionStatus::Closed {
            return;
        }
        self.select_tab(Some(tab.id.clone()), cx);
        self.focus_active_terminal(window, cx);
        let app = self.app.clone();
        window.defer(cx, move |window, cx| {
            let _ = app.update(cx, |this, cx| {
                this.reconnect_terminal(pane_id, &connection, window, cx)
            });
        });
        cx.notify();
    }

    fn tab_menu(
        id: &str,
        menu: PopupMenu,
        window: &mut Window,
        cx: &mut Context<PopupMenu>,
        ws: WeakEntity<Self>,
    ) -> PopupMenu {
        let Some(workspace) = ws.upgrade() else {
            return menu;
        };
        let this = workspace.read(cx);
        let Some(index) = this.tabs.iter().position(|tab| tab.id == id) else {
            return menu;
        };
        let tab = &this.tabs[index];
        let colors = tab.options.color;
        let pinned = tab.options.pinned;
        let item = |label: &'static str, icon: IconName, action, enabled: bool| {
            let id = id.to_owned();
            let ws = ws.clone();
            PopupMenuItem::new(label)
                .icon(Icon::new(icon))
                .disabled(!enabled)
                .on_click(move |_, window, cx| {
                    let _ = ws.update(cx, |this, cx| {
                        this.handle_tab_action(&id, action, window, cx)
                    });
                })
        };
        let files = this.tab_file_actions(id, cx);
        let reconnect = this
            .panes
            .get(&tab.focused_pane_id)
            .is_some_and(|p| p.read(cx).status == TerminalSessionStatus::Closed);
        let can_merge = this
            .active_tab_id
            .as_deref()
            .is_some_and(|active| active != id);
        let has_other_window = cx
            .try_global::<crate::persistence::DesktopRuntime>()
            .is_some_and(|rt| rt.has_other_workspace(window.window_handle().window_id(), cx));
        let color_target = id.to_owned();
        let color_ws = ws.clone();
        let can_close = |tabs: &[TerminalTab]| tabs.iter().any(|tab| !tab.options.pinned);
        let can_reopen = this.tab_tools.can_reopen();
        let close_left = can_close(&this.tabs[..index]);
        let close_right = can_close(&this.tabs[index + 1..]);
        let has_pinned = this.tabs.iter().any(|tab| tab.options.pinned);
        let close_all = can_close(&this.tabs);
        menu.max_h((window.viewport_size().height - px(24.)).max(px(120.)))
            .scrollable(true)
            .item(item(
                tr("复制终端标签"),
                IconName::CopyPlus,
                TabAction::Duplicate,
                true,
            ))
            .item(item(
                tr("在新窗口打开"),
                IconName::ExternalLink,
                TabAction::NewWindow,
                true,
            ))
            .when(can_merge, |menu| {
                menu.separator()
                    .item(item(
                        tr("并入当前分屏（右侧）"),
                        IconName::Columns2,
                        TabAction::MergeSplitRight,
                        true,
                    ))
                    .item(item(
                        tr("并入当前分屏（下方）"),
                        IconName::Rows2,
                        TabAction::MergeSplitBottom,
                        true,
                    ))
            })
            .when(has_other_window, |menu| {
                menu.item(item(
                    tr("移入其他窗口分屏"),
                    IconName::PanelLeft,
                    TabAction::DockToOtherWindow,
                    true,
                ))
            })
            .when_some(files, |menu, (cwd, integrate)| {
                menu.separator()
                    .item(item(
                        tr("打开服务器文件（SFTP）"),
                        IconName::FolderOpen,
                        TabAction::OpenSftp,
                        true,
                    ))
                    .item(if cwd {
                        item(
                            tr("在 SFTP 中打开当前目录"),
                            IconName::FolderOpenDot,
                            TabAction::OpenSftpDirectory,
                            true,
                        )
                    } else {
                        item(
                            tr("启用 Bash / Zsh 目录联动…"),
                            IconName::FolderSync,
                            TabAction::EnableDirectory,
                            integrate,
                        )
                    })
                    .when(reconnect, |m| {
                        m.item(item(
                            t("重新连接", "Reconnect"),
                            IconName::RotateCw,
                            TabAction::Reconnect,
                            true,
                        ))
                    })
            })
            .separator()
            .item(item(
                t("重命名标签", "Rename tab"),
                IconName::Pencil,
                TabAction::Rename,
                true,
            ))
            .item(item(
                if pinned {
                    t("取消固定", "Unpin tab")
                } else {
                    t("固定标签", "Pin tab")
                },
                if pinned {
                    IconName::PinOff
                } else {
                    IconName::Pin
                },
                TabAction::TogglePin,
                true,
            ))
            .submenu_with_icon(
                Some(Icon::new(IconName::Palette)),
                t("标签颜色", "Tab color"),
                window,
                cx,
                move |menu, _, _| {
                    TabColor::COLORS.into_iter().fold(
                        menu.check_side(gpui_kit::component::Side::Right),
                        |menu, color| {
                            let id = color_target.clone();
                            let app = color_ws.clone();
                            let icon = match color.color() {
                                Some(c) => Icon::new(IconName::Circle).text_color(c),
                                None => Icon::new(IconName::CircleDashed),
                            };
                            menu.item(
                                PopupMenuItem::new(color.label())
                                    .icon(icon)
                                    .checked(colors == color)
                                    .on_click(move |_, window, cx| {
                                        let _ = app.update(cx, |this, cx| {
                                            this.handle_tab_action(
                                                &id,
                                                TabAction::SetColor(color),
                                                window,
                                                cx,
                                            )
                                        });
                                    }),
                            )
                        },
                    )
                },
            )
            .separator()
            .item(item(
                t("重新打开刚关闭的标签", "Reopen closed tab"),
                IconName::Undo2,
                TabAction::Reopen,
                can_reopen,
            ))
            .item(item(tr("关闭标签"), IconName::X, TabAction::Close, true))
            .item(item(
                tr("关闭左侧标签"),
                IconName::PanelLeftClose,
                TabAction::CloseLeft,
                close_left,
            ))
            .item(item(
                tr("关闭右侧标签"),
                IconName::PanelRightClose,
                TabAction::CloseRight,
                close_right,
            ))
            .item(item(
                if has_pinned {
                    t("关闭所有未固定标签", "Close all unpinned tabs")
                } else {
                    tr("关闭所有标签")
                },
                IconName::CircleX,
                TabAction::CloseAll,
                close_all,
            ))
    }

    pub(super) fn render_tab(
        &self,
        tab: &TerminalTab,
        theme: &KunTheme,
        cx: &Context<Self>,
    ) -> AnyElement {
        let active = Some(&tab.id) == self.active_tab_id.as_ref();
        let pane_ids = tab.layout.pane_ids();
        let production = pane_ids.iter().any(|id| {
            self.panes
                .get(id)
                .is_some_and(|p| self.production_profile(p.read(cx).connection_id.as_deref(), cx))
        });
        let indicator = pane_ids
            .iter()
            .filter_map(|id| self.panes.get(id))
            .map(|p| TabIndicator::for_pane(p.read(cx)))
            .max()
            .unwrap_or(TabIndicator::Idle);
        let mut label = tab.title(self.tab_local(tab, cx));
        if pane_ids.len() > 1 {
            label.push_str(&format!(" [{}]", pane_ids.len()));
        }
        if indicator == TabIndicator::Connecting {
            label.push_str(&format!(" · {}", tr("连接中...")));
        }
        let mut accessible = indicator.accessible_label(&label);
        if production {
            accessible = format!("{} · {accessible}", marks::production_label());
        }
        if tab.options.pinned {
            accessible = format!("{} · {accessible}", t("已固定", "Pinned"));
        }
        let details = self.tab_details(tab, cx);
        if !details.is_empty() && details != label {
            accessible.push_str(&format!("\n{details}"));
        }
        let marker = tab.options.color.color();
        let pinned = tab.options.pinned;
        let root =
            div()
                .id(SharedString::from(format!("term-tab-{}", tab.id)))
                .group("terminal-tab")
                .relative()
                .role(gpui_kit::Role::Tab)
                .aria_label(accessible.clone())
                .aria_selected(active)
                .h(px(36.))
                .pl(px(8.))
                .pr(px(12.))
                .max_w(px(300.))
                .flex()
                .items_center()
                .gap(px(7.))
                .flex_shrink_0()
                .border_r_1()
                .border_color(theme.line)
                .bg(if active { theme.canvas } else { theme.surface })
                .text_color(if active {
                    theme.text
                } else {
                    theme.muted_strong
                })
                .when(active || production, |el| {
                    el.child(div().absolute().top_0().left_0().w_full().h(px(2.)).bg(
                        if production {
                            theme.danger
                        } else {
                            theme.primary
                        },
                    ))
                })
                .when(production, |el| {
                    el.child(marks::production_badge(
                        format!("prod-tab-{}", tab.id),
                        theme,
                    ))
                })
                .when_some(marker, |el, color| {
                    el.child(
                        div()
                            .w(px(4.))
                            .h(px(15.))
                            .flex_shrink_0()
                            .rounded_full()
                            .bg(color),
                    )
                });
        if let Some((_, input)) = self.tab_tools.edit.as_ref().filter(|(id, _)| id == &tab.id) {
            return root
                .w(px(210.))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .capture_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                            if event.keystroke.key == "escape" {
                                this.end_rename(false, true, window, cx);
                                cx.stop_propagation();
                            }
                        }))
                        .child(
                            Input::new(input)
                                .small()
                                .aria_label(t("重命名标签", "Rename tab")),
                        ),
                )
                .into_any_element();
        }
        let click = tab.id.clone();
        let close = tab.id.clone();
        let target = tab.id.clone();
        let menu_id = tab.id.clone();
        let workspace = cx.weak_entity();
        let owner = workspace.entity_id();
        let tint = theme.primary_soft;
        let preview = theme.clone();
        let source = TabDrag {
            owner,
            id: tab.id.clone(),
            pinned,
            title: label.clone(),
        };
        root.tab_index(0)
            .focus_visible(|el| el.bg(tint))
            .cursor_pointer()
            .tooltip(move |window, cx| Tooltip::new(accessible.clone()).build(window, cx))
            .when(!active, |el| {
                el.hover(|h| h.bg(theme.surface_hover).text_color(theme.text))
            })
            .active(|h| h.bg(tint))
            .on_click(cx.listener(move |this, ev: &ClickEvent, window, cx| {
                if ev.click_count() == 2 {
                    if let Some(index) = this.tabs.iter().position(|tab| tab.id == click) {
                        this.rename_tab(index, window, cx);
                    }
                } else {
                    this.select_tab(Some(click.clone()), cx);
                    this.focus_active_terminal(window, cx);
                    cx.notify();
                }
            }))
            .on_drag(source, move |drag, _, _, cx| {
                cx.stop_propagation();
                cx.new(|_| TabPreview {
                    title: drag.title.clone(),
                    theme: preview.clone(),
                })
            })
            .can_drop(move |payload, _, _| {
                payload
                    .downcast_ref::<TabDrag>()
                    .is_some_and(|drag| drag.owner == owner && drag.pinned == pinned)
            })
            .drag_over::<TabDrag>(move |style, drag, _, _| {
                if drag.owner == owner && drag.pinned == pinned {
                    style.bg(tint)
                } else {
                    style
                }
            })
            .on_drop(
                cx.listener(move |ws, drag: &TabDrag, _, cx| ws.move_tab(&drag.id, &target, cx)),
            )
            .test_support()
            .context_menu(move |menu, window, cx| {
                Self::tab_menu(&menu_id, menu, window, cx, workspace.clone())
            })
            .child(
                small_icon_button(
                    SharedString::from(format!("term-tab-close-{}", tab.id)),
                    if pinned { IconName::Pin } else { IconName::X },
                    if pinned {
                        t("取消固定", "Unpin tab")
                    } else {
                        tr("关闭标签")
                    },
                )
                .flex_shrink_0()
                .text_color(if pinned {
                    theme.accent_text()
                } else {
                    theme.secondary_text()
                })
                .opacity(if pinned { 1. } else { 0.6 })
                .group_hover("terminal-tab", |el| el.opacity(1.))
                .focus_visible(|el| el.opacity(1.))
                .on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    let action = if pinned {
                        TabAction::TogglePin
                    } else {
                        TabAction::Close
                    };
                    this.handle_tab_action(&close, action, window, cx);
                })),
            )
            .child(
                div()
                    .min_w_0()
                    .text_xs()
                    .font_family("monospace")
                    .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                    .truncate()
                    .child(label),
            )
            .child(indicator.render(theme))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests;
