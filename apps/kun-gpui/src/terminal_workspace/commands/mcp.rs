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
        if !kun_core::mcp_command_eligible(&command) {
            let message = if english() {
                "Use a named, single-line command without interactive prompts or control characters. Shell syntax is supported."
            } else {
                "请选择有名称的单行命令，不支持交互式步骤和控制字符。可使用管道等 Shell 语法。"
            };
            window.push_notification(warning_notification(message, cx), cx);
            return;
        }
        let (title, note, action) = if english() {
            (
                "Allow MCP clients to request this command on any shared server?",
                "Clients can see its name. Check for sensitive information. Depending on your MCP policy, this command can run without further approval.",
                "Allow",
            )
        } else {
            (
                "允许 MCP 客户端在所有已授权服务器上申请执行此命令？",
                "客户端可看到命令名称。请确认不含敏感信息。根据当前 MCP 限制程度，命令可能无需再次确认即可执行。",
                "允许",
            )
        };
        let name = if command.title.is_empty() {
            &command.name
        } else {
            &command.title
        };
        let details = format!("{name}\n{}\n\n{note}", command.command);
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
