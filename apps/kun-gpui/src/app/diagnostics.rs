use gpui_kit::assets::IconName;
use gpui_kit::component::Icon;
use gpui_kit::component::button::ButtonVariants;
use gpui_kit::{
    AnyElement, AppContext, ClipboardItem, Context, FontWeight, WeakEntity, div, prelude::*, px,
};

use super::KunTerminalApp;
use crate::diagnostics::{self, Event};
use crate::i18n::tr;
use crate::feedback::Timed;
use crate::theme::KunTheme;
use crate::views::controls::{compact_button, toggle_button};

#[derive(Default)]
pub(crate) struct Center {
    events: Vec<Event>,
    service: bool,
    connections: usize,
    tabs: usize,
    crash_only: bool,
    confirm_clear: bool,
    notice: Option<Timed<&'static str>>,
    pending: Option<gpui_kit::Task<()>>,
}

impl KunTerminalApp {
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
                    Err(_) => center.show_notice("读取诊断日志失败", cx),
                }
                center.pending = None;
                cx.notify();
            });
        }));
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
                let message = if result.is_ok() {
                    "诊断报告已导出"
                } else {
                    "诊断报告导出失败"
                };
                app.preferences.diagnostics.show_notice(message, cx);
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
            let message = if diagnostics::clear(self.config_store.config_dir()).is_ok() {
                center.events.clear();
                "诊断日志已清空"
            } else {
                "清空诊断日志失败"
            };
            center.show_notice(message, cx);
        }
        cx.notify();
    }
}

impl Center {
    fn show_notice(&mut self, message: &'static str, cx: &mut Context<KunTerminalApp>) {
        self.notice = Some(Timed::new(message, cx, |app| {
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

    pub(crate) fn render(&self, theme: &KunTheme, app: WeakEntity<KunTerminalApp>) -> AnyElement {
        let refresh = app.clone();
        let copy = app.clone();
        let export = app.clone();
        let clear = app.clone();
        let cancel = app.clone();
        let mut list = self.visible().peekable();
        let empty = list.peek().is_none();
        let tools = div()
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
                            cx.write_to_clipboard(ClipboardItem::new_string(state.report()));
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
            )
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
                    .when(self.confirm_clear, |b| b.danger())
                    .on_click(move |_, _, cx| {
                        let _ = clear.update(cx, |app, cx| app.clear_diagnostics(cx));
                    }),
                )
            })
            .when(self.confirm_clear, |row| {
                row.child(compact_button("diagnostic-cancel", tr("取消")).on_click(
                    move |_, _, cx| {
                        let _ = cancel.update(cx, |app, cx| {
                            app.preferences.diagnostics.confirm_clear = false;
                            cx.notify();
                        });
                    },
                ))
            });
        let filters = [
            (false, "diagnostic-all", "全部事件"),
            (true, "diagnostic-crash", "崩溃与异常退出"),
        ]
        .map(|(flag, id, label)| {
            let app = app.clone();
            toggle_button(id, tr(label), self.crash_only == flag, theme).on_click(
                move |_, _, cx| {
                    let _ = app.update(cx, |app, cx| {
                        let center = &mut app.preferences.diagnostics;
                        center.crash_only = flag;
                        center.confirm_clear = false;
                        center.notice = None;
                        cx.notify();
                    });
                },
            )
        });
        let description = tr(
            "本地记录事件类型、时间和异常代码位置，可导出最近 300 条。报告不含主机地址、终端内容或凭据。",
        );
        let mut panel = div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .p(px(16.))
            .rounded(px(8.))
            .border_1()
            .border_color(theme.line)
            .bg(theme.surface)
            .text_xs()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(7.))
                    .child(
                        Icon::new(IconName::Activity)
                            .size(px(16.))
                            .text_color(theme.accent_text()),
                    )
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(tr("诊断中心")),
                    ),
            )
            .child(self.summary())
            .child(div().text_color(theme.secondary_text()).child(description))
            .child(tools)
            .when_some(self.notice.as_deref().copied(), |el, text| {
                el.child(div().text_color(theme.secondary_text()).child(tr(text)))
            })
            .child(div().flex().flex_wrap().gap(px(6.)).children(filters));
        if empty {
            panel = panel.child(div().text_color(theme.secondary_text()).child(tr(
                if self.pending.is_some() {
                    "正在加载…"
                } else {
                    "暂无诊断记录"
                },
            )));
        }
        panel
            .children(list.take(50).map(|e| {
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(8.))
                    .pt(px(8.))
                    .border_t_1()
                    .border_color(theme.line_soft)
                    .child(div().text_color(theme.secondary_text()).child(e.time()))
                    .child(div().text_color(theme.accent_text()).child(tr(if e.daemon {
                        "会话服务"
                    } else {
                        "桌面端"
                    })))
                    .child(
                        div()
                            .text_color(if e.kind.crash() {
                                theme.error_text()
                            } else {
                                theme.text
                            })
                            .child(format!("{}{}", tr(e.kind.label()), e.location())),
                    )
            }))
            .when(self.visible().count() > 50, |el| {
                el.child(
                    div()
                        .text_color(theme.secondary_text())
                        .child(tr("列表显示前 50 条，导出可查看全部筛选记录。")),
                )
            })
            .into_any_element()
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
            window.click("settings-tab-3", cx);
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
}
