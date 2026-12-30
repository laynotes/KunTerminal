mod ai;
mod ai_context;
mod errors;
mod files;
mod message;
mod recovery;
mod terminal;

use gpui_kit::base::input::{InputBaseState, InputModeKind};
use gpui_kit::{App, Entity, Global, Window};
use std::cell::Cell;

pub(crate) use errors::error;
pub(crate) use message::Message;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct Language(pub &'static str);

impl Global for Language {}

thread_local! {
    static ENGLISH: Cell<bool> = const { Cell::new(false) };
}

// All native windows share the UI thread. Keep the setting in GPUI so
// mounted controls can observe it without recreating their input state.
pub fn set_language(language: &str, cx: &mut App) {
    let language = Language(if language == "en" { "en" } else { "zh" });
    if cx.try_global::<Language>() == Some(&language) {
        return;
    }
    ENGLISH.set(language.0 == "en");
    gpui_kit::component::set_locale(if english() { "en" } else { "zh-CN" });
    cx.set_global(language);
    cx.refresh_windows();
}

pub(crate) fn placeholder<M: InputModeKind>(
    field: &Entity<InputBaseState<M>>,
    label: &'static str,
    window: &mut Window,
    cx: &mut App,
) {
    field.update(cx, |input, cx| {
        input.set_placeholder(tr(label), window, cx);
        cx.observe_global_in::<Language>(window, move |input, window, cx| {
            input.set_placeholder(tr(label), window, cx);
        })
        .detach();
    });
}

pub fn english() -> bool {
    ENGLISH.get()
}

pub fn tr(label: &str) -> &str {
    if !english() {
        return label;
    }
    match label {
        "连接迁移" => "Connection migration",
        "从其他 SSH 客户端导入连接，或导出备份" => {
            "Import from other SSH clients or export backups"
        }
        "最近导入" => "Recently imported",
        "待补充凭据" => "Needs credentials",
        "暂无最近导入的连接" => "No recently imported connections",
        "当前没有待补充凭据的连接" => "No connections need credentials",
        "选择要导入的会话文件或目录" => "Choose a session file or folder to import",
        "选择导出位置" => "Choose export location",
        "文件导入" => "File import",
        "将更新分组" => "Update group",
        "本次导入没有可用的备份，无法撤销。" => {
            "This import has no backup and cannot be undone."
        }
        "已撤销本次导入，并恢复到导入前的连接配置。" => {
            "Import undone; connections restored to the previous state."
        }
        "运行信息" => "Runtime details",
        "关于与更新" => "About & updates",
        "版本、软件更新与运行模式" => "Version, updates and runtime",
        "交互式功能导览" => "Interactive Guide",
        "打开交互式功能导览" => "Open Interactive Guide",
        "访问官网" => "Visit Website",
        "功能导览" => "Guide",
        "在浏览器中交互体验终端、SFTP、AI 与 MCP 完整工作流" => {
            "Explore terminal, SFTP, AI and MCP workflows interactively in your browser"
        }
        "终端" => "Terminal",
        "快捷操作" => "Quick Actions",
        "命令历史、别名与键盘快捷键" => {
            "Command history, aliases and keyboard shortcuts"
        }
        "全局设置" => "Global settings",
        "自动记录历史命令" => "Record command history automatically",
        "高频统计最低次数" => "Minimum uses for frequency statistics",
        "按当前筛选范围计数，达到此次数的命令才会显示。可设置 1–500 次。" => {
            "Show commands used at least this many times within the current filters. Choose 1–500."
        }
        "自动应用别名" => "Apply aliases automatically",
        "所有窗口共享最近 500 条命令，加密保存在本机。命令前加空格可跳过记录。" => {
            "All windows share the last 500 commands, encrypted on this device. Start a command with a space to skip it."
        }
        "命令历史读写失败，请检查配置目录及加密密钥。" => {
            "History file unavailable. Check the config directory and encryption key."
        }
        "新建、重连或确认切换用户后自动应用别名，编辑后同步到匹配的会话。关闭后仍可在「快捷命令 → 别名」中手动应用。" => {
            "Apply aliases on connection, reconnection or a confirmed user switch. Edits sync to matching sessions. When off, you can still apply aliases manually under Commands → Aliases."
        }
        "SSH 心跳间隔和最大并行传输数必须为正整数。" => {
            "The SSH keepalive interval and transfer limit must be positive integers."
        }
        "自动保存失败，按回车重试。" => "Auto-save failed. Press Enter to retry.",
        "本地" => "LOCAL",
        "[成功]" => "[SUCCESS]",
        "[警告]" => "[WARNING]",
        "[错误]" => "[ERROR]",
        "[信息]" => "[INFO]",
        "连接管理" => "Connections",
        "SFTP 文件管理" => "File Manager",
        "系统设置" => "Settings",
        "语言与连接" => "Language and connections",
        "路径" => "Path",
        "连接数" => "Connections",
        "已识别旧配置命令数" => "Imported commands",
        "UI 框架" => "UI framework",
        "终端引擎" => "Terminal engine",
        "当前运行模式：独立会话服务" => "Runtime: standalone session service",
        "当前运行模式：进程内会话" => "Runtime: in-process sessions",
        "主题、语言、连接与会话服务" => {
            "Theme, language, connections and session service"
        }
        "主题、语言、传输与会话服务" => {
            "Theme, language, transfers and session service"
        }
        "主题、语言、动效与会话服务" => "Theme, language, motion and session service",
        "语言与通用" => "Language & general",
        "SFTP 最大并行传输数" => "Max SFTP parallel transfers",
        "同时执行的 SFTP 上传或下载任务上限，修改后即时生效。" => {
            "Maximum concurrent SFTP upload or download tasks. Applies immediately."
        }
        "会话服务" => "Session service",
        "后台会话常驻" => "Background session service",
        "开启后会在后台保留本地和 SSH 会话：关闭窗口时应用常驻系统托盘（macOS 为 Dock），可随时打开窗口并回放输出；点击「退出」会停止后台服务并关闭全部会话。默认关闭以在同进程运行，不残留后台进程。" => {
            "Keep local and SSH sessions alive in a background service: closing the window leaves the app in the system tray (the Dock on macOS) so you can reopen it and replay output at any time. Quitting stops the service and closes every session. Off by default for zero background processes."
        }
        "窗口" => "Window",
        "退出" => "Quit",
        "配置已更改，重启应用后生效" => "Setting changed — restart the app to apply",
        "已保存，重启应用后生效。" => "Saved. Restart the app to apply.",
        "后台服务运行中" => "Background service running",
        "未检测到运行中的后台服务" => "No background service running",
        "停止后台服务" => "Stop background service",
        "停止仍在后台运行的独立会话服务及其终端会话" => {
            "Stop the running background session service and close its sessions"
        }
        "已停止后台会话服务" => "Background session service stopped",
        "当前没有运行中的后台会话服务" => {
            "No background session service is currently running"
        }
        "停止后台服务失败。" => "Could not stop the background session service.",
        "会话服务已停止" => "Session service stopped",
        "当前后台运行的旧版会话服务不支持远程停止，请手动结束 KunTerminal --core-daemon 进程后重启。" => {
            "The running legacy background session service does not support remote shutdown. Quit the KunTerminal --core-daemon process manually and restart."
        }
        "心跳维持网络连接，无法延长 Shell 的输入时限。新间隔对新建的 SSH 和 SFTP 连接生效。" => {
            "Keepalives maintain the connection without resetting the shell's idle timer. Changes apply to new SSH and SFTP connections."
        }
        "可填写多个字体，按顺序尝试。" => {
            "Enter one or more font families in order of preference."
        }
        "减小字号" => "Decrease font size",
        "增大字号" => "Increase font size",
        "已保存" => "Saved",
        "已删除" => "Deleted",
        "保存失败。" => "Could not save.",
        "删除失败。" => "Could not delete.",
        " 副本" => " copy",
        "FTP 登录成功" => "FTP login successful",
        "SSH 已连接到" => "Connected via SSH to",
        "切换到" => "Switch to",
        "连接到" => "Connection to",
        "建立 SSH 会话失败。" => "SSH connection failed.",
        "建立文件连接失败。" => "File connection failed.",
        "建立 IDE 终端失败。" => "Could not open the IDE terminal.",
        "测试连接失败。" => "Connection test failed.",
        "正在建立 IDE 终端…" => "Opening IDE terminal…",
        "正在建立 SSH 会话…" => "Opening SSH session…",
        "正在建立文件连接…" => "Connecting to file server…",
        "正在测试连接…" => "Testing connection…",
        "正在验证主机指纹…" => "Verifying host key…",
        "已取消主机指纹确认" => "Host key verification canceled",
        "原连接配置已移除，无法复制终端。" => {
            "Cannot duplicate this terminal because its connection profile was removed."
        }
        "原连接配置已移除，无法重连" => {
            "Cannot reconnect because the original profile was removed"
        }
        "写入最近连接时间失败。" => "Could not save the last connection time.",
        "KunTerminal 会话服务已连接" => "Connected to the KunTerminal session service",
        "KunTerminal 核心已启动（同进程模式）" => {
            "KunTerminal started with in-process sessions"
        }
        "已加载配置" => "Loaded configuration",
        "保存主题失败。" => "Could not save the theme.",
        "保存窗口布局失败。" => "Could not save the window layout.",
        "已切换为深色主题" => "Switched to dark mode",
        "已切换为浅色主题" => "Switched to light mode",
        "已切换为跟随系统主题" => "Switched to system appearance",
        "通信监视控制台" => "Activity log",
        "切换到浅色主题" => "Switch to light theme",
        "切换到深色主题" => "Switch to dark theme",
        "左右分屏" => "Split side by side",
        "上下分屏" => "Split top and bottom",
        "找不到当前窗格的 SSH 连接配置，无法分屏。" => {
            "Cannot split this pane because its SSH profile is unavailable."
        }
        "关闭标签" => "Close tab",
        "有新输出" => "New output",
        "已断开" => "Disconnected",
        "连接失败" => "Connection failed",
        "关闭窗格" => "Close pane",
        "基础设置" => "General",
        "终端设置" => "Terminal",
        "AI 设置" => "AI Settings",
        "检测 CLI" => "Detect CLI",
        "重新检测" => "Rescan",
        "快速预设" => "Quick presets",
        "未检测到本地 CLI" => "No local CLI found",
        "正在检测本地 CLI…" => "Looking for local tools…",
        "请重新检测本地 CLI，或在 AI 设置中填写命令" => {
            "Rescan for local tools or enter a command in AI settings"
        }
        "可引用当前终端内容或添加图片" => {
            "Use the current terminal output or attach images"
        }
        "可引用当前终端内容" => "Use the current terminal output",
        "检测中" => "Detecting",
        "已检测" => "Detected",
        "未安装" => "Not installed",
        "检测失败" => "Detection failed",
        "当前使用" => "Using",
        "模型服务已保存" => "Provider saved",
        "原预设不可用，自动使用" => "Saved preset unavailable, using",
        "未配置模型" => "No models configured",
        "请移除图片或选择支持图片的模型" => {
            "Remove images or select a model that accepts images"
        }
        "命令已复制" => "Command copied",
        "运行命令" => "Run command",
        "复制命令" => "Copy command",
        "请先完成或取消当前编辑。" => "Please finish or cancel the current edit first.",
        "多行或含控制字符的命令不能保存为别名" => {
            "Multi-line commands or commands with control characters cannot be saved as aliases"
        }
        "拖动调整侧栏宽度，双击还原" => {
            "Drag to resize the sidebar, double-click to reset"
        }
        "本地 CLI" => "Local CLI",
        "打开 AI 设置" => "Open AI settings",
        "切换模型或本地 CLI" => "Switch model or local CLI",
        "请先选择文件或目录" => "Select files or folders first",
        "请选择左侧端点" => "Select the left endpoint",
        "请选择右侧端点" => "Select the right endpoint",
        "请刷新左侧目录" => "Refresh the left directory",
        "请刷新右侧目录" => "Refresh the right directory",
        "请先处理文件冲突" => "Resolve the file conflict first",
        "本地 CLI 命令" => "Local CLI command",
        "留空自动检测，也可填写工具名或命令" => {
            "Leave blank to auto-detect, or enter a tool name or command"
        }
        "已找到本地 CLI" => "Found local CLI",
        "终端助手" => "Terminal",
        "只读诊断" => "Read-only",
        "运维助手" => "Maintenance",
        "关于" => "About",
        "主题、语言、连接和传输" => "Theme, language, SSH and transfers",
        "字号与字体" => "Font size and family",
        "OpenAI 与本地 CLI 配置" => "OpenAI and local CLI providers",
        "API 提供商与本地 CLI 配置" => "API providers and local CLI",
        "架构版本、运行模式与兼容信息" => "Version, runtime and compatibility",
        "界面主题" => "Appearance",
        "主题与皮肤" => "Themes & Skins",
        "浅色和深色皮肤分别保存，随明暗模式生效。" => {
            "Light and dark skins are saved separately and apply with the active mode."
        }
        "浅色和深色皮肤分别保存；选「跟随系统」时，macOS 切换浅色 / 深色模式，界面跟着变。" => {
            "Light and dark skins are saved separately; with System, macOS appearance changes update the interface."
        }
        "浅色和深色皮肤分别保存；选「跟随系统」时，Windows 切换浅色 / 深色模式，界面跟着变。" => {
            "Light and dark skins are saved separately; with System, Windows appearance changes update the interface."
        }
        "浅色和深色皮肤分别保存；选「跟随系统」时，系统切换浅色 / 深色模式，界面跟着变。" => {
            "Light and dark skins are saved separately; with System, system appearance changes update the interface."
        }
        "当前生效" => "Active",
        "浅色模式预设" => "Light mode preset",
        "深色模式预设" => "Dark mode preset",
        "前往终端设置" => "Open Terminal Settings",
        "复制路径" => "Copy path",
        "已复制配置文件路径" => "Copied configuration file path",
        "应用外观" => "Appearance",
        "选「跟随系统」时，macOS 切换浅色 / 深色模式，界面跟着变。" => {
            "With Follow System, switching Light / Dark mode in macOS updates the interface."
        }
        "选「跟随系统」时，Windows 切换浅色 / 深色模式，界面跟着变。" => {
            "With Follow System, switching Light / Dark mode in Windows updates the interface."
        }
        "选「跟随系统」时，系统切换浅色 / 深色模式，界面跟着变。" => {
            "With Follow System, switching Light / Dark mode in your system updates the interface."
        }
        "浅色" => "Light",
        "深色" => "Dark",
        "跟随系统" => "System",
        "浅色皮肤" => "Light skins",
        "深色皮肤" => "Dark skins",
        "纸白" => "Paper",
        "石墨" => "Graphite",
        "界面动效" => "Interface animations",
        "开启后遵循系统的减少动态效果设置" => {
            "When enabled, animations follow the system’s reduced motion setting"
        }
        "深色主题" => "Dark",
        "浅色主题" => "Light",
        "配置文件" => "Configuration file",
        "界面语言" => "Language",
        "SSH 心跳发送间隔（秒）" => "SSH keepalive interval (seconds)",
        "最大并行传输数" => "Maximum parallel transfers",
        "终端字号" => "Terminal font size",
        "终端字体" => "Terminal font family",
        "自动选择" => "Automatic",
        "字体方案" => "Font options",
        "内置字体" => "Bundled fonts",
        "系统等宽字体" => "System monospace fonts",
        "内置字体许可" => "Bundled font licenses",
        "自定义字体组合" => "Custom font stack",
        "输入字体名称，用逗号分隔" => "Enter font family names separated by commas",
        "选择终端字体" => "Choose a terminal font",
        "搜索等宽字体" => "Search monospace fonts",
        "没有匹配的字体" => "No matching fonts",
        "正在加载字体库…" => "Loading fonts…",
        "字体预览" => "Font preview",
        "恢复 14px" => "Reset to 14 px",
        "保存" => "Save",
        "保存中" => "Saving",
        "预览" => "Preview",
        "查看源码" => "View source",
        "无法显示该图片，仅支持 PNG、JPEG、GIF、WebP、BMP、TIFF 或 ICO。" => {
            "Cannot display this image. Supported: PNG, JPEG, GIF, WebP, BMP, TIFF or ICO."
        }
        "无法显示该图片。" => "Cannot display this image.",
        "取消" => "Cancel",
        "确定" => "OK",
        "请输入整数。" => "Enter a whole number.",
        "连接" => "Connect",
        "断开" => "Disconnect",
        "测试" => "Test",
        "已连接" => "Connected",
        "未连接" => "Disconnected",
        "密码" => "Password",
        "私钥" => "Private key",
        "新建连接" => "New connection",
        "编辑连接" => "Edit connection",
        "复制连接配置" => "Duplicate connection profile",
        "删除连接" => "Delete connection",
        "搜索别名、主机或用户名" => "Search name, host or username",
        "连接别名" => "Name",
        "主机" => "Host",
        "端口" => "Port",
        "用户名" => "Username",
        "分组" => "Group",
        "认证方式" => "Authentication",
        "私钥路径" => "Private key path",
        "私钥口令（可选）" => "Private key passphrase (optional)",
        "删除" => "Delete",
        "重命名" => "Rename",
        "新建目录" => "New folder",
        "新建文件" => "New file",
        "全选" => "Select All",
        "当前文件身份无权限读取" => "File access denied",
        "目标终端" => "Target terminal",
        "生产环境" => "PROD",
        "命令预览" => "Command preview",
        "删除后无法恢复。" => "This cannot be undone.",
        "重新读取会丢弃此文件未保存的修改。" => "Reloading will discard unsaved changes to this file.",
        "以下文件的未保存修改将丢弃。" => "Unsaved changes to these files will be lost.",
        "切换身份并重试" => "Switch and retry",
        "AI助手" => "AI Assistant",
        "剪切" => "Cut",
        "粘贴" => "Paste",
        "确认删除" => "Confirm deletion",
        "文件或目录名" => "File or folder name",
        "显示隐藏文件" => "Show hidden files",
        "本地路径" => "Local path",
        "远端路径" => "Remote path",
        "刷新列表" => "Refresh",
        "返回上级" => "Parent directory",
        "打开目录" => "Open folder",
        "左侧端点" => "Left endpoint",
        "右侧端点" => "Right endpoint",
        "目录" => "Folder",
        "文件" => "File",
        "软链接" => "Symbolic link",
        "其他" => "Other",
        "快捷命令" => "Commands",
        "内置命令" => "Built-in commands",
        "自定义命令" => "Custom commands",
        "搜索命令" => "Search commands",
        "清屏" => "Clear terminal",
        "新建命令" => "New command",
        "新建分组" => "New group",
        "恢复内置" => "Restore built-ins",
        "命令名称" => "Command name",
        "命令内容" => "Command text",
        "分组名称" => "Group name",
        "分组名称（可选）" => "Group name (optional)",
        "无匹配命令" => "No matching commands",
        "复制" => "Copy",
        "隐藏" => "Hide",
        "暂无打开的终端会话" => "No terminal sessions",
        "点击下方按钮新建本地终端，或通过快捷键 Cmd+T 快速创建。" => {
            "Open a local terminal or press Cmd+T."
        }
        "新建本地终端" => "New local terminal",
        "搜索终端缓冲区" => "Search terminal buffer",
        "上一个匹配" => "Previous match",
        "下一个匹配" => "Next match",
        "关闭搜索" => "Close search",
        "复制终端标签" => "Duplicate terminal tab",
        "在新窗口打开" => "Open in new window",
        "关闭左侧标签" => "Close tabs to the left",
        "关闭右侧标签" => "Close tabs to the right",
        "关闭所有标签" => "Close all tabs",
        "终端工作台" => "Terminal workspace",
        "清空" => "Clear",
        "收起" => "Collapse",
        "展开" => "Expand",
        "▼ 收起" => "▼ Collapse",
        "▲ 展开" => "▲ Expand",
        "已加载本地配置" => "Loaded local configuration",
        "使用默认参数" => "Using default settings",
        "AI 配置预览（M5 接入全 Rust kun-ai）" => "AI provider configuration",
        "例如 生产服务器" => "e.g. Production server",
        "域名或 IP 地址" => "Host name or IP address",
        "SSH 用户名" => "SSH username",
        "默认" => "Default",
        "输入密码" => "Enter password",
        "留空以保留已保存的密码" => "Leave blank to keep the saved password",
        "没有口令时可留空" => "Leave blank for an unencrypted key",
        "留空以保留已保存的口令" => "Leave blank to keep the saved passphrase",
        "请填写连接别名、主机和用户名。" => "Enter a name, host and username.",
        "端口须为 1 到 65535 之间的整数。" => "Enter a port from 1 through 65535.",
        "请填写 SSH 私钥文件路径。" => "Enter an SSH private key path.",
        "全部" => "All",
        "搜索连接" => "Search connections",
        "别名 / 主机" => "Name / Host",
        "协议端口" => "Protocol / Port",
        "最近连接" => "Last connected",
        "状态" => "Status",
        "操作" => "Actions",
        "暂无保存的连接" => "No saved connections",
        "没有符合筛选条件的连接" => "No matching connections",
        "打开本地终端" => "Open local terminal",
        "全部连接" => "All connections",
        "连接分组" => "Groups",
        "分组操作" => "Group actions",
        "重命名分组" => "Rename group",
        "删除分组" => "Delete group",
        "在此分组新建连接" => "New connection in group",
        "分组共享转发" => "Shared forwards",
        "新建共享转发" => "New shared forward",
        "删除共享转发" => "Delete shared forward",
        "暂无共享规则，创建后将自动应用于此分组下的 SSH 连接" => {
            "No shared rules yet. New rules apply to all SSH connections in this group."
        }
        "当前没有活动连接" => "No active connections",
        "该分组暂无连接" => "No connections in this group",
        "重命名后，分组内所有连接、默认跳板机与共享端口转发规则将自动同步更新。" => {
            "Connections, default jump host and shared forwards in this group will be updated automatically."
        }
        "重命名后，分组内所有连接和绑定的共享端口转发规则将自动同步更新。" => {
            "All connections and shared port forwards in this group will be updated automatically."
        }
        "跳板机" => "Jump host",
        "跳板机（ProxyJump）" => "Jump host (ProxyJump)",
        "默认跳板机" => "Default jump host",
        "直连" => "Direct",
        "跟随" => "Follow group",
        "跟随分组" => "Follow group",
        "指定跳板机" => "Custom jump host",
        "直连（不使用分组跳板机）" => "Direct (no group jump host)",
        "暂无可作为跳板机的 SSH 连接，请先新建 SSH 连接。" => {
            "No SSH connections available to use as a jump host yet."
        }
        "会形成循环引用，不可选" => "Would create a cycle (unavailable)",
        "选择该节点将形成循环引用" => "Selecting this host would create a cycle",
        "上级链" => "Upstream",
        "链路异常" => "Invalid route",
        "跳板" => "Jump",
        "当前主机" => "Current host",
        "请选择 SSH 跳板机…" => "Select SSH jump host…",
        "暂无其他可用的 SSH 连接，请先新建一个跳板机连接。" => {
            "No other SSH connections available. Create a jump host connection first."
        }
        "尚未选择跳板机" => "No jump host selected",
        "FTP 协议不支持通过 SSH 跳板机转发。" => {
            "FTP does not support forwarding through an SSH jump host."
        }
        "当前为直连模式，直接连接目标主机。" => {
            "Direct connection: dials the target host without a jump host."
        }
        "当前连接即该分组默认跳板机，连接自身时自动直连。" => {
            "This host is the group's default jump host and connects directly to itself."
        }
        "分组暂未设置默认跳板机，当前将按直连建立会话。" => {
            "No group default jump host is configured; connecting directly."
        }
        "注意：该连接正被用作跳板机" => "Note: this host is used as a jump host",
        "已设置分组默认跳板机" => "Set group default jump host",
        "已清除分组默认跳板机" => "Cleared group default jump host",
        "设置分组默认跳板机失败。" => "Could not update group default jump host.",
        "指定跳板机模式下请选择跳板主机。" => {
            "Select a jump host for custom jump mode."
        }
        "多跳建连时会逐级校验尚未信任的跳板机与目标主机指纹。" => {
            "Unverified jump hosts and the target host key will be verified hop by hop."
        }
        "分组名称不能为空" | "分组名称不能为空。" => "Group name cannot be empty.",
        "默认分组不能重命名" => "The default group cannot be renamed.",
        "默认分组不能删除" => "The default group cannot be deleted.",
        "已新建分组" => "Created group",
        "已重命名分组" => "Renamed group",
        "已删除分组" => "Deleted group",
        "已删除共享转发" => "Deleted shared forward",
        "移动到分组" => "Move to group",
        "已移动到分组" => "Moved to group",
        "移动失败。" => "Could not move.",
        "找不到指定的连接配置" => "Connection profile not found.",
        "例如 生产环境" => "e.g. Production",
        "该配置的活动会话也会断开。" => {
            "Active sessions for this profile will disconnect."
        }
        "SSH 主机指纹已变更" => "SSH host key changed",
        "确认 SSH 主机指纹" => "Verify SSH host key",
        "替换指纹并继续" => "Replace key and continue",
        "信任并继续" => "Trust and continue",
        "新建 SSH 连接" => "New SSH connection",
        "关闭" => "Close",
        "测试连接" => "Test connection",
        "服务器提供的指纹与已保存的指纹不同。仅在通过可信渠道核实新指纹后继续。" => {
            "The server presented a different fingerprint. Verify it through a trusted channel before continuing."
        }
        "这是此主机首次提供的指纹。请通过可信渠道核对后继续。" => {
            "This is the first connection to this host. Verify its fingerprint through a trusted channel."
        }
        "⇤  左侧端点" => "⇤ Left endpoint",
        "⇥  右侧端点" => "⇥ Right endpoint",
        "◀ 上一级" => "◀ Parent",
        "⇢ 传到右侧" => "⇢ Copy right",
        "⇠ 传到左侧" => "⇠ Copy left",
        "正在读取目录…" => "Reading directory…",
        "未选择右侧文件端点" => "Select an endpoint on the right",
        "未找到匹配的目录或文件。" => "No matching files or folders.",
        "目录为空。" => "This folder is empty.",
        "选" => "Sel.",
        "文件实体名称" => "Name",
        "类型" => "Type",
        "物理大小" => "Size",
        "最后修改" => "Modified",
        "编辑路径" => "Edit path",
        "传到右侧" => "Copy right",
        "传到左侧" => "Copy left",
        "删除…" => "Delete…",
        "目录路径" => "Directory path",
        "本地文件系统" => "Local filesystem",
        "连接中..." => "Connecting…",
        "选择端点" => "Select endpoint",
        "未找到匹配的端点" => "No matching endpoints",
        "搜索文件端点" => "Search endpoints",
        "关闭端点提示" => "Dismiss endpoint message",
        "就绪" => "Ready",
        "离线" => "Offline",
        "已完成" => "Done",
        "重试" => "Retry",
        "失败" => "Failed",
        "已取消" => "Canceled",
        "已跳过" => "Skipped",
        "正在取消" => "Canceling",
        "传输中" => "Transferring",
        "待处理重名" => "Name conflict",
        "等待传输" => "Queued",
        "传输队列" => "Transfer queue",
        "清空已完成" => "Clear completed",
        "取消传输" => "Cancel transfer",
        "目标已存在同名文件，请选择本次传输的处理方式。" => {
            "A file with this name already exists. Choose how to continue."
        }
        "目标已存在同名条目，可换个名字保留两者。" => {
            "An entry already exists. Save under a different name to keep both."
        }
        "文件名冲突" => "Name conflict",
        "冲突文件" => "Conflicting file",
        "保留两者" => "Keep both",
        "覆盖原文件" => "Replace file",
        "搜索服务器、IP、用户名..." => "Search server, IP or username…",
        "连接服务器" => "Connect to server",
        "搜索服务器" => "Search servers",
        "本地终端" => "Local terminal",
        "没有匹配的服务器" => "No matching servers",
        "已打开" => "Open",
        "关闭错误提示" => "Dismiss error",
        "当前目录" => "Current directory",
        "主目录文件" => "Home directory files",
        "系统与内核信息" => "System and kernel",
        "磁盘空间占用" => "Disk usage",
        "内存使用概览" => "Memory usage",
        "监听端口列表" => "Listening ports",
        "进程资源使用" => "Process resource usage",
        "系统日志" => "System journal",
        "Nginx 状态" => "Nginx status",
        "Git 状态与近期提交" => "Git status and recent commits",
        "请填写名称和命令内容。" => "Enter a name and command.",
        "我的命令" => "My commands",
        "无活跃终端" => "No active terminal",
        "正在统计选中的文件和目录…" => "Counting selected files and folders…",
        "删除预览未完成。" => "The deletion preview is unavailable.",
        "崩溃连接、AI 运维与 MCP 调用日志" => "Crashes, AI ops and MCP call logs",
        "本地记录崩溃与连接事件，以及分开落盘的 AI 运维日志（logs/ai/）与 MCP 调用日志（logs/mcp/）。" => {
            "Local crash & connection events, plus separately stored AI ops (logs/ai/) and MCP call logs (logs/mcp/)."
        }
        "崩溃与连接" => "Crashes & connections",
        "AI 运维日志" => "AI ops logs",
        "MCP 调用日志" => "MCP call logs",
        "保留策略" => "Retention",
        "日志保留策略" => "Log retention policy",
        "独立存储，策略对 AI 与 MCP 日志分别生效" => {
            "Stored separately; policy applies independently to AI and MCP logs"
        }
        "保留脱敏后的命令与输出预览；链路 ID 映射对话任务 ID。" => {
            "Keeps redacted commands and output previews; Trace ID maps to task ID."
        }
        "仅记录工具与调用摘要，不含输出正文；链路 ID 映射客户端会话 ID。" => {
            "Records tool and summary only (no output body); Trace ID maps to session ID."
        }
        "保留时长" => "Retention days",
        "天" => "days",
        "单文件大小上限" => "Max file size",
        "将分别清理 logs/ai/ 与 logs/mcp/ 中超出保留天数的文件；各自单文件超过上限时自动滚动新建文件。" => {
            "Prunes expired files separately from logs/ai/ and logs/mcp/; rotates into a new file when either exceeds the limit."
        }
        "保存策略" => "Save policy",
        "恢复默认" => "Reset defaults",
        "保留策略已保存" => "Retention policy saved",
        "保留时长必须是 1 到 3650 之间的整数。" => {
            "Retention days must be an integer between 1 and 3650."
        }
        "单文件大小上限必须是 1 到 1024 MB 之间的整数。" => {
            "Max file size must be an integer between 1 and 1024 MB."
        }
        "保存保留策略失败，请检查配置目录权限。" => {
            "Failed to save retention policy. Check config directory permissions."
        }
        "全部主机" => "All hosts",
        "存储：" => "Storage: ",
        "清除筛选" => "Clear filters",
        "本地时间 ↓" => "Local time ↓",
        "链路 ID" => "Trace ID",
        "AI 运维内部对应任务 ID" => "Maps internally to AI task ID",
        "MCP 内部对应会话 ID" => "Maps internally to MCP session ID",
        "调用工具 / 摘要" => "Tool / Summary",
        "暂无调用记录" => "No call logs yet",
        "AI 运维执行的工具与命令会写入 logs/ai/。" => {
            "Tools and commands run by AI ops are saved to logs/ai/."
        }
        "外部 MCP 客户端调用会写入 logs/mcp/。" => {
            "Calls from external MCP clients are saved to logs/mcp/."
        }
        "未找到匹配的日志" => "No matching logs",
        "试试其他关键词或主机" => "Try another keyword or host",
        "搜索链路 ID (任务)、命令、主机或模型" => {
            "Search Trace ID (task), command, host or model"
        }
        "搜索链路 ID (会话)、工具、主机或摘要" => {
            "Search Trace ID (session), tool, host or summary"
        }
        "搜索链路 ID (会话)、客户端、工具、主机或摘要" => {
            "Search Trace ID (session), client, tool, host or summary"
        }
        "内部映射：任务 ID" => "Maps to: Task ID",
        "内部映射：会话 ID" => "Maps to: Session ID",
        "AI 运维" => "AI ops",
        "MCP 调用" => "MCP call",
        "AI 运维 · 任务链路" => "AI ops · Task trace",
        "MCP 调用 · 会话链路" => "MCP · Session trace",
        "返回日志" => "Back to logs",
        "全部成功" => "All succeeded",
        "条未成功" => "unsuccessful",
        "按时间正序" => "Oldest first",
        "按时间倒序" => "Newest first",
        "已复制链路 ID" => "Trace ID copied",
        "已复制命令" => "Command copied",
        "已复制摘要" => "Summary copied",
        "复制链路 ID" => "Copy Trace ID",
        "复制摘要" => "Copy summary",
        "工具名" => "Tool",
        "客户端" => "Client",
        "访问主机" => "Target host",
        "模型" => "Model",
        "切换用户" => "Switched user",
        "存储位置" => "Storage",
        "输出预览" => "Output preview",
        "错误摘要" => "Error summary",
        "调用摘要" => "Call summary",
        "查看同链路" => "View trace",
        "查看链路时间线" => "View timeline",
        "历史日志未记录链路 ID（无法自动关联时间线）" => {
            "Legacy log without Trace ID (cannot link timeline)"
        }
        "超时" => "Timed out",
        "已拒绝" => "Denied",
        "匹配" => "Matched",
        "共" => "Total",
        "处理中…" => "Working…",
        "导入 / 导出" => "Import / export",
        "导入 / 导出连接" => "Import / export connections",
        "导入连接" => "Import connections",
        "导出连接" => "Export connections",
        "导入" => "Import",
        "导出" => "Export",
        "文件或目录路径，例如 ~/.ssh/config" => {
            "File or directory path, e.g. ~/.ssh/config"
        }
        "导出文件路径" => "Export file path",
        "可填写文件，或填写包含 .xsh 会话文件的目录。" => {
            "Enter a file, or a directory containing .xsh session files."
        }
        "支持 KunTerminal 导出 JSON、OpenSSH config、Xshell .xsh 文件或目录、Termius 导出 JSON。密码和私钥口令不会导出或导入。" => {
            "Supports KunTerminal export JSON, OpenSSH config, Xshell .xsh files or directories, and Termius export JSON. Passwords and key passphrases are not exported or imported."
        }
        "导出仅包含连接配置、分组与跳板关系，不包含密码、私钥口令和本机状态。" => {
            "Exports connection settings, groups, and jump host links only — not passwords, key passphrases, or local state."
        }
        "请填写导入路径。" => "Enter an import path.",
        "请填写导出文件路径。" => "Enter an export file path.",
        "无法定位文件路径。" => "Could not resolve the file path.",
        _ => ai::translate(label)
            .or_else(|| ai_context::translate(label))
            .or_else(|| files::translate(label))
            .or_else(|| terminal::translate(label))
            .or_else(|| recovery::translate(label))
            .or_else(|| errors::translate(label))
            .unwrap_or(label),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn switching_languages_updates_common_controls_in_both_directions() {
        let labels = [
            ("语言与连接", "Language and connections"),
            ("快捷操作", "Quick Actions"),
            ("自动记录历史命令", "Record command history automatically"),
            ("自动应用别名", "Apply aliases automatically"),
            ("主题与皮肤", "Themes & Skins"),
            ("跟随系统", "System"),
            ("纸白", "Paper"),
            ("石墨", "Graphite"),
            ("界面主题", "Appearance"),
            ("未保存", "Unsaved"),
            ("终端字号", "Terminal font size"),
            ("搜索别名、主机或用户名", "Search name, host or username"),
            ("正在测试连接…", "Testing connection…"),
            ("搜索终端缓冲区", "Search terminal buffer"),
            ("新建快捷命令或分组", "New command or group"),
            ("有新输出", "New output"),
            ("问问 AI…", "Ask AI…"),
            ("等待确认", "Awaiting approval"),
            ("显示隐藏文件", "Show hidden files"),
            ("文件资源管理器", "Explorer"),
            ("保存到远端 · ⌘S / Ctrl+S", "Save to server · ⌘S / Ctrl+S"),
            ("API 提供商", "API providers"),
            ("新增提供商", "Add provider"),
            ("拉取模型", "Fetch models"),
            ("推理强度", "Reasoning effort"),
            ("默认模型", "Default model"),
            ("搜索模型或提供商", "Search models or providers"),
            (
                "该 CLI 不支持推理强度",
                "This CLI does not support reasoning effort",
            ),
            ("后台会话常驻", "Background session service"),
            ("停止后台服务", "Stop background service"),
            ("窗口", "Window"),
            ("退出", "Quit"),
            (
                "已保存，重启应用后生效。",
                "Saved. Restart the app to apply.",
            ),
            ("删除分组", "Delete group"),
            ("已删除分组", "Deleted group"),
            ("已删除命令", "Deleted command"),
            ("在此分组新建命令", "New command in this group"),
            ("该分组暂无命令", "No commands in this group yet"),
            ("端口转发", "Port forwarding"),
            ("检测到的服务", "Detected services"),
            ("映射到本地", "Map locally"),
            ("创建并启动", "Create & Start"),
            ("新建别名", "New alias"),
            ("应用到当前会话", "Apply to current session"),
            (
                "未确认新 Shell，请在空闲提示符下点击「应用到当前会话」",
                "Could not confirm the new shell. At an idle prompt, click “Apply to current session”.",
            ),
            ("不适用于当前 Shell", "Not used by this shell"),
            ("当前 Shell 没有适用的别名", "No aliases for this shell"),
            ("检测到已存在", "Already exists"),
            ("全部 Shell", "All shells"),
            ("启用并同步", "Enable and sync"),
            (
                "展开内容不能超过 512 个字符",
                "Expansions must be 512 characters or fewer",
            ),
            (
                "等待提示超时，未确认别名是否生效",
                "Timed out waiting for the prompt. Alias changes are unconfirmed.",
            ),
            (
                "请先回到空闲的命令提示符",
                "Return to an idle command prompt first",
            ),
            (
                "当前 Shell 暂不支持自动注入",
                "Alias injection is not supported for this shell",
            ),
            ("展开内容不能为空", "Expansion cannot be empty"),
            ("命令别名", "Command aliases"),
        ];
        for en in [false, true, false] {
            ENGLISH.set(en);
            for (key, translation) in labels {
                assert_eq!(tr(key), if en { translation } else { key });
            }
            assert_eq!(tr("custom-label"), "custom-label");
        }
    }

    #[test]
    fn exit_messages_explain_the_cause_and_only_offer_available_reconnects() {
        use crate::terminal_view::session_ended;
        use kun_terminal::exit;

        for (reason, zh, en) in [
            (
                exit::IDLE_LOGOUT,
                "等待输入超时，已自动注销（SSH 心跳不算输入）",
                "Shell logged out. Keepalives don't count as input",
            ),
            (
                exit::NETWORK_LOST,
                "网络连接中断",
                "network connection lost",
            ),
            (exit::KEEPALIVE_TIMEOUT, "心跳超时", "keepalive timed out"),
            ("exited (0)", "会话正常退出", "exited normally"),
            ("exited (7)", "退出码 7", "Exit 7"),
            ("terminated by signal TERM", "信号终止 TERM", "signal TERM"),
            ("closed", "原因未知", "unknown reason"),
        ] {
            ENGLISH.set(true);
            let message = session_ended(reason, true);
            assert!(message.contains(en) && message.ends_with("Press Enter to reconnect"));
            ENGLISH.set(false);
            let message = session_ended(reason, true);
            assert!(message.contains(zh) && message.ends_with("按 Enter 重连"));
            assert!(!session_ended(reason, false).contains("按 Enter"));
        }
        assert!(!session_ended("exited (7)", true).contains("正常退出"));
        assert!(!session_ended("closed", true).contains("网络"));
    }

    #[test]
    fn retained_feedback_preserves_user_values_across_language_changes() {
        let saved = Message::Named("已保存", "生产环境 · 保存".into());
        let test = Message::Test("SSH 连接测试成功 (root@db:22)".into(), "12 ms".into());
        let failure = Message::Failure(
            "测试连接失败。",
            "authentication failed: 用户名或密码不正确".into(),
        );
        ENGLISH.set(true);
        assert_eq!(saved.text(), "Saved “生产环境 · 保存”");
        assert_eq!(
            test.text(),
            "SSH connection successful (root@db:22) · 12 ms"
        );
        assert_eq!(
            failure.text(),
            "Connection test failed. Incorrect username or password"
        );
        ENGLISH.set(false);
        assert_eq!(saved.text(), "已保存「生产环境 · 保存」");
        assert_eq!(test.text(), "SSH 连接测试成功 (root@db:22) · 12 ms");
        assert!(failure.text().contains("用户名或密码不正确"));
    }

    #[test]
    fn update_errors_localize_mirror_counts_and_preserve_details() {
        let previous = ENGLISH.replace(true);
        for (message, expected) in [
            (
                "更新下载中断，请稍后重试。",
                "Update download interrupted. Please try again later.",
            ),
            (
                "GitHub 暂时不可用，请稍后再试。（已尝试 1 个加速镜像）",
                "GitHub is temporarily unavailable. Try again later. (Tried 1 mirror)",
            ),
            (
                "连接 GitHub 超时，请检查网络或代理。（已尝试 12 个加速镜像）",
                "The connection to GitHub timed out. Check your network or proxy. (Tried 12 mirrors)",
            ),
            (
                "本次发布没有适用于 macos-aarch64 的更新包。",
                "This release has no update package for macos-aarch64.",
            ),
            (
                "更新包签名验证失败。",
                "Update package signature verification failed.",
            ),
            (
                "无法创建更新临时目录：/下载/tmp",
                "Could not create a temporary folder for the update: /下载/tmp",
            ),
        ] {
            assert_eq!(error(message), expected);
        }
        ENGLISH.set(previous);
    }

    #[test]
    fn translate_only_known_error_text_without_rewriting_paths_or_diagnostics() {
        ENGLISH.set(true);
        assert_eq!(
            error("internal error: 读取配置文件失败: /配置/文件"),
            "Could not read the configuration file: /配置/文件"
        );
        assert_eq!(
            error("读取本地目录「/下载/文件」失败：permission denied"),
            "Read local folder “/下载/文件” failed. permission denied"
        );
        assert_eq!(
            error("internal error: 无法启动本地 CLI「我的命令」：not found"),
            "Could not start local CLI “我的命令”. not found"
        );
        assert_eq!(error("server: 自定义输出"), "server: 自定义输出");
        ENGLISH.set(false);
    }
}
