//! Unified Diagnostics Center call logs UI: separate `logs/ai/` and `logs/mcp/`
//! views sharing one retention policy and a single-channel `链路 ID` timeline.
use std::collections::BTreeMap;

use gpui_kit::assets::IconName;
use gpui_kit::base::TestSupportExt;
use gpui_kit::component::button::ButtonVariants;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::{DropdownMenu, PopupMenuItem};
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Disableable, Icon, Sizable};
use gpui_kit::{
    Anchor, AnyElement, AppContext, ClipboardItem, Context, Entity, FontWeight, SharedString,
    WeakEntity, Window, div, prelude::*, px, rgb,
};
use kun_core::call_logs::{self, CallLogEntry, CallLogKind, CallLogStatus};
use kun_proto::CallLogRetentionSettings;

use super::DiagnosticsTab;
use crate::app::{KunTerminalApp, mcp};
use crate::i18n::tr;
use crate::theme::{KunTheme, ThemeMode};
use crate::views::controls::{compact_button, small_icon_button};

const PER_PAGE: usize = 12;

#[derive(Clone)]
struct KindView {
    keyword: String,
    host: Option<String>,
    page: usize,
    expanded_id: Option<String>,
}

impl Default for KindView {
    fn default() -> Self {
        Self {
            keyword: String::new(),
            host: None,
            page: 1,
            expanded_id: None,
        }
    }
}

#[derive(Clone)]
struct TraceView {
    kind: CallLogKind,
    trace_id: String,
    expanded_id: Option<String>,
    origin_id: Option<String>,
}

pub(super) struct CallLogsUi {
    pub(super) ai_entries: Vec<CallLogEntry>,
    pub(super) mcp_entries: Vec<CallLogEntry>,
    pub(super) loading: bool,
    pub(super) editing_policy: bool,
    pub(super) policy_error: Option<&'static str>,
    pub(super) policy_days: Entity<InputState>,
    pub(super) policy_mb: Entity<InputState>,
    pub(super) search: Entity<InputState>,
    ai_view: KindView,
    mcp_view: KindView,
    trace: Option<TraceView>,
    pending: Option<gpui_kit::Task<()>>,
    pub(super) notice: Option<&'static str>,
    notice_task: Option<gpui_kit::Task<()>>,
}

impl CallLogsUi {
    pub(super) fn new(
        policy: CallLogRetentionSettings,
        window: &mut Window,
        cx: &mut Context<KunTerminalApp>,
    ) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx));
        let policy_days = cx.new(|cx| {
            InputState::new(window, cx)
                .default_value(policy.retention_days.to_string())
                .validate(|text, _| text.is_empty() || text.bytes().all(|b| b.is_ascii_digit()))
        });
        let policy_mb = cx.new(|cx| {
            InputState::new(window, cx)
                .default_value(policy.max_file_mb.to_string())
                .validate(|text, _| text.is_empty() || text.bytes().all(|b| b.is_ascii_digit()))
        });
        cx.subscribe_in(&search, window, |app, input, event: &InputEvent, _, cx| {
            if matches!(event, InputEvent::Change) {
                let Some(kind) = app.preferences.diagnostics.tab.call_log_kind() else {
                    return;
                };
                let value = input.read(cx).value().to_string();
                let view = app.preferences.diagnostics.call_logs.view_mut(kind);
                if view.keyword != value {
                    view.keyword = value;
                    view.page = 1;
                    view.expanded_id = None;
                    cx.notify();
                }
            }
        })
        .detach();
        for field in [&policy_days, &policy_mb] {
            cx.subscribe_in(field, window, |app, _, event: &InputEvent, window, cx| {
                match event {
                    InputEvent::Change => {
                        app.preferences.diagnostics.call_logs.policy_error = None;
                        cx.notify();
                    }
                    InputEvent::PressEnter { .. } => {
                        app.save_call_log_policy(window, cx);
                    }
                    _ => {}
                }
            })
            .detach();
        }
        cx.observe_global_in::<crate::i18n::Language>(window, |app, window, cx| {
            if let Some(kind) = app.preferences.diagnostics.tab.call_log_kind() {
                app.preferences.diagnostics.call_logs.search.update(cx, |input, cx| {
                    input.set_placeholder(search_placeholder(kind), window, cx);
                });
            }
        })
        .detach();
        cx.observe_global_in::<crate::i18n::Language>(window, |app, window, cx| {
            if let Some(kind) = app.preferences.diagnostics.tab.call_log_kind() {
                app.preferences.diagnostics.call_logs.search.update(cx, |input, cx| {
                    input.set_placeholder(search_placeholder(kind), window, cx);
                });
            }
        })
        .detach();
        Self {
            ai_entries: Vec::new(),
            mcp_entries: Vec::new(),
            loading: false,
            editing_policy: false,
            policy_error: None,
            policy_days,
            policy_mb,
            search,
            ai_view: KindView::default(),
            mcp_view: KindView::default(),
            trace: None,
            pending: None,
            notice: None,
            notice_task: None,
        }
    }

    pub(super) fn count(&self, kind: CallLogKind) -> usize {
        self.entries(kind).len()
    }

    fn entries(&self, kind: CallLogKind) -> &[CallLogEntry] {
        match kind {
            CallLogKind::Ai => &self.ai_entries,
            CallLogKind::Mcp => &self.mcp_entries,
        }
    }

    fn view(&self, kind: CallLogKind) -> &KindView {
        match kind {
            CallLogKind::Ai => &self.ai_view,
            CallLogKind::Mcp => &self.mcp_view,
        }
    }

    fn view_mut(&mut self, kind: CallLogKind) -> &mut KindView {
        match kind {
            CallLogKind::Ai => &mut self.ai_view,
            CallLogKind::Mcp => &mut self.mcp_view,
        }
    }

    pub(super) fn on_tab_changed(&mut self, tab: DiagnosticsTab, window: &mut Window, cx: &mut Context<KunTerminalApp>) {
        self.trace = None;
        self.policy_error = None;
        if let Some(kind) = tab.call_log_kind() {
            let keyword = self.view(kind).keyword.clone();
            self.search.update(cx, |input, cx| {
                input.set_value(keyword, window, cx);
                input.set_placeholder(search_placeholder(kind), window, cx);
            });
        } else {
            self.editing_policy = false;
        }
    }

    pub(super) fn show_policy_form(
        &mut self,
        open: bool,
        policy: CallLogRetentionSettings,
        window: &mut Window,
        cx: &mut Context<KunTerminalApp>,
    ) {
        self.editing_policy = open;
        self.policy_error = None;
        if open {
            self.policy_days.update(cx, |input, cx| {
                input.set_value(policy.retention_days.to_string(), window, cx);
            });
            self.policy_mb.update(cx, |input, cx| {
                input.set_value(policy.max_file_mb.to_string(), window, cx);
            });
        }
    }

    fn show_notice(&mut self, msg: &'static str, cx: &mut Context<KunTerminalApp>) {
        self.notice = Some(msg);
        let timer = cx
            .background_executor()
            .timer(std::time::Duration::from_millis(2200));
        self.notice_task = Some(cx.spawn(async move |this, cx| {
            timer.await;
            let _ = this.update(cx, |app, cx| {
                app.preferences.diagnostics.call_logs.notice = None;
                cx.notify();
            });
        }));
    }
}

fn search_placeholder(kind: CallLogKind) -> &'static str {
    match kind {
        CallLogKind::Ai => tr("搜索链路 ID (任务)、命令、主机或模型"),
        CallLogKind::Mcp => tr("搜索链路 ID (会话)、客户端、工具、主机或摘要"),
    }
}

fn map_label(kind: CallLogKind) -> &'static str {
    match kind {
        CallLogKind::Ai => tr("内部映射：任务 ID"),
        CallLogKind::Mcp => tr("内部映射：会话 ID"),
    }
}

fn local_time_full(ms: i64, zone: &jiff::tz::TimeZone) -> String {
    jiff::Timestamp::from_millisecond(ms)
        .ok()
        .map(|t| {
            t.to_zoned_datetime(zone.clone())
                .strftime("%Y-%m-%d %H:%M:%S")
                .to_string()
        })
        .unwrap_or_else(|| "—".to_owned())
}

fn local_time_short(ms: i64, zone: &jiff::tz::TimeZone) -> String {
    jiff::Timestamp::from_millisecond(ms)
        .ok()
        .map(|t| {
            t.to_zoned_datetime(zone.clone())
                .strftime("%m-%d %H:%M:%S")
                .to_string()
        })
        .unwrap_or_else(|| "—".to_owned())
}

fn format_duration(ms: u64) -> String {
    if ms >= 1000 {
        format!("{:.2} s", ms as f64 / 1000.0)
    } else {
        format!("{ms} ms")
    }
}

fn status_meta(status: CallLogStatus, theme: &KunTheme) -> (&'static str, IconName, gpui_kit::Hsla) {
    match status {
        CallLogStatus::Success => (tr("成功"), IconName::CircleCheck, theme.accent_text()),
        CallLogStatus::Failure => (tr("失败"), IconName::CircleX, theme.error_text()),
        CallLogStatus::Denied => (tr("已拒绝"), IconName::ShieldMinus, theme.warning_text()),
        CallLogStatus::Timeout => (tr("超时"), IconName::Clock, theme.warning_text()),
        CallLogStatus::Cancelled => (tr("已取消"), IconName::CircleStop, theme.secondary_text()),
    }
}

fn entry_matches(entry: &CallLogEntry, kind: CallLogKind, term: &str) -> bool {
    if term.is_empty() {
        return true;
    }
    let tool_label = if kind == CallLogKind::Mcp {
        mcp::tool_label(&entry.action)
    } else {
        ""
    };
    [
        entry.trace_id.as_deref().unwrap_or(""),
        entry.host.as_str(),
        entry.action.as_str(),
        entry.summary.as_str(),
        entry.client.as_str(),
        entry.model.as_deref().unwrap_or(""),
        entry.switched_user.as_deref().unwrap_or(""),
        entry.transport.as_deref().unwrap_or(""),
        entry.raw_status.as_deref().unwrap_or(""),
        tool_label,
    ]
    .iter()
    .any(|field| field.to_lowercase().contains(term))
}

impl KunTerminalApp {
    pub(crate) fn refresh_call_logs(&mut self, cx: &mut Context<Self>) {
        let dir = self.config_store.config_dir().to_owned();
        let policy = self.config_store.load_call_log_retention();
        let legacy = self.config_info.state.ai_audit_records.clone();
        self.config_info.state.settings.call_log_retention = policy;
        self.preferences.diagnostics.call_logs.loading = true;
        let load = cx.background_spawn(async move {
            let ai = call_logs::load_ai_with_legacy(&dir, policy, &legacy).unwrap_or_default();
            let mcp = call_logs::load(&dir, CallLogKind::Mcp, policy).unwrap_or_default();
            (ai, mcp)
        });
        self.preferences.diagnostics.call_logs.pending = Some(cx.spawn(async move |this, cx| {
            let (ai, mcp) = load.await;
            let _ = this.update(cx, |app, cx| {
                let ui = &mut app.preferences.diagnostics.call_logs;
                ui.ai_entries = ai;
                ui.mcp_entries = mcp;
                ui.loading = false;
                ui.pending = None;
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub(super) fn save_call_log_policy(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let ui = &self.preferences.diagnostics.call_logs;
        let raw_days = ui.policy_days.read(cx).value();
        let raw_mb = ui.policy_mb.read(cx).value();
        let days = raw_days
            .trim()
            .parse::<u32>()
            .ok()
            .filter(|&v| (CallLogRetentionSettings::MIN_DAYS..=CallLogRetentionSettings::MAX_DAYS).contains(&v));
        let mb = raw_mb
            .trim()
            .parse::<u32>()
            .ok()
            .filter(|&v| (CallLogRetentionSettings::MIN_FILE_MB..=CallLogRetentionSettings::MAX_FILE_MB).contains(&v));
        let Some(days) = days else {
            self.preferences.diagnostics.call_logs.policy_error =
                Some("保留时长必须是 1 到 3650 之间的整数。");
            cx.notify();
            return;
        };
        let Some(mb) = mb else {
            self.preferences.diagnostics.call_logs.policy_error =
                Some("单文件大小上限必须是 1 到 1024 MB 之间的整数。");
            cx.notify();
            return;
        };
        match self.config_store.update_call_log_retention(|policy| {
            policy.retention_days = days;
            policy.max_file_mb = mb;
        }) {
            Ok(saved) => {
                self.config_info.state.settings.call_log_retention = saved;
                self.preferences
                    .diagnostics
                    .call_logs
                    .show_policy_form(false, saved, window, cx);
                let dir = self.config_store.config_dir().to_owned();
                let prune_job = cx.background_spawn(async move {
                    let _ = call_logs::prune(&dir, CallLogKind::Ai, saved);
                    let _ = call_logs::prune(&dir, CallLogKind::Mcp, saved);
                });
                cx.spawn(async move |this, cx| {
                    prune_job.await;
                    let _ = this.update(cx, |app, cx| {
                        app.preferences
                            .diagnostics
                            .call_logs
                            .show_notice("保留策略已保存", cx);
                        app.refresh_call_logs(cx);
                    });
                })
                .detach();
                cx.notify();
            }
            Err(_) => {
                self.preferences.diagnostics.call_logs.policy_error =
                    Some("保存保留策略失败，请检查配置目录权限。");
                cx.notify();
            }
        }
    }
}

pub(super) fn render_policy_form(
    ui: &CallLogsUi,
    theme: &KunTheme,
    app: WeakEntity<KunTerminalApp>,
) -> AnyElement {
    let restore = app.clone();
    let cancel = app.clone();
    let save = app;
    let store_card = |icon: IconName, title: &'static str, path: &'static str, desc: &'static str| {
        div()
            .flex_1()
            .min_w(px(220.))
            .p(px(9.))
            .rounded(px(6.))
            .border_1()
            .border_color(theme.line_soft)
            .bg(theme.canvas)
            .flex()
            .flex_col()
            .gap(px(3.))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(6.))
                    .text_xs()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.text)
                    .child(Icon::new(icon).size(px(13.)).text_color(theme.accent_text()))
                    .child(tr(title))
                    .child(
                        div()
                            .px(px(5.))
                            .py(px(1.))
                            .rounded(px(4.))
                            .bg(theme.surface)
                            .border_1()
                            .border_color(theme.line_soft)
                            .font_family("monospace")
                            .text_size(px(10.5))
                            .text_color(theme.secondary_text())
                            .child(path),
                    ),
            )
            .child(
                div()
                    .text_size(px(11.))
                    .text_color(theme.secondary_text())
                    .child(tr(desc)),
            )
    };
    let field = |label: &'static str, unit: &'static str, input: &Entity<InputState>| {
        div()
            .flex_1()
            .min_w(px(180.))
            .flex()
            .flex_col()
            .gap(px(4.))
            .child(
                div()
                    .text_xs()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.text)
                    .child(tr(label)),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(div().flex_1().child(Input::new(input).small()))
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_xs()
                            .text_color(theme.secondary_text())
                            .child(tr(unit)),
                    ),
            )
    };

    div()
        .id("call-log-policy-form")
        .test_support()
        .flex_shrink_0()
        .p(px(12.))
        .rounded(px(7.))
        .border_1()
        .border_color(theme.line)
        .bg(theme.surface)
        .flex()
        .flex_col()
        .gap(px(10.))
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(8.))
                .child(
                    Icon::new(IconName::Layers)
                        .size(px(14.))
                        .text_color(theme.accent_text()),
                )
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.text)
                        .child(tr("日志保留策略")),
                )
                .child(
                    div()
                        .text_size(px(11.))
                        .text_color(theme.secondary_text())
                        .child(tr("独立存储，策略对 AI 与 MCP 日志分别生效")),
                ),
        )
        .child(
            div()
                .flex()
                .flex_wrap()
                .gap(px(8.))
                .child(store_card(
                    IconName::Bot,
                    "AI 运维日志",
                    "logs/ai/*.jsonl",
                    "保留脱敏后的命令与输出预览；链路 ID 映射对话任务 ID。",
                ))
                .child(store_card(
                    IconName::Link,
                    "MCP 调用日志",
                    "logs/mcp/*.jsonl",
                    "仅记录工具与调用摘要，不含输出正文；链路 ID 映射客户端会话 ID。",
                )),
        )
        .child(
            div()
                .flex()
                .flex_wrap()
                .gap(px(12.))
                .child(field("保留时长", "天", &ui.policy_days))
                .child(field("单文件大小上限", "MB", &ui.policy_mb)),
        )
        .child(
            div()
                .text_size(px(11.))
                .text_color(theme.secondary_text())
                .child(tr(
                    "将分别清理 logs/ai/ 与 logs/mcp/ 中超出保留天数的文件；各自单文件超过上限时自动滚动新建文件。",
                )),
        )
        .when_some(ui.policy_error, |el, err| {
            el.child(
                div()
                    .text_xs()
                    .text_color(theme.error_text())
                    .child(tr(err)),
            )
        })
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.))
                .child(
                    compact_button("call-log-policy-default", tr("恢复默认"))
                        .ghost()
                        .on_click(move |_, window, cx| {
                            let _ = restore.update(cx, |app, cx| {
                                let defaults = CallLogRetentionSettings::default();
                                let ui = &mut app.preferences.diagnostics.call_logs;
                                ui.policy_error = None;
                                ui.policy_days.update(cx, |inp, cx| {
                                    inp.set_value(defaults.retention_days.to_string(), window, cx)
                                });
                                ui.policy_mb.update(cx, |inp, cx| {
                                    inp.set_value(defaults.max_file_mb.to_string(), window, cx)
                                });
                                cx.notify();
                            });
                        }),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .child(
                            compact_button("call-log-policy-cancel", tr("取消")).on_click(
                                move |_, window, cx| {
                                    let _ = cancel.update(cx, |app, cx| {
                                        let policy =
                                            app.config_info.state.settings.call_log_retention;
                                        app.preferences
                                            .diagnostics
                                            .call_logs
                                            .show_policy_form(false, policy, window, cx);
                                        cx.notify();
                                    });
                                },
                            ),
                        )
                        .child(
                            compact_button("call-log-policy-save", tr("保存策略"))
                                .primary()
                                .on_click(move |_, window, cx| {
                                    let _ = save.update(cx, |app, cx| {
                                        app.save_call_log_policy(window, cx)
                                    });
                                }),
                        ),
                ),
        )
        .into_any_element()
}

pub(super) fn render(
    ui: &CallLogsUi,
    kind: CallLogKind,
    theme: &KunTheme,
    app: WeakEntity<KunTerminalApp>,
    window: &Window,
) -> AnyElement {
    let zone = jiff::tz::TimeZone::system();
    if let Some(trace) = ui.trace.as_ref().filter(|t| t.kind == kind) {
        return render_trace(ui, trace, &zone, theme, app, window);
    }

    let entries = ui.entries(kind);
    let view = ui.view(kind);
    let show_client_col = kind == CallLogKind::Mcp
        && entries.iter().any(|e| !e.client.trim().is_empty());
    let mut host_counts: BTreeMap<String, usize> = BTreeMap::new();
    for entry in entries {
        if !entry.host.is_empty() {
            *host_counts.entry(entry.host.clone()).or_default() += 1;
        }
    }
    let active_host = view
        .host
        .as_ref()
        .filter(|h| host_counts.contains_key(*h))
        .cloned();
    let term = view.keyword.trim().to_lowercase();
    let filtered: Vec<&CallLogEntry> = entries
        .iter()
        .filter(|e| active_host.as_ref().is_none_or(|h| &e.host == h))
        .filter(|e| entry_matches(e, kind, &term))
        .collect();

    let total_hits = filtered.len();
    let last_page = (total_hits.max(1)).div_ceil(PER_PAGE);
    let page = view.page.clamp(1, last_page);
    let start = (page - 1) * PER_PAGE;
    let slice: Vec<&CallLogEntry> = filtered.iter().skip(start).take(PER_PAGE).copied().collect();

    // Count occurrences of each traceId within this channel only.
    let mut trace_counts: BTreeMap<&str, usize> = BTreeMap::new();
    for entry in entries {
        if let Some(tid) = entry.trace_id.as_deref() {
            *trace_counts.entry(tid).or_default() += 1;
        }
    }

    let host_button_label = active_host
        .clone()
        .unwrap_or_else(|| tr("全部主机").to_owned());
    let host_menu_app = app.clone();
    let host_counts_for_menu = host_counts.clone();
    let host_filter = compact_button("call-log-host-filter", host_button_label)
        .icon(IconName::Server)
        .when(active_host.is_some(), |b| b.primary())
        .dropdown_menu_with_anchor(Anchor::BottomLeft, move |mut menu, _, _| {
            let clear_app = host_menu_app.clone();
            menu = menu.item(
                PopupMenuItem::new(tr("全部主机")).on_click(move |_, _, cx| {
                    let _ = clear_app.update(cx, |app, cx| {
                        let v = app.preferences.diagnostics.call_logs.view_mut(kind);
                        v.host = None;
                        v.page = 1;
                        v.expanded_id = None;
                        cx.notify();
                    });
                }),
            );
            for (host, count) in &host_counts_for_menu {
                let item_app = host_menu_app.clone();
                let value = host.clone();
                menu = menu.item(
                    PopupMenuItem::new(format!("{host} ({count})")).on_click(move |_, _, cx| {
                        let _ = item_app.update(cx, |app, cx| {
                            let v = app.preferences.diagnostics.call_logs.view_mut(kind);
                            v.host = Some(value.clone());
                            v.page = 1;
                            v.expanded_id = None;
                            cx.notify();
                        });
                    }),
                );
            }
            menu
        });

    let refresh_app = app.clone();
    let reset_app = app.clone();
    let has_filter = !term.is_empty() || active_host.is_some();

    let toolbar = div()
        .flex_shrink_0()
        .px(px(12.))
        .py(px(10.))
        .flex()
        .flex_wrap()
        .items_center()
        .gap(px(8.))
        .border_b_1()
        .border_color(theme.line_soft)
        .child(host_filter)
        .child(
            div()
                .flex_1()
                .min_w(px(180.))
                .child(Input::new(&ui.search).small().cleanable(true)),
        )
        .child(
            div()
                .flex_shrink_0()
                .flex()
                .items_center()
                .gap(px(5.))
                .px(px(7.))
                .py(px(3.))
                .rounded(px(5.))
                .border_1()
                .border_color(theme.line_soft)
                .bg(theme.canvas)
                .text_size(px(11.))
                .text_color(theme.secondary_text())
                .child(Icon::new(IconName::Folder).size(px(12.)).text_color(theme.muted_strong))
                .child(format!("{}{}", tr("存储："), kind.relative_dir())),
        )
        .when(has_filter, |el| {
            el.child(
                compact_button("call-log-reset-filter", tr("清除筛选"))
                    .ghost()
                    .on_click(move |_, window, cx| {
                        let _ = reset_app.update(cx, |app, cx| {
                            let logs = &mut app.preferences.diagnostics.call_logs;
                            let v = logs.view_mut(kind);
                            v.keyword.clear();
                            v.host = None;
                            v.page = 1;
                            v.expanded_id = None;
                            logs.search
                                .update(cx, |inp, cx| inp.set_value("", window, cx));
                            cx.notify();
                        });
                    }),
            )
        })
        .child(
            compact_button("call-log-refresh", tr("刷新"))
                .icon(IconName::RefreshCw)
                .on_click(move |_, _, cx| {
                    let _ = refresh_app.update(cx, |app, cx| app.refresh_call_logs(cx));
                }),
        );

    let trace_heading_tip = match kind {
        CallLogKind::Ai => tr("AI 运维内部对应任务 ID"),
        CallLogKind::Mcp => tr("MCP 内部对应会话 ID"),
    };
    let header = div()
        .flex_shrink_0()
        .px(px(12.))
        .py(px(6.))
        .bg(theme.canvas)
        .border_b_1()
        .border_color(theme.line_soft)
        .flex()
        .items_center()
        .gap(px(10.))
        .text_size(px(11.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(theme.secondary_text())
        .child(div().w(px(16.)).flex_shrink_0())
        .child(div().w(px(102.)).flex_shrink_0().child(tr("本地时间 ↓")))
        .child(
            div()
                .id("call-log-trace-heading")
                .w(px(90.))
                .flex_shrink_0()
                .tooltip(move |window, cx| Tooltip::new(trace_heading_tip).build(window, cx))
                .child(tr("链路 ID")),
        )
        .when(show_client_col, |el| {
            el.child(div().w(px(112.)).flex_shrink_0().child(tr("客户端")))
        })
        .child(div().w(px(116.)).flex_shrink_0().child(tr("访问主机")))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(if kind == CallLogKind::Ai {
                    tr("执行命令")
                } else {
                    tr("调用工具 / 摘要")
                }),
        )
        .child(div().w(px(64.)).flex_shrink_0().child(tr("状态")))
        .child(div().w(px(62.)).flex_shrink_0().text_right().child(tr("耗时")));

    let list_max_h = (window.viewport_size().height - px(320.)).clamp(px(180.), px(620.));
    let body: AnyElement = if slice.is_empty() {
        let (title, hint) = if ui.loading {
            (tr("正在加载…"), "")
        } else if entries.is_empty() {
            (
                tr("暂无调用记录"),
                if kind == CallLogKind::Ai {
                    tr("AI 运维执行的工具与命令会写入 logs/ai/。")
                } else {
                    tr("外部 MCP 客户端调用会写入 logs/mcp/。")
                },
            )
        } else {
            (tr("未找到匹配的日志"), tr("试试其他关键词或主机"))
        };
        div()
            .flex_1()
            .min_h(px(160.))
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(5.))
            .child(
                Icon::new(IconName::Inbox)
                    .size(px(22.))
                    .text_color(theme.muted_strong),
            )
            .child(
                div()
                    .text_xs()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.text)
                    .child(title),
            )
            .when(!hint.is_empty(), |el| {
                el.child(
                    div()
                        .text_size(px(11.))
                        .text_color(theme.secondary_text())
                        .child(hint),
                )
            })
            .into_any_element()
    } else {
        let mut rows = div()
            .id("call-log-list-scroll")
            .flex_1()
            .min_h_0()
            .max_h(list_max_h)
            .overflow_y_scrollbar()
            .flex()
            .flex_col();
        for (idx, entry) in slice.iter().enumerate() {
            let expanded = view.expanded_id.as_deref() == Some(entry.id.as_str());
            let same_count = entry
                .trace_id
                .as_deref()
                .and_then(|t| trace_counts.get(t).copied())
                .unwrap_or(1);
            rows = rows.child(render_entry_row(
                idx,
                entry,
                kind,
                show_client_col,
                expanded,
                same_count,
                &zone,
                theme,
                app.clone(),
            ));
        }
        rows.into_any_element()
    };

    let summary_text = if has_filter {
        format!(
            "{} {total_hits} {}",
            tr("匹配"),
            tr("条记录")
        )
    } else if last_page > 1 {
        format!(
            "{} {total_hits} {} · {}–{}",
            tr("共"),
            tr("条记录"),
            start + 1,
            start + slice.len()
        )
    } else {
        format!("{} {total_hits} {}", tr("共"), tr("条记录"))
    };

    let prev_app = app.clone();
    let next_app = app.clone();
    let footer = div()
        .flex_shrink_0()
        .px(px(12.))
        .py(px(8.))
        .border_t_1()
        .border_color(theme.line_soft)
        .flex()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap(px(8.))
        .text_size(px(11.))
        .text_color(theme.secondary_text())
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(10.))
                .child(summary_text)
                .when_some(ui.notice, |el, msg| {
                    el.child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(4.))
                            .text_color(theme.accent_text())
                            .child(Icon::new(IconName::CircleCheck).size(px(12.)))
                            .child(tr(msg)),
                    )
                }),
        )
        .when(last_page > 1, |el| {
            let mut pager = div().flex().items_center().gap(px(4.)).child(
                compact_button("call-log-page-prev", "")
                    .icon(IconName::ChevronLeft)
                    .ghost()
                    .disabled(page <= 1)
                    .on_click(move |_, _, cx| {
                        let _ = prev_app.update(cx, |app, cx| {
                            let v = app.preferences.diagnostics.call_logs.view_mut(kind);
                            v.page = v.page.saturating_sub(1).max(1);
                            v.expanded_id = None;
                            cx.notify();
                        });
                    }),
            );
            let win_start = page.saturating_sub(2).max(1);
            let win_end = (win_start + 4).min(last_page);
            for p in win_start..=win_end {
                let p_app = app.clone();
                let current = p == page;
                pager = pager.child(
                    compact_button(SharedString::from(format!("call-log-page-{p}")), p.to_string())
                        .when(current, |b| b.primary())
                        .when(!current, |b| b.ghost())
                        .on_click(move |_, _, cx| {
                            let _ = p_app.update(cx, |app, cx| {
                                let v = app.preferences.diagnostics.call_logs.view_mut(kind);
                                v.page = p;
                                v.expanded_id = None;
                                cx.notify();
                            });
                        }),
                );
            }
            pager = pager.child(
                compact_button("call-log-page-next", "")
                    .icon(IconName::ChevronRight)
                    .ghost()
                    .disabled(page >= last_page)
                    .on_click(move |_, _, cx| {
                        let _ = next_app.update(cx, |app, cx| {
                            let v = app.preferences.diagnostics.call_logs.view_mut(kind);
                            v.page = (v.page + 1).min(last_page);
                            v.expanded_id = None;
                            cx.notify();
                        });
                    }),
            );
            el.child(pager)
        });

    div()
        .id("call-log-browser")
        .test_support()
        .flex_1()
        .min_h_0()
        .min_w_0()
        .rounded(px(7.))
        .border_1()
        .border_color(theme.line)
        .bg(theme.surface)
        .overflow_hidden()
        .flex()
        .flex_col()
        .child(toolbar)
        .child(header)
        .child(body)
        .child(footer)
        .into_any_element()
}

fn sorted_trace_entries<'a>(
    entries: &'a [CallLogEntry],
    trace_id: &str,
) -> Vec<&'a CallLogEntry> {
    let mut items: Vec<&'a CallLogEntry> = entries
        .iter()
        .filter(|e| e.trace_id.as_deref() == Some(trace_id))
        .collect();
    items.sort_by_key(|e| e.created_at_ms);
    items.reverse();
    items
}

fn render_trace(
    ui: &CallLogsUi,
    trace: &TraceView,
    zone: &jiff::tz::TimeZone,
    theme: &KunTheme,
    app: WeakEntity<KunTerminalApp>,
    window: &Window,
) -> AnyElement {
    let kind = trace.kind;
    let items = sorted_trace_entries(ui.entries(kind), &trace.trace_id);

    let issues = items
        .iter()
        .filter(|e| e.status != CallLogStatus::Success)
        .count();
    let status_summary = if issues == 0 {
        format!(
            "{} {} · {} · {}",
            items.len(),
            tr("条记录"),
            tr("全部成功"),
            tr("按时间倒序")
        )
    } else {
        format!(
            "{} {} · {issues} {} · {}",
            items.len(),
            tr("条记录"),
            tr("条未成功"),
            tr("按时间倒序")
        )
    };
    let badge_text = match kind {
        CallLogKind::Ai => format!("{} · {}", tr("AI 运维 · 任务链路"), kind.relative_dir()),
        CallLogKind::Mcp => format!("{} · {}", tr("MCP 调用 · 会话链路"), kind.relative_dir()),
    };
    let back_app = app.clone();
    let copy_app = app.clone();
    let copy_tid = trace.trace_id.clone();

    let topbar = div()
        .flex_shrink_0()
        .px(px(12.))
        .py(px(9.))
        .border_b_1()
        .border_color(theme.line_soft)
        .flex()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap(px(8.))
        .child(
            compact_button("call-log-trace-back", tr("返回日志"))
                .icon(IconName::ChevronLeft)
                .ghost()
                .on_click(move |_, _, cx| {
                    let _ = back_app.update(cx, |app, cx| {
                        let logs = &mut app.preferences.diagnostics.call_logs;
                        if let Some(t) = logs.trace.take()
                            && let Some(origin) = t.origin_id
                        {
                            logs.view_mut(t.kind).expanded_id = Some(origin);
                        }
                        cx.notify();
                    });
                }),
        )
        .child(
            div()
                .px(px(8.))
                .py(px(3.))
                .rounded(px(5.))
                .bg(theme.primary_soft)
                .text_color(theme.accent_text())
                .text_size(px(11.))
                .font_weight(FontWeight::MEDIUM)
                .child(badge_text),
        );

    let head = div()
        .flex_shrink_0()
        .px(px(12.))
        .py(px(9.))
        .bg(theme.canvas)
        .border_b_1()
        .border_color(theme.line_soft)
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
                .text_xs()
                .text_color(theme.secondary_text())
                .child(tr("链路 ID"))
                .child(
                    div()
                        .font_family("monospace")
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.text)
                        .child(trace.trace_id.clone()),
                )
                .child(
                    small_icon_button(
                        "call-log-trace-copy-id",
                        IconName::Copy,
                        tr("复制链路 ID"),
                    )
                    .text_color(theme.secondary_text())
                    .on_click(move |_, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(copy_tid.clone()));
                        let _ = copy_app.update(cx, |app, cx| {
                            app.preferences
                                .diagnostics
                                .call_logs
                                .show_notice("已复制链路 ID", cx);
                            cx.notify();
                        });
                    }),
                )
                .child(
                    div()
                        .px(px(6.))
                        .py(px(1.))
                        .rounded(px(4.))
                        .bg(theme.surface)
                        .border_1()
                        .border_color(theme.line_soft)
                        .text_size(px(10.5))
                        .child(map_label(kind)),
                ),
        )
        .child(
            div()
                .text_size(px(11.))
                .text_color(theme.secondary_text())
                .child(status_summary),
        );

    let list_max_h = (window.viewport_size().height - px(290.)).clamp(px(180.), px(640.));
    let mut rows = div()
        .id("call-log-trace-scroll")
        .flex_1()
        .min_h_0()
        .max_h(list_max_h)
        .overflow_y_scrollbar()
        .flex()
        .flex_col();
    let total = items.len();
    for (idx, entry) in items.iter().enumerate() {
        let expanded = trace.expanded_id.as_deref() == Some(entry.id.as_str());
        rows = rows.child(render_trace_row(
            idx,
            total,
            entry,
            kind,
            expanded,
            zone,
            theme,
            app.clone(),
        ));
    }

    div()
        .id("call-log-trace-view")
        .test_support()
        .flex_1()
        .min_h_0()
        .min_w_0()
        .rounded(px(7.))
        .border_1()
        .border_color(theme.line)
        .bg(theme.surface)
        .overflow_hidden()
        .flex()
        .flex_col()
        .child(topbar)
        .child(head)
        .child(rows)
        .into_any_element()
}

#[allow(clippy::too_many_arguments)]
fn render_trace_row(
    idx: usize,
    total: usize,
    entry: &CallLogEntry,
    kind: CallLogKind,
    expanded: bool,
    zone: &jiff::tz::TimeZone,
    theme: &KunTheme,
    app: WeakEntity<KunTerminalApp>,
) -> AnyElement {
    let (status_text, status_icon, status_color) = status_meta(entry.status, theme);
    let toggle_app = app.clone();
    let toggle_id = entry.id.clone();
    let host_text = if entry.host.is_empty() {
        "—".to_owned()
    } else {
        mcp::preview(&entry.host, false)
    };
    let hover_bg = theme.surface_hover;
    let action_text = if kind == CallLogKind::Ai {
        mcp::preview(&entry.action, false)
    } else {
        mcp::tool_label(&entry.action).to_owned()
    };
    let mcp_summary = if kind == CallLogKind::Mcp {
        mcp::preview(&entry.summary, false)
    } else {
        String::new()
    };
    let kind_label = match kind {
        CallLogKind::Ai => tr("AI 运维"),
        CallLogKind::Mcp => tr("MCP 调用"),
    };

    let header = div()
        .id(SharedString::from(format!("call-log-trace-row-{idx}")))
        .test_support()
        .w_full()
        .min_w_0()
        .pl(px(6.))
        .pr(px(14.))
        .pt(px(11.))
        .pb(px(10.))
        .flex()
        .flex_col()
        .cursor_pointer()
        .when(!expanded, |el| el.hover(move |s| s.bg(hover_bg)))
        .on_click(move |_, _, cx| {
            let _ = toggle_app.update(cx, |app, cx| {
                if let Some(t) = app.preferences.diagnostics.call_logs.trace.as_mut() {
                    t.expanded_id = if t.expanded_id.as_deref() == Some(toggle_id.as_str()) {
                        None
                    } else {
                        Some(toggle_id.clone())
                    };
                }
                cx.notify();
            });
        })
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(10.))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .gap(px(7.))
                        .child(
                            div()
                                .flex_shrink_0()
                                .px(px(5.))
                                .py(px(1.))
                                .rounded(px(4.))
                                .bg(theme.canvas)
                                .border_1()
                                .border_color(theme.line_soft)
                                .font_family("monospace")
                                .text_size(px(10.5))
                                .text_color(theme.secondary_text())
                                .child(format!("#{}", total.saturating_sub(idx))),
                        )
                        .child(
                            div()
                                .flex_shrink_0()
                                .px(px(6.))
                                .py(px(1.))
                                .rounded(px(4.))
                                .bg(theme.primary_soft)
                                .text_size(px(10.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.accent_text())
                                .child(kind_label),
                        )
                        .when_some(
                            (kind == CallLogKind::Mcp).then_some(entry.transport.as_deref()).flatten(),
                            |el, transport| {
                                el.child(
                                    div()
                                        .flex_shrink_0()
                                        .px(px(5.))
                                        .py(px(1.))
                                        .rounded(px(4.))
                                        .bg(theme.canvas)
                                        .border_1()
                                        .border_color(theme.line_soft)
                                        .font_family("monospace")
                                        .text_size(px(10.))
                                        .text_color(if transport == "HTTP" {
                                            theme.accent_text()
                                        } else {
                                            theme.secondary_text()
                                        })
                                        .child(transport.to_owned()),
                                )
                            },
                        )
                        .when(kind == CallLogKind::Mcp && !entry.client.trim().is_empty(), |el| {
                            el.child(
                                div()
                                    .flex_shrink_0()
                                    .max_w(px(140.))
                                    .truncate()
                                    .px(px(5.))
                                    .py(px(1.))
                                    .rounded(px(4.))
                                    .bg(theme.canvas)
                                    .border_1()
                                    .border_color(theme.line_soft)
                                    .text_size(px(10.))
                                    .text_color(theme.secondary_text())
                                    .child(mcp::preview(&entry.client, false)),
                            )
                        })
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_xs()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.text)
                                .child(host_text),
                        ),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(4.))
                                .text_color(status_color)
                                .text_size(px(11.))
                                .font_weight(FontWeight::MEDIUM)
                                .child(Icon::new(status_icon).size(px(12.5)))
                                .child(status_text),
                        )
                        .child(
                            div()
                                .min_w(px(52.))
                                .text_right()
                                .font_family("monospace")
                                .text_size(px(11.))
                                .text_color(theme.secondary_text())
                                .child(format_duration(entry.duration_ms)),
                        )
                        .child(
                            Icon::new(if expanded {
                                IconName::ChevronDown
                            } else {
                                IconName::ChevronRight
                            })
                            .size(px(13.))
                            .text_color(if expanded {
                                theme.accent_text()
                            } else {
                                theme.muted_strong
                            }),
                        ),
                ),
        )
        .child(
            div()
                .mt(px(4.))
                .min_w_0()
                .child(if kind == CallLogKind::Ai {
                    div()
                        .font_family("monospace")
                        .text_xs()
                        .text_color(theme.text)
                        .truncate()
                        .child(action_text)
                        .into_any_element()
                } else {
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .text_xs()
                        .child(
                            div()
                                .flex_shrink_0()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.text)
                                .child(action_text),
                        )
                        .when(!mcp_summary.is_empty(), |el| {
                            el.child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .font_family("monospace")
                                    .text_color(theme.secondary_text())
                                    .truncate()
                                    .child(mcp_summary),
                            )
                        })
                        .into_any_element()
                }),
        );

    let mut content = div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .child(header);

    if expanded {
        let meta_item = |label: &'static str, value: String| {
            div()
                .flex()
                .items_center()
                .gap(px(5.))
                .child(
                    div()
                        .text_size(px(11.))
                        .text_color(theme.secondary_text())
                        .child(tr(label)),
                )
                .child(
                    div()
                        .text_size(px(11.))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.text)
                        .child(value),
                )
        };
        let copy_cmd_text = entry.action.clone();
        let copy_cmd_app = app.clone();
        let copy_summary_text = entry.summary.clone();
        let copy_summary_app = app;

        let mut detail = div()
            .id(SharedString::from(format!("call-log-detail-{idx}")))
            .test_support()
            .pl(px(6.))
            .pr(px(14.))
            .pb(px(12.))
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(14.))
                    .child(meta_item("本地时间", local_time_full(entry.created_at_ms, zone)))
                    .child(meta_item(
                        if kind == CallLogKind::Ai {
                            "执行来源"
                        } else {
                            "工具名"
                        },
                        if kind == CallLogKind::Ai {
                            "AI Copilot".to_owned()
                        } else {
                            entry.action.clone()
                        },
                    ))
                    .child(meta_item("客户端", mcp::preview(&entry.client, false)))
                    .when_some(entry.transport.as_ref(), |el, transport| {
                        el.child(meta_item("传输通道", mcp::preview(transport, false)))
                    })
                    .when_some(entry.model.as_ref(), |el, model| {
                        el.child(meta_item("模型", mcp::preview(model, false)))
                    })
                    .when_some(entry.switched_user.as_ref(), |el, user| {
                        el.child(meta_item("切换用户", mcp::preview(user, false)))
                    })
                    .when_some(entry.queue_wait_ms.filter(|&w| w > 0), |el, wait_ms| {
                        el.child(meta_item("排队耗时", format_duration(wait_ms)))
                    })
                    .child(meta_item("耗时", format!("{} ms", entry.duration_ms)))
                    .child(meta_item("存储位置", kind.relative_dir().to_owned())),
            );

        if kind == CallLogKind::Ai {
            let is_light = theme.mode == ThemeMode::Light;
            let code_bg = if is_light { rgb(0x1E2430).into() } else { theme.canvas };
            let code_fg = if is_light { rgb(0xE8EDF5).into() } else { theme.text };
            let prompt_fg = if is_light { rgb(0x60A5FA).into() } else { theme.accent_text() };
            let copy_fg = if is_light { rgb(0xCBD5E1).into() } else { theme.secondary_text() };
            detail = detail.child(
                div()
                    .p(px(9.))
                    .rounded(px(6.))
                    .bg(code_bg)
                    .when(!is_light, |el| el.border_1().border_color(theme.line_soft))
                    .flex()
                    .items_start()
                    .gap(px(8.))
                    .child(
                        div()
                            .flex_shrink_0()
                            .font_family("monospace")
                            .font_weight(FontWeight::BOLD)
                            .text_color(prompt_fg)
                            .child("$"),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .font_family("monospace")
                            .text_size(px(11.5))
                            .text_color(code_fg)
                            .whitespace_normal()
                            .child(mcp::preview(&entry.action, true)),
                    )
                    .child(
                        small_icon_button(
                            SharedString::from(format!("call-log-copy-cmd-{idx}")),
                            IconName::Copy,
                            tr("复制命令"),
                        )
                        .flex_shrink_0()
                        .text_color(copy_fg)
                        .when(is_light, |el| {
                            el.tint(gpui_kit::hsla(0.0, 0.0, 1.0, 0.12), rgb(0xFFFFFF).into())
                        })
                        .on_click(move |_, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(
                                copy_cmd_text.clone(),
                            ));
                            let _ = copy_cmd_app.update(cx, |app, cx| {
                                app.preferences
                                    .diagnostics
                                    .call_logs
                                    .show_notice("已复制命令", cx);
                                cx.notify();
                            });
                        }),
                    ),
            );
        }

        if !entry.summary.is_empty() {
            let note_label = if kind == CallLogKind::Mcp {
                tr("调用摘要")
            } else if entry.status == CallLogStatus::Success {
                tr("输出预览")
            } else {
                tr("错误摘要")
            };
            detail = detail.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(theme.secondary_text())
                            .child(note_label),
                    )
                    .child(
                        div()
                            .p(px(8.))
                            .rounded(px(6.))
                            .bg(theme.surface)
                            .border_1()
                            .border_color(theme.line_soft)
                            .flex()
                            .items_start()
                            .gap(px(8.))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .when(kind == CallLogKind::Mcp, |el| {
                                        el.font_family("monospace").text_size(px(11.5))
                                    })
                                    .when(kind == CallLogKind::Ai, |el| el.text_xs())
                                    .text_color(theme.text)
                                    .whitespace_normal()
                                    .child(mcp::preview(&entry.summary, true)),
                            )
                            .child(
                                small_icon_button(
                                    SharedString::from(format!("call-log-trace-copy-summary-{idx}")),
                                    IconName::Copy,
                                    tr("复制摘要"),
                                )
                                .flex_shrink_0()
                                .text_color(theme.secondary_text())
                                .on_click(move |_, _, cx| {
                                    cx.write_to_clipboard(ClipboardItem::new_string(
                                        copy_summary_text.clone(),
                                    ));
                                    let _ = copy_summary_app.update(cx, |app, cx| {
                                        app.preferences
                                            .diagnostics
                                            .call_logs
                                            .show_notice("已复制摘要", cx);
                                        cx.notify();
                                    });
                                }),
                            ),
                    ),
            );
        }

        content = content.child(detail);
    }

    div()
        .w_full()
        .min_w_0()
        .flex()
        .flex_row()
        .items_stretch()
        .when(idx > 0, |el| el.border_t_1().border_color(theme.line_soft))
        .when(expanded, |el| el.bg(theme.canvas.opacity(0.45)))
        .child(
            div()
                .w(px(118.))
                .flex_shrink_0()
                .pl(px(14.))
                .pr(px(4.))
                .pt(px(13.))
                .font_family("monospace")
                .text_size(px(11.))
                .text_color(theme.secondary_text())
                .whitespace_nowrap()
                .child(local_time_short(entry.created_at_ms, zone)),
        )
        .child(
            div()
                .w(px(24.))
                .flex_shrink_0()
                .flex()
                .flex_col()
                .items_center()
                .child(
                    div()
                        .w(px(1.5))
                        .h(px(16.))
                        .flex_shrink_0()
                        .when(idx > 0, |el| el.bg(theme.line)),
                )
                .child(
                    div()
                        .size(px(10.))
                        .flex_shrink_0()
                        .rounded_full()
                        .border_2()
                        .border_color(status_color)
                        .bg(theme.surface),
                )
                .child(
                    div()
                        .w(px(1.5))
                        .flex_1()
                        .min_h(px(14.))
                        .when(idx + 1 < total, |el| el.bg(theme.line)),
                ),
        )
        .child(content)
        .into_any_element()
}

#[allow(clippy::too_many_arguments)]
fn render_entry_row(
    idx: usize,
    entry: &CallLogEntry,
    kind: CallLogKind,
    show_client_col: bool,
    expanded: bool,
    same_count: usize,
    zone: &jiff::tz::TimeZone,
    theme: &KunTheme,
    app: WeakEntity<KunTerminalApp>,
) -> AnyElement {
    let (status_text, status_icon, status_color) = status_meta(entry.status, theme);
    let toggle_app = app.clone();
    let toggle_id = entry.id.clone();
    let trace_app = app.clone();
    let trace_entry_id = entry.id.clone();
    let trace_id_opt = entry.trace_id.clone();
    let host_text = if entry.host.is_empty() {
        "—".to_owned()
    } else {
        mcp::preview(&entry.host, false)
    };
    let hover_bg = theme.surface_hover;
    let action_text = if kind == CallLogKind::Ai {
        mcp::preview(&entry.action, false)
    } else {
        mcp::tool_label(&entry.action).to_owned()
    };
    let mcp_summary = if kind == CallLogKind::Mcp {
        mcp::preview(&entry.summary, false)
    } else {
        String::new()
    };

    let row_main = div()
        .id(SharedString::from(format!("call-log-row-{idx}")))
        .test_support()
        .w_full()
        .min_w_0()
        .px(px(12.))
        .py(px(8.))
        .flex()
        .items_center()
        .gap(px(10.))
        .cursor_pointer()
        .when(expanded, |el| el.bg(theme.primary_soft))
        .when(!expanded, |el| el.hover(move |s| s.bg(hover_bg)))
        .text_xs()
        .on_click(move |_, _, cx| {
            let _ = toggle_app.update(cx, |app, cx| {
                let v = app.preferences.diagnostics.call_logs.view_mut(kind);
                v.expanded_id = if v.expanded_id.as_deref() == Some(toggle_id.as_str()) {
                    None
                } else {
                    Some(toggle_id.clone())
                };
                cx.notify();
            });
        })
        .child(
            Icon::new(if expanded {
                IconName::ChevronDown
            } else {
                IconName::ChevronRight
            })
            .size(px(13.))
            .text_color(if expanded {
                theme.accent_text()
            } else {
                theme.muted_strong
            }),
        )
        .child(
            div()
                .w(px(102.))
                .flex_shrink_0()
                .font_family("monospace")
                .text_size(px(11.))
                .text_color(theme.secondary_text())
                .whitespace_nowrap()
                .child(local_time_short(entry.created_at_ms, zone)),
        )
        .child(if let Some(tid) = trace_id_opt {
            compact_button(SharedString::from(format!("call-log-trace-{idx}")), tid.clone())
                .ghost()
                .w(px(90.))
                .justify_start()
                .font_family("monospace")
                .text_size(px(11.))
                .text_color(theme.accent_text())
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    let _ = trace_app.update(cx, |app, cx| {
                        app.preferences.diagnostics.call_logs.trace = Some(TraceView {
                            kind,
                            trace_id: tid.clone(),
                            expanded_id: Some(trace_entry_id.clone()),
                            origin_id: Some(trace_entry_id.clone()),
                        });
                        cx.notify();
                    });
                })
                .into_any_element()
        } else {
            div()
                .w(px(90.))
                .flex_shrink_0()
                .font_family("monospace")
                .text_color(theme.muted_strong)
                .child("—")
                .into_any_element()
        })
        .when(show_client_col, |el| {
            let trimmed = entry.client.trim();
            if trimmed.is_empty() {
                el.child(
                    div()
                        .w(px(112.))
                        .flex_shrink_0()
                        .text_color(theme.muted_strong)
                        .child("—"),
                )
            } else {
                let client_text = mcp::preview(trimmed, false);
                let client_tip = client_text.clone();
                el.child(
                    div()
                        .id(SharedString::from(format!("call-log-client-{idx}")))
                        .w(px(112.))
                        .flex_shrink_0()
                        .truncate()
                        .text_color(theme.text)
                        .tooltip(move |window, cx| {
                            Tooltip::new(client_tip.clone()).build(window, cx)
                        })
                        .child(client_text),
                )
            }
        })
        .child(
            div()
                .w(px(116.))
                .flex_shrink_0()
                .font_weight(FontWeight::MEDIUM)
                .truncate()
                .child(host_text),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(
                    div()
                        .when(kind == CallLogKind::Ai, |el| {
                            el.flex_1().min_w_0().font_family("monospace")
                        })
                        .when(kind == CallLogKind::Mcp, |el| {
                            el.flex_shrink_0().font_weight(FontWeight::SEMIBOLD)
                        })
                        .truncate()
                        .child(action_text),
                )
                .when(kind == CallLogKind::Mcp && !mcp_summary.is_empty(), |el| {
                    el.child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_color(theme.secondary_text())
                            .truncate()
                            .child(mcp_summary),
                    )
                }),
        )
        .child(
            div()
                .w(px(64.))
                .flex_shrink_0()
                .flex()
                .items_center()
                .gap(px(4.))
                .text_color(status_color)
                .text_size(px(11.))
                .font_weight(FontWeight::MEDIUM)
                .child(Icon::new(status_icon).size(px(12.)))
                .child(status_text),
        )
        .child(
            div()
                .w(px(62.))
                .flex_shrink_0()
                .text_right()
                .font_family("monospace")
                .text_size(px(11.))
                .text_color(theme.secondary_text())
                .child(format_duration(entry.duration_ms)),
        );

    let mut wrapper = div()
        .w_full()
        .min_w_0()
        .flex()
        .flex_col()
        .when(idx > 0, |el| el.border_t_1().border_color(theme.line_soft))
        .child(row_main);

    if expanded {
        let meta_item = |label: &'static str, value: String| {
            div()
                .flex()
                .items_center()
                .gap(px(5.))
                .child(
                    div()
                        .text_size(px(11.))
                        .text_color(theme.secondary_text())
                        .child(tr(label)),
                )
                .child(
                    div()
                        .text_size(px(11.))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.text)
                        .child(value),
                )
        };
        let copy_cmd_text = entry.action.clone();
        let copy_cmd_app = app.clone();
        let copy_summary_text = entry.summary.clone();
        let copy_summary_app = app.clone();
        let copy_trace_app = app.clone();
        let open_trace_app = app.clone();
        let open_trace_entry_id = entry.id.clone();

        let mut detail = div()
            .id(SharedString::from(format!("call-log-detail-{idx}")))
            .test_support()
            .px(px(14.))
            .py(px(10.))
            .pl(px(36.))
            .bg(theme.canvas)
            .border_t_1()
            .border_color(theme.line_soft)
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(14.))
                    .child(meta_item("本地时间", local_time_full(entry.created_at_ms, zone)))
                    .child(meta_item(
                        if kind == CallLogKind::Ai {
                            "执行来源"
                        } else {
                            "工具名"
                        },
                        if kind == CallLogKind::Ai {
                            "AI Copilot".to_owned()
                        } else {
                            entry.action.clone()
                        },
                    ))
                    .child(meta_item("客户端", mcp::preview(&entry.client, false)))
                    .when_some(entry.transport.as_ref(), |el, transport| {
                        el.child(meta_item("传输通道", mcp::preview(transport, false)))
                    })
                    .when_some(entry.model.as_ref(), |el, model| {
                        el.child(meta_item("模型", mcp::preview(model, false)))
                    })
                    .when_some(entry.switched_user.as_ref(), |el, user| {
                        el.child(meta_item("切换用户", mcp::preview(user, false)))
                    })
                    .when_some(entry.queue_wait_ms.filter(|&w| w > 0), |el, wait_ms| {
                        el.child(meta_item("排队耗时", format_duration(wait_ms)))
                    })
                    .child(meta_item("耗时", format!("{} ms", entry.duration_ms)))
                    .child(meta_item("存储位置", kind.relative_dir().to_owned())),
            );

        if kind == CallLogKind::Ai {
            detail = detail.child(
                div()
                    .p(px(9.))
                    .rounded(px(6.))
                    .bg(theme.surface)
                    .border_1()
                    .border_color(theme.line_soft)
                    .flex()
                    .items_start()
                    .gap(px(8.))
                    .child(
                        div()
                            .flex_shrink_0()
                            .font_family("monospace")
                            .font_weight(FontWeight::BOLD)
                            .text_color(theme.accent_text())
                            .child("$"),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .font_family("monospace")
                            .text_size(px(11.5))
                            .whitespace_normal()
                            .child(mcp::preview(&entry.action, true)),
                    )
                    .child(
                        small_icon_button(
                            SharedString::from(format!("call-log-copy-cmd-{idx}")),
                            IconName::Copy,
                            tr("复制命令"),
                        )
                        .flex_shrink_0()
                        .text_color(theme.secondary_text())
                        .on_click(move |_, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(
                                copy_cmd_text.clone(),
                            ));
                            let _ = copy_cmd_app.update(cx, |app, cx| {
                                app.preferences
                                    .diagnostics
                                    .call_logs
                                    .show_notice("已复制命令", cx);
                                cx.notify();
                            });
                        }),
                    ),
            );
        }

        if !entry.summary.is_empty() {
            let note_label = if kind == CallLogKind::Mcp {
                tr("调用摘要")
            } else if entry.status == CallLogStatus::Success {
                tr("输出预览")
            } else {
                tr("错误摘要")
            };
            detail = detail.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(theme.secondary_text())
                            .child(note_label),
                    )
                    .child(
                        div()
                            .p(px(9.))
                            .rounded(px(6.))
                            .bg(theme.surface)
                            .border_1()
                            .border_color(theme.line_soft)
                            .flex()
                            .items_start()
                            .gap(px(8.))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .when(kind == CallLogKind::Mcp, |el| {
                                        el.font_family("monospace").text_size(px(11.5))
                                    })
                                    .when(kind == CallLogKind::Ai, |el| el.text_xs())
                                    .text_color(theme.text)
                                    .whitespace_normal()
                                    .child(mcp::preview(&entry.summary, true)),
                            )
                            .child(
                                small_icon_button(
                                    SharedString::from(format!("call-log-copy-summary-{idx}")),
                                    IconName::Copy,
                                    tr("复制摘要"),
                                )
                                .flex_shrink_0()
                                .text_color(theme.secondary_text())
                                .on_click(move |_, _, cx| {
                                    cx.write_to_clipboard(ClipboardItem::new_string(
                                        copy_summary_text.clone(),
                                    ));
                                    let _ = copy_summary_app.update(cx, |app, cx| {
                                        app.preferences
                                            .diagnostics
                                            .call_logs
                                            .show_notice("已复制摘要", cx);
                                        cx.notify();
                                    });
                                }),
                            ),
                    ),
            );
        }

        let lineage = if let Some(tid) = entry.trace_id.clone() {
            let tid_copy = tid.clone();
            let open_label = if same_count > 1 {
                format!("{} {same_count} {}", tr("查看同链路"), tr("条记录"))
            } else {
                tr("查看链路时间线").to_owned()
            };
            div()
                .pt(px(8.))
                .border_t_1()
                .border_color(theme.line_soft)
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
                        .text_size(px(11.))
                        .text_color(theme.secondary_text())
                        .child(tr("链路 ID"))
                        .child(
                            div()
                                .font_family("monospace")
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.text)
                                .child(tid.clone()),
                        )
                        .child(
                            small_icon_button(
                                SharedString::from(format!("call-log-copy-trace-{idx}")),
                                IconName::Copy,
                                tr("复制链路 ID"),
                            )
                            .text_color(theme.secondary_text())
                            .on_click(move |_, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(
                                    tid_copy.clone(),
                                ));
                                let _ = copy_trace_app.update(cx, |app, cx| {
                                    app.preferences
                                        .diagnostics
                                        .call_logs
                                        .show_notice("已复制链路 ID", cx);
                                    cx.notify();
                                });
                            }),
                        )
                        .child(
                            div()
                                .px(px(6.))
                                .py(px(1.))
                                .rounded(px(4.))
                                .bg(theme.surface)
                                .border_1()
                                .border_color(theme.line_soft)
                                .text_size(px(10.5))
                                .child(map_label(kind)),
                        ),
                )
                .child(
                    compact_button(
                        SharedString::from(format!("call-log-open-trace-{idx}")),
                        open_label,
                    )
                    .icon(IconName::ChevronRight)
                    .ghost()
                    .on_click(move |_, _, cx| {
                        let _ = open_trace_app.update(cx, |app, cx| {
                            app.preferences.diagnostics.call_logs.trace = Some(TraceView {
                                kind,
                                trace_id: tid.clone(),
                                expanded_id: Some(open_trace_entry_id.clone()),
                                origin_id: Some(open_trace_entry_id.clone()),
                            });
                            cx.notify();
                        });
                    }),
                )
        } else {
            div()
                .pt(px(8.))
                .border_t_1()
                .border_color(theme.line_soft)
                .text_size(px(11.))
                .text_color(theme.muted_strong)
                .child(tr("历史日志未记录链路 ID（无法自动关联时间线）"))
        };
        detail = detail.child(lineage);

        wrapper = wrapper.child(detail);
    }

    wrapper.into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_entry(id: &str, trace_id: &str, created_at_ms: i64) -> CallLogEntry {
        CallLogEntry {
            id: id.to_owned(),
            trace_id: Some(trace_id.to_owned()),
            created_at_ms,
            host: "staging".to_owned(),
            action: "exec_command".to_owned(),
            summary: String::new(),
            status: CallLogStatus::Success,
            duration_ms: 10,
            client: "test".to_owned(),
            model: None,
            switched_user: None,
            raw_status: None,
            transport: None,
            queue_wait_ms: None,
        }
    }

    #[test]
    fn sorted_trace_entries_orders_newest_first_and_reverses_ties() {
        let entries = vec![
            sample_entry("oldest", "T-1", 100),
            sample_entry("tie-a", "T-1", 200),
            sample_entry("other", "T-2", 999),
            sample_entry("tie-b", "T-1", 200),
            sample_entry("newest", "T-1", 300),
        ];
        let ids: Vec<&str> = sorted_trace_entries(&entries, "T-1")
            .into_iter()
            .map(|e| e.id.as_str())
            .collect();
        assert_eq!(ids, vec!["newest", "tie-b", "tie-a", "oldest"]);
    }
}
