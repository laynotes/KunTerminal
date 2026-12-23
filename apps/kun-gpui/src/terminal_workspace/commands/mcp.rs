use super::*;
use crate::i18n::english;
use crate::views::controls::warning_notification;
use gpui_kit::PromptLevel;

pub(super) fn access_label(allowed: bool) -> &'static str {
    match (allowed, english()) {
        (false, false) => "允许 MCP 调用",
        (false, true) => "Allow MCP requests",
        (true, false) => "撤销 MCP 授权",
        (true, true) => "Revoke MCP access",
    }
}

impl TerminalWorkspace {
    pub(super) fn toggle_mcp_command(
        &mut self,
        id: &str,
        allow: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(command) = self
            .command_panel
            .state
            .commands
            .iter()
            .find(|c| c.id == id)
            .cloned()
        else {
            return;
        };
        if !allow {
            self.set_mcp_command_access(&command, false, window, cx);
            return;
        }
        let Some(kind) = kun_core::mcp_command_kind(&command) else {
            let message = if english() {
                "Use a named single-line command or the standard switch-user template. Custom multi-step prompts and control characters are not supported."
            } else {
                "请选择有名称的单行命令或标准「切换用户」命令，不支持其他自定义交互步骤和控制字符。"
            };
            window.push_notification(warning_notification(message, cx), cx);
            return;
        };
        let (title, note, action, body_line) = match kind {
            kun_core::McpCommandKind::Command => (
                if english() {
                    "Allow MCP clients to request this command on any shared server?"
                } else {
                    "允许 MCP 客户端在所有已授权服务器上申请执行此命令？"
                },
                if english() {
                    "Clients can see its name. Check for sensitive information. Depending on your MCP policy, this command can run without further approval."
                } else {
                    "客户端可看到命令名称。请确认不含敏感信息。根据当前 MCP 限制程度，命令可能无需再次确认即可执行。"
                },
                if english() { "Allow" } else { "允许" },
                command.command.clone(),
            ),
            kun_core::McpCommandKind::SwitchUser { target } => (
                if english() {
                    "Allow MCP clients to use this switch-user command on shared servers?"
                } else {
                    "允许 MCP 客户端在已授权服务器上调用此切换用户命令？"
                },
                if english() {
                    "KunTerminal enters the password over SSH with echo disabled and does not share it with clients. On connections set to Open, clients can elevate automatically."
                } else {
                    "桌面端通过 SSH 无回显输入密码，不会发送给客户端。在设为「放开」的服务器上，客户端可自动提权执行。"
                },
                if english() { "Allow" } else { "允许" },
                kun_core::switch_user::resolve_switch(&command)
                    .map(|plan| plan.display())
                    .unwrap_or_else(|| format!("su - {target}")),
            ),
        };
        let name = if command.title.is_empty() {
            &command.name
        } else {
            &command.title
        };
        let details = format!("{name}\n{body_line}\n\n{note}");
        let answer = window.prompt(
            PromptLevel::Warning,
            title,
            Some(&details),
            &[tr("取消"), action],
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            if answer.await.ok() == Some(1) {
                let _ = this.update_in(cx, |ws, window, cx| {
                    ws.set_mcp_command_access(&command, true, window, cx)
                });
            }
        })
        .detach();
    }

    fn set_mcp_command_access(
        &mut self,
        expected: &CustomCommand,
        allow: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut applied = false;
        if self.change_commands(
            |state| {
                // A second window may have replaced the action during confirmation.
                if let Some(command) = state.commands.iter_mut().find(|c| c.id == expected.id)
                    && (!allow || command == expected)
                {
                    command.mcp_allowed = allow;
                    applied = true;
                }
            },
            cx,
        ) && !applied
        {
            let message = if english() {
                "The command changed. Review the current command and try again."
            } else {
                "命令已变更，请检查最新内容后重试。"
            };
            window.push_notification(warning_notification(message, cx), cx);
        }
    }
}
