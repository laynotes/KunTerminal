pub(super) fn translate(label: &str) -> Option<&'static str> {
    Some(match label {
        "无匹配" => "No matches",
        "上一个匹配 · Shift+Enter" => "Previous match · Shift+Enter",
        "下一个匹配 · Enter" => "Next match · Enter",
        "关闭搜索 · Esc" => "Close search · Esc",
        "⌘ + 单击打开链接" => "⌘ + click to open link",
        "Ctrl + 单击打开链接" => "Ctrl + click to open link",
        "AI 助手" => "AI Copilot",
        "说明（可选）" => "Description (optional)",
        "新建快捷命令或分组" => "New command or group",
        "恢复内置命令" => "Restore built-in commands",
        "清除搜索" => "Clear search",
        "说明" => "Description",
        "命令分组" => "Command group",
        "选择已有分组" => "Choose an existing group",
        "命令操作" => "Command actions",
        "隐藏内置命令" => "Hide built-in command",
        "删除自定义命令" => "Delete custom command",
        "在此分组新建命令" => "New command in this group",
        "删除分组" => "Delete group",
        "已删除分组" => "Deleted group",
        "已删除命令" => "Deleted command",
        "该分组暂无命令" => "No commands in this group yet",
        "添加命令" => "Add command",
        "终端未返回有效退出码。" => "The terminal did not return a valid exit code.",
        "命令输出超过 1 MiB，可在终端查看完整输出。" => {
            "Command output exceeded 1 MiB. View the full output in the terminal."
        }
        "终端未连接或仍在等待上一条命令。" => {
            "The terminal is disconnected or still waiting for the previous command."
        }
        "命令包含无法发送到终端的控制字符。" => {
            "The command contains control characters that cannot be sent to the terminal."
        }
        "已取消命令。" => "Command canceled.",
        "终端连接已关闭。" => "The terminal connection has closed.",
        "会话已关闭" => "Session closed",
        "会话已断开" => "Session disconnected",
        "会话已退出" => "Session exited",
        "会话正常退出" => "Session exited normally",
        "会话被信号终止" => "Session terminated by signal",
        "远端 Shell 等待输入超时，已自动注销（SSH 心跳不算输入）" => {
            "Shell logged out. Keepalives don't count as input"
        }
        "SSH 网络连接中断" => "SSH network connection lost",
        "SSH 心跳超时，服务器未响应" => {
            "SSH keepalive timed out. The server did not respond"
        }
        "服务器已关闭 SSH 会话，未提供退出状态" => {
            "The server closed the SSH session without an exit status"
        }
        "SSH 会话已断开，原因未知" => "SSH session disconnected for an unknown reason",
        "按 Enter 重连" => "Press Enter to reconnect",
        "正在重新连接 SSH…" => "Reconnecting to SSH…",
        "SSH 已重新连接" => "SSH reconnected",
        "已启动本地终端会话" => "Local terminal session started",
        "创建本地终端失败。" => "Could not start the local terminal.",
        "已水平分屏终端" => "Split terminal side by side",
        "已垂直分屏终端" => "Split terminal top and bottom",
        _ => return None,
    })
}
