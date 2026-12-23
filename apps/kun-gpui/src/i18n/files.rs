pub(super) fn translate(label: &str) -> Option<&'static str> {
    Some(match label {
        // Cloud IDE
        "展开文件树" => "Show file tree",
        "折叠文件树" => "Hide file tree",
        "刷新文件树" => "Refresh file tree",
        "选择服务器连接…" => "Choose a server…",
        "搜索服务器…" => "Search servers…",
        "暂无 SSH 连接" => "No SSH connections",
        "新建文件或目录" => "New file or folder",
        "新建文件" => "New file",
        "输入目录路径" => "Enter folder path",
        "文件资源管理器" => "Explorer",
        "切换远端文件用户" => "Switch user for remote files",
        "切换远端文件用户？" => "Switch user for remote files?",
        "切换终端用户" => "Switch terminal user",
        "同步文件树用户" => "Use file tree account",
        "同步文件树目录到终端" => "Change terminal directory to file tree folder",
        "此主机暂无切换用户命令" => "No saved user switches for this host",
        "临时 sudo 用户…" => "Temporary sudo account…",
        "登录账号" => "Login",
        "登录时运行" => "On login",
        "切换期间文件又被修改，已保留原用户和文件。" => {
            "Files changed during the switch. Your account and open files are unchanged."
        }
        "远端无法以目标用户启动 sftp-server。" => {
            "Could not start sftp-server as the requested user."
        }
        "远端用户身份验证失败。" => "Remote user authentication failed.",
        "远端不支持所选切换方式。" => {
            "The remote host does not support this switch method."
        }
        "重新读取" => "Reload",
        "关闭其他" => "Close others",
        "关闭全部" => "Close all",
        "未保存" => "Unsaved",
        "保存中" => "Saving",
        "保存到远端 · ⌘S / Ctrl+S" => "Save to server · ⌘S / Ctrl+S",
        "问 AI" => "Ask AI",
        "解释" => "Explain",
        "查错" => "Find problems",
        "生成修改" => "Suggest changes",
        "附加选区" => "Attach selection",
        "附加文件片段" => "Attach file excerpt",
        "文件内容已变化，请重新打开「问 AI」菜单。" => {
            "File changed. Reopen the Ask AI menu."
        }
        "最多 8 KiB" => "Up to 8 KiB",
        "请结合行号解释这段代码或配置的作用。" => {
            "Explain what this code or configuration does, referring to the line numbers."
        }
        "请检查这段代码或配置，按行号说明问题、影响和修复建议。" => {
            "Review this code or configuration. Give line numbers, impact, and a fix for each issue."
        }
        "请根据这段代码或配置生成最小修改，并说明如何验证。" => {
            "Suggest a minimal change to this code or configuration and explain how to verify it."
        }
        "已截断" => "Truncated",
        "此文件路径不支持作为 AI 附件。" => {
            "This file cannot be attached to an AI request."
        }
        "当前文件为空，暂无内容可附加。" => {
            "This file is empty. There is nothing to attach."
        }
        "AI 已更新远端文件，已保留编辑器中的本地修改。" => {
            "AI updated the remote file. Your local edits are preserved in the editor."
        }
        "正在读取远端内容…" => "Loading remote content…",
        "打开一个文件开始编辑" => "Open a file to start editing",
        "从左侧文件树打开文本文件" => {
            "Choose a text file from the file tree on the left"
        }
        "先从左侧选择 SSH 主机" => "Select an SSH host on the left first",
        "收起终端" => "Collapse terminal",
        "展开终端" => "Expand terminal",
        "打开终端" => "Open terminal",
        "结束 IDE 终端会话" => "End IDE terminal session",
        "目录为空" => "Empty folder",
        "复制路径" => "Copy path",
        "删除远端文件" => "Delete remote file",
        "使用服务器授权的用户进行文件操作。" => {
            "Use an account authorized by the server to manage files."
        }
        "切换主机？" => "Switch hosts?",
        "切换后会关闭当前文件，未保存的修改将丢弃。" => {
            "Switching will close open files and discard unsaved changes."
        }
        "切换" => "Switch",
        "关闭所选标签？" => "Close selected tabs?",
        "未保存的修改将丢弃。" => "Unsaved changes will be lost.",
        "重新读取远端文件？" => "Reload the remote file?",
        "已重新读取远端文件。" => "Remote file reloaded.",
        "文件在读取期间又被修改。" => "The file changed again while it was being read.",
        "文件已保存。" => "File saved.",
        "请先保存或关闭修改过的文件。" => "Save or close modified files first.",
        "sudo 口令（可选）" => "sudo password (optional)",
        "请输入有效的文件名。" => "Enter a valid file name.",

        // File manager
        "在终端打开当前目录" => "Open current folder in terminal",
        "在终端打开此目录" => "Open this folder in terminal",
        "打开服务器文件（SFTP）" => "Open server files (SFTP)",
        "在 SFTP 中打开当前目录" => "Open current folder in SFTP",
        "启用 Bash / Zsh 目录联动…" => "Enable Bash / Zsh folder tracking…",
        "进入目录" => "Change directory",
        "当前终端不支持自动切换目录" => {
            "This terminal cannot change directories automatically"
        }
        "SSH 连接配置已移除或目标已更改，请重新连接。" => {
            "This SSH profile was removed or its target changed. Reconnect to continue."
        }
        "请先完成正在进行的连接或文件操作。" => {
            "Finish the current connection or file operation first."
        }
        "仅支持无控制字符的 UTF-8 绝对目录和 Unix Shell。" => {
            "Requires a Unix shell and an absolute UTF-8 path without control characters."
        }
        "删除所选条目" => "Delete selected items",
        "选择当前列表中的所有条目" => "Select all items in this list",
        "选择" => "Select",
        "保留两者时，新内容将保存为" => {
            "If you keep both, the new item will be saved as"
        }
        "个项目" => "items",
        "左侧仍连接" => "Left pane still connected to",
        "右侧仍连接" => "Right pane still connected to",
        "已连接到" => "Connected to",
        "文件连接已关闭" => "File connection closed",
        "删除预览已失效" => "The deletion preview has expired",
        "已创建目录" => "Folder created",
        "已重命名" => "Item renamed",
        "已传输" => "Transferred",
        "快捷目录" => "Quick folders",
        "快捷目录名称" => "Quick folder name",
        "本地目录路径" => "Local folder path",
        "远程目录路径" => "Remote folder path",
        "搜索快捷目录" => "Search quick folders",
        "收藏当前目录" => "Bookmark current folder",
        "编辑此快捷目录" => "Edit this quick folder",
        "编辑快捷目录" => "Edit quick folder",
        "添加快捷目录" => "Add quick folder",
        "我的收藏" => "Saved folders",
        "最近访问" => "Recent",
        "暂无快捷目录" => "No quick folders yet",
        "未找到匹配的快捷目录" => "No matching folders",
        "点击星标收藏当前目录，常用路径会显示在这里。" => {
            "Bookmark the current folder with the star to keep common paths here."
        }
        "名称" => "Name",
        "本地目录" => "Local folder",
        "远程目录" => "Remote folder",
        "留空则不切换本地窗口" => "Leave empty to leave the local pane unchanged",
        "留空则仅保存本地目录" => "Leave empty to save only the local folder",
        "填入左侧当前目录" => "Use left pane folder",
        "填入右侧当前目录" => "Use right pane folder",
        "适用范围" => "Applies to",
        "当前服务器" => "This server",
        "当前分组" => "This group",
        "所有远程服务器" => "All remote servers",
        "本地目录在所有本地窗口可用。" => {
            "Local folders are available in every local pane."
        }
        "置顶到工具栏" => "Pin to toolbar",
        "连接后默认进入此目录" => "Open this folder after connecting",
        "删除快捷目录" => "Delete quick folder",
        "添加" => "Add",
        "当前没有可用的远程服务器。" => "No remote server is available.",
        "当前没有可用的分组。" => "No group is available.",
        "请输入本地或远程目录。" => "Enter a local or remote folder.",
        "已存在相同路径的快捷目录。" => {
            "A quick folder with these paths already exists."
        }
        "路径不能包含控制字符。" => "Paths cannot contain control characters.",
        "请输入绝对路径或 ~ 开头的路径。" => {
            "Enter an absolute path or a path starting with ~."
        }

        // File operation names and errors emitted by kun-core.
        "FTP 主机无可用地址。" => "No address is available for the FTP host.",
        "FTP 保存锁不可用" => "The FTP save lock is unavailable",
        "FTP 参数包含非法字符。" => "The FTP parameter contains invalid characters.",
        "FTP 路径必须为 UTF-8。" => "FTP paths must be UTF-8.",
        "SFTP 传输的目标路径不匹配" => "SFTP destination path mismatch",
        "SFTP 通道已关闭" => "SFTP channel closed",
        "不是普通文件或目录" => "is not a regular file or directory",
        "上传 FTP 文件" => "Upload FTP file",
        "下载 FTP 文件" => "Download FTP file",
        "传输字节数与源文件大小不一致" => {
            "The number of bytes transferred differs from the source file size."
        }
        "保存 FTP 文件" => "Save FTP file",
        "保存本地文件" => "Save local file",
        "保存远端文件" => "Save remote file",
        "关闭远端临时文件" => "Close temporary remote file",
        "关闭远端文件" => "Close remote file",
        "写入传输数据" => "Write transfer data",
        "写入文件失败" => "Could not write file",
        "写入远端文件" => "Write remote file",
        "切换远端文件用户失败" => "Could not switch user for remote files",
        "切换远端文件用户超时。" => "Timed out switching user for remote files.",
        "创建 FTP 临时目录" => "Create temporary FTP folder",
        "创建 FTP 目录" => "Create FTP folder",
        "创建传输临时目录" => "Create temporary transfer folder",
        "创建本地临时文件" => "Create temporary local file",
        "创建本地临时目录" => "Create temporary local folder",
        "创建本地目录" => "Create local folder",
        "创建远端临时文件" => "Create temporary remote file",
        "创建远端目录" => "Create remote folder",
        "初始化 SFTP 失败" => "Could not initialize SFTP",
        "删除 FTP 条目" => "Delete FTP item",
        "删除本地条目" => "Delete local item",
        "删除远端条目" => "Delete remote item",
        "刷新文件失败" => "Could not flush file",
        "原子保存远端文件" => "Save remote file atomically",
        "启动 SFTP 子系统超时" => "Timed out starting the SFTP subsystem",
        "定位 FTP 目录" => "Locate FTP folder",
        "定位本地文件" => "Locate local file",
        "定位本地目录" => "Locate local folder",
        "定位远端文件" => "Locate remote file",
        "定位远端目录" => "Locate remote folder",
        "打开 SFTP 通道失败" => "Could not open SFTP channel",
        "打开本地文件" => "Open local file",
        "打开远端文件" => "Open remote file",
        "文件名无法用于远端路径" => "This file name cannot be used in a remote path.",
        "文本超过 8 MiB。" => "The text exceeds 8 MiB.",
        "无法上传文件" => "Could not upload file",
        "无法传输 FTP 条目" => "Could not transfer FTP item",
        "无法使用该文件名作为目标路径" => {
            "This file name cannot be used as a destination path."
        }
        "无法删除根目录。" => "The root folder cannot be deleted.",
        "无法将目录复制到自身或其子目录。" => {
            "A folder cannot be copied into itself or one of its subfolders."
        }
        "无法操作 FTP 根目录。" => "This operation is unavailable on the FTP root folder.",
        "无法操作根目录或无效路径。" => {
            "This operation is unavailable for the root folder or an invalid path."
        }
        "无法重命名根目录。" => "The root folder cannot be renamed.",
        "服务器不支持原子覆盖。" => "The server does not support atomic replacement.",
        "服务器不支持原子覆盖，请选择保留两者" => {
            "The server does not support atomic replacement. Choose Keep both."
        }
        "服务器拒绝了 SFTP 子系统请求" => {
            "The server rejected the SFTP subsystem request."
        }
        "检查本地目标" => "Check local destination",
        "检查远端文件" => "Check remote file",
        "检查远端目标" => "Check remote destination",
        "目录包含指向目录的符号链接" => {
            "The folder contains a symbolic link to a directory"
        }
        "目标文件名已存在。" => "An item with this name already exists.",
        "目标文件名持续变化，请重新传输" => {
            "The destination name keeps changing. Retry the transfer."
        }
        "移除远端临时文件" => "Remove temporary remote file",
        "移除远端临时目录" => "Remove temporary remote folder",
        "结束 FTP 上传" => "Finish FTP upload",
        "结束 FTP 下载" => "Finish FTP download",
        "编辑器只打开 8 MiB 以内的文本文件。" => {
            "The editor supports text files up to 8 MiB."
        }
        "覆盖远端文件" => "Replace remote file",
        "解析 FTP 主机" => "Resolve FTP host",
        "设置 FTP 传输模式" => "Set FTP transfer mode",
        "设置文件权限" => "Set file permissions",
        "该文件不是 UTF-8 文本。" => "The file is not UTF-8 text.",
        "请从 FTP 目录选择条目。" => "Select an item from the FTP folder.",
        "请从列表选择要传输的文件或目录" => {
            "Select a file or folder to transfer from the list."
        }
        "请求 SFTP 子系统失败" => "Could not request the SFTP subsystem",
        "请输入一个有效的文件或目录名。" => "Enter a valid file or folder name.",
        "请输入有效的远端用户名和口令。" => {
            "Enter a valid remote username and password."
        }
        "请选择要传输的文件或目录" => "Select a file or folder to transfer.",
        "读取 FTP 主目录" => "Read FTP home folder",
        "读取 FTP 目录" => "Read FTP folder",
        "读取 FTP 路径" => "Read FTP path",
        "读取传输数据" => "Read transfer data",
        "读取文件失败" => "Could not read file",
        "读取文件权限" => "Read file permissions",
        "读取本地文件" => "Read local file",
        "读取本地条目" => "Read local item",
        "读取本地目录" => "Read local folder",
        "读取远端临时目录" => "Read temporary remote folder",
        "读取远端文件" => "Read remote file",
        "读取远端目录" => "Read remote folder",
        "远端 sudo 无法启动 SFTP" => "Remote sudo could not start SFTP",
        "远端 sudo 输出超限。" => "Remote sudo output exceeded the limit.",
        "远端 sudo 需要有效口令。" => "Remote sudo requires a valid password.",
        "远端临时目录包含无效文件名" => {
            "A temporary remote folder contains an invalid file name."
        }
        "远端文件内容已改变，请刷新后再保存。" => {
            "The remote content has changed. Refresh before saving."
        }
        "远端文件名无法用于本地路径" => {
            "The remote file name cannot be used in a local path."
        }
        "远端文件状态已改变，请刷新后再保存。" => {
            "The remote file status has changed. Refresh before saving."
        }
        "远端目录包含无效文件名。" => {
            "The remote folder contains an invalid file name."
        }
        "连接 FTP" => "Connect to FTP",
        "重命名 FTP 条目" => "Rename FTP item",
        "重命名本地条目" => "Rename local item",
        "重命名远端条目" => "Rename remote item",
        "预览本地删除" => "Preview local deletion",
        "预览远端删除" => "Preview remote deletion",
        _ => return None,
    })
}
