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
        "新建快捷命令或别名" => "New command or alias",
        "新建切换用户" => "New switch user",
        "当前服务器" => "Current server",
        "分组共享" => "Group shared",
        "全局命令" => "Global commands",
        "其他分组" => "Other groups",
        "服务器私有" => "Server only",
        "全局" => "Global",
        "分组" => "Group",
        "适用范围" => "Scope",
        "适用终端" => "Shells",
        "选择服务器" => "Select server",
        "选择服务器分组" => "Select server group",
        "请选择所属服务器" => "Select a server",
        "请选择所属服务器。" => "Select a server.",
        "请选择所属服务器分组" => "Select a server group",
        "请选择所属服务器分组。" => "Select a server group.",
        "在此范围新建命令" => "New command in this scope",
        "该范围暂无命令" => "No commands in this scope yet",
        "显示全部" => "Show all",
        "当前终端没有适用的别名" => "No aliases apply to this terminal",
        "已被更高优先级覆盖" => "Overridden by narrower scope",
        "不适用于当前终端" => "Not used by this terminal",
        "编辑命令" => "Edit command",
        "保存后，所有绑定此命令的连接都会使用新内容。" => {
            "Saving updates this command for all linked connections."
        }
        "普通命令" => "Plain",
        "多步交互" => "Interactive",
        "命令名称（留空时按目标用户命名）" => "Name (defaults to the target user)",
        "切换用户" => "Switch user",
        "切换方式" => "Method",
        "直接切换" => "Direct su",
        "经 root 中转" => "Via root",
        "sudo" => "sudo",
        "设为 root" => "Use root",
        "改用免密" => "Use passwordless",
        "保留已存密码" => "Keep saved password",
        "目标用户" => "Target user",
        "例如 root、deploy" => "e.g. root, deploy",
        "目标用户（如 capaa、deploy）" => "Target user (e.g. capaa, deploy)",
        "root 密码" => "Root password",
        "sudo 密码（免密可留空）" => "sudo password (optional for NOPASSWD)",
        "留空则按免密 (NOPASSWD) 执行" => "Leave blank for passwordless (NOPASSWD)",
        "认证成功后，直接进入 root 登录 Shell。仅在可信 Linux 主机使用。" => {
            "Starts a root login shell after authentication. Use only on trusted Linux hosts."
        }
        "使用目标用户密码认证（当前已是 root 时自动免密）。仅在可信 Linux 主机使用。" => {
            "Authenticates with the target user's password (passwordless if already root). Use only on trusted Linux hosts."
        }
        "root 认证成功后，服务器会继续切换到目标用户。仅在可信 Linux 主机使用。" => {
            "After root authentication, the server switches to the target user. Use only on trusted Linux hosts."
        }
        "优先尝试免密提权；若主机要求验证，则无回显输入上方密码。" => {
            "Tries passwordless sudo first; enters the password above without echo if required."
        }
        "免密模式（NOPASSWD）；若主机要求密码将提示补充。" => {
            "Passwordless mode (NOPASSWD); prompts you to add a password if the host requires one."
        }
        "root 认证成功后，服务器会直接切换到目标用户。" => {
            "After root authentication, the server switches directly to the target user."
        }
        "仅在可信的 Linux 主机上使用。" => "Use only on trusted Linux hosts.",
        "正在切换到" => "Switching to",
        "正在验证用户" => "Verifying user",
        "请等待终端空闲后再切换用户" => {
            "Wait for the terminal to be idle before switching users."
        }
        "切换用户命令已修改，请重新选择" => {
            "The switch command changed. Select it again."
        }
        "已切换到" => "Switched to",
        "找不到目标用户，请检查用户名" => {
            "Target account not found. Check the username."
        }
        "root 认证失败或服务器不允许此认证方式" => {
            "Root authentication failed or the server blocked this method"
        }
        "目标用户认证失败或服务器不允许此认证方式" => {
            "Target account authentication failed or the server blocked this method"
        }
        "sudo 认证失败或当前账号无提权权限" => {
            "sudo authentication failed or this account lacks permission"
        }
        "此服务器需要 sudo 密码，请编辑命令填写密码" => {
            "This server requires a sudo password. Edit the command to add one."
        }
        "服务器的 su 不支持 --session-command，未发送密码" => {
            "The server's su lacks --session-command. No password was sent."
        }
        "目标 Shell 未就绪，请检查目标用户的登录权限和 Shell 配置" => {
            "The target shell did not start. Check the account's login access and shell settings."
        }
        "实际用户与目标用户不符，已停止切换" => {
            "Account mismatch. Switch stopped."
        }
        "未能确认切换结果，请用 whoami 核对当前用户" => {
            "Switch not verified. Check the current user with whoami."
        }
        "已中断切换，请核对当前用户" => "Switch interrupted. Check the current user.",
        "切换用户需要 Linux、Bash 和 su，未发送密码" => {
            "Switching users requires Linux, Bash and su. No password was sent."
        }
        "切换用户需要 Linux、Bash 和 sudo，未发送密码" => {
            "Switching users requires Linux, Bash and sudo. No password was sent."
        }
        "切换用户超时，未发送密码" => "Switch timed out. No password was sent.",
        "切换用户已中断，未发送密码" => "Switch interrupted. No password was sent.",
        "请输入有效的目标用户名。" => "Enter a valid target username.",
        "经 root 中转时目标用户不能是 root，请改用「直接切换」。" => {
            "Via-root mode requires a non-root target user. Use Direct su instead."
        }
        "经 root 中转时目标用户不能是 root，请改用直接切换。" => {
            "Via-root mode requires a non-root target user. Use Direct su instead."
        }
        "密码不能包含换行或其他控制字符。" => {
            "Passwords cannot contain line breaks or control characters."
        }
        "请输入 root 密码。" => "Enter the root password.",
        "请输入目标用户密码。" => "Enter the target user's password.",
        "快捷命令标识无效" => "Invalid quick command ID",
        "添加步骤" => "Add step",
        "添加密码步骤" => "Add password step",
        "删除步骤" => "Remove step",
        "等待文本" => "Wait for text",
        "等待" => "Wait for",
        "留空立即发送" => "Leave blank to send immediately",
        "发送内容" => "Text to send",
        "等待密码提示" => "Waiting for a password prompt",
        "等待提示" => "Waiting for a prompt",
        "等待登录提示符" => "Waiting for the shell prompt",
        "取消 · Esc" => "Cancel · Esc",
        "每步自动回车。仅在可信主机上运行。" => {
            "Each step sends Enter. Use only on trusted hosts."
        }
        "每个步骤都需要填写发送内容。" => "Enter text to send for every step.",
        "除第一步外，必须填写等待文本。" => {
            "Only the first step can have an empty prompt."
        }
        "密码提示请使用密码步骤。" => "Use a password step for password prompts.",
        "步骤请使用单行文本，等待文本不能超过 512 字节。" => {
            "Use one line per step. Prompts must be 512 bytes or fewer."
        }
        "等待提示超时，快捷命令已停止" => {
            "Command stopped. Timed out waiting for a prompt."
        }
        "未收到预期提示，快捷命令已停止" => "Command stopped. Unexpected prompt.",
        "认证或授权失败，快捷命令已停止" => {
            "Command stopped. Authentication or authorization failed."
        }
        "发送失败，快捷命令已停止" => {
            "Command stopped. Could not write to the terminal."
        }
        "找不到指定的快捷命令" => "Quick command not found",
        "请重新设置快捷命令密码" => "Set the quick command password again",
        "解密快捷命令密码失败" => "Could not decrypt the quick command password",
        "快捷命令步骤标识无效" => "Invalid quick command step ID",
        "请填写快捷命令密码" => "Enter the quick command password",
        "加密快捷命令密码失败" => "Could not encrypt the quick command password",
        "读取命令配置失败" => "Could not load quick commands",
        "登录后自动运行快捷命令" => "Run a quick command after login",
        "不运行" => "Don't run",
        "原命令已删除或不可用，保存后将解除绑定。" => {
            "The command is unavailable. Saving will remove the binding."
        }
        "目标主机或账号已更改，请重新选择登录命令。" => {
            "Host or account changed. Select the login command again."
        }
        "请先在终端的快捷命令面板中新建命令。" => {
            "Create a command in the terminal’s Commands panel first."
        }
        "此命令会向服务器发送密码，请确认主机可信。" => {
            "This command sends a password to the server. Use only on trusted hosts."
        }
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
        "搜索服务器、IP、用户名或分组，支持拼音首字母" => {
            "Search server, IP, username or group, including pinyin initials"
        }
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
        "别名" => "Alias",
        "新建别名" => "New alias",
        "编辑别名" => "Edit alias",
        "复制别名" => "Duplicate alias",
        "删除别名" => "Delete alias",
        "启用别名" => "Enable alias",
        "已复制别名" => "Duplicated alias",
        "已删除别名" => "Deleted alias",
        "展开为" => "Expands to",
        "适用 Shell" => "Shells",
        "全部 Shell" => "All shells",
        "启用并同步" => "Enable and sync",
        "在所有匹配的会话中启用或停用" => {
            "Enable or disable in all matching sessions"
        }
        "等待提示超时，未确认别名是否生效" => {
            "Timed out waiting for the prompt. Alias changes are unconfirmed."
        }
        "命令将以明文保存到配置文件，清空历史不会删除它。请先移除敏感信息。" => {
            "This command will be saved as plain text in your configuration and kept after you clear history. Remove sensitive information first."
        }
        "启用" => "Enabled",
        "已停用" => "Disabled",
        "注入预览" => "Injection preview",
        "应用到当前会话" => "Apply to current session",
        "未确认新 Shell，请在空闲提示符下点击「应用到当前会话」" => {
            "Could not confirm the new shell. At an idle prompt, click “Apply to current session”."
        }
        "别名，例如 ll" => "Alias, e.g. ll",
        "展开为，例如 ls -l" => "Expands to, e.g. ls -l",
        "为常用命令创建别名，例如 ll → ls -l" => {
            "Create aliases for common commands, e.g. ll → ls -l"
        }
        "不适用于当前 Shell" => "Not used by this shell",
        "当前 Shell 没有适用的别名" => "No aliases for this shell",
        "检测到已存在" => "Already exists",
        "当前会话冲突" => "Session conflict",
        "当前 Shell 暂不支持自动注入" => {
            "Alias injection is not supported for this shell"
        }
        "请先回到空闲的命令提示符" => "Return to an idle command prompt first",
        "当前 Shell 没有可用的命令别名" => "No command aliases apply to this shell",
        "填写有效的别名、展开内容并选择 Shell 后显示注入命令。" => {
            "Enter a valid alias and expansion and pick a shell to preview the injected command."
        }
        "别名会同步到匹配的会话。切换用户后，确认新 Shell 就绪时会重新检查冲突并应用别名。若未生效，请在空闲提示符下点击「应用到当前会话」。" => {
            "Aliases sync to matching sessions. After you switch users, KunTerminal checks for conflicts and applies aliases once the new shell is ready. If needed, click “Apply to current session” at an idle prompt."
        }
        "别名仅在当前 Shell 中定义，不会修改 Shell 启动文件或注册表。" => {
            "Aliases are defined only in the current shell. Shell profiles and the registry stay unchanged."
        }
        "命令别名" => "Command aliases",
        "自动应用已关闭。可手动应用到当前会话，或在「快捷操作」中开启自动应用。" => {
            "Automatic application is off. Apply aliases to the current session manually or enable automatic application in Quick Actions."
        }
        "请填写别名" => "Enter an alias",
        "展开内容不能为空" => "Expansion cannot be empty",
        "展开内容不能与别名相同" => "Expansion cannot be the same as the alias",
        "展开内容不能包含换行或其他控制字符" => {
            "Expansion cannot contain line breaks or control characters"
        }
        "请至少选择一种适用的 Shell" => "Select at least one shell",
        "不支持的 Shell 类型" => "Unsupported shell type",
        "适用的 Shell 不能重复" => "Shells cannot repeat",
        "PowerShell 展开内容暂不支持 { }" => "PowerShell expansions cannot contain { }",
        "cmd 展开内容不能包含 & | < > ^ % $" => {
            "cmd expansions cannot contain & | < > ^ % $"
        }
        "别名只能包含字母、数字、_ . -，且以字母或下划线开头" => {
            "Aliases may contain letters, digits, _ . - and start with a letter or underscore"
        }
        "别名不能超过 32 个字符" => "Aliases must be 32 characters or fewer",
        "展开内容不能超过 512 个字符" => "Expansions must be 512 characters or fewer",
        "说明不能超过 120 个字符" => "Descriptions must be 120 characters or fewer",
        "放大当前窗格" => "Zoom active pane",
        "放大窗格" => "Zoom pane",
        "还原分屏" => "Restore split",
        "已放大" => "Zoomed",
        "均分窗格" => "Equalize panes",
        "拆分为独立标签" => "Move pane to new tab",
        "关闭其他窗格" => "Close other panes",
        "重新连接" => "Reconnect",
        "并入当前分屏（右侧）" => "Merge into split (right)",
        "并入当前分屏（下方）" => "Merge into split (bottom)",
        "在右侧分屏打开" => "Open in right split",
        "在下方分屏打开" => "Open in bottom split",
        "在左侧分屏" => "Split left",
        "在右侧分屏" => "Split right",
        "在上方分屏" => "Split top",
        "在下方分屏" => "Split bottom",
        "拖动调整比例，双击均分" => "Drag to resize, double-click to equalize",
        "已将标签并入分屏" => "Merged tab into split",
        "已将窗格拆分为独立标签" => "Moved pane to new tab",
        "切换此窗格服务器" => "Switch pane server",
        "重连" => "Reconnect",
        "已切换窗格服务器" => "Switched pane server",
        "已切换为本地终端" => "Switched pane to local terminal",
        "分屏布局与快照" => "Split layouts & snapshots",
        "预设布局" => "Layout presets",
        "左右双栏" => "Two columns",
        "上下双栏" => "Two rows",
        "主从 1+2" => "Main + 2",
        "四宫格" => "2×2 grid",
        "同主机分屏继承当前目录" => "Inherit working directory on same-host split",
        "基于 OSC 7 自动切换目录" => "Auto cd via OSC 7 directory tracking",
        "命名工作区快照" => "Workspace snapshots",
        "输入快照名称…" => "Snapshot name…",
        "保存当前" => "Save",
        "保存当前分屏组合，后续可一键恢复" => "Save current split layout to restore anytime",
        "恢复" => "Restore",
        "删除快照" => "Delete snapshot",
        "移出到独立窗口" => "Move pane to new window",
        "移入其他窗口分屏" => "Move into other window split",
        "已套用预设布局" => "Applied split layout preset",
        "已保存分屏快照" => "Saved split snapshot",
        "已恢复分屏快照" => "Restored split snapshot",
        "已删除分屏快照" => "Deleted split snapshot",
        "已将窗格移出到独立窗口" => "Moved pane to new window",
        "已将窗格并入其他窗口分屏" => "Merged pane into other window split",
        "部分连接配置已移除，已改为本地终端打开。" => {
            "Some saved connections were removed and opened as local terminals."
        }
        "字体、外观、交互与本地 Shell" => "Fonts, appearance, interaction and local shell",
        "字体、外观、交互与 SSH 会话" => "Fonts, appearance, interaction and SSH session",
        "字体、外观、交互与 SSH 传输" => "Fonts, appearance, interaction and SSH transfers",
        "SSH 保活与自动重连" => "SSH keepalive & auto-reconnect",
        "SSH 连接与传输" => "SSH connections & transfers",
        "1–20 次" => "1–20 times",
        "1–300 秒" => "1–300 s",
        "不小于初始间隔" => "≥ initial delay",
        "外观与排版" => "Appearance & typography",
        "交互与剪贴板" => "Interaction & clipboard",
        "缓冲区与本地 Shell" => "Buffer & local shell",
        "终端实时预览" => "Live terminal preview",
        "跟随应用皮肤" => "Follow app skin",
        "行高倍率" => "Line height",
        "减小行高" => "Decrease line height",
        "增大行高" => "Increase line height",
        "恢复 1.25" => "Reset 1.25",
        "光标样式" => "Cursor style",
        "块状" => "Block",
        "下划线" => "Underline",
        "竖线" => "Beam",
        "光标闪烁" => "Cursor blink",
        "开启后终端聚焦时以固定频率闪烁，失焦后自动保持空心框。" => {
            "Blinks while the terminal is focused; unfocused panes keep a hollow outline."
        }
        "终端配色方案" => "Terminal color scheme",
        "可独立于应用皮肤指定深色或浅色终端配色。" => {
            "Pick a dark or light terminal palette independently from the app skin."
        }
        "选中文本自动复制" => "Copy on select",
        "拖选或双击单词时自动写入剪贴板；关闭后仍可用快捷键或右键菜单复制。" => {
            "Automatically copy dragged or double-clicked text. Shortcuts and the context menu still copy when off."
        }
        "右键点击行为" => "Right-click action",
        "在生产主机上可改为「弹出菜单」或「无操作」，避免误触右键直接粘贴执行命令。" => {
            "Switch to Menu or None on production hosts to prevent accidental paste-and-run."
        }
        "直接粘贴" => "Paste",
        "弹出菜单" => "Menu",
        "无操作" => "None",
        "多行粘贴前确认" => "Confirm multiline paste",
        "粘贴包含换行符的文本时弹出预览确认，防止误粘贴多条命令。" => {
            "Show a preview confirmation before pasting text containing newlines."
        }
        "确认粘贴多行内容？" => "Paste multiple lines?",
        "粘贴" => "Paste",
        "划选文本显示「问 AI」浮标" => "Show Ask AI pill on selection",
        "关闭后划选终端文本不再弹出浮标，仍可使用快捷键或菜单向 AI 提问。" => {
            "Hide the floating Ask AI button after dragging. Shortcuts and menus still work."
        }
        "Option 键作为 Meta 键" => "Use Option as Meta",
        "Alt 键作为 Meta 键" => "Use Alt as Meta",
        "开启后 Option + 字母/退格将发送 ESC 前缀，方便 Bash/Zsh 按词跳转与删除。" => {
            "Send ESC-prefixed sequences for Option + key/backspace for word motion and deletion."
        }
        "开启后 Alt + 字母/退格将发送 ESC 前缀，方便终端命令行编辑。" => {
            "Send ESC-prefixed sequences for Alt + key/backspace for shell line editing."
        }
        "回滚缓冲区行数" => "Scrollback lines",
        "保留在内存中的历史输出行数，可设置 500–100000 行，修改后即时生效。" => {
            "History lines kept in memory (500–100,000). Applies immediately."
        }
        "回滚缓冲区行数须为 500–100000 之间的整数。" => {
            "Scrollback lines must be an integer between 500 and 100,000."
        }
        "终端提示音 (Bell)" => "Terminal bell",
        "收到 BEL 控制字符（\\x07）时的提示方式，系统提示音在不支持的平台上自动回退为视觉闪烁。" => {
            "How to signal BEL (\\x07). System sound falls back to visual flash on unsupported platforms."
        }
        "静音" => "Off",
        "视觉闪烁" => "Visual flash",
        "系统提示音" => "System sound",
        "默认本地 Shell" => "Default local shell",
        "对新建本地终端标签生效，留空则自动检测系统默认 Shell。" => {
            "Applies to new local tabs. Leave empty to auto-detect the system shell."
        }
        "留空自动检测系统默认 Shell" => "Leave empty to auto-detect system shell",
        "本地终端启动目录" => "Local starting directory",
        "对新建本地终端标签生效，支持 ~ 前缀；目录不存在时自动回退到用户主目录。" => {
            "Applies to new local tabs. Supports ~; falls back to home if missing."
        }
        "留空默认使用用户主目录 (~)" => "Leave empty for home directory (~)",
        "选择目录" => "Choose folder",
        "选择本地终端启动目录" => "Choose starting directory for local terminals",
        "搜索缓冲区" => "Find in buffer",
        "清空终端" => "Clear terminal",
        _ => return None,
    })
}
