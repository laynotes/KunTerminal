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
        "端口转发" => "Port forwarding",
        "找不到该转发规则对应的 SSH 连接配置。" => {
            "Could not find the SSH connection profile for this rule."
        }
        "保存端口转发失败。" => "Could not save port forwarding rules.",
        "已启动端口转发" => "Started port forward",
        "端口转发失败。" => "Port forward failed.",
        "打开 ↗" => "Open ↗",
        "检测到服务" => "Service detected",
        "映射到本地" => "Map locally",
        "切换连接" => "Switch connection",
        "在线连接" => "Online",
        "其他服务器" => "Other servers",
        "当前" => "Active",
        "请先在连接管理中添加 SSH 服务器" => "Add an SSH server in Connections first",
        "检测到的服务" => "Detected services",
        "来自终端输出" => "from terminal output",
        "映射" => "Map",
        "转发规则" => "Forward rules",
        "+ 新建" => "+ New",
        "还没有转发规则" => "No forward rules yet",
        "点击「+ 新建」添加规则，或在终端启动服务后自动识别" => {
            "Click “+ New” to add a rule, or start a service in the terminal to auto-detect it"
        }
        "正在启动…" => "Starting…",
        "未启动" => "Stopped",
        "更多" => "More",
        "复制本地地址" => "Copy local address",
        "复制远端地址" => "Copy remote address",
        "方向" => "Direction",
        "规则域" => "Scope",
        "私有" => "Private",
        "共享" => "Shared",
        "已被私有规则覆盖" => "Overridden by private rule",
        "应用于该分组下所有连接；若与私有规则端口冲突，优先使用私有规则。" => {
            "Applies to all connections in this group; private rules take priority on port conflicts."
        }
        "本地转发 (-L)" => "Local (-L)",
        "远端转发 (-R)" => "Remote (-R)",
        "远端服务 → 本地访问" => "Remote service → Local access",
        "本地服务 → 远端访问" => "Local service → Remote access",
        "编辑" => "Edit",
        "重启" => "Restart",
        "停止" => "Stop",
        "启动" => "Start",
        "远端" => "Remote",
        "本地主机" => "Local host",
        "本地端口" => "Local port",
        "远端主机" => "Remote host",
        "远端端口" => "Remote port",
        "例如 Vite dev" => "e.g. Vite dev",
        "编辑端口转发" => "Edit port forward",
        "新建端口转发" => "New port forward",
        "请输入 1–65535 之间的本地端口" => "Enter a local port between 1 and 65535",
        "请输入 1–65535 之间的远端端口" => "Enter a remote port between 1 and 65535",
        "创建并启动" => "Create & Start",
        "连接建立后自动启动" => "Auto-start after connecting",
        "启动后打开浏览器" => "Open in browser after starting",
        "仅本机可访问。本地绑定 127.0.0.1 时，局域网内其他设备不会连接到此端口。" => {
            "Only accessible on this machine. Binding to 127.0.0.1 prevents other devices on the LAN from connecting."
        }
        "注意：绑定非 127.0.0.1 地址可能会向局域网内其他设备暴露端口。" => {
            "Warning: Binding outside 127.0.0.1 exposes this port to other devices on your network."
        }
        "远端绑定 127.0.0.1 时仅服务器本机可访问；如需公网或局域网访问请填 0.0.0.0 并在服务器 sshd 开启 GatewayPorts。" => {
            "Binding to 127.0.0.1 on the server is reachable only from the server itself. To expose it externally, use 0.0.0.0 and enable GatewayPorts in sshd."
        }
        "远端绑定非 127.0.0.1 地址需服务器 sshd 开启 GatewayPorts（否则仍仅限服务器本机），且可能对外暴露你的本地服务。" => {
            "Warning: Binding outside 127.0.0.1 requires GatewayPorts in sshd and may expose your local service externally."
        }
        "SSH 连接已断开" => "SSH connection closed",
        "本地监听套接字已关闭" => "Local listener socket closed",
        "远端主机地址不能为空" => "Remote host cannot be empty",
        "缺少端口转发规则 ID" => "Missing port forward rule ID",
        "仅服务器本机可访问（服务器未开启 GatewayPorts）" => {
            "Only reachable on server localhost (GatewayPorts is disabled)"
        }
        "服务器禁止远端端口监听（PermitListen=none）" => {
            "Server forbids remote port listening (PermitListen=none)"
        }
        _ => return None,
    })
}
