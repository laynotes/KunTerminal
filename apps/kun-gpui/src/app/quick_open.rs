//! A window-local SSH switcher. Keep only public profile metadata in the
//! search index. Activation always goes through the normal SSH / SFTP paths.
use std::cmp::Reverse;
use std::rc::Rc;

use gpui_kit::assets::IconName;
use gpui_kit::base::{Button, FocusTrapElement};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{Icon, Selectable, Sizable};
use gpui_kit::{
    AnyElement, App, AppContext, Context, Entity, FocusHandle, Focusable, FontWeight, Modifiers,
    MouseButton, Role, ScrollStrategy, SharedString, Subscription, UniformListScrollHandle, Window,
    div, prelude::*, px, uniform_list,
};
use kun_proto::{Connection, ConnectionMarks};
use pinyin::ToPinyin;

use super::{KunTerminalApp, MainTab, connections::is_ftp};
use crate::i18n::{english, tr};
use crate::theme::KunTheme;
use crate::views::connections::marks;
use crate::views::controls::{
    enter_backdrop, enter_dialog, icon_button, toggle_button, toolbar_icon,
};

fn text(zh: &'static str, en: &'static str) -> &'static str {
    if english() { en } else { zh }
}

fn shortcut(modifiers: Modifiers) -> bool {
    modifiers
        == if cfg!(target_os = "macos") {
            Modifiers::command()
        } else {
            Modifiers::control()
        }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Scope {
    All,
    Recent,
    Favorites,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Action {
    Open,
    Duplicate,
    Files,
}

fn action(modifiers: Modifiers) -> Option<Action> {
    if shortcut(modifiers) {
        Some(Action::Files)
    } else if modifiers == Modifiers::shift() {
        Some(Action::Duplicate)
    } else if modifiers == Modifiers::none() {
        Some(Action::Open)
    } else {
        None
    }
}

struct Server {
    id: String,
    title: String,
    endpoint: String,
    group: String,
    marks: ConnectionMarks,
    recent: String,
    fields: Vec<String>,
}

impl Server {
    fn new(profile: &Connection) -> Self {
        let host = profile.host.trim();
        let port = if (1..=65535).contains(&profile.port) {
            profile.port
        } else {
            22
        };
        let title = if profile.name.trim().is_empty() {
            host
        } else {
            profile.name.trim()
        };
        let endpoint = if host.contains(':') && !host.starts_with('[') {
            format!("{}@[{host}]:{port}", profile.username)
        } else {
            format!("{}@{host}:{port}", profile.username)
        };
        let mut fields = vec![
            title.to_lowercase(),
            host.to_lowercase(),
            profile.username.to_lowercase(),
            profile.group.to_lowercase(),
            endpoint.to_lowercase(),
        ];
        for field in [title, &profile.group, &profile.username, host] {
            if !field.is_ascii() {
                let mut initials = String::new();
                let mut pinyin = String::new();
                for ch in field.chars() {
                    if let Some(py) = ch.to_pinyin() {
                        initials.push_str(py.first_letter());
                        pinyin.push_str(py.plain());
                    } else if ch.is_alphanumeric() {
                        initials.extend(ch.to_lowercase());
                        pinyin.extend(ch.to_lowercase());
                    }
                }
                fields.extend([initials, pinyin]);
            }
        }
        Self {
            id: profile.id.clone(),
            title: title.into(),
            endpoint,
            group: profile.group.clone(),
            marks: profile.marks,
            recent: marks::recent_sort_key(&profile.last_connected).to_owned(),
            fields,
        }
    }

    fn score(&self, query: &str) -> Option<usize> {
        query
            .split_whitespace()
            .map(|term| {
                self.fields
                    .iter()
                    .filter_map(|s| match_score(s, term))
                    .min()
            })
            .sum()
    }
}

// Lower is better. Exact matches beat prefixes, substrings and then
// subsequences. Numeric IP fragments must be contiguous to avoid surprises.
fn match_score(field: &str, term: &str) -> Option<usize> {
    if field == term {
        return Some(0);
    }
    if field.starts_with(term) {
        return Some(1);
    }
    if field.contains(term) {
        return Some(2);
    }
    if term.chars().all(|ch| ch.is_ascii_digit() || ch == '.') {
        return None;
    }
    let mut skipped = 0;
    let mut chars = field.chars();
    for ch in term.chars() {
        skipped += chars.position(|c| c == ch)?;
    }
    Some(3 + skipped.min(24))
}

struct Palette {
    rows: Rc<[Server]>,
    matches: Rc<[usize]>,
    scope: Scope,
    selected: usize,
    scroll: UniformListScrollHandle,
    previous: Option<FocusHandle>,
}

impl Palette {
    fn filter(&mut self, search: &str) {
        let query = search.trim().to_lowercase();
        let mut ranked: Vec<_> = self
            .rows
            .iter()
            .enumerate()
            .filter_map(|(index, row)| {
                if (self.scope == Scope::Favorites && !row.marks.favorite)
                    || (self.scope == Scope::Recent && row.recent.is_empty())
                {
                    return None;
                }
                let score = row.score(&query)?;
                let key = if self.scope == Scope::Recent {
                    (
                        score,
                        false,
                        false,
                        Reverse(row.recent.as_str()),
                        !row.marks.pinned,
                        !row.marks.favorite,
                        index,
                    )
                } else {
                    (
                        score,
                        !row.marks.pinned,
                        !row.marks.favorite,
                        Reverse(row.recent.as_str()),
                        false,
                        false,
                        index,
                    )
                };
                Some((key, index))
            })
            .collect();
        ranked.sort_unstable();
        self.matches = ranked.into_iter().map(|(_, index)| index).collect();
        self.selected = 0;
        self.scroll = UniformListScrollHandle::new();
    }

    fn move_selection(&mut self, up: bool) {
        let count = self.matches.len();
        if count == 0 {
            return;
        }
        self.selected = if up {
            (self.selected + count - 1) % count
        } else {
            (self.selected + 1) % count
        };
        self.scroll
            .scroll_to_item(self.selected, ScrollStrategy::Nearest);
    }

    fn choice(&self, index: usize) -> Option<&str> {
        self.matches.get(index).map(|i| self.rows[*i].id.as_str())
    }
}

pub(super) struct QuickOpen {
    search: Entity<InputState>,
    focus: FocusHandle,
    palette: Option<Palette>,
    _keys: Subscription,
}

impl QuickOpen {
    pub(super) fn new(window: &mut Window, cx: &mut Context<KunTerminalApp>) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx));
        crate::i18n::placeholder(
            &search,
            "搜索服务器、IP、用户名或分组，支持拼音首字母",
            window,
            cx,
        );
        cx.subscribe(&search, |app, input, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change)
                && let Some(palette) = &mut app.quick_open.palette
            {
                palette.filter(input.read(cx).value().as_ref());
                cx.notify();
            }
        })
        .detach();
        // Input controls have their own Enter and arrow bindings. Intercept
        // only this window's palette keys before those (and any terminal).
        let owner = window.window_handle().window_id();
        let app = cx.weak_entity();
        let keys = cx.intercept_keystrokes(move |event, window, cx| {
            if window.window_handle().window_id() != owner {
                return;
            }
            let key = event.keystroke.key.as_str();
            let mods = event.keystroke.modifiers;
            if !matches!(key, "up" | "down" | "escape" | "enter")
                || !app
                    .read_with(cx, |app, _| app.quick_open.visible())
                    .unwrap_or(false)
            {
                return;
            }
            let _ = app.update(cx, |app, cx| {
                if app.quick_open.search.read(cx).is_composing()
                    || (key != "escape"
                        && !app
                            .quick_open
                            .search
                            .read(cx)
                            .focus_handle(cx)
                            .is_focused(window))
                {
                    // Leave candidate selection to the IME and normal
                    // keyboard activation to Tab-focused controls.
                    return;
                } else if let Some(palette) = &mut app.quick_open.palette {
                    match key {
                        "escape" => app.dismiss_quick_open(window, cx),
                        "up" | "down" if !mods.modified() => {
                            palette.move_selection(key == "up");
                            cx.notify();
                        }
                        "enter" => {
                            if let Some(action) = action(mods)
                                && let Some(id) =
                                    palette.choice(palette.selected).map(str::to_owned)
                            {
                                app.activate_server(&id, action, window, cx);
                            }
                        }
                        _ => return,
                    }
                }
                window.prevent_default();
                cx.stop_propagation();
            });
        });
        Self {
            search,
            focus: cx.focus_handle(),
            palette: None,
            _keys: keys,
        }
    }

    pub(super) fn visible(&self) -> bool {
        self.palette.is_some()
    }
}

impl KunTerminalApp {
    pub(super) fn quick_open_blocked(&self, cx: &App) -> bool {
        self.about_modal_open
            || self.ai_settings.provider_editor_open()
            || self.connection_ui.confirmation.is_some()
            || self.connection_ui.editor.is_some()
            || self.connection_ui.group_editor.is_some()
            || self.connection_ui.progress.is_some()
            || (self.current_tab == MainTab::Ide && self.ide.prompt.is_some())
            || (self.current_tab == MainTab::Sftp
                && (self.sftp.file_operation.is_some()
                    || self.sftp.shortcut_editor.is_some()
                    || self.sftp.conflict().is_some()))
            || self.terminal_workspace.read(cx).port_forward_modal_open()
    }

    pub(super) fn toggle_quick_open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.quick_open.visible() {
            self.dismiss_quick_open(window, cx);
            return;
        }
        if self.quick_open_blocked(cx) {
            return;
        }
        let rows = self
            .config_info
            .state
            .connections
            .iter()
            .filter(|conn| !conn.id.is_empty() && !is_ftp(conn))
            .map(Server::new)
            .collect();
        let mut palette = Palette {
            rows,
            matches: Rc::default(),
            scope: Scope::All,
            selected: 0,
            scroll: UniformListScrollHandle::new(),
            previous: window.focused(cx),
        };
        palette.filter("");
        self.quick_open.palette = Some(palette);
        cx.focus_view(&self.quick_open.search, window);
        cx.notify();
    }

    fn close_quick_open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(palette) = self.quick_open.palette.take() else {
            return;
        };
        self.quick_open
            .search
            .update(cx, |input, cx| input.set_value("", window, cx));
        if let Some(previous) = palette.previous {
            window.focus(&previous, cx);
        } else {
            window.blur(cx);
        }
        cx.notify();
    }

    pub(super) fn dismiss_quick_open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_quick_open(window, cx);
        self.present_ssh_confirmation(window, cx);
    }

    fn activate_server(
        &mut self,
        id: &str,
        action: Action,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.quick_open_blocked(cx) {
            return;
        }
        let Some(conn) = self.saved_ssh_connection(id) else {
            return;
        };
        self.close_quick_open(window, cx);
        match action {
            Action::Open => {
                self.current_tab = MainTab::Terminal;
                self.open_terminal_from_picker(Some(id), window, cx);
            }
            Action::Duplicate => self.duplicate_terminal(id, window, cx),
            Action::Files => self.open_terminal_files(conn, None, window, cx),
        }
        self.present_ssh_confirmation(window, cx);
        cx.notify();
    }

    pub(super) fn quick_open_button(
        &self,
        theme: &KunTheme,
        window: &Window,
        cx: &Context<Self>,
    ) -> AnyElement {
        let label = if cfg!(target_os = "macos") {
            text("快速连接 · ⌘P", "Quick connect · ⌘P")
        } else {
            text("快速连接 · Ctrl+P", "Quick connect · Ctrl+P")
        };
        toolbar_icon(
            icon_button("quick-open-trigger", IconName::Search, label),
            theme,
            theme.accent_text(),
        )
        .with_size(px(21.))
        .w(px(40.))
        .h(px(if window.viewport_size().height < px(430.) {
            28.
        } else {
            40.
        }))
        .rounded(px(8.))
        .tooltip_placement(gpui_kit::component::Placement::Right)
        .selected(self.quick_open.visible())
        .on_click(cx.listener(|this, _, window, cx| this.toggle_quick_open(window, cx)))
        .into_any_element()
    }

    pub(super) fn render_quick_open(
        &self,
        theme: &KunTheme,
        window: &Window,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let palette = self.quick_open.palette.as_ref()?;
        let matches = palette.matches.clone();
        let count = matches.len();
        let available = (window.viewport_size().height - px(212.)).max(px(55.));
        let height = px(54. * count.clamp(1, 8) as f32).min(available);
        let list = if count == 0 {
            let message = if palette.rows.is_empty() {
                tr("请先在连接管理中添加 SSH 服务器")
            } else if self.quick_open.search.read(cx).value().trim().is_empty()
                && palette.scope == Scope::Recent
            {
                text("暂无最近连接", "No recent connections")
            } else if self.quick_open.search.read(cx).value().trim().is_empty()
                && palette.scope == Scope::Favorites
            {
                text("暂无收藏", "No favorites")
            } else {
                tr("没有匹配的服务器")
            };
            div()
                .h(px(66.))
                .flex()
                .items_center()
                .justify_center()
                .text_xs()
                .text_color(theme.secondary_text())
                .child(message)
                .into_any_element()
        } else {
            let (_, connected, connecting) = self.terminal_picker_profiles(cx);
            let app = cx.weak_entity();
            let rows = palette.rows.clone();
            let selected = palette.selected;
            let recent = palette.scope == Scope::Recent;
            let theme = theme.clone();
            uniform_list("quick-open-list", count, move |range, _, _| {
                range
                    .map(|position| {
                        let server = &rows[matches[position]];
                        let id = server.id.clone();
                        let app = app.clone();
                        let status = if connected.contains(&id) {
                            tr("已打开")
                        } else if connecting.contains(&id) {
                            tr("连接中...")
                        } else {
                            ""
                        };
                        server
                            .row(&theme, selected == position, status, recent)
                            .on_click(move |event, window, cx| {
                                if let Some(action) = action(event.modifiers()) {
                                    let _ = app.update(cx, |app, cx| {
                                        app.activate_server(&id, action, window, cx)
                                    });
                                }
                            })
                    })
                    .collect::<Vec<_>>()
            })
            .track_scroll(&palette.scroll)
            .h(height)
            .w_full()
            .into_any_element()
        };
        let tabs = [
            (Scope::All, "quick-all", text("全部", "All")),
            (Scope::Recent, "quick-recent", text("最近连接", "Recent")),
            (
                Scope::Favorites,
                "quick-starred",
                text("我的收藏", "Favorites"),
            ),
        ]
        .map(|(scope, id, label)| {
            toggle_button(id, label, scope == palette.scope, theme).on_click(cx.listener(
                move |app, _, window, cx| {
                    if let Some(palette) = &mut app.quick_open.palette {
                        palette.scope = scope;
                        palette.filter(app.quick_open.search.read(cx).value().as_ref());
                        cx.focus_view(&app.quick_open.search, window);
                        cx.notify();
                    }
                },
            ))
        });
        let instructions = if cfg!(target_os = "macos") {
            text(
                "↑↓ 选择     Enter 连接     ⇧ Enter 新标签     ⌘ Enter SFTP",
                "↑↓ Select     Enter Connect     ⇧ Enter New tab     ⌘ Enter SFTP",
            )
        } else {
            text(
                "↑↓ 选择     Enter 连接     Shift+Enter 新标签     Ctrl+Enter SFTP",
                "↑↓ Select     Enter Connect     Shift+Enter New tab     Ctrl+Enter SFTP",
            )
        };
        let panel = div()
            .id("quick-open")
            .role(Role::Dialog)
            .aria_label(text("快速连接", "Quick connect"))
            .w(px(590.))
            .max_w_full()
            .flex()
            .flex_col()
            .rounded(px(12.))
            .overflow_hidden()
            .bg(theme.surface)
            .border_1()
            .border_color(theme.line)
            .text_color(theme.text)
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .h(px(50.))
                    .px(px(14.))
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .border_b_1()
                    .border_color(theme.line_soft)
                    .child(
                        Icon::new(IconName::Search)
                            .size(px(17.))
                            .text_color(theme.secondary_text()),
                    )
                    .child(
                        div().flex_1().min_w_0().child(
                            Input::new(&self.quick_open.search)
                                .appearance(false)
                                .aria_label(text("快速连接", "Quick connect")),
                        ),
                    )
                    .child(
                        icon_button("quick-open-close", IconName::X, tr("关闭")).on_click(
                            cx.listener(|app, _, window, cx| app.dismiss_quick_open(window, cx)),
                        ),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .p(px(10.))
                    .children(tabs)
                    .child(div().flex_1())
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.secondary_text())
                            .child(format!(
                                "{} / {count}",
                                if count == 0 { 0 } else { palette.selected + 1 }
                            )),
                    ),
            )
            .child(div().px(px(6.)).child(list))
            .child(
                div()
                    .flex()
                    .justify_between()
                    .px(px(14.))
                    .py(px(10.))
                    .border_t_1()
                    .border_color(theme.line_soft)
                    .text_size(px(11.))
                    .text_color(theme.secondary_text())
                    .child(instructions)
                    .child("Esc"),
            )
            .focus_trap("quick-open-trap", &self.quick_open.focus);
        Some(enter_backdrop(
            div()
                .absolute()
                .inset_0()
                .occlude()
                .flex()
                .flex_col()
                .items_center()
                .pt((window.viewport_size().height * 0.12)
                    .min(px(95.))
                    .max(px(42.)))
                .px(px(18.))
                .bg(theme.overlay)
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|app, _, window, cx| app.dismiss_quick_open(window, cx)),
                )
                .child(enter_dialog(panel, cx)),
            "quick-open-backdrop",
            cx,
        ))
    }
}

impl Server {
    fn row(&self, theme: &KunTheme, selected: bool, status: &'static str, recent: bool) -> Button {
        Button::new(SharedString::from(format!("quick-server-{}", self.id)))
            .accessibility_label(format!("{} {} {status}", self.title, self.endpoint))
            .selected(selected)
            .w_full()
            .h(px(54.))
            .px(px(10.))
            .rounded(px(7.))
            .cursor_pointer()
            .flex()
            .items_center()
            .gap(px(9.))
            .justify_start()
            .bg(if selected {
                theme.primary_soft
            } else {
                theme.surface
            })
            .when(!selected, |el| el.hover(|el| el.bg(theme.surface_hover)))
            .child(
                Icon::new(IconName::Server)
                    .size(px(16.))
                    .text_color(if selected {
                        theme.accent_text()
                    } else {
                        theme.secondary_text()
                    }),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(3.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(5.))
                            .when(self.marks.production, |el| {
                                el.child(marks::production_badge(
                                    format!("quick-prod-{}", self.id),
                                    theme,
                                ))
                            })
                            .when(self.marks.pinned, |el| {
                                el.child(
                                    Icon::new(IconName::Pin)
                                        .size(px(12.))
                                        .text_color(theme.accent_text()),
                                )
                            })
                            .when(self.marks.favorite, |el| {
                                el.child(
                                    Icon::new(IconName::StarFill)
                                        .size(px(12.))
                                        .text_color(theme.warning_text()),
                                )
                            })
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .text_sm()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(self.title.clone()),
                            ),
                    )
                    .child(
                        div()
                            .text_xs()
                            .truncate()
                            .text_color(theme.secondary_text())
                            .child(self.endpoint.clone()),
                    ),
            )
            .when(!self.group.is_empty(), |el| {
                el.child(
                    div()
                        .max_w(px(125.))
                        .truncate()
                        .text_xs()
                        .text_color(theme.secondary_text())
                        .child(self.group.clone()),
                )
            })
            .when(!status.is_empty(), |el| {
                el.child(
                    div()
                        .text_xs()
                        .text_color(theme.accent_text())
                        .child(status),
                )
            })
            .when(recent, |el| {
                el.child(
                    div()
                        .text_size(px(11.))
                        .text_color(theme.secondary_text())
                        .child(self.recent.clone()),
                )
            })
    }
}

#[cfg(test)]
mod tests;
