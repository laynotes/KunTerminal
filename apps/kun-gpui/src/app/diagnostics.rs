mod call_logs;

use gpui_kit::assets::IconName;
use gpui_kit::component::Icon;
use gpui_kit::component::Sizable;
use gpui_kit::component::button::ButtonVariants;
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::{
    AnyElement, AppContext, ClipboardItem, Context, FontWeight, Hsla, SharedString, WeakEntity,
    Window, div, prelude::*, px,
};
use kun_core::call_logs::CallLogKind;

use super::{KunTerminalApp, MainTab, SettingsTab};
use crate::diagnostics::{self, Event, Level};
use crate::feedback::Timed;
use crate::i18n::tr;
use crate::theme::KunTheme;
use crate::views::controls::{compact_button, icon_tile, toggle_button};

/// Rows rendered at once; the exported report keeps every matching event.
const SHOWN_LIMIT: usize = 50;

#[derive(Clone, Copy)]
struct Notice {
    text: &'static str,
    error: bool,
}

struct Tone {
    dot: Hsla,
    text: Hsla,
    weight: FontWeight,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum DiagnosticsTab {
    #[default]
    Events,
    AiLogs,
    McpLogs,
}

impl DiagnosticsTab {
    pub(super) fn call_log_kind(self) -> Option<CallLogKind> {
        match self {
            Self::Events => None,
            Self::AiLogs => Some(CallLogKind::Ai),
            Self::McpLogs => Some(CallLogKind::Mcp),
        }
    }
}

pub(crate) struct Center {
    pub(crate) tab: DiagnosticsTab,
    call_logs: call_logs::CallLogsUi,
    events: Vec<Event>,
    service: bool,
    connections: usize,
    tabs: usize,
    crash_only: bool,
    confirm_clear: bool,
    notice: Option<Timed<Notice>>,
    pending: Option<gpui_kit::Task<()>>,
}

impl Center {
    pub(crate) fn new(
        settings: &kun_proto::Settings,
        window: &mut Window,
        cx: &mut Context<KunTerminalApp>,
    ) -> Self {
        cx.observe_window_activation(window, |app, window, cx| {
            if window.is_window_active()
                && app.current_tab == MainTab::Settings
                && app.settings_tab == SettingsTab::Diagnostics
            {
                app.refresh_call_logs(cx);
            }
        })
        .detach();
        Self {
            tab: DiagnosticsTab::default(),
            call_logs: call_logs::CallLogsUi::new(settings.call_log_retention, window, cx),
            events: Vec::new(),
            service: false,
            connections: 0,
            tabs: 0,
            crash_only: false,
            confirm_clear: false,
            notice: None,
            pending: None,
        }
    }
}

impl KunTerminalApp {
    pub(crate) fn open_diagnostics_tab(
        &mut self,
        tab: DiagnosticsTab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.current_tab = MainTab::Settings;
        self.settings_tab = SettingsTab::Diagnostics;
        self.preferences.diagnostics.tab = tab;
        self.preferences
            .diagnostics
            .call_logs
            .on_tab_changed(tab, window, cx);
        self.refresh_diagnostics(cx);
        cx.notify();
    }

    pub(crate) fn refresh_diagnostics(&mut self, cx: &mut Context<Self>) {
        let directory = self.config_store.config_dir().to_owned();
        let center = &mut self.preferences.diagnostics;
        center.service = self.backend.is_daemon();
        center.connections = self.config_info.state.connections.len();
        center.tabs = self.terminal_workspace.read(cx).tab_count();
        center.confirm_clear = false;
        center.notice = None;
        let read = cx.background_spawn(async move { diagnostics::load(&directory) });
        center.pending = Some(cx.spawn(async move |this, cx| {
            let result = read.await;
            let _ = this.update(cx, |app, cx| {
                let center = &mut app.preferences.diagnostics;
                match result {
                    Ok(events) => center.events = events,
                    Err(_) => center.show_error("读取诊断日志失败", cx),
                }
                center.pending = None;
                cx.notify();
            });
        }));
        self.refresh_call_logs(cx);
        cx.notify();
    }

    fn export_diagnostics(&self, cx: &mut Context<Self>) {
        let report = self.preferences.diagnostics.report();
        let name = format!(
            "KunTerminal-{}.txt",
            jiff::ZonedDateTime::now().strftime("%Y%m%d-%H%M%S")
        );
        let selection = cx.prompt_for_new_path(&kun_core::sftp::local_home(), Some(&name));
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(path))) = selection.await else {
                return;
            };
            let result = cx
                .background_executor()
                .spawn(async move { std::fs::write(path, report) })
                .await;
            let _ = this.update(cx, |app, cx| {
                let center = &mut app.preferences.diagnostics;
                match result {
                    Ok(()) => center.show_notice("诊断报告已导出", cx),
                    Err(_) => center.show_error("诊断报告导出失败", cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn clear_diagnostics(&mut self, cx: &mut Context<Self>) {
        let center = &mut self.preferences.diagnostics;
        if !center.confirm_clear {
            center.confirm_clear = true;
        } else {
            center.pending = None;
            center.confirm_clear = false;
            if diagnostics::clear(self.config_store.config_dir()).is_ok() {
                center.events.clear();
                center.show_notice("诊断日志已清空", cx);
            } else {
                center.show_error("清空诊断日志失败", cx);
            }
        }
        cx.notify();
    }
}

fn tone(level: Level, theme: &KunTheme) -> Tone {
    match level {
        Level::Routine => Tone {
            dot: theme.muted,
            text: theme.secondary_text(),
            weight: FontWeight::MEDIUM,
        },
        Level::Notice => Tone {
            dot: theme.accent_text(),
            text: theme.accent_text(),
            weight: FontWeight::MEDIUM,
        },
        Level::Warning => Tone {
            dot: theme.warning,
            text: theme.warning_text(),
            weight: FontWeight::MEDIUM,
        },
        Level::Critical => Tone {
            dot: theme.danger,
            text: theme.error_text(),
            weight: FontWeight::SEMIBOLD,
        },
    }
}

fn anomaly_hint(count: usize) -> String {
    if count == 0 {
        tr("无异常记录").to_owned()
    } else if crate::i18n::english() {
        format!(
            "{count} {}",
            if count == 1 { "anomaly" } else { "anomalies" }
        )
    } else {
        format!("含 {count} 条异常")
    }
}

impl Center {
    fn show_notice(&mut self, message: &'static str, cx: &mut Context<KunTerminalApp>) {
        self.set_notice(message, false, cx);
    }

    fn show_error(&mut self, message: &'static str, cx: &mut Context<KunTerminalApp>) {
        self.set_notice(message, true, cx);
    }

    fn set_notice(&mut self, text: &'static str, error: bool, cx: &mut Context<KunTerminalApp>) {
        self.notice = Some(Timed::new(Notice { text, error }, cx, |app| {
            app.preferences.diagnostics.notice = None;
        }));
    }

    fn summary(&self) -> String {
        format!(
            "KunTerminal {} · {} {} · {}\n{} {} · {} {}",
            env!("CARGO_PKG_VERSION"),
            std::env::consts::OS,
            std::env::consts::ARCH,
            tr(if self.service {
                "后台会话常驻"
            } else {
                "进程内会话"
            }),
            tr("连接数"),
            self.connections,
            tr("终端标签"),
            self.tabs
        )
    }

    fn visible(&self) -> impl Iterator<Item = &Event> {
        self.events
            .iter()
            .filter(|e| !self.crash_only || e.kind.crash())
    }

    fn report(&self) -> String {
        use std::fmt::Write;
        let mut text = self.summary();
        text.push_str("\n\n");
        for e in self.visible() {
            let _ = writeln!(
                text,
                "{}  [{}] {}{}",
                e.time(),
                if e.daemon { "daemon" } else { "desktop" },
                tr(e.kind.label()),
                e.location()
            );
        }
        text
    }

    pub(crate) fn render(
        &self,
        theme: &KunTheme,
        policy: kun_proto::CallLogRetentionSettings,
        app: WeakEntity<KunTerminalApp>,
        window: &Window,
    ) -> AnyElement {
        let header = div()
            .flex_shrink_0()
            .flex()
            .flex_wrap()
            .items_start()
            .justify_between()
            .gap(px(10.))
            .child(
                div()
                    .flex_1()
                    .min_w(px(260.))
                    .flex()
                    .items_start()
                    .gap(px(10.))
                    .child(icon_tile(theme, IconName::Activity))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(3.))
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.text)
                                    .child(tr("诊断中心")),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme.secondary_text())
                                    .child(tr(
                                        "本地记录崩溃与连接事件，以及分开落盘的 AI 运维日志（logs/ai/）与 MCP 调用日志（logs/mcp/）。",
                                    )),
                            ),
                    ),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .px(px(8.))
                    .py(px(4.))
                    .rounded(px(5.))
                    .border_1()
                    .border_color(theme.line_soft)
                    .bg(theme.canvas)
                    .font_family("monospace")
                    .text_size(px(11.))
                    .text_color(theme.secondary_text())
                    .child(format!(
                        "KunTerminal {} · {} {}",
                        env!("CARGO_PKG_VERSION"),
                        std::env::consts::OS,
                        std::env::consts::ARCH
                    )),
            );

        let sub_tab = |id: &'static str,
                       tab: DiagnosticsTab,
                       label: &'static str,
                       icon: IconName,
                       count: usize| {
            let selected = self.tab == tab;
            let app = app.clone();
            let hover_text = theme.text;
            gpui_kit::base::Button::new(id)
                .role(gpui_kit::Role::Tab)
                .selected(selected)
                .accessibility_label(tr(label))
                .h_full()
                .px(px(2.))
                .flex()
                .items_center()
                .gap(px(6.))
                .border_b_2()
                .border_color(if selected {
                    theme.primary
                } else {
                    gpui_kit::transparent_black()
                })
                .text_xs()
                .font_weight(if selected {
                    FontWeight::SEMIBOLD
                } else {
                    FontWeight::MEDIUM
                })
                .text_color(if selected {
                    theme.accent_text()
                } else {
                    theme.secondary_text()
                })
                .cursor_pointer()
                .hover(move |s| s.text_color(hover_text))
                .child(Icon::new(icon).size(px(13.)))
                .child(tr(label))
                .child(
                    div()
                        .px(px(5.))
                        .py(px(1.))
                        .rounded(px(99.))
                        .bg(if selected {
                            theme.primary_soft
                        } else {
                            theme.canvas
                        })
                        .text_size(px(10.5))
                        .text_color(if selected {
                            theme.accent_text()
                        } else {
                            theme.secondary_text()
                        })
                        .child(count.to_string()),
                )
                .on_click(move |_, window, cx| {
                    let _ = app.update(cx, |app, cx| {
                        app.preferences.diagnostics.tab = tab;
                        app.preferences
                            .diagnostics
                            .call_logs
                            .on_tab_changed(tab, window, cx);
                        if tab != DiagnosticsTab::Events {
                            app.refresh_call_logs(cx);
                        }
                        cx.notify();
                    });
                })
        };

        let policy_toggle_app = app.clone();
        let tab_bar = div()
            .id("diagnostics-tabs")
            .role(gpui_kit::Role::TabList)
            .flex_shrink_0()
            .w_full()
            .h(px(36.))
            .border_b_1()
            .border_color(theme.line_soft)
            .flex()
            .items_center()
            .justify_between()
            .gap(px(12.))
            .child(
                div()
                    .h_full()
                    .flex()
                    .items_center()
                    .gap(px(18.))
                    .child(sub_tab(
                        "diagnostics-tab-events",
                        DiagnosticsTab::Events,
                        "崩溃与连接",
                        IconName::ShieldAlert,
                        self.events.len(),
                    ))
                    .child(sub_tab(
                        "diagnostics-tab-ai",
                        DiagnosticsTab::AiLogs,
                        "AI 运维日志",
                        IconName::Bot,
                        self.call_logs.count(CallLogKind::Ai),
                    ))
                    .child(sub_tab(
                        "diagnostics-tab-mcp",
                        DiagnosticsTab::McpLogs,
                        "MCP 调用日志",
                        IconName::Link,
                        self.call_logs.count(CallLogKind::Mcp),
                    )),
            )
            .when(self.tab != DiagnosticsTab::Events, |el| {
                let policy_text = if crate::i18n::english() {
                    format!(
                        "Keep {}d · {} MB/file",
                        policy.retention_days, policy.max_file_mb
                    )
                } else {
                    format!(
                        "保留 {} 天 · 单文件 {} MB",
                        policy.retention_days, policy.max_file_mb
                    )
                };
                el.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(
                            div()
                                .text_size(px(11.))
                                .text_color(theme.secondary_text())
                                .child(policy_text),
                        )
                        .child(
                            compact_button("call-log-policy-toggle", tr("保留策略"))
                                .icon(IconName::SlidersHorizontal)
                                .when(self.call_logs.editing_policy, |b| b.primary())
                                .on_click(move |_, window, cx| {
                                    let _ = policy_toggle_app.update(cx, |app, cx| {
                                        let open =
                                            !app.preferences.diagnostics.call_logs.editing_policy;
                                        let saved =
                                            app.config_info.state.settings.call_log_retention;
                                        app.preferences
                                            .diagnostics
                                            .call_logs
                                            .show_policy_form(open, saved, window, cx);
                                        cx.notify();
                                    });
                                }),
                        ),
                )
            });

        let mut panel = div()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(12.))
            .p(px(16.))
            .rounded(px(8.))
            .border_1()
            .border_color(theme.line)
            .bg(theme.surface)
            .text_xs()
            .child(header)
            .child(tab_bar);

        if let Some(kind) = self.tab.call_log_kind() {
            if self.call_logs.editing_policy {
                panel = panel.child(call_logs::render_policy_form(&self.call_logs, theme, app.clone()));
            }
            panel = panel.child(call_logs::render(&self.call_logs, kind, theme, app, window));
            return panel.into_any_element();
        }

        // Only the event rows scroll; keep the panel header, stats and tools fixed.
        let list_max_h = (window.viewport_size().height - px(430.)).clamp(px(160.), px(560.));
        let refresh = app.clone();
        let copy = app.clone();
        let export = app.clone();
        let clear = app.clone();
        let cancel = app.clone();

        let total = self.events.len();
        let crash_count = self.events.iter().filter(|e| e.kind.crash()).count();
        let visible: Vec<&Event> = self.visible().collect();
        let truncated = visible.len() > SHOWN_LIMIT;
        let shown: Vec<&Event> = visible.iter().take(SHOWN_LIMIT).copied().collect();
        let notice = self.notice.as_deref().copied();

        let stat = |label: &'static str, value: String, extra: Option<String>, dot: bool| {
            div()
                .flex_1()
                .min_w(px(132.))
                .px(px(10.))
                .py(px(8.))
                .rounded(px(6.))
                .border_1()
                .border_color(theme.line_soft)
                .bg(theme.canvas)
                .flex()
                .flex_col()
                .gap(px(3.))
                .child(
                    div()
                        .text_size(px(11.))
                        .text_color(theme.secondary_text())
                        .child(tr(label)),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(5.))
                        .when(dot, |el| {
                            el.child(div().size(px(6.)).rounded_full().bg(theme.accent_text()))
                        })
                        .child(
                            div()
                                .text_sm()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.text)
                                .child(value),
                        )
                        .when_some(extra, |el, extra| {
                            el.child(
                                div()
                                    .text_size(px(11.))
                                    .text_color(theme.secondary_text())
                                    .child(extra),
                            )
                        }),
                )
        };
        let stats = div()
            .flex()
            .flex_wrap()
            .gap(px(8.))
            .child(stat(
                "运行模式",
                tr(if self.service {
                    "后台会话常驻"
                } else {
                    "进程内会话"
                })
                .to_owned(),
                None,
                true,
            ))
            .child(stat("连接数", self.connections.to_string(), None, false))
            .child(stat("终端标签", self.tabs.to_string(), None, false))
            .child(stat(
                "已记录事件",
                total.to_string(),
                Some(anomaly_hint(crash_count)),
                false,
            ));

        let tools = div()
            .flex()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap(px(8.))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(6.))
                    .child(
                        compact_button("diagnostic-refresh", tr("刷新"))
                            .icon(IconName::RefreshCw)
                            .on_click(move |_, _, cx| {
                                let _ = refresh.update(cx, |app, cx| app.refresh_diagnostics(cx));
                            }),
                    )
                    .child(
                        compact_button("diagnostic-copy", tr("复制报告"))
                            .icon(IconName::Copy)
                            .on_click(move |_, _, cx| {
                                let _ = copy.update(cx, |app, cx| {
                                    let state = &mut app.preferences.diagnostics;
                                    cx.write_to_clipboard(ClipboardItem::new_string(
                                        state.report(),
                                    ));
                                    state.show_notice("诊断报告已复制", cx);
                                    cx.notify();
                                });
                            }),
                    )
                    .child(
                        compact_button("diagnostic-export", tr("导出报告"))
                            .icon(IconName::Download)
                            .primary()
                            .on_click(move |_, _, cx| {
                                let _ = export.update(cx, |app, cx| app.export_diagnostics(cx));
                            }),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(6.))
                    .when(self.confirm_clear, |row| {
                        row.child(
                            compact_button("diagnostic-cancel", tr("取消"))
                                .ghost()
                                .on_click(move |_, _, cx| {
                                    let _ = cancel.update(cx, |app, cx| {
                                        app.preferences.diagnostics.confirm_clear = false;
                                        cx.notify();
                                    });
                                }),
                        )
                    })
                    .when(!self.events.is_empty(), |row| {
                        row.child(
                            compact_button(
                                "diagnostic-clear",
                                tr(if self.confirm_clear {
                                    "确认清空全部日志"
                                } else {
                                    "清空日志"
                                }),
                            )
                            .icon(IconName::Trash)
                            .when(self.confirm_clear, |b| b.danger())
                            .when(!self.confirm_clear, |b| {
                                b.ghost().tint(theme.danger_soft, theme.error_text())
                            })
                            .on_click(move |_, _, cx| {
                                let _ = clear.update(cx, |app, cx| app.clear_diagnostics(cx));
                            }),
                        )
                    }),
            );

        let filter_chip = |id: &'static str, label: &'static str, flag: bool, count: usize| {
            let app = app.clone();
            let selected = self.crash_only == flag;
            toggle_button(id, tr(label), selected, theme)
                .child(
                    div()
                        .px(px(5.))
                        .py(px(1.))
                        .rounded(px(4.))
                        .bg(if selected {
                            theme.surface
                        } else {
                            theme.canvas
                        })
                        .text_size(px(10.))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.secondary_text())
                        .child(count.to_string()),
                )
                .on_click(move |_, _, cx| {
                    let _ = app.update(cx, |app, cx| {
                        let center = &mut app.preferences.diagnostics;
                        center.crash_only = flag;
                        center.confirm_clear = false;
                        center.notice = None;
                        cx.notify();
                    });
                })
        };

        let notice_view = notice.map(|notice| {
            let color = if notice.error {
                theme.error_text()
            } else {
                theme.secondary_text()
            };
            div()
                .flex()
                .items_center()
                .gap(px(5.))
                .child(
                    Icon::new(if notice.error {
                        IconName::CircleAlert
                    } else {
                        IconName::CircleCheck
                    })
                    .size(px(13.))
                    .text_color(if notice.error {
                        theme.error_text()
                    } else {
                        theme.accent_text()
                    }),
                )
                .child(div().text_xs().text_color(color).child(tr(notice.text)))
        });
        let filters = div()
            .flex()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap(px(8.))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(6.))
                    .child(filter_chip("diagnostic-all", "全部事件", false, total))
                    .child(filter_chip(
                        "diagnostic-crash",
                        "崩溃与异常退出",
                        true,
                        crash_count,
                    )),
            )
            .when_some(notice_view, |row, notice| row.child(notice));

        let column_header = div()
            .flex()
            .items_center()
            .gap(px(10.))
            .px(px(12.))
            .py(px(6.))
            .bg(theme.canvas)
            .border_b_1()
            .border_color(theme.line_soft)
            .text_size(px(11.))
            .font_weight(FontWeight::MEDIUM)
            .text_color(theme.secondary_text())
            .child(div().w(px(132.)).flex_shrink_0().child(tr("时间")))
            .child(div().flex_1().min_w_0().child(tr("事件")))
            .child(
                div()
                    .w(px(80.))
                    .flex_shrink_0()
                    .text_right()
                    .child(tr("来源")),
            );

        let mut list_card = div()
            .flex()
            .flex_col()
            .rounded(px(6.))
            .border_1()
            .border_color(theme.line_soft)
            .overflow_hidden()
            .bg(theme.surface)
            .child(column_header);

        if shown.is_empty() {
            let (title, hint) = if self.pending.is_some() {
                (tr("正在加载…"), None)
            } else if total == 0 {
                (
                    tr("暂无诊断记录"),
                    Some(tr("进程启动、异常退出与连接事件会记录在这里。")),
                )
            } else {
                (
                    tr("暂无崩溃或异常退出记录"),
                    Some(tr("切换到「全部事件」查看其他诊断记录。")),
                )
            };
            list_card = list_card.child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap(px(5.))
                    .px(px(16.))
                    .py(px(32.))
                    .child(
                        div()
                            .size(px(32.))
                            .rounded_full()
                            .bg(theme.canvas)
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(if self.pending.is_some() {
                                Spinner::new().with_size(px(14.)).into_any_element()
                            } else {
                                Icon::new(IconName::Inbox)
                                    .size(px(15.))
                                    .text_color(theme.muted_strong)
                                    .into_any_element()
                            }),
                    )
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.text)
                            .child(title),
                    )
                    .when_some(hint, |el, hint| {
                        el.child(
                            div()
                                .text_size(px(11.))
                                .text_color(theme.secondary_text())
                                .child(hint),
                        )
                    }),
            );
        } else {
            let row_hover = theme.surface_hover;
            let mut rows = div()
                .id("diagnostic-list-scroll")
                .flex()
                .flex_col()
                .max_h(list_max_h)
                .overflow_y_scrollbar();
            for (row_index, &event) in shown.iter().enumerate() {
                let look = tone(event.kind.level(), theme);
                let detail = event.detail();
                let daemon = event.daemon;
                let row = div()
                    .id(SharedString::from(format!("diagnostic-row-{row_index}")))
                    .mx(px(4.))
                    .my(px(1.))
                    .px(px(8.))
                    .py(px(6.))
                    .rounded(px(5.))
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .hover(move |style| style.bg(row_hover))
                    .child(
                        div()
                            .w(px(132.))
                            .flex_shrink_0()
                            .font_family("monospace")
                            .text_size(px(11.))
                            .text_color(theme.secondary_text())
                            .child(event.time()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap(px(7.))
                            .child(
                                div()
                                    .size(px(6.))
                                    .rounded_full()
                                    .flex_shrink_0()
                                    .bg(look.dot),
                            )
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .text_xs()
                                    .font_weight(look.weight)
                                    .text_color(look.text)
                                    .child(tr(event.kind.label())),
                            )
                            .when(!detail.is_empty(), |el| {
                                el.child(
                                    div()
                                        .min_w_0()
                                        .truncate()
                                        .px(px(5.))
                                        .py(px(1.))
                                        .rounded(px(4.))
                                        .border_1()
                                        .border_color(theme.line_soft)
                                        .bg(theme.canvas)
                                        .font_family("monospace")
                                        .text_size(px(11.))
                                        .text_color(theme.secondary_text())
                                        .child(detail),
                                )
                            }),
                    )
                    .child(
                        div().w(px(80.)).flex_shrink_0().flex().justify_end().child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(4.))
                                .px(px(6.))
                                .py(px(2.))
                                .rounded(px(4.))
                                .border_1()
                                .border_color(theme.line_soft)
                                .bg(theme.canvas)
                                .text_size(px(11.))
                                .text_color(theme.secondary_text())
                                .child(
                                    Icon::new(if daemon {
                                        IconName::Server
                                    } else {
                                        IconName::Monitor
                                    })
                                    .size(px(11.))
                                    .text_color(theme.muted_strong),
                                )
                                .child(tr(if daemon { "会话服务" } else { "桌面端" })),
                        ),
                    );
                rows = rows.child(row);
            }
            list_card = list_card.child(rows);
        }

        panel = panel
            .child(stats)
            .child(tools)
            .child(filters)
            .child(list_card);
        if truncated {
            panel = panel.child(
                div()
                    .text_size(px(11.))
                    .text_color(theme.secondary_text())
                    .child(tr("列表显示前 50 条，导出可查看全部筛选记录。")),
            );
        }
        panel.into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::{MainTab, ai_settings::AiProviders};
    use crate::persistence::DesktopRuntime;
    use gpui_kit::{TestAppContext, base::Root, test::TestWindowExt};
    use kun_core::ConfigStore;
    use kun_proto::Connection;

    #[gpui_kit::test]
    fn diagnostics_copy_filtered_report_and_require_clear_confirmation(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let store = ConfigStore::at(dir.path().join("config.json"));
        store
            .save_connection(Connection {
                name: "private name".into(),
                host: "private.invalid".into(),
                username: "private user".into(),
                password: "not-in-report".into(),
                ..Default::default()
            })
            .unwrap();
        std::fs::create_dir(dir.path().join("diagnostics")).unwrap();
        std::fs::write(dir.path().join("diagnostics/desktop.jsonl"),
            concat!(r#"{"time_ms":1000,"daemon":false,"kind":"Start"}"#,"\n",
                r#"{"time_ms":2000,"daemon":false,"kind":"Panic","source":["test.rs",45,7],"text":"sensitive"}"#,"\n")).unwrap();
        cx.update(|cx| {
            cx.set_global(DesktopRuntime::with_config(store));
            cx.set_global(AiProviders::default());
            gpui_kit::init(cx);
        });
        let mut holder = None;
        let (_, cx) = cx.add_window_view(|window, cx| {
            let app = cx.new(|cx| {
                let mut app = KunTerminalApp::new(None, None, window, cx);
                app.current_tab = MainTab::Settings;
                app
            });
            holder = Some(app.clone());
            cx.set_reduce_motion(true);
            Root::new(app, window, cx)
        });
        let app = holder.unwrap();
        cx.update(|window, cx| {
            window.render_frame(cx);
            window.click("settings-tab-5", cx);
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.render_frame(cx);
            assert_eq!(app.read(cx).preferences.diagnostics.events.len(), 2);
            window.click("diagnostic-crash", cx);
            window.click("diagnostic-copy", cx);
            let report = cx.read_from_clipboard().unwrap().text().unwrap();
            assert!(report.contains("test.rs:45:7"));
            for secret in ["private", "sensitive", "not-in-report", tr("进程启动")] {
                assert!(!report.contains(secret));
            }
            window.click("diagnostic-clear", cx);
            assert_eq!(diagnostics::load(dir.path()).unwrap().len(), 2);
            window.click("diagnostic-clear", cx);
            assert!(diagnostics::load(dir.path()).unwrap().is_empty());
            assert!(dir.path().join("config.json").exists());
        });
    }

    #[gpui_kit::test]
    fn call_log_tabs_isolate_traces_and_persist_retention_policy(cx: &mut TestAppContext) {
        use jiff::ToSpan;
        use kun_core::call_logs::{self, CallLogEntry, CallLogKind, CallLogStatus};
        use kun_proto::CallLogRetentionSettings;

        let dir = tempfile::tempdir().unwrap();
        let store = ConfigStore::at(dir.path().join("config.json"));
        let now = jiff::Timestamp::now();
        let old = now
            .to_zoned_datetime(jiff::tz::TimeZone::system())
            .date()
            .checked_sub(4.days())
            .unwrap()
            .at(10, 0, 0, 0)
            .to_zoned_datetime(jiff::tz::TimeZone::system())
            .unwrap()
            .timestamp()
            .as_millisecond();
        let policy = CallLogRetentionSettings::default();
        let make = |id: &str, tid: &str, ms: i64, action: &str| CallLogEntry {
            id: id.into(),
            trace_id: Some(tid.into()),
            created_at_ms: ms,
            host: "prod-web-01".into(),
            action: action.into(),
            summary: "ok".into(),
            status: CallLogStatus::Success,
            duration_ms: 25,
            client: "Codex".into(),
            model: Some("test-model".into()),
            switched_user: None,
            raw_status: None,
            transport: None,
            queue_wait_ms: None,
        };
        call_logs::append(
            dir.path(),
            CallLogKind::Ai,
            make("ai-1", "T-11111111", now.as_millisecond() - 2000, "df -h"),
            policy,
        )
        .unwrap();
        call_logs::append(
            dir.path(),
            CallLogKind::Ai,
            make("ai-2", "T-11111111", now.as_millisecond() - 1000, "nginx -t"),
            policy,
        )
        .unwrap();
        call_logs::append(
            dir.path(),
            CallLogKind::Ai,
            make("ai-old", "T-OLDTRACE", old, "uptime"),
            policy,
        )
        .unwrap();
        call_logs::append(
            dir.path(),
            CallLogKind::Mcp,
            make("mcp-1", "S-22222222", now.as_millisecond() - 3000, "open_session"),
            policy,
        )
        .unwrap();
        call_logs::append(
            dir.path(),
            CallLogKind::Mcp,
            make("mcp-2", "S-22222222", now.as_millisecond() - 500, "exec_command"),
            policy,
        )
        .unwrap();
        call_logs::append(
            dir.path(),
            CallLogKind::Mcp,
            make("mcp-old", "S-OLDTRACE", old, "list_files"),
            policy,
        )
        .unwrap();

        cx.update(|cx| {
            cx.set_global(DesktopRuntime::with_config(store.clone()));
            cx.set_global(AiProviders::default());
            gpui_kit::init(cx);
        });
        let mut holder = None;
        let (_, cx) = cx.add_window_view(|window, cx| {
            let app = cx.new(|cx| {
                let mut app = KunTerminalApp::new(None, None, window, cx);
                app.current_tab = MainTab::Settings;
                app
            });
            holder = Some(app.clone());
            cx.set_reduce_motion(true);
            Root::new(app, window, cx)
        });
        let app = holder.unwrap();
        cx.update(|window, cx| {
            window.render_frame(cx);
            window.click("settings-tab-5", cx);
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.render_frame(cx);
            assert!(window.find("diagnostics-tab-events").visible());
            assert!(window.find("diagnostics-tab-ai").visible());
            assert!(window.find("diagnostics-tab-mcp").visible());

            // AI tab shows AI entries only and opens chronological trace timeline.
            window.click("diagnostics-tab-ai", cx);
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.render_frame(cx);
            assert_eq!(
                app.read(cx).preferences.diagnostics.call_logs.ai_entries.len(),
                3
            );
            window.click("call-log-trace-0", cx);
            window.render_frame(cx);
            assert!(window.find("call-log-trace-view").visible());
            assert!(window.find("call-log-trace-row-0").visible());
            assert!(window.find("call-log-trace-row-1").visible());
            assert!(window.try_find("call-log-trace-row-2").is_none());
            window.click("call-log-trace-back", cx);
            window.render_frame(cx);
            assert!(window.find("call-log-browser").visible());

            // MCP tab opens MCP-only chronological trace timeline.
            window.click("diagnostics-tab-mcp", cx);
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.render_frame(cx);
            assert_eq!(
                app.read(cx).preferences.diagnostics.call_logs.mcp_entries.len(),
                3
            );
            window.click("call-log-trace-0", cx);
            window.render_frame(cx);
            assert!(window.find("call-log-trace-view").visible());
            assert!(window.find("call-log-trace-row-0").visible());
            assert!(window.find("call-log-trace-row-1").visible());
            window.click("call-log-trace-back", cx);
            window.render_frame(cx);

            // Retention policy validation + save prunes old files in both logs/ai and logs/mcp.
            window.click("call-log-policy-toggle", cx);
            window.render_frame(cx);
            let days_input = app
                .read(cx)
                .preferences
                .diagnostics
                .call_logs
                .policy_days
                .clone();
            days_input.update(cx, |inp, cx| inp.set_value("0", window, cx));
            window.click("call-log-policy-save", cx);
            window.render_frame(cx);
            assert!(
                app.read(cx)
                    .preferences
                    .diagnostics
                    .call_logs
                    .policy_error
                    .is_some()
            );
            days_input.update(cx, |inp, cx| inp.set_value("1", window, cx));
            window.click("call-log-policy-save", cx);
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.render_frame(cx);
            assert_eq!(store.load_call_log_retention().retention_days, 1);
            assert_eq!(
                app.read(cx).preferences.diagnostics.call_logs.ai_entries.len(),
                2
            );
            assert_eq!(
                app.read(cx).preferences.diagnostics.call_logs.mcp_entries.len(),
                2
            );
        });
    }
}
