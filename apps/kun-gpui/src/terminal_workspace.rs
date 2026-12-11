mod picker;

use std::collections::HashMap;
use std::sync::Arc;

use async_channel::Receiver;
use gpui_kit::assets::IconName;
use gpui_kit::component::Icon;
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::{
    AnyElement, App, Context, Entity, KeyDownEvent, SharedString, WeakEntity, Window, div,
    prelude::*, px,
};
use kun_core::SessionBackend;
use kun_layout::{LayoutNode, SplitDirection};
use kun_proto::{CommandState, SessionInfo};
use kun_terminal::{PtyEvent, TerminalTransport};
use uuid::Uuid;

use crate::app::KunTerminalApp;
use crate::terminal_view::{TerminalSessionStatus, TerminalView};
use crate::theme::{KunTheme, ThemeMode};
use picker::TerminalPicker;

pub(crate) use picker::PickerStatus;

#[derive(Clone)]
struct CommandSnippet {
    group: &'static str,
    title: &'static str,
    command: &'static str,
    description: &'static str,
}

const BUILTIN_SNIPPETS: &[CommandSnippet] = &[
    CommandSnippet {
        group: "系统诊断",
        title: "系统与内核信息",
        command: "uname -a && uptime",
        description: "查看当前主机架构、内核版本与运行时长",
    },
    CommandSnippet {
        group: "系统诊断",
        title: "磁盘空间占用",
        command: "df -h",
        description: "按可读单位列出各挂载点使用率",
    },
    CommandSnippet {
        group: "系统诊断",
        title: "内存使用概览",
        command: if cfg!(target_os = "macos") {
            "vm_stat | head -n 12"
        } else {
            "free -h"
        },
        description: "快速排查内存压力与页缓存",
    },
    CommandSnippet {
        group: "进程与网络",
        title: "监听端口列表",
        command: if cfg!(target_os = "macos") {
            "lsof -nP -iTCP -sTCP:LISTEN"
        } else {
            "ss -tlnp"
        },
        description: "排查端口冲突与服务监听地址",
    },
    CommandSnippet {
        group: "进程与网络",
        title: "CPU 占用 Top 10",
        command: "ps aux | head -n 11",
        description: "快速定位高占用进程",
    },
    CommandSnippet {
        group: "Git 与开发",
        title: "Git 状态与近期提交",
        command: "git status -sb && git log --oneline -n 5",
        description: "确认仓库工作区状态与最近 5 次提交",
    },
];

pub struct TerminalTab {
    pub id: String,
    pub title: String,
    pub layout: LayoutNode,
    pub focused_pane_id: String,
}

pub struct TerminalWorkspace {
    backend: Arc<dyn SessionBackend>,
    tabs: Vec<TerminalTab>,
    active_tab_id: Option<String>,
    panes: HashMap<String, Entity<TerminalView>>,
    theme_mode: ThemeMode,
    font_size: f32,
    is_commands_open: bool,
    is_ai_open: bool,
    custom_commands: CommandState,
    picker: TerminalPicker,
    on_log: Option<Box<dyn Fn(&str, &str, &mut App) + 'static>>,
}

impl TerminalWorkspace {
    pub fn new(
        backend: Arc<dyn SessionBackend>,
        theme_mode: ThemeMode,
        font_size: f32,
        custom_commands: CommandState,
        app: WeakEntity<KunTerminalApp>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            backend,
            tabs: Vec::new(),
            active_tab_id: None,
            panes: HashMap::new(),
            theme_mode,
            font_size,
            is_commands_open: false,
            is_ai_open: false,
            custom_commands,
            picker: TerminalPicker::new(app, window, cx),
            on_log: None,
        }
    }

    pub fn set_on_log(&mut self, on_log: impl Fn(&str, &str, &mut App) + 'static) {
        self.on_log = Some(Box::new(on_log));
    }

    pub fn tab_count(&self) -> usize {
        self.tabs.len()
    }

    pub fn set_theme_mode(&mut self, mode: ThemeMode, cx: &mut Context<Self>) {
        self.theme_mode = mode;
        for pane in self.panes.values() {
            pane.update(cx, |view, cx| view.set_theme_mode(mode, cx));
        }
        cx.notify();
    }

    pub fn set_font_size(&mut self, font_size: f32, cx: &mut Context<Self>) {
        self.font_size = font_size.clamp(10.0, 32.0);
        for pane in self.panes.values() {
            pane.update(cx, |view, cx| view.set_font_size(self.font_size, cx));
        }
        cx.notify();
    }

    pub fn font_size(&self) -> f32 {
        self.font_size
    }

    pub fn open_new_local_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((pane_id, pane_entity)) = self.spawn_local_pane(cx) else {
            return;
        };

        let tab_num = self.tabs.len() + 1;
        let title = if tab_num == 1 {
            "Local Terminal".to_string()
        } else {
            format!("Local #{tab_num}")
        };

        self.insert_tab(pane_id, pane_entity, title, window, cx);
        self.emit_log("success", "已启动本地终端会话", cx);
    }

    pub fn open_ssh_tab(
        &mut self,
        info: SessionInfo,
        transport: Arc<dyn TerminalTransport>,
        rx: Receiver<PtyEvent>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let title = info.name.clone();
        let (pane_id, pane_entity) = self.spawn_pane(info, transport, rx, cx);
        self.insert_tab(pane_id, pane_entity, title, window, cx);
    }

    fn insert_tab(
        &mut self,
        pane_id: String,
        pane_entity: Entity<TerminalView>,
        title: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let tab_id = format!("tab-{}", Uuid::new_v4());
        let pane = pane_entity.read(cx);
        let layout = LayoutNode::terminal_pane(pane_id.clone(), &pane.session_id, title.clone());
        let focus = pane.focus_handle.clone();
        self.panes.insert(pane_id.clone(), pane_entity);
        self.tabs.push(TerminalTab {
            id: tab_id.clone(),
            title,
            layout,
            focused_pane_id: pane_id,
        });
        self.active_tab_id = Some(tab_id);
        window.focus(&focus, cx);
        cx.notify();
    }

    pub fn focus_active_terminal(&self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(pane) = self.focused_pane_entity() {
            let fh = pane.read(cx).focus_handle.clone();
            window.focus(&fh, cx);
        }
    }

    pub(crate) fn focus_existing_session(
        &mut self,
        connection_id: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let sessions = self.backend.list_sessions();
        let existing = self.tabs.iter_mut().find_map(|tab| {
            tab.layout.pane_ids().into_iter().find_map(|pane_id| {
                let pane = self.panes.get(&pane_id)?.read(cx);
                let matches = pane.status == TerminalSessionStatus::Active
                    && sessions.iter().any(|session| {
                        session.id == pane.session_id
                            && match connection_id {
                                Some(id) => session.connection_id == id,
                                None => session.mode == "local",
                            }
                    });
                if matches {
                    tab.focused_pane_id = pane_id;
                    Some((tab.id.clone(), pane.focus_handle.clone()))
                } else {
                    None
                }
            })
        });
        if let Some((tab_id, focus)) = existing {
            self.active_tab_id = Some(tab_id);
            window.focus(&focus, cx);
            cx.notify();
            true
        } else {
            false
        }
    }

    pub(crate) fn set_picker_status(
        &mut self,
        status: Option<PickerStatus>,
        cx: &mut Context<Self>,
    ) {
        self.picker.status = status;
        cx.notify();
    }

    fn spawn_local_pane(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Option<(String, Entity<TerminalView>)> {
        let (info, transport, rx) = match self.backend.create_local_session(100, 30) {
            Ok(res) => res,
            Err(err) => {
                self.emit_log("danger", &format!("创建本地终端失败: {err}"), cx);
                return None;
            }
        };
        Some(self.spawn_pane(info, transport, rx, cx))
    }

    fn spawn_pane(
        &self,
        info: SessionInfo,
        transport: Arc<dyn TerminalTransport>,
        rx: Receiver<PtyEvent>,
        cx: &mut Context<Self>,
    ) -> (String, Entity<TerminalView>) {
        let pane_id = format!("pane-{}", Uuid::new_v4());
        let theme_mode = self.theme_mode;
        let font_size = self.font_size;
        let workspace_entity = cx.entity().downgrade();

        let pane_entity = cx.new(|cx| {
            let mut view = TerminalView::new(
                info.id.clone(),
                pane_id.clone(),
                info.name,
                transport,
                rx,
                theme_mode,
                font_size,
                cx,
            );
            let session_id = info.id;
            view.set_on_state_change(move |cx| {
                if let Some(ws) = workspace_entity.upgrade() {
                    ws.update(cx, |ws, cx| {
                        let _ = ws.backend.close_session(&session_id);
                        cx.notify();
                    });
                }
            });
            view
        });
        (pane_id, pane_entity)
    }

    pub fn split_focused_pane(
        &mut self,
        direction: SplitDirection,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(active_id) = self.active_tab_id.clone() else {
            return;
        };
        let Some((new_pane_id, new_pane_entity)) = self.spawn_local_pane(cx) else {
            return;
        };
        let pane = new_pane_entity.read(cx);
        let new_node =
            LayoutNode::terminal_pane(new_pane_id.clone(), &pane.session_id, "Local Split");
        let focus = pane.focus_handle.clone();
        self.panes.insert(new_pane_id.clone(), new_pane_entity);

        if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == active_id) {
            if tab
                .layout
                .split_pane(&tab.focused_pane_id, direction, new_node)
            {
                tab.focused_pane_id = new_pane_id;
                window.focus(&focus, cx);
                self.emit_log(
                    "info",
                    match direction {
                        SplitDirection::Horizontal => "已水平分屏终端",
                        SplitDirection::Vertical => "已垂直分屏终端",
                    },
                    cx,
                );
            }
        }
        cx.notify();
    }

    pub fn close_pane(&mut self, pane_id: &str, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(pane) = self.panes.remove(pane_id) {
            let sid = pane.read(cx).session_id.clone();
            let _ = self.backend.close_session(&sid);
        }

        let mut tab_to_remove = None;
        for (idx, tab) in self.tabs.iter_mut().enumerate() {
            let (removed, empty) = tab.layout.close_pane(pane_id);
            if removed {
                if empty {
                    tab_to_remove = Some(idx);
                } else if tab.focused_pane_id == pane_id {
                    if let Some(next_id) = tab.layout.pane_ids().into_iter().next() {
                        tab.focused_pane_id = next_id;
                    }
                }
                break;
            }
        }

        if let Some(idx) = tab_to_remove {
            let removed_tab = self.tabs.remove(idx);
            if self.active_tab_id.as_deref() == Some(removed_tab.id.as_str()) {
                let next_idx = idx.min(self.tabs.len().saturating_sub(1));
                self.active_tab_id = self.tabs.get(next_idx).map(|t| t.id.clone());
            }
        }

        self.focus_active_terminal(window, cx);
        cx.notify();
    }

    pub fn close_tab(&mut self, tab_id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(pos) = self.tabs.iter().position(|t| t.id == tab_id) else {
            return;
        };
        let tab = self.tabs.remove(pos);
        for pane_id in tab.layout.pane_ids() {
            if let Some(pane) = self.panes.remove(&pane_id) {
                let sid = pane.read(cx).session_id.clone();
                let _ = self.backend.close_session(&sid);
            }
        }
        if self.active_tab_id.as_deref() == Some(tab_id) {
            let next_idx = pos.min(self.tabs.len().saturating_sub(1));
            self.active_tab_id = self.tabs.get(next_idx).map(|t| t.id.clone());
        }
        self.focus_active_terminal(window, cx);
        cx.notify();
    }

    fn focused_pane_entity(&self) -> Option<Entity<TerminalView>> {
        let active_id = self.active_tab_id.as_deref()?;
        let tab = self.tabs.iter().find(|t| t.id == active_id)?;
        self.panes.get(&tab.focused_pane_id).cloned()
    }

    fn emit_log(&self, level: &str, msg: &str, cx: &mut Context<Self>) {
        if let Some(cb) = &self.on_log {
            cb(level, msg, cx);
        }
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let ks = &event.keystroke;
        if ks.modifiers.platform && !ks.modifiers.control && !ks.modifiers.alt {
            match ks.key.as_str() {
                "t" => {
                    self.open_new_local_tab(window, cx);
                    cx.stop_propagation();
                }
                "w" => {
                    if let Some(active_id) = self.active_tab_id.clone() {
                        if let Some(tab) = self.tabs.iter().find(|t| t.id == active_id) {
                            let pane_ids = tab.layout.pane_ids();
                            if pane_ids.len() > 1 {
                                let target = tab.focused_pane_id.clone();
                                self.close_pane(&target, window, cx);
                            } else {
                                self.close_tab(&active_id, window, cx);
                            }
                        }
                    }
                    cx.stop_propagation();
                }
                _ => {}
            }
        }
    }

    fn render_header(
        &self,
        theme: &KunTheme,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let active_id = self.active_tab_id.as_deref();

        div()
            .h(px(36.0))
            .w_full()
            .flex()
            .items_center()
            .justify_between()
            .bg(theme.surface)
            .border_b_1()
            .border_color(theme.line)
            .flex_shrink_0()
            .child(
                div()
                    .id("terminal-tabs")
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .flex()
                    .items_stretch()
                    .overflow_x_scroll()
                    .scrollbar_width(px(0.0))
                    .children(self.tabs.iter().map(|tab| {
                        let is_active = Some(tab.id.as_str()) == active_id;
                        let pane_ids = tab.layout.pane_ids();
                        let split_suffix = if pane_ids.len() > 1 {
                            format!(" [{}]", pane_ids.len())
                        } else {
                            String::new()
                        };
                        let any_closed = pane_ids.iter().any(|pid| {
                            self.panes
                                .get(pid)
                                .is_some_and(|p| p.read(cx).status == TerminalSessionStatus::Closed)
                        });
                        let tab_id_click = tab.id.clone();
                        let tab_id_close = tab.id.clone();

                        div()
                            .id(SharedString::from(format!("term-tab-{}", tab.id)))
                            .h(px(36.0))
                            .px(px(12.0))
                            .max_w(px(260.0))
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .flex_shrink_0()
                            .cursor_pointer()
                            .border_r_1()
                            .border_color(theme.line)
                            .when(is_active, |el| {
                                el.bg(theme.canvas)
                                    .border_t_2()
                                    .border_color(theme.primary)
                                    .text_color(theme.text)
                            })
                            .when(!is_active, |el| {
                                el.bg(theme.surface)
                                    .text_color(theme.muted_strong)
                                    .hover(|h| h.bg(theme.surface_hover).text_color(theme.text))
                            })
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.active_tab_id = Some(tab_id_click.clone());
                                this.focus_active_terminal(window, cx);
                                cx.notify();
                            }))
                            .child(
                                div()
                                    .id(SharedString::from(format!("term-tab-close-{}", tab.id)))
                                    .p(px(2.0))
                                    .rounded(px(4.0))
                                    .text_color(theme.muted)
                                    .hover(|h| h.bg(theme.danger_soft).text_color(theme.danger))
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        cx.stop_propagation();
                                        this.close_tab(&tab_id_close, window, cx);
                                    }))
                                    .child(Icon::new(IconName::X).size(px(13.0))),
                            )
                            .when(any_closed, |el| {
                                el.child(div().size(px(6.0)).rounded_full().bg(theme.primary))
                            })
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                    .truncate()
                                    .child(format!("{}{}", tab.title, split_suffix)),
                            )
                    }))
                    .child(self.picker.render(theme, window, cx)),
            )
            .child(
                div()
                    .h_full()
                    .px(px(8.0))
                    .flex()
                    .items_center()
                    .gap(px(4.0))
                    .flex_shrink_0()
                    .when(!self.tabs.is_empty(), |el| {
                        el.child(header_icon_btn(
                            "split-horizontal-btn",
                            IconName::Columns2,
                            false,
                            theme,
                            cx.listener(|this, _, window, cx| {
                                this.split_focused_pane(SplitDirection::Horizontal, window, cx);
                            }),
                        ))
                        .child(header_icon_btn(
                            "split-vertical-btn",
                            IconName::Rows2,
                            false,
                            theme,
                            cx.listener(|this, _, window, cx| {
                                this.split_focused_pane(SplitDirection::Vertical, window, cx);
                            }),
                        ))
                    })
                    .child(header_icon_btn(
                        "toggle-commands-btn",
                        IconName::PanelRight,
                        self.is_commands_open,
                        theme,
                        cx.listener(|this, _, _, cx| {
                            this.is_commands_open = !this.is_commands_open;
                            if this.is_commands_open {
                                this.is_ai_open = false;
                            }
                            cx.notify();
                        }),
                    ))
                    .child(header_icon_btn(
                        "toggle-ai-btn",
                        IconName::Bot,
                        self.is_ai_open,
                        theme,
                        cx.listener(|this, _, _, cx| {
                            this.is_ai_open = !this.is_ai_open;
                            if this.is_ai_open {
                                this.is_commands_open = false;
                            }
                            cx.notify();
                        }),
                    )),
            )
    }

    fn render_layout_node(
        &self,
        node: &LayoutNode,
        focused_pane_id: &str,
        multi_pane: bool,
        theme: &KunTheme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        match node {
            LayoutNode::Pane { id, title, .. } => {
                let is_focused = id == focused_pane_id;
                let Some(pane_entity) = self.panes.get(id).cloned() else {
                    return div().flex_1().bg(theme.canvas).into_any_element();
                };
                let pane_id_focus = id.clone();
                let pane_id_close = id.clone();
                let pane_title = title.clone().unwrap_or_else(|| "Terminal".to_string());

                div()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .overflow_hidden()
                    .when(multi_pane, |el| {
                        el.border_1().border_color(if is_focused {
                            theme.primary
                        } else {
                            theme.line
                        })
                    })
                    .on_mouse_down(
                        gpui_kit::MouseButton::Left,
                        cx.listener(move |this, _, window, cx| {
                            if let Some(active_id) = this.active_tab_id.as_deref()
                                && let Some(tab) = this.tabs.iter_mut().find(|t| t.id == active_id)
                            {
                                tab.focused_pane_id = pane_id_focus.clone();
                                this.focus_active_terminal(window, cx);
                                cx.notify();
                            }
                        }),
                    )
                    .when(multi_pane, |el| {
                        el.child(
                            div()
                                .h(px(22.0))
                                .px(px(8.0))
                                .flex()
                                .items_center()
                                .justify_between()
                                .bg(theme.surface)
                                .border_b_1()
                                .border_color(theme.line_soft)
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(if is_focused {
                                            theme.text
                                        } else {
                                            theme.muted
                                        })
                                        .child(pane_title),
                                )
                                .child(
                                    div()
                                        .id(SharedString::from(format!("close-pane-{id}")))
                                        .p(px(2.0))
                                        .rounded(px(4.0))
                                        .cursor_pointer()
                                        .text_color(theme.muted)
                                        .hover(|h| h.bg(theme.danger_soft).text_color(theme.danger))
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            cx.stop_propagation();
                                            this.close_pane(&pane_id_close, window, cx);
                                        }))
                                        .child(Icon::new(IconName::X).size(px(12.0))),
                                ),
                        )
                    })
                    .child(div().flex_1().min_w_0().min_h_0().child(pane_entity))
                    .into_any_element()
            }
            LayoutNode::Split {
                direction,
                first,
                second,
                ..
            } => {
                let first_el =
                    self.render_layout_node(first, focused_pane_id, multi_pane, theme, cx);
                let second_el =
                    self.render_layout_node(second, focused_pane_id, multi_pane, theme, cx);

                match direction {
                    SplitDirection::Horizontal => div()
                        .flex_1()
                        .min_w_0()
                        .min_h_0()
                        .flex()
                        .flex_row()
                        .gap(px(1.0))
                        .bg(theme.line)
                        .child(first_el)
                        .child(second_el)
                        .into_any_element(),
                    SplitDirection::Vertical => div()
                        .flex_1()
                        .min_w_0()
                        .min_h_0()
                        .flex()
                        .flex_col()
                        .gap(px(1.0))
                        .bg(theme.line)
                        .child(first_el)
                        .child(second_el)
                        .into_any_element(),
                }
            }
            LayoutNode::Tabs {
                children, active, ..
            } => {
                if let Some(child) = children.get(*active).or_else(|| children.first()) {
                    self.render_layout_node(child, focused_pane_id, multi_pane, theme, cx)
                } else {
                    div().flex_1().bg(theme.canvas).into_any_element()
                }
            }
        }
    }

    fn render_commands_panel(&self, theme: &KunTheme, cx: &mut Context<Self>) -> impl IntoElement {
        let total = BUILTIN_SNIPPETS.len() + self.custom_commands.commands.len();

        div()
            .w(px(360.0))
            .h_full()
            .min_h_0()
            .flex_shrink_0()
            .flex()
            .flex_col()
            .bg(if theme.mode == ThemeMode::Dark {
                theme.sidebar
            } else {
                theme.surface
            })
            .border_l_1()
            .border_color(theme.line)
            .child(
                div()
                    .h(px(44.0))
                    .flex_shrink_0()
                    .px(px(16.0))
                    .flex()
                    .items_center()
                    .justify_between()
                    .border_b_1()
                    .border_color(theme.line_soft)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                    .text_color(theme.muted_strong)
                                    .child("COMMANDS"),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme.secondary_text())
                                    .child(format!("{total}")),
                            ),
                    )
                    .child(
                        div()
                            .id("commands-clear-terminal")
                            .px(px(8.0))
                            .py(px(4.0))
                            .rounded(px(4.0))
                            .cursor_pointer()
                            .text_xs()
                            .text_color(theme.secondary_text())
                            .hover(|h| h.bg(theme.surface_hover).text_color(theme.text))
                            .on_click(cx.listener(|this, _, window, cx| {
                                if let Some(pane) = this.focused_pane_entity() {
                                    pane.update(cx, |view, cx| view.clear_buffer(cx));
                                    this.focus_active_terminal(window, cx);
                                    this.emit_log("info", "已清理终端缓冲区", cx);
                                }
                            }))
                            .child("clear"),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .p(px(12.0))
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .children(BUILTIN_SNIPPETS.iter().enumerate().map(|(idx, item)| {
                        let cmd_to_run = format!("{}\n", item.command);
                        div()
                            .id(SharedString::from(format!("builtin-cmd-{idx}")))
                            .flex_shrink_0()
                            .p(px(10.0))
                            .rounded(px(8.0))
                            .border_1()
                            .border_color(theme.line_soft)
                            .bg(theme.surface)
                            .cursor_pointer()
                            .hover(|h| h.bg(theme.surface_hover).border_color(theme.line))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                if let Some(pane) = this.focused_pane_entity() {
                                    pane.update(cx, |view, cx| view.write_str(&cmd_to_run, cx));
                                    this.focus_active_terminal(window, cx);
                                }
                            }))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .mb(px(4.0))
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                            .text_color(theme.text)
                                            .child(item.title),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(theme.accent_text())
                                            .child(item.group),
                                    ),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme.muted_strong)
                                    .mb(px(2.0))
                                    .child(item.command),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme.secondary_text())
                                    .child(item.description),
                            )
                    }))
                    .when(!self.custom_commands.commands.is_empty(), |el| {
                        el.child(
                            div()
                                .mt(px(4.0))
                                .flex_shrink_0()
                                .text_xs()
                                .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                .text_color(theme.muted_strong)
                                .child(format!(
                                    "已加载旧版自定义命令 ({})",
                                    self.custom_commands.commands.len()
                                )),
                        )
                        .children(
                            self.custom_commands.commands.iter().enumerate().map(
                                |(idx, custom)| {
                                    let cmd_str = format!("{}\n", custom.command);
                                    let label = if custom.title.is_empty() {
                                        custom.name.clone()
                                    } else {
                                        custom.title.clone()
                                    };
                                    div()
                                        .id(SharedString::from(format!("custom-cmd-{idx}")))
                                        .flex_shrink_0()
                                        .p(px(10.0))
                                        .rounded(px(8.0))
                                        .border_1()
                                        .border_color(theme.line_soft)
                                        .bg(theme.surface)
                                        .cursor_pointer()
                                        .hover(|h| h.bg(theme.surface_hover))
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            if let Some(pane) = this.focused_pane_entity() {
                                                pane.update(cx, |view, cx| {
                                                    view.write_str(&cmd_str, cx)
                                                });
                                                this.focus_active_terminal(window, cx);
                                            }
                                        }))
                                        .child(
                                            div()
                                                .text_xs()
                                                .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                                .text_color(theme.text)
                                                .child(label),
                                        )
                                        .child(
                                            div()
                                                .text_xs()
                                                .text_color(theme.secondary_text())
                                                .child(custom.command.clone()),
                                        )
                                },
                            ),
                        )
                    })
                    .overflow_y_scrollbar()
                    .id("commands-list"),
            )
    }

    fn render_ai_panel(&self, theme: &KunTheme, cx: &mut Context<Self>) -> impl IntoElement {
        let active_ctx = self
            .focused_pane_entity()
            .map(|p| format!("Session: {}", p.read(cx).title))
            .unwrap_or_else(|| "无活跃终端".to_string());

        div()
            .w(px(380.0))
            .h_full()
            .flex_shrink_0()
            .flex()
            .flex_col()
            .bg(theme.surface)
            .border_l_1()
            .border_color(theme.line)
            .child(
                div()
                    .h(px(44.0))
                    .px(px(16.0))
                    .flex()
                    .items_center()
                    .justify_between()
                    .border_b_1()
                    .border_color(theme.line_soft)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .child(Icon::new(IconName::Bot).size(px(16.0)).text_color(theme.primary))
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                    .text_color(theme.text)
                                    .child("AI Copilot"),
                            ),
                    )
                    .child(
                        div()
                            .id("close-ai-panel-btn")
                            .p(px(4.0))
                            .rounded(px(6.0))
                            .cursor_pointer()
                            .text_color(theme.muted)
                            .hover(|h| h.bg(theme.surface_hover).text_color(theme.text))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.is_ai_open = false;
                                cx.notify();
                            }))
                            .child(Icon::new(IconName::X).size(px(14.0))),
                    ),
            )
            .child(
                div()
                    .p(px(16.0))
                    .flex()
                    .flex_col()
                    .gap(px(12.0))
                    .child(
                        div()
                            .p(px(12.0))
                            .rounded(px(8.0))
                            .bg(theme.canvas)
                            .border_1()
                            .border_color(theme.line)
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                    .text_color(theme.primary)
                                    .mb(px(4.0))
                                    .child(active_ctx),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme.muted_strong)
                                    .child("M1 原型已保留右侧 AI Copilot 侧栏骨架；M5 将在此接入全 Rust OpenAI / 本地 CLI 编排与 waiting_confirm 安全确认流。"),
                            ),
                    ),
            )
    }
}

fn header_icon_btn(
    id: &'static str,
    icon: IconName,
    active: bool,
    theme: &KunTheme,
    on_click: impl Fn(&gpui_kit::ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    div()
        .id(id)
        .size(px(28.0))
        .rounded(px(6.0))
        .border_1()
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .when(active, |el| {
            el.border_color(theme.primary)
                .bg(theme.primary_soft)
                .text_color(theme.primary)
        })
        .when(!active, |el| {
            el.border_color(gpui_kit::transparent_black())
                .text_color(theme.muted_strong)
                .hover(|h| {
                    h.border_color(theme.line)
                        .bg(theme.surface_hover)
                        .text_color(theme.text)
                })
        })
        .on_click(on_click)
        .child(Icon::new(icon).size(px(15.0)))
}

impl Render for TerminalWorkspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = KunTheme::for_mode(self.theme_mode);
        let active_tab = self
            .active_tab_id
            .as_deref()
            .and_then(|id| self.tabs.iter().find(|t| t.id == id));

        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(theme.canvas)
            .text_color(theme.text)
            .overflow_hidden()
            .on_key_down(cx.listener(Self::on_key_down))
            .child(self.render_header(&theme, window, cx))
            .children(self.picker.render_status(&theme, cx))
            .child(match active_tab {
                None => div()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap(px(14.0))
                    .child(
                        div()
                            .size(px(64.0))
                            .rounded(px(16.0))
                            .border_1()
                            .border_color(theme.line)
                            .bg(theme.surface)
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_color(theme.primary)
                            .child(Icon::new(IconName::Terminal).size(px(30.0))),
                    )
                    .child(
                        div()
                            .text_base()
                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                            .child("暂无打开的终端会话"),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.muted)
                            .child("点击下方按钮新建本地终端，或通过快捷键 Cmd+T 快速创建。"),
                    )
                    .child(
                        div()
                            .id("empty-open-local-terminal-btn")
                            .px(px(16.0))
                            .py(px(8.0))
                            .rounded(px(10.0))
                            .bg(theme.primary)
                            .text_color(theme.text_inverse)
                            .text_xs()
                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                            .cursor_pointer()
                            .hover(|h| h.bg(theme.primary_hover))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_new_local_tab(window, cx);
                            }))
                            .child("新建本地终端"),
                    )
                    .into_any_element(),
                Some(tab) => {
                    let multi_pane = tab.layout.pane_ids().len() > 1;
                    let main_area = self.render_layout_node(
                        &tab.layout,
                        &tab.focused_pane_id,
                        multi_pane,
                        &theme,
                        cx,
                    );
                    div()
                        .flex_1()
                        .min_h_0()
                        .flex()
                        .flex_row()
                        .overflow_hidden()
                        .child(div().flex_1().min_w_0().min_h_0().flex().child(main_area))
                        .when(self.is_commands_open, |el| {
                            el.child(self.render_commands_panel(&theme, cx))
                        })
                        .when(self.is_ai_open, |el| {
                            el.child(self.render_ai_panel(&theme, cx))
                        })
                        .into_any_element()
                }
            })
    }
}
