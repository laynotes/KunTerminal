//! A window-local filter over the application-wide, opt-in command log.
use gpui_kit::assets::IconName;
use gpui_kit::component::button::ButtonVariants;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::{DropdownMenu, PopupMenuItem};
use gpui_kit::component::{Disableable, Icon, Sizable, WindowExt};
use gpui_kit::{
    AnyElement, App, AppContext, ClipboardItem, Context, Entity, FontWeight, PromptLevel,
    SharedString, Window, div, prelude::*, px,
};
use uuid::Uuid;

use super::{KunTheme, PanelScroll, TerminalWorkspace};
use crate::terminal_view::history::{Block, History, INTEGRATION};
use crate::views::controls::{
    compact_button, enter_panel, icon_button, micro_button, notice_notification, small_icon_button,
    toggle_button, warning_notification,
};

fn t(zh: &'static str, en: &'static str) -> &'static str {
    if crate::i18n::english() { en } else { zh }
}

pub(super) fn title() -> &'static str {
    t("命令历史", "Command history")
}

#[derive(Default, Clone, Copy, PartialEq, Eq)]
enum ResultFilter {
    #[default]
    All,
    Success,
    Failed,
    Unknown,
}

impl ResultFilter {
    fn label(self) -> &'static str {
        match self {
            Self::All => t("全部结果", "All results"),
            Self::Success => t("成功", "Success"),
            Self::Failed => t("失败", "Failed"),
            Self::Unknown => t("未知", "Unknown"),
        }
    }

    fn matches(self, code: Option<i32>) -> bool {
        match self {
            Self::All => true,
            Self::Success => code == Some(0),
            Self::Failed => code.is_some_and(|status| status != 0),
            Self::Unknown => code.is_none(),
        }
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
enum HistoryView {
    #[default]
    Detail,
    Frequency,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct CommandStat {
    command: String,
    count: usize,
    last_started: i64,
    hosts: Vec<String>,
}

/// Merge identical commands (trimmed, exact match) across the selected
/// entries and count how often each occurred, most frequent first.
fn aggregate_history<'a>(entries: impl IntoIterator<Item = &'a Block>) -> Vec<CommandStat> {
    let mut stats: Vec<CommandStat> = Vec::new();
    for entry in entries {
        let command = entry.command.trim();
        if command.is_empty() {
            continue;
        }
        let host = entry.host.trim();
        if let Some(stat) = stats.iter_mut().find(|stat| stat.command == command) {
            stat.count += 1;
            if entry.started > stat.last_started {
                stat.last_started = entry.started;
            }
            if !host.is_empty() && !stat.hosts.iter().any(|item| item == host) {
                stat.hosts.push(host.to_owned());
                stat.hosts.sort();
            }
        } else {
            stats.push(CommandStat {
                command: command.to_owned(),
                count: 1,
                last_started: entry.started,
                hosts: (!host.is_empty())
                    .then(|| host.to_owned())
                    .into_iter()
                    .collect(),
            });
        }
    }
    stats.sort_by(|a, b| {
        b.count
            .cmp(&a.count)
            .then_with(|| b.last_started.cmp(&a.last_started))
            .then_with(|| a.command.cmp(&b.command))
    });
    stats
}

fn frequency_title(classes: usize, uses: usize) -> String {
    if crate::i18n::english() {
        format!(
            "Frequency · {classes} {} · {uses} {}",
            if classes == 1 { "type" } else { "types" },
            if uses == 1 { "use" } else { "uses" }
        )
    } else {
        format!("高频统计 · {classes} 类 · {uses} 次")
    }
}

fn frequency_scope_text(current_host: bool, host: Option<&str>) -> String {
    if crate::i18n::english() {
        match (current_host, host) {
            (true, Some(host)) => format!("Current host {host} · duplicate commands merged"),
            (true, None) => "Current host · duplicate commands merged".to_owned(),
            (false, _) => "All hosts · duplicate commands merged".to_owned(),
        }
    } else {
        match (current_host, host) {
            (true, Some(host)) => format!("当前主机 {host} · 相同命令已合并计数"),
            (true, None) => "当前主机 · 相同命令已合并计数".to_owned(),
            (false, _) => "全部主机 · 相同命令已合并计数".to_owned(),
        }
    }
}

fn stat_hosts_label(stat: &CommandStat, current_host: bool) -> String {
    if current_host {
        return stat
            .hosts
            .first()
            .cloned()
            .unwrap_or_else(|| t("当前主机", "Current host").to_owned());
    }
    match stat.hosts.as_slice() {
        [] => t("未知主机", "Unknown host").to_owned(),
        [one] => one.clone(),
        hosts if crate::i18n::english() => format!("{} hosts", hosts.len()),
        hosts => format!("{} 台主机", hosts.len()),
    }
}

fn stamp_text(started: i64) -> String {
    jiff::Timestamp::from_second(started)
        .ok()
        .map(|n| {
            n.to_zoned_datetime(jiff::tz::TimeZone::system())
                .strftime("%m-%d %H:%M")
                .to_string()
        })
        .unwrap_or_default()
}

fn history_convert_button(
    id: SharedString,
    command: String,
    host: String,
    cx: &Context<TerminalWorkspace>,
) -> AnyElement {
    let alias_ok = !command.chars().any(char::is_control);
    let command_alias = command.clone();
    let ws_command = cx.weak_entity();
    let ws_alias = cx.weak_entity();
    micro_button(id, t("转换", "Convert"))
        .dropdown_caret(true)
        .dropdown_menu(move |menu, _, _| {
            let ws_command = ws_command.clone();
            let ws_alias = ws_alias.clone();
            let command_item = command.clone();
            let host_item = host.clone();
            let command_item_alias = command_alias.clone();
            menu.item(
                PopupMenuItem::new(t("保存为快捷命令", "Save as quick command"))
                    .icon(Icon::new(IconName::Terminal))
                    .on_click(move |_, window, cx| {
                        let _ = ws_command.update(cx, |ws, cx| {
                            ws.new_command_from_history(
                                command_item.clone(),
                                &host_item,
                                window,
                                cx,
                            )
                        });
                    }),
            )
            .item(
                PopupMenuItem::new(if alias_ok {
                    t("保存为别名", "Save as alias")
                } else {
                    t(
                        "保存为别名（多行命令不支持）",
                        "Save as alias (single line only)",
                    )
                })
                .icon(Icon::new(IconName::Zap))
                .disabled(!alias_ok)
                .on_click(move |_, window, cx| {
                    let _ = ws_alias.update(cx, |ws, cx| {
                        ws.new_alias_from_history(command_item_alias.clone(), window, cx)
                    });
                }),
            )
        })
        .into_any_element()
}

pub(super) struct HistoryPanel {
    search: Entity<InputState>,
    exclude: Entity<InputState>,
    settings: bool,
    result: ResultFilter,
    recent_days: i64,
    current_host: bool,
    starred: bool,
    view: HistoryView,
    limit: usize,
    expanded: Option<Uuid>,
    scroll: PanelScroll,
}

impl HistoryPanel {
    pub(super) fn new(window: &mut Window, cx: &mut Context<TerminalWorkspace>) -> Self {
        History::init(cx);
        cx.observe_global::<History>(|ws, cx| {
            if ws.drawer == Some(super::Drawer::History) {
                cx.notify();
            }
        })
        .detach();
        let search = cx.new(|cx| InputState::new(window, cx));
        let exclude = cx.new(|cx| InputState::new(window, cx));
        cx.subscribe(&search, |ws, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                ws.history.reset();
                cx.notify();
            }
        })
        .detach();
        cx.observe_global_in::<crate::i18n::Language>(window, |ws, window, cx| {
            ws.history.set_hints(window, cx);
        })
        .detach();
        let panel = Self {
            search,
            exclude,
            settings: false,
            result: Default::default(),
            recent_days: 0,
            current_host: false,
            starred: false,
            view: HistoryView::Detail,
            limit: 30,
            expanded: None,
            scroll: Default::default(),
        };
        panel.set_hints(window, cx);
        panel
    }

    fn reset(&mut self) {
        self.expanded = None;
        self.limit = 30;
        self.scroll.handle.set_offset(Default::default());
    }

    fn set_hints(&self, window: &mut Window, cx: &mut App) {
        self.search.update(cx, |field, cx| {
            field.set_placeholder(t("搜索命令或主机", "Search commands or hosts"), window, cx)
        });
        self.exclude.update(cx, |field, cx| {
            field.set_placeholder(
                t("排除关键词，用逗号分隔", "Excluded words, comma separated"),
                window,
                cx,
            )
        });
    }

    fn time_label(days: i64) -> &'static str {
        match days {
            1 => t("24 小时", "24 hours"),
            7 => t("7 天", "7 days"),
            30 => t("30 天", "30 days"),
            _ => t("全部时间", "All time"),
        }
    }
}

impl TerminalWorkspace {
    pub(super) fn focus_history_search(&self, window: &mut Window, cx: &mut Context<Self>) {
        cx.focus_view(&self.history.search, window);
    }

    pub(super) fn setup_history_integration(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(pane) = self.focused_pane_entity() else {
            return;
        };
        let view = pane.read(cx);
        if view.shell_os == "windows" || !view.history_at_prompt() {
            window.push_notification(
                warning_notification(
                    t(
                        "请先回到空闲的 Bash 或 Zsh 提示符。",
                        "Return to an idle Bash or Zsh prompt first.",
                    ),
                    cx,
                ),
                cx,
            );
            return;
        }
        let session = view.session_id.clone();
        let answer = window.prompt(
            PromptLevel::Warning,
            t(
                "在当前 Bash 或 Zsh 会话启用目录联动和命令分块？",
                "Enable folder tracking and command blocks for this Bash or Zsh session?",
            ),
            Some(INTEGRATION),
            &[t("取消", "Cancel"), t("仅本次会话", "This session")],
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            if answer.await.ok() == Some(1) {
                let _ = this.update_in(cx, |ws, window, cx| {
                    if ws.focused_pane_entity().as_ref() != Some(&pane)
                        || pane.read(cx).session_id != session
                        || !pane.read(cx).history_at_prompt()
                    {
                        window.push_notification(
                            warning_notification(
                                t(
                                    "终端状态已改变，未执行。",
                                    "Terminal changed. Nothing was run.",
                                ),
                                cx,
                            ),
                            cx,
                        );
                        return;
                    }
                    pane.update(cx, |view, cx| view.enable_shell_integration(cx));
                    ws.focus_active_terminal(window, cx);
                });
            }
        })
        .detach();
    }

    fn clear_history(&self, window: &mut Window, cx: &mut Context<Self>) {
        let answer = window.prompt(
            PromptLevel::Warning,
            t("清空所有窗口的命令历史？", "Clear history for all windows?"),
            Some(t(
                "同时删除收藏和输出预览。",
                "This also removes favorites and output previews.",
            )),
            &[t("取消", "Cancel"), t("清空", "Clear")],
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            if answer.await.ok() == Some(1) {
                let _ = this.update(cx, |ws, cx| {
                    cx.global_mut::<History>().clear();
                    ws.history.reset();
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn jump_to_command(&mut self, id: Uuid, window: &mut Window, cx: &mut Context<Self>) {
        let found = cx
            .global::<History>()
            .entries
            .iter()
            .find(|e| e.id == id)
            .and_then(|entry| {
                self.panes
                    .iter()
                    .find(|(_, p)| {
                        !entry.session.is_empty() && p.read(cx).session_id == entry.session
                    })
                    .map(|(pane_id, pane)| (pane_id.clone(), pane.clone(), entry.command.clone()))
            });
        if let Some((pane_id, pane, text)) = found
            && let Some(tab) = self
                .tabs
                .iter_mut()
                .find(|tab| tab.layout.pane_ids().contains(&pane_id))
        {
            tab.focused_pane_id = pane_id;
            let tab_id = tab.id.clone();
            self.select_tab(Some(tab_id), cx);
            self.focus_active_terminal(window, cx);
            cx.notify();
            if pane.update(cx, |view, cx| view.reveal_history(&text, window, cx)) {
                return;
            }
        }
        window.push_notification(
            warning_notification(
                t(
                    "原会话不在本窗口或命令已滚出缓冲区。",
                    "Session unavailable in this window or command no longer in scrollback.",
                ),
                cx,
            ),
            cx,
        );
    }

    pub(super) fn render_history_panel(
        &self,
        width: f32,
        animate_enter: bool,
        theme: &KunTheme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let state = &self.history;
        let log = cx.global::<History>();
        let enabled = log.enabled;
        let query = state.search.read(cx).value().trim().to_lowercase();
        let pane = self.focused_pane_entity();
        let host = pane.as_ref().map(|p| p.read(cx).connection_id.clone());
        let now = jiff::Timestamp::now().as_second();
        let matches: Vec<_> = log
            .entries
            .iter()
            .filter(|e| {
                (!state.current_host || host.as_ref() == Some(&e.connection))
                    && (!state.starred || e.starred)
                    && (state.recent_days == 0
                        || now.saturating_sub(e.started) < state.recent_days * 86400)
                    && state.result.matches(e.exit)
                    && (query.is_empty()
                        || e.host.to_lowercase().contains(&query)
                        || e.command.to_lowercase().contains(&query))
            })
            .collect();
        let frequency = state.view == HistoryView::Frequency;
        let stats = if frequency {
            aggregate_history(matches.iter().copied())
        } else {
            Vec::new()
        };
        let row_count = if frequency {
            stats.len()
        } else {
            matches.len()
        };
        let has_more = row_count > state.limit;
        let header_title = if frequency {
            frequency_title(stats.len(), matches.len())
        } else {
            format!("{} · {}", title(), matches.len())
        };
        let result = state.result;
        let days = state.recent_days;
        let ws = cx.weak_entity();
        let status_filter = micro_button("history-result", result.label())
            .dropdown_caret(true)
            .dropdown_menu(move |menu, _, _| {
                [
                    ResultFilter::All,
                    ResultFilter::Success,
                    ResultFilter::Failed,
                    ResultFilter::Unknown,
                ]
                .into_iter()
                .fold(menu, |menu, value| {
                    let ws = ws.clone();
                    menu.item(
                        PopupMenuItem::new(value.label())
                            .checked(value == result)
                            .on_click(move |_, _, cx| {
                                let _ = ws.update(cx, |ws, cx| {
                                    ws.history.result = value;
                                    ws.history.reset();
                                    cx.notify();
                                });
                            }),
                    )
                })
            });
        let ws = cx.weak_entity();
        let time_filter = micro_button("history-time", HistoryPanel::time_label(days))
            .dropdown_caret(true)
            .dropdown_menu(move |menu, _, _| {
                [0, 1, 7, 30].into_iter().fold(menu, |menu, d| {
                    let ws = ws.clone();
                    menu.item(
                        PopupMenuItem::new(HistoryPanel::time_label(d))
                            .checked(d == days)
                            .on_click(move |_, _, cx| {
                                let _ = ws.update(cx, |ws, cx| {
                                    ws.history.recent_days = d;
                                    ws.history.reset();
                                    cx.notify();
                                });
                            }),
                    )
                })
            });

        let record_label = if enabled {
            t("记录中", "Recording")
        } else {
            t("开启记录", "Enable")
        };
        let header = div()
            .h(px(44.))
            .flex_shrink_0()
            .flex()
            .items_center()
            .gap(px(6.))
            .px(px(12.))
            .border_b_1()
            .border_color(theme.line_soft)
            .child(
                Icon::new(IconName::ClockArrowLeft)
                    .size(px(15.))
                    .text_color(theme.accent_text()),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(header_title),
            )
            .child(
                toggle_button("history-enabled", record_label, enabled, theme)
                    .disabled(log.read_only)
                    .on_click(cx.listener(move |_, _, _, cx| {
                        let history = cx.global_mut::<History>();
                        history.configure(!enabled, history.exclude.clone());
                    })),
            )
            .child(
                icon_button(
                    "history-settings",
                    IconName::Settings2,
                    t("记录设置", "History options"),
                )
                .on_click(cx.listener(|ws, _, window, cx| {
                    ws.history.settings = !ws.history.settings;
                    if ws.history.settings {
                        let exclude = cx.global::<History>().exclude.clone();
                        ws.history
                            .exclude
                            .update(cx, |input, cx| input.set_value(exclude, window, cx));
                    }
                    cx.notify();
                })),
            )
            .child(
                icon_button("history-close", IconName::X, t("关闭", "Close"))
                    .on_click(cx.listener(|ws, _, window, cx| ws.set_drawer(None, window, cx))),
            );

        let star_icon = if state.starred {
            IconName::StarFill
        } else {
            IconName::Star
        };
        let filters = div()
            .p(px(10.))
            .flex()
            .flex_shrink_0()
            .flex_col()
            .gap(px(7.))
            .child(
                Input::new(&state.search).small().prefix(
                    Icon::new(IconName::Search)
                        .size(px(14.))
                        .text_color(theme.secondary_text()),
                ),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(5.))
                    .items_center()
                    .child(status_filter)
                    .child(time_filter)
                    .child(
                        toggle_button(
                            "history-host",
                            t("当前主机", "Current host"),
                            state.current_host,
                            theme,
                        )
                        .on_click(cx.listener(|ws, _, _, cx| {
                            ws.history.current_host = !ws.history.current_host;
                            ws.history.reset();
                            cx.notify();
                        })),
                    )
                    .child(
                        toggle_button(
                            "history-frequency",
                            t("高频统计", "Frequency"),
                            frequency,
                            theme,
                        )
                        .on_click(cx.listener(|ws, _, _, cx| {
                            ws.history.view = if ws.history.view == HistoryView::Frequency {
                                HistoryView::Detail
                            } else {
                                HistoryView::Frequency
                            };
                            ws.history.reset();
                            cx.notify();
                        })),
                    )
                    .child(
                        small_icon_button(
                            "history-starred",
                            star_icon,
                            t("仅收藏", "Favorites only"),
                        )
                        .on_click(cx.listener(|ws, _, _, cx| {
                            ws.history.starred = !ws.history.starred;
                            ws.history.reset();
                            cx.notify();
                        })),
                    ),
            );
        let active = pane
            .as_ref()
            .and_then(|pane| pane.read(cx).running_history_command(log));
        let empty = if !enabled {
            t(
                "记录已关闭。开启后在所有窗口加密保存最近 500 条命令。以空格开头可跳过记录。",
                "Recording is off. Enable to encrypt up to 500 commands across windows. Start with a space to skip a command.",
            )
        } else if log.entries.is_empty() {
            t(
                "请在终端执行命令。设置中可启用 Bash / Zsh 分块以获取退出码。",
                "Run a command. Enable Bash / Zsh integration in options for exit codes.",
            )
        } else {
            t("没有匹配的命令", "No matching commands")
        };
        let mut list_rows: Vec<AnyElement> = Vec::new();
        if frequency && enabled && !matches.is_empty() {
            let host = matches.first().map(|entry| entry.host.as_str());
            list_rows.push(
                div()
                    .px(px(2.0))
                    .pt(px(1.0))
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(5.0))
                    .text_size(px(10.0))
                    .text_color(theme.secondary_text())
                    .child(
                        Icon::new(IconName::ChartBar)
                            .size(px(11.0))
                            .text_color(theme.muted_strong),
                    )
                    .child(frequency_scope_text(state.current_host, host))
                    .into_any_element(),
            );
        }
        if frequency {
            list_rows.extend(
                stats
                    .iter()
                    .take(state.limit)
                    .enumerate()
                    .map(|(index, stat)| {
                        self.render_history_stat(index + 1, stat, state.current_host, theme, cx)
                    }),
            );
        } else {
            list_rows.extend(
                matches
                    .iter()
                    .take(state.limit)
                    .map(|entry| self.render_history_block(entry, theme, cx)),
            );
        }
        let rows = div()
            .px(px(10.))
            .pb(px(12.))
            .flex()
            .flex_col()
            .gap(px(7.))
            .when_some(active, |el, command| {
                el.child(
                    div()
                        .p(px(8.))
                        .rounded(px(7.))
                        .bg(theme.primary_soft)
                        .text_color(theme.accent_text())
                        .truncate()
                        .child(format!("{} · {command}", t("正在执行", "Running"))),
                )
            })
            .when(!enabled || matches.is_empty(), |el| {
                el.child(
                    div()
                        .p(px(10.))
                        .rounded(px(7.))
                        .bg(theme.canvas)
                        .text_color(theme.secondary_text())
                        .child(empty),
                )
            })
            .children(list_rows)
            .when(has_more, |el| {
                el.child(
                    compact_button("history-more", t("显示更多", "Show more")).on_click(
                        cx.listener(|ws, _, _, cx| {
                            ws.history.limit += 30;
                            cx.notify();
                        }),
                    ),
                )
            });
        let panel = div()
            .id("history-panel").w(px(width)).h_full().min_h_0().flex_shrink_0().flex().flex_col()
            .bg(theme.surface).text_color(theme.text).text_xs()
            .child(header)
            .when(log.failed, |el|el.child(div().px(px(12.)).py(px(6.)).text_color(theme.error_text())
                .child(t("命令历史读写失败，请检查配置目录及加密密钥。","History file unavailable. Check the config directory and encryption key."))))
            .when(state.settings, |el|el.child(self.render_history_settings(theme,pane.is_some(),cx)))
            .child(filters)
            .child(state.scroll.viewport("history-list",rows));
        if animate_enter { enter_panel(panel, "history-enter", cx) } else { panel.into_any_element() }
    }

    fn render_history_settings(
        &self,
        theme: &KunTheme,
        has_pane: bool,
        cx: &Context<Self>,
    ) -> AnyElement {
        let apply = micro_button("history-apply", t("应用", "Apply")).on_click(cx.listener(
            |ws, _, _, cx| {
                let value = ws.history.exclude.read(cx).value().to_string();
                let history = cx.global_mut::<History>();
                history.configure(history.enabled, value);
                ws.history.settings = false;
                cx.notify();
            },
        ));
        let integrate = micro_button(
            "history-integrate",
            t("启用 Bash / Zsh 分块", "Bash / Zsh integration"),
        )
        .disabled(!has_pane)
        .on_click(cx.listener(|ws, _, window, cx| ws.setup_history_integration(window, cx)));
        let clear = micro_button("history-clear", t("清空历史", "Clear history"))
            .danger()
            .disabled(cx.global::<History>().entries.is_empty())
            .on_click(cx.listener(|ws, _, window, cx| ws.clear_history(window, cx)));
        let privacy = t(
            "最多加密保存 500 条。输出仅在内存中预览，敏感内容可能无法全部识别。",
            "Up to 500 encrypted commands. Output stays in memory. Filters can miss secrets.",
        );
        div()
            .px(px(12.))
            .pt(px(10.))
            .flex()
            .flex_col()
            .gap(px(6.))
            .flex_shrink_0()
            .child(div().text_color(theme.secondary_text()).child(privacy))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(5.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(Input::new(&self.history.exclude).small()),
                    )
                    .child(apply),
            )
            .child(div().flex().justify_between().child(integrate).child(clear))
            .into_any_element()
    }

    fn render_history_stat(
        &self,
        rank: usize,
        stat: &CommandStat,
        current_host: bool,
        theme: &KunTheme,
        cx: &Context<Self>,
    ) -> AnyElement {
        let key = |kind: &str| SharedString::from(format!("history-stat-{rank}-{kind}"));
        let fill = stat.command.clone();
        let can_fill = !stat.command.chars().any(char::is_control)
            && self.focused_pane_entity().is_some();
        let can_view = !stat.command.chars().any(char::is_control);
        let view_command = stat.command.clone();
        let stamp = stamp_text(stat.last_started);
        let host_label = stat_hosts_label(stat, current_host);
        div()
            .id(key("card"))
            .p(px(9.))
            .rounded(px(7.))
            .bg(theme.canvas)
            .border_1()
            .border_color(theme.line_soft)
            .flex()
            .flex_col()
            .gap(px(5.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(
                        div()
                            .font_family("monospace")
                            .text_size(px(10.))
                            .text_color(theme.muted_strong)
                            .child(format!("#{rank}")),
                    )
                    .child(
                        div()
                            .px(px(5.))
                            .py(px(1.))
                            .rounded(px(4.))
                            .bg(theme.primary_soft)
                            .text_size(px(11.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.accent_text())
                            .child(format!("×{}", stat.count)),
                    )
                    .child(div().flex_1())
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(theme.secondary_text())
                            .child(stamp),
                    ),
            )
            .child(
                div()
                    .font_family("monospace")
                    .text_size(px(12.))
                    .truncate()
                    .child(stat.command.clone()),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(3.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(10.))
                            .text_color(theme.secondary_text())
                            .child(host_label),
                    )
                    .child(
                        micro_button(key("insert"), t("填入终端", "Insert"))
                            .disabled(!can_fill)
                            .on_click(cx.listener(move |ws, _, window, cx| {
                                if let Some(pane) = ws.focused_pane_entity() {
                                    if pane.update(cx, |view, cx| view.insert_history(&fill, cx)) {
                                        ws.focus_active_terminal(window, cx);
                                    } else {
                                        window.push_notification(
                                            warning_notification(
                                                t(
                                                    "请先回到空白的 Shell 提示符。",
                                                    "Return to an empty shell prompt first.",
                                                ),
                                                cx,
                                            ),
                                            cx,
                                        );
                                    }
                                }
                            })),
                    )
                    .child(history_convert_button(
                        key("convert"),
                        stat.command.clone(),
                        stat.hosts.first().cloned().unwrap_or_default(),
                        cx,
                    ))
                    .when(can_view, |el| {
                        el.child(
                            micro_button(key("records"), t("查看记录", "Records")).on_click(
                                cx.listener(move |ws, _, window, cx| {
                                    ws.history.view = HistoryView::Detail;
                                    ws.history.expanded = None;
                                    ws.history.search.update(cx, |input, cx| {
                                        input.set_value(view_command.clone(), window, cx);
                                    });
                                    ws.history.reset();
                                    cx.notify();
                                }),
                            ),
                        )
                    }),
            )
            .into_any_element()
    }

    fn render_history_block(
        &self,
        entry: &Block,
        theme: &KunTheme,
        cx: &Context<Self>,
    ) -> AnyElement {
        let id = entry.id;
        let expanded = self.history.expanded == Some(id);
        let stamp = stamp_text(entry.started);
        let (badge, color) = match entry.exit {
            Some(0) => (t("成功 · 0", "OK · 0").to_owned(), theme.accent_text()),
            Some(code) => (format!("{} {code}", t("退出", "Exit")), theme.error_text()),
            None => (t("未知", "Unknown").to_owned(), theme.secondary_text()),
        };
        let elapsed = if entry.elapsed_ms < 1000 {
            format!("{} ms", entry.elapsed_ms)
        } else {
            format!("{:.1} s", entry.elapsed_ms as f64 / 1000.)
        };
        let key = |kind: &str| SharedString::from(format!("history-{kind}-{id}"));
        let copy = entry.command.clone();
        let fill = entry.command.clone();
        let can_fill =
            !entry.command.chars().any(char::is_control) && self.focused_pane_entity().is_some();
        let block = div()
            .p(px(9.))
            .rounded(px(7.))
            .bg(theme.canvas)
            .border_1()
            .border_color(if expanded {
                theme.primary
            } else {
                theme.line_soft
            })
            .flex()
            .flex_col()
            .gap(px(5.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(7.))
                    .text_size(px(11.))
                    .text_color(theme.secondary_text())
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(theme.accent_text())
                            .child(entry.host.clone()),
                    )
                    .child(stamp)
                    .child(elapsed)
                    .child(div().text_color(color).child(badge)),
            )
            .child(
                div()
                    .font_family("monospace")
                    .text_size(px(12.))
                    .when(!expanded, |el| el.truncate())
                    .child(entry.command.clone()),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(3.))
                    .child(
                        micro_button(
                            key("expand"),
                            if expanded {
                                t("收起", "Collapse")
                            } else {
                                t("详情", "Details")
                            },
                        )
                        .on_click(cx.listener(move |ws, _, _, cx| {
                            ws.history.expanded = if expanded {
                                ws.history.scroll.restore();
                                None
                            } else {
                                ws.history.scroll.request(id.to_string());
                                Some(id)
                            };
                            cx.notify();
                        })),
                    )
                    .child(
                        micro_button(key("insert"), t("填入终端", "Insert"))
                            .disabled(!can_fill)
                            .on_click(cx.listener(move |ws, _, window, cx| {
                                if let Some(pane) = ws.focused_pane_entity() {
                                    if pane.update(cx, |view, cx| view.insert_history(&fill, cx)) {
                                        ws.focus_active_terminal(window, cx);
                                    } else {
                                        window.push_notification(
                                            warning_notification(
                                                t(
                                                    "请先回到空白的 Shell 提示符。",
                                                    "Return to an empty shell prompt first.",
                                                ),
                                                cx,
                                            ),
                                            cx,
                                        );
                                    }
                                }
                            })),
                    )
                    .child(history_convert_button(
                        key("convert"),
                        entry.command.clone(),
                        entry.host.clone(),
                        cx,
                    ))
                    .child(div().flex_1())
                    .child(
                        small_icon_button(
                            key("star"),
                            if entry.starred {
                                IconName::StarFill
                            } else {
                                IconName::Star
                            },
                            t("收藏或取消收藏", "Toggle favorite"),
                        )
                        .on_click(
                            cx.listener(move |_, _, _, cx| cx.global_mut::<History>().star(id)),
                        ),
                    )
                    .child(
                        small_icon_button(
                            key("copy"),
                            IconName::Copy,
                            t("复制命令", "Copy command"),
                        )
                        .on_click(move |_, window, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(copy.clone()));
                            window.push_notification(
                                notice_notification(t("命令已复制", "Command copied"), cx),
                                cx,
                            );
                        }),
                    )
                    .child(
                        small_icon_button(
                            key("delete"),
                            IconName::Trash,
                            t("移除这条记录", "Delete this entry"),
                        )
                        .on_click(
                            cx.listener(move |_, _, _, cx| cx.global_mut::<History>().remove(id)),
                        ),
                    ),
            )
            .when(expanded, |el| {
                el.child(
                    div()
                        .flex()
                        .justify_between()
                        .items_center()
                        .child(
                            div()
                                .text_color(theme.secondary_text())
                                .child(t("输出预览", "Output preview")),
                        )
                        .child(
                            micro_button(key("jump"), t("在原终端查找", "Find in source"))
                                .disabled(entry.session.is_empty() || entry.command.contains('\n'))
                                .on_click(cx.listener(move |ws, _, window, cx| {
                                    ws.jump_to_command(id, window, cx)
                                })),
                        ),
                )
                .child(
                    div()
                        .id(key("output"))
                        .p(px(7.))
                        .max_h(px(152.))
                        .rounded(px(5.))
                        .bg(theme.surface)
                        .overflow_y_scroll()
                        .text_size(px(11.))
                        .font_family("monospace")
                        .child(match entry.output.as_deref() {
                            Some("") => t("无输出", "No output").to_owned(),
                            Some(text) => text.to_owned(),
                            None => t(
                                "无预览，输出未保存或已过滤。",
                                "Preview unavailable or filtered.",
                            )
                            .to_owned(),
                        }),
                )
            });
        self.history.scroll.reveal(&id.to_string(), block)
    }
}

#[cfg(test)]
mod tests;
