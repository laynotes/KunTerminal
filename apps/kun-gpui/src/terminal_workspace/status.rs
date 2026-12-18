//! Live, focused-pane metadata. Updating the clock never invalidates the terminal grid.
#[cfg(test)]
mod tests;

use super::*;
use crate::i18n::{english, tr};
use crate::persistence::DesktopRuntime;
use crate::terminal_view::su_target;
use crate::views::controls::{micro_button, notice_notification};
use gpui_kit::component::menu::DropdownMenu;
use gpui_kit::{Anchor, ClipboardItem, Task};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

fn t(zh: &'static str, en: &'static str) -> &'static str {
    if english() { en } else { zh }
}

pub(super) struct StatusBar {
    workspace: WeakEntity<TerminalWorkspace>,
    tick: Option<Task<()>>,
    probe: Option<Task<()>>,
    session: String,
    rtt: Option<u32>,
    polled: Option<Instant>,
}

fn elapsed(start: &str, now: u64) -> Option<String> {
    let start = start.parse::<u64>().ok().filter(|&n| n > 0)?;
    let seconds = now.saturating_sub(start);
    Some(format!(
        "{:02}:{:02}:{:02}",
        seconds / 3600,
        seconds / 60 % 60,
        seconds % 60
    ))
}

fn short(value: &str, limit: usize) -> String {
    if value.chars().count() <= limit {
        return value.into();
    }
    let left = limit / 2;
    let right = value.chars().count() - (limit - left - 1);
    format!(
        "{}…{}",
        value.chars().take(left).collect::<String>(),
        value.chars().skip(right).collect::<String>()
    )
}

#[derive(Clone)]
struct Target {
    pane: String,
    session: String,
}

impl Target {
    // A popup can outlive a tab switch, a disconnect or a reattachment.
    fn current(&self, ws: &TerminalWorkspace, cx: &App) -> Option<Entity<TerminalView>> {
        let pane = ws.focused_pane_entity()?;
        let view = pane.read(cx);
        (view.pane_id == self.pane
            && view.session_id == self.session
            && view.status == TerminalSessionStatus::Active
            && !self.session.is_empty())
        .then_some(pane)
    }
}

struct SwitchOption {
    id: String,
    target: String,
    label: String,
}

fn switch_options(state: &CommandState, preferred: Option<&str>) -> Vec<SwitchOption> {
    let mut options: Vec<_> = state
        .commands
        .iter()
        .filter_map(|cmd| {
            let target = su_target(cmd)?;
            let name = if cmd.title.is_empty() {
                &cmd.name
            } else {
                &cmd.title
            };
            let label = if name.trim().is_empty() || name == target {
                target.to_owned()
            } else {
                format!("{}  ·  {target}", short(name, 28))
            };
            let label = state
                .groups
                .iter()
                .find(|group| !cmd.group_id.is_empty() && group.id == cmd.group_id)
                .map_or_else(
                    || label.clone(),
                    |group| format!("{}  /  {label}", short(&group.name, 16)),
                );
            Some(SwitchOption {
                id: cmd.id.clone(),
                target: target.into(),
                label,
            })
        })
        .collect();
    // Distinguish duplicate names before sorting by recent use, so their
    // numbering stays stable even when the selected item moves to the top.
    let mut counts = HashMap::new();
    for entry in &options {
        *counts.entry(entry.label.clone()).or_insert(0usize) += 1;
    }
    for (index, entry) in options.iter_mut().enumerate() {
        if counts[&entry.label] > 1 {
            entry.label = format!("#{}  {}", index + 1, entry.label);
        }
    }
    options.sort_by_key(|entry| Some(entry.id.as_str()) != preferred);
    options
}

impl TerminalWorkspace {
    fn open_session_forwards(
        &mut self,
        origin: &Target,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let valid = origin.current(self, cx).is_some()
            && self.recovery.session(&origin.pane).is_some_and(|session| {
                session.id == origin.session
                    && self
                        .app
                        .read_with(cx, |app, _| {
                            app.saved_ssh_connection(&session.connection_id)
                                .is_some_and(|profile| files::same_server(session, &profile))
                        })
                        .unwrap_or(false)
            });
        if !valid {
            window.push_notification(
                warning_notification(tr("SSH 连接配置已移除或目标已更改，请重新连接。"), cx),
                cx,
            );
            return;
        }
        self.port_forwards.clear_selected_connection();
        self.set_drawer(Some(Drawer::Forwards), window, cx);
    }

    fn switch_user(
        &mut self,
        origin: &Target,
        option: &SwitchOption,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(pane) = origin.current(self, cx) else {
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
        };
        let Some(connection) = pane.read(cx).connection_id.clone() else {
            return;
        };
        if pane.update(cx, |view, cx| {
            view.run_switch_command(&option.id, &option.target, cx)
        }) {
            self.recent_switch.insert(connection, option.id.clone());
        }
        self.focus_active_terminal(window, cx);
    }
}

impl StatusBar {
    pub(super) fn new(workspace: WeakEntity<TerminalWorkspace>) -> Self {
        Self {
            workspace,
            tick: None,
            probe: None,
            session: String::new(),
            rtt: None,
            polled: None,
        }
    }

    fn refresh(
        &mut self,
        session: &str,
        ssh: bool,
        backend: Arc<dyn SessionBackend>,
        cx: &mut Context<Self>,
    ) {
        if self.session != session {
            self.session = session.to_owned();
            self.rtt = None;
            self.probe = None;
            self.polled = None;
        }
        if session.is_empty() {
            return;
        }
        // Re-arm on render only, so a hidden workspace stops polling.
        if self.tick.is_none() {
            self.tick = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                let _ = this.update(cx, |bar, cx| {
                    bar.tick = None;
                    cx.notify();
                });
            }));
        }
        if !ssh
            || self.probe.is_some()
            || self
                .polled
                .is_some_and(|last| last.elapsed() < Duration::from_secs(30))
        {
            return;
        }
        self.polled = Some(Instant::now());
        let id = session.to_owned();
        let probe = cx.background_spawn(async move {
            let ms = backend.round_trip_ms(&id);
            (id, ms)
        });
        self.probe = Some(cx.spawn(async move |this, cx| {
            let (id, ms) = probe.await;
            let _ = this.update(cx, |bar, cx| {
                if bar.session == id {
                    bar.rtt = ms;
                    bar.probe = None;
                    cx.notify();
                }
            });
        }));
    }

    fn user_menu(
        &self,
        label: Button,
        origin: Target,
        profile: String,
    ) -> impl IntoElement + use<> {
        let workspace = self.workspace.clone();
        label.dropdown_caret(true).dropdown_menu_with_anchor(
            Anchor::BottomLeft,
            move |mut menu, _, cx| {
                let Some(runtime) = cx.try_global::<DesktopRuntime>() else {
                    return menu;
                };
                let config = runtime.config.load_readonly().state;
                let Some(owner) = workspace.upgrade() else {
                    return menu;
                };
                let ws = owner.read(cx);
                let Some(session) = ws
                    .recovery
                    .session(&origin.pane)
                    .filter(|s| s.id == origin.session)
                else {
                    return menu;
                };
                let bound = config
                    .connections
                    .iter()
                    .find(|c| files::same_server(session, c))
                    .map(|c| c.login_command_id.as_str())
                    .filter(|id| !id.is_empty());
                let recent = ws.recent_switch.get(&profile).map(String::as_str);
                let options = switch_options(&config.commands, recent.or(bound));
                menu = menu.scrollable(true);
                if !options.is_empty() {
                    menu = menu.label(tr("切换用户"));
                    for option in options {
                        let ws = workspace.clone();
                        let origin = origin.clone();
                        let title = if bound == Some(option.id.as_str()) {
                            format!("{}  ·  {}", t("登录时运行", "On login"), option.label)
                        } else {
                            option.label.clone()
                        };
                        menu =
                            menu.item(PopupMenuItem::new(title).on_click(move |_, window, cx| {
                                let _ = ws.update(cx, |ws, cx| {
                                    ws.switch_user(&origin, &option, window, cx)
                                });
                            }));
                    }
                    menu = menu.separator();
                }
                let ws = workspace.clone();
                menu.item(
                    PopupMenuItem::new(t("新建切换用户命令", "New switch user command"))
                        .icon(Icon::new(IconName::Plus))
                        .on_click(move |_, window, cx| {
                            let _ = ws.update(cx, |ws, cx| ws.new_switch_command(window, cx));
                        }),
                )
            },
        )
    }
}

impl Render for StatusBar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(workspace) = self.workspace.upgrade() else {
            return div().into_any_element();
        };
        let ws = workspace.read(cx);
        let Some(pane) = ws.focused_pane_entity() else {
            return div().into_any_element();
        };
        let view = pane.read(cx);
        let ssh = view.connection_id.is_some();
        let live = view.status == TerminalSessionStatus::Active;
        let session_id = view.session_id.clone();
        let origin = Target {
            pane: view.pane_id.clone(),
            session: view.session_id.clone(),
        };
        let info = ws
            .recovery
            .session(&view.pane_id)
            .filter(|info| info.id == view.session_id);
        let theme = KunTheme::for_skin(ws.theme_skin);
        let backend = ws.backend.clone();
        let width = f32::from(window.viewport_size().width) - SIDEBAR_WIDTH;
        let compact = width < 780.;
        let (dot, kind) = match view.status {
            TerminalSessionStatus::Connecting => (theme.warning, tr("连接中...")),
            TerminalSessionStatus::Closed => (theme.muted_strong, tr("已断开")),
            TerminalSessionStatus::Active if ssh => (theme.success, "SSH"),
            TerminalSessionStatus::Active => (theme.success, tr("本地")),
        };
        let mut bar = div()
            .id("session-status")
            .h(px(30.))
            .w_full()
            .flex_shrink_0()
            .border_t_1()
            .border_color(theme.line_soft)
            .bg(theme.surface)
            .px(px(10.))
            .gap(px(5.))
            .flex()
            .items_center()
            .overflow_hidden()
            .text_xs()
            .text_color(theme.secondary_text())
            .child(div().size(px(6.)).rounded_full().bg(dot).flex_shrink_0())
            .child(kind);
        if !live {
            let title = view.display_title();
            self.refresh("", false, backend, cx);
            return bar.child(title).into_any_element();
        }
        if let Some(info) = info.filter(|i| ssh && !i.host.is_empty()) {
            let host = info.host.clone();
            let tip = format!(
                "{}  ·  {}@{}  ·  {}",
                info.name,
                info.username,
                host,
                t("点击复制地址", "Click to copy host")
            );
            bar = bar.child(
                micro_button("status-host", short(&host, if compact { 15 } else { 26 }))
                    .ghost()
                    .px(px(4.))
                    .tooltip(tip)
                    .on_click(move |_, window, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(host.clone()));
                        window.push_notification(
                            notice_notification(t("已复制服务器地址", "Host copied"), cx),
                            cx,
                        );
                    }),
            );
        }
        let reported = view.reported_user();
        let login = info.map(|s| s.username.as_str()).filter(|s| !s.is_empty());
        let user = reported.or(login).unwrap_or("—");
        let account = if reported.is_some() {
            short(user, 18)
        } else {
            format!("{} {}", t("登录", "Login"), short(user, 14))
        };
        let hint = if reported.is_some() {
            t("当前用户", "Current user")
        } else {
            t(
                "登录账号，尚未确认当前用户",
                "Login account. Current user unconfirmed",
            )
        };
        let switchable = ssh && !matches!(view.shell_os.as_str(), "windows" | "macos");
        let user_btn = micro_button("status-user", account.clone())
            .ghost()
            .px(px(5.))
            .tooltip(if switchable {
                format!("{hint}  ·  {user}  ·  {}", tr("切换用户"))
            } else {
                format!("{hint}  ·  {user}")
            })
            .when(user == "root", |b| {
                b.bg(theme.danger_soft)
                    .text_color(theme.error_text())
                    .tint(theme.danger_soft, theme.error_text())
            });
        bar = if let Some(profile) = view.connection_id.clone().filter(|_| switchable) {
            bar.child(self.user_menu(user_btn, origin.clone(), profile))
        } else {
            bar.child(
                div()
                    .text_color(if user == "root" {
                        theme.error_text()
                    } else {
                        theme.secondary_text()
                    })
                    .child(account),
            )
        };
        let cwd = view.reported_directory().map(ToString::to_string);
        let directory = cwd.as_deref().unwrap_or_else(|| {
            if view.shell_os == "windows" {
                t("目录未知", "Folder unknown")
            } else {
                t("启用目录联动", "Track folder")
            }
        });
        let reveal = cwd.is_some();
        let directory_tip = if !reveal {
            t(
                "仅为当前 Bash 或 Zsh 会话启用 Shell 集成",
                "Enable shell integration for this Bash or Zsh session",
            )
            .into()
        } else if ssh {
            format!(
                "{}  ·  {directory}",
                t("用登录账号在 SFTP 中打开", "Open in SFTP as the login user")
            )
        } else {
            directory.to_owned()
        };
        let folder = div().flex_1().min_w_0().overflow_hidden().child(
            if (reveal && !ssh) || view.shell_os == "windows" {
                div()
                    .truncate()
                    .child(directory.to_owned())
                    .into_any_element()
            } else {
                let ws = self.workspace.clone();
                let origin = origin.clone();
                micro_button(
                    "status-directory",
                    short(directory, if compact { 16 } else { 36 }),
                )
                .ghost()
                .px(px(4.))
                .tooltip(directory_tip)
                .on_click(move |_, window, cx| {
                    let _ = ws.update(cx, |ws, cx| {
                        if origin.current(ws, cx).is_none() {
                            return;
                        }
                        if reveal {
                            if let Some(index) = ws
                                .tabs
                                .iter()
                                .position(|tab| tab.focused_pane_id == origin.pane)
                            {
                                ws.open_tab_files(index, true, window, cx);
                            }
                        } else {
                            ws.setup_history_integration(window, cx);
                        }
                    });
                })
                .into_any_element()
            },
        );
        bar = bar.child(folder);
        if let Some(id) = view.connection_id.as_ref() {
            let count = cx
                .try_global::<DesktopRuntime>()
                .map_or(0, |r| r.port_forwards.running_count_for_connection(id));
            let ws = self.workspace.clone();
            bar = bar.child(
                micro_button("status-forwards", count.to_string())
                    .ghost()
                    .px(px(5.))
                    .tooltip(t(
                        "当前服务器运行中的转发",
                        "Running forwards on this server",
                    ))
                    .icon(IconName::ArrowLeftRight)
                    .on_click(move |_, window, cx| {
                        let _ = ws.update(cx, |ws, cx| {
                            ws.open_session_forwards(&origin, window, cx);
                        });
                    }),
            );
        }
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        let duration = info.and_then(|i| elapsed(&i.started_at, now));
        self.refresh(&session_id, ssh, backend, cx);
        if ssh && width >= 490. {
            let rtt = self
                .rtt
                .map_or_else(|| "— ms".to_owned(), |n| format!("{n} ms"));
            bar = bar.child(
                div()
                    .id("status-latency")
                    .flex_shrink_0()
                    .px(px(4.))
                    .tooltip(|window, cx| {
                        Tooltip::new(t(
                            "SSH 往返延迟，每 30 秒测量一次",
                            "SSH round trip, measured every 30s",
                        ))
                        .build(window, cx)
                    })
                    .child(rtt),
            );
        }
        bar.when(width >= 610., |b| {
            b.children(duration.map(|d| {
                div()
                    .id("status-elapsed")
                    .mx(px(4.))
                    .flex_shrink_0()
                    .child(d)
            }))
        })
        .when(!compact, |b| b.child("UTF-8"))
        .into_any_element()
    }
}
