//! One broker for all windows. Desktop prompts have no counterpart in the MCP API.
use std::collections::VecDeque;

use gpui_kit::{App, Context, Global, PromptLevel, Window, component::WindowExt};
use kun_core::mcp::{Approval, Event, Record, Service};

use super::{KunTerminalApp, MainTab, SettingsTab};
use crate::{persistence::DesktopRuntime, views::controls::error_notification};

pub(crate) fn t(zh: &'static str, en: &'static str) -> &'static str {
    if crate::i18n::english() { en } else { zh }
}

#[derive(Default)]
pub(crate) struct State {
    pub enabled: bool,
    pub clients: usize,
    pub service: Option<Service>,
    pub recent: VecDeque<(String, Record)>,
    generation: u64,
    prompting: bool,
}

impl Global for State {}

pub(super) fn register_window(enabled: bool, cx: &mut Context<KunTerminalApp>) {
    if !cx.has_global::<State>() {
        cx.set_global(State::default());
        if enabled {
            start(cx);
        }
    }
    cx.observe_global::<State>(|app, cx| {
        app.config_info.state.settings.mcp_enabled = cx.global::<State>().enabled;
        if app.current_tab == MainTab::Settings && app.settings_tab == SettingsTab::Mcp {
            cx.notify();
        }
    })
    .detach();
}

pub(crate) fn stop(cx: &mut App) {
    if cx.has_global::<State>() {
        let state = cx.global_mut::<State>();
        state.generation += 1;
        state.clients = 0;
        state.enabled = false;
        state.service = None;
    }
}

fn start(cx: &mut App) {
    let config = cx.global::<DesktopRuntime>().config.clone();
    let state = cx.global_mut::<State>();
    state.enabled = true;
    let Ok((service, events)) = Service::start(config) else {
        return;
    };
    state.service = Some(service);
    let generation = state.generation;
    cx.spawn(async move |cx| {
        while let Ok(event) = events.recv().await {
            let active = cx.update(|cx| {
                if cx.global::<State>().generation != generation {
                    return false;
                }
                match event {
                    Event::Clients(n) => cx.global_mut::<State>().clients = n,
                    Event::Confirm(request) => confirm(request, cx),
                    Event::Record(record) => {
                        let recent = &mut cx.global_mut::<State>().recent;
                        let time = jiff::ZonedDateTime::now().strftime("%H:%M:%S").to_string();
                        recent.push_front((time, record));
                        recent.truncate(50);
                    }
                }
                true
            });
            if !active {
                break;
            }
        }
    })
    .detach();
}

fn confirm(request: Approval, cx: &mut App) {
    if !request.pending() {
        return;
    }
    if cx.global::<State>().prompting {
        // A previously cancelled/timed-out native sheet may still be visible.
        request.busy();
        return;
    }
    let Some(handle) = cx
        .active_window()
        .or_else(|| cx.windows().into_iter().next())
    else {
        return; // fail closed while resident with no approval surface
    };
    let heading = if request.production {
        t(
            "MCP 请求在生产服务器执行命令",
            "MCP request on a production server",
        )
    } else {
        t("MCP 请求执行快捷命令", "MCP quick command request")
    };
    // Show the saved endpoint and exact command. Never display caller-provided text.
    let clean = |s: &str| {
        s.chars()
            .filter(|c| {
                !c.is_control() && !matches!(*c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
            })
            .collect::<String>()
    };
    let detail = format!(
        "{}  ·  {}\n\n{}\n\n{}",
        clean(&request.server),
        clean(&request.endpoint),
        request.command,
        t(
            "仅批准本次操作，45 秒后自动失效。",
            "This request expires after 45 seconds."
        )
    );
    let Ok(response) = handle.update(cx, |_, window, cx| {
        window.activate_window();
        window.prompt(
            PromptLevel::Warning,
            heading,
            Some(&detail),
            &[t("拒绝", "Deny"), t("仅执行一次", "Run once")],
            cx,
        )
    }) else {
        return;
    };
    cx.global_mut::<State>().prompting = true;
    cx.spawn(async move |cx| {
        let approved = response.await.ok() == Some(1);
        cx.update(|cx| {
            cx.global_mut::<State>().prompting = false;
            request.respond(approved);
        });
    })
    .detach();
}

impl KunTerminalApp {
    pub(crate) fn set_mcp(&mut self, enabled: bool, window: &mut Window, cx: &mut Context<Self>) {
        if enabled == cx.global::<State>().enabled {
            return;
        }
        let mut settings = self.config_info.state.settings.clone();
        settings.mcp_enabled = enabled;
        if !enabled {
            // Close the listener even if persisting the preference fails.
            stop(cx);
        }
        if !self.save_preferences(settings, &["mcpEnabled"], cx) {
            window.push_notification(
                error_notification(
                    t(
                        "无法保存 MCP 设置，请检查配置目录权限。",
                        "Could not save MCP settings. Check directory permissions.",
                    ),
                    cx,
                ),
                cx,
            );
            return;
        }
        if enabled {
            start(cx);
        }
    }
}
