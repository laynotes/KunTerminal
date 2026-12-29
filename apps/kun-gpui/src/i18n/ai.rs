pub(super) fn translate(label: &str) -> Option<&'static str> {
    Some(match label {
        "本机自动记忆此连接" => "Saved locally for this host",
        "仅本次会话" => "This session only",
        "恢复默认" => "Reset",
        "保存 AI 权限失败，请检查连接和配置文件。" => "Could not save AI permissions. Check the connection and configuration file.",
        "已恢复内置工具的默认权限。" => "Default tool permissions restored.",
        "远端文件已不再是本次写入的版本，已阻止回滚。" => "The remote file has changed since this write. Restore blocked.",
        "原备份已改变或不存在，已阻止回滚。" => "The original backup changed or is missing. Restore blocked.",
        "写入时的主机、路由或文件身份已变化，已阻止回滚。" => "The host, route, or file account changed. Restore blocked.",
        "回滚结果未知，请先核对远端文件。" => "Restore status unknown. Verify the remote file before continuing.",
        "请在后台 SSH 通道中选择代理模式后回滚。" => "Select an agent mode and the background SSH channel to restore a file.",
        "正在取消…" => "Cancelling…",
        "正在备份当前版本并回滚…" => "Backing up the current version and restoring…",
        "正在核对当前文件和备份…" => "Checking the current file and backup…",
        "预览回滚" => "Preview restore",
        "恢复此备份前会先备份当前文件" => "The current file will be backed up before restoring this version.",
        "确认回滚" => "Confirm restore",
        "已回滚，替换前的版本已备份" => "Restored. Previous version backed up",
        "已暂停，未开始下一步。" => "Paused before the next step.",
        "执行结果未知。请先核实远端状态，避免重复执行。" => "Unknown outcome. Check the remote state before retrying.",
        "变更失败，后续操作已暂停。请先核实当前状态。" => "Change failed. Subsequent steps paused. Verify the current state first.",
        "已拒绝执行，后续操作已暂停。" => "Action rejected. Subsequent steps paused.",
        "终端报告" => "Reported user",
        "终端用户未报告" => "Terminal user unknown",
        "请核对执行用户、文件权限和已保存的切换动作。" => "Check the account, file permissions and saved switch actions.",
        "请检查命令是否已安装以及 PATH 设置。" => "Check that the command is installed and available in PATH.",
        "命令有语法错误，请检查换行、引号和语句分隔符。" => "Command syntax error. Check line breaks, quotes and statement separators.",
        "请核对路径、工作目录和当前用户。" => "Check the path, working directory and account.",
        "请检查连接、远端进程和目标文件后再决定是否重试。" => "Check the connection, remote process and target files before retrying.",
        "请检查退出码和命令输出。" => "Check the exit code and output.",
        "已跳过" => "Skipped",
        "用户已跳过此步骤。" => "The user skipped this step.",
        "任务已暂停" => "Task paused",
        "正在执行" => "Running",
        "后续计划" => "Next steps",
        "取消暂停" => "Keep running",
        "完成本步后暂停" => "Pause after step",
        "重新规划会先核实状态，再按当前权限策略继续。" => "Replanning checks the current state first, then continues under the current permission policy.",
        "指定的提权快捷命令不存在或已不可用，本次命令未执行。请省略 switch_action_id 或选择当前主机可用的身份。" => "The specified privilege action does not exist or is unavailable, so the command was not run. Omit switch_action_id or choose an available identity for this host.",
        "继续执行" => "Resume",
        "重新规划" => "Replan",
        "跳过下一步" => "Skip next",
        "只总结" => "Summarize only",
        "收起计划" => "Collapse plan",
        "查看全部计划" => "Show full plan",
        "已批准" => "Approved",
        "正在建立 SSH 连接…" => "Connecting via SSH…",
        "正在复用后台 SSH 连接…" => "Reusing background SSH connection…",
        "正在切换执行身份…" => "Switching execution account…",
        "命令已下发，等待远端输出…" => "Command sent, waiting for remote output…",
        "等待命令输出…" => "Waiting for output…",
        "登录" => "Login",
        "复制消息" => "Copy message",
        "已复制消息" => "Message copied",
        "引用回复" => "Quote in reply",
        "移除引用" => "Remove quote",
        "添加到聊天" => "Add to chat",
        "已复制选中内容" => "Selection copied",
        "重发" => "Resend",
        "加入队列，待当前任务结束后发送" => {
            "Queue this message to send after the current task"
        }
        "加入队列 · Enter" => "Add to queue · Enter",
        "排队中" => "Queued",
        "等待继续" => "Paused",
        "继续发送" => "Resume sending",
        "立即发送" => "Send now",
        "立即发送，补充到当前任务" => "Send now as additional instructions for the current task",
        "已补充指令，当前命令结束后将按新要求继续。" => "Instructions added. The task will use them after the current command finishes.",
        "已补充到当前任务。" => "Instructions added to the current task.",
        "移除排队消息" => "Remove queued message",
        "请先选择可用的 AI 模型。" => "Select an available model first.",
        "连接或文件身份已变化，请切回原会话后继续。" => {
            "The session or file account changed. Switch back before continuing."
        }
        "模型或执行设置已更改，请确认后继续发送。" => {
            "Model or execution settings changed. Review them before resuming."
        }
        "请分析附图。" => "Please analyze the attached image.",
        "请移除图片或选择支持图片的模型" => {
            "Remove the images or choose a model with image support."
        }
        "每条消息最多附加 4 张图片。" => "Attach up to 4 images per message.",
        "当前模型未开启图片输入，请启用多模态或切换模型。" => {
            "Enable image input for this model or switch models."
        }
        "图片" => "Image",
        "无法插入图片引用，请重试。" => "Could not insert the image reference. Try again.",
        "剪贴板图片" => "Clipboard image",
        "无法读取剪贴板图片，请换用 PNG 或 JPEG。" => {
            "Could not read the clipboard image. Try PNG or JPEG."
        }
        "图片预览失败" => "Could not preview image",
        "正在处理图片…" => "Processing images…",
        "只读问答不调用执行工具。" => "Read-only Q&A does not run tools.",
        "当前通道或权限不支持切换用户，命令未执行。" => "The current channel or policy does not allow switching users. The command was not run.",
        "无法隔离 Codex 的本地工具，请检查 CLI 版本或切换模型。" => "Could not isolate Codex tools. Check your CLI version or choose another model.",
        "命令在当前终端的子 Shell 中执行，目录和环境变量的更改仅对本次命令生效。" => {
            "Commands run in a child shell in the current terminal. Directory and environment changes last for one command."
        }
        "前台 CMD 仅支持单行命令，请分步执行。" => {
            "Foreground CMD supports one line per command. Run each step separately."
        }
        "内置命令在独立的后台本地进程中执行，不写入当前终端，仅支持执行命令。" => {
            "Built-in commands run in a separate local background process without writing to the current terminal; only shell commands are supported."
        }
        "此工具需要已保存的 SSH 连接；本地后台通道仅支持执行命令。" => {
            "This tool requires a saved SSH connection; the local background channel only runs shell commands."
        }
        "此工具需要已保存的 SSH 连接；当前终端通道仅支持执行命令。" => {
            "This tool requires a saved SSH connection; the current terminal channel only runs shell commands."
        }
        "后台本地" => "Background local",
        "执行目录" => "Working directory",
        "终端目录不可用，使用默认目录" => "Terminal directory unavailable, using the default directory",
        "当前通道没有可用的执行目标，仅支持问答。" => {
            "No target is available on this channel. Only Q&A is available for now."
        }
        "后台本地通道" => "Background local",
        "后台本地通道（推荐）" => "Background local (recommended)",
        "在隐藏的后台本地进程执行命令，不占用也不污染当前终端" => {
            "Run commands in a hidden background process without touching or polluting the current terminal"
        }
        "已取消执行。" => "Execution cancelled.",
        "后台命令启动失败" => "Failed to start background command",
        "后台命令等待失败" => "Failed while waiting for background command",
        "后台命令超过 120 秒，已停止该命令。" => "The background command exceeded 120 seconds and was stopped.",
        "后台命令执行超时，已终止。" => "Background command timed out and was terminated.",
        "后台命令输出超过上限，已终止。" => "Background command output exceeded the limit and was stopped.",
        "命令输出过大，已停止读取；请缩小查询范围。" => "Command output was too large and reading stopped; narrow the query scope.",
        "内置工具通过独立的 SSH/SFTP 通道执行，无需开启 MCP 服务。" => "Built-in tools use a separate SSH/SFTP connection. The MCP service is optional.",
        "本地 CLI 生成回答和工具请求。KunTerminal 按 AI 面板的权限和通道执行，无需配置 MCP。" => "The local CLI writes replies and proposes tool calls. KunTerminal runs them under the policy and channel in the AI panel. No MCP setup is required.",
        "代码片段已附加，点击附件可预览。" => {
            "Code attached. Click the attachment to preview it."
        }
        "预览附件" => "Preview attachment",
        "以下是已收到的部分回复，内容不完整。" => {
            "The response below is incomplete."
        }
        "重试回答" => "Retry answer",
        "仅使用已有结果生成回答，不再执行工具。" => {
            "Use existing results to answer without running tools again."
        }
        "AI 回复正文和工具参数合计超过 1 MiB，请缩小问题范围或分段提问。" => {
            "The reply and tool arguments exceed 1 MiB. Try a narrower question or ask in parts."
        }
        "AI 流式传输超过 32 MiB，请分段提问。" => {
            "The AI response stream exceeds 32 MiB. Ask in smaller parts."
        }
        "AI 响应数据超过 8 MiB，请分段提问。" => {
            "The AI response data exceeds 8 MiB. Ask in smaller parts."
        }
        "读取 AI 回复时连接中断，请检查网络后重试。" => {
            "The connection broke while reading the AI response. Check the network and try again."
        }
        "AI 回复不完整，请重试。" => "The AI response was incomplete. Try again.",
        "AI 服务返回了无效的回复格式。" => {
            "The AI service returned an invalid response format."
        }
        "AI 服务已达到输出上限，请分段提问。" => {
            "The AI service reached its output limit. Ask in smaller parts."
        }
        "不限模式下，手动续跑也不设步数上限。" => "Continuing also has no step limit in unlimited mode.",
        "重复成功的调用可能一直运行，建议开启检测。" => "Successful calls could repeat indefinitely. Consider enabling detection.",
        "仅在达到步数或连续失败上限时暂停。" => "Pauses at the step limit or after consecutive failures.",
        "AI 排查设置" => "AI investigation settings",
        "每次工具调用计一步。设置自动保存，从下一轮排查起生效。" => "Each tool call counts as one step. Changes are saved automatically for new investigations.",
        "每轮步数上限" => "Steps per investigation",
        "每次续跑步数" => "Steps per continuation",
        "连续失败上限" => "Consecutive failure limit",
        "智能重复检测" => "Repetition detection",
        "连续第三次发起相似调用前暂停。" => "Pause before the third similar tool call in a row.",
        "输入正整数" => "Positive integer",
        "自定义步数" => "Custom step limit",
        "请输入大于零的整数步数。" => "Enter a whole number greater than zero.",
        "应用" => "Apply",
        "不限" => "Unlimited",
        "不限步数时，审批和暂停保护仍然生效。" => "Approvals and pause safeguards still apply without a step limit.",
        "先打开 IDE 终端，连接后再确认发送" => "Open the IDE terminal, then confirm sending the command",
        "无法引用当前文件。" => "This file cannot be attached.",
        "移除文件引用" => "Remove file reference",
        "已附加代码片段" => "Code excerpt attached",
        "仅引用路径和文件用户" => "Path and file account only",
        "文件身份或连接已更改，请重新发起请求。" => "File account or connection changed. Start a new request.",
        "提权已关闭，无法使用此文件身份。" => "Privilege escalation is off. The selected file account is unavailable.",
        "临时 sudo 口令不提供给 AI，请切回登录用户或选择已保存的切换动作。" => "AI cannot use temporary sudo credentials. Choose the login account or a saved switch action.",
        "读取原文件失败，无法应用修改。" => "Unable to read the original file. Changes cannot be applied.",
        "批准读取原文件后显示 Diff，写入需再次确认。" => "Approve reading the original file to see the diff. Writing requires a separate approval.",
        "读取并预览 Diff" => "Read and preview diff",
        "批准创建文件" => "Approve file creation",
        "此文件有未保存的编辑或正在保存，请先处理再批准。" => "This file has unsaved changes or a save in progress. Resolve them before approving.",
        "已关联主机，可通过后台 SSH 排查。" => "Host linked. Background SSH is available.",
        "模型服务" => "Providers",
        "AI 模型服务" => "AI provider",
        "API 提供商" => "API providers",
        "新增提供商" => "Add provider",
        "请输入 API 密钥" => "Enter an API key",
        "输入模型名称" => "Enter a model name",
        "请选择或输入一个默认模型。" => "Select or enter one default model.",
        "请填写服务地址。" => "Enter the service URL.",
        "请求头名称" => "Header name",
        "请求头值" => "Header value",
        "留空保留原值" => "Leave blank to keep the saved value",
        "留空使用默认超时" => "Leave blank for the default timeout",
        "请求超时须为 1–600 秒，留空使用默认值。" => {
            "Enter a timeout of 1–600 seconds or leave it blank for the default."
        }
        "自定义请求头不能超过 16 个。" => "Use up to 16 custom headers.",
        "自定义请求头名称无效或重复。" => "Invalid or duplicate header name.",
        "不能覆盖系统请求头。" => "System headers cannot be overridden.",
        "自定义请求头值无效。" => "Invalid custom header value.",
        "请填写自定义请求头的值。" => "Enter a value for the custom header.",
        "无法读取已保存的自定义请求头。" => {
            "Could not read the saved custom headers."
        }
        "提供商标识重复。" => "Duplicate provider ID.",
        "提供商配置已变化，请重新打开。" => {
            "Provider settings changed. Reopen the editor to continue."
        }
        "AI 请求超时。" => "AI request timed out.",
        "提供商类型" => "Provider type",
        "提供商名称" => "Provider name",
        "默认模型" => "Default model",
        "默认服务地址" => "Default endpoint",
        "默认模型（沿用 CLI 配置）" => "Default (use CLI configuration)",
        "沿用 CLI 默认" => "CLI default",
        "拉取模型" => "Fetch models",
        "刷新模型" => "Refresh models",
        "删除提供商" => "Delete provider",
        "删除提供商？" => "Delete provider?",
        "保存提供商" => "Save provider",
        "设为当前" => "Set as active",
        "未选择模型" => "No model selected",
        "暂无可用模型" => "No models available",
        "请在 AI 设置中配置提供商并拉取模型" => {
            "Configure a provider and fetch its models in AI settings"
        }
        "点击“拉取模型”获取可用模型，或手动输入模型名称" => {
            "Fetch available models or enter a model name manually"
        }
        "搜索模型或提供商…" => "Search models or providers…",
        "搜索模型或提供商" => "Search models or providers",
        "清除搜索" => "Clear search",
        "搜索结果" => "Search results",
        "没有匹配的模型" => "No matching models",
        "个模型" => "models",
        "推理强度" => "Reasoning effort",
        "低" => "Low",
        "中" => "Medium",
        "高" => "High",
        "极高" => "XHigh",
        "最大" => "Max",
        "当前不支持" => "Not supported",
        "该 CLI 不支持推理强度" => "This CLI does not support reasoning effort",
        "该 CLI 使用默认模型" => "This CLI uses its default model",
        "未发现可切换的模型，可沿用 CLI 配置" => {
            "No switchable models found. Keep using the CLI configuration."
        }
        "自定义命令使用其默认模型" => "Custom commands use their default model",
        "自定义" => "Custom",
        "自定义技能" => "Custom skills",
        "知识文档" => "Knowledge",
        "主机记忆" => "Host memory",
        "服务地址" => "Base URL",
        "OpenAI 服务地址" => "OpenAI base URL",
        "模型" => "Model",
        "OpenAI 模型" => "OpenAI model",
        "API 密钥" => "API key",
        "OpenAI API 密钥" => "OpenAI API key",
        "API 密钥（留空保留已保存的密钥）" => "Leave blank to keep the saved API key",
        "名称或连接 ID" => "Name or connection ID",
        "多模态" => "Multimodal",
        "支持发送图片" => "Allow image attachments",
        "命令" => "Command",
        "新建" => "New",
        "暂无条目" => "No entries yet",
        "编辑条目" => "Edit entry",
        "新建条目" => "New entry",
        "连接名称或 ID" => "Connection name or ID",
        "名称" => "Name",
        "内容" => "Content",
        "删除条目" => "Delete entry",
        "保存条目" => "Save entry",
        "删除条目？" => "Delete entry?",
        "已删除条目" => "Entry deleted",
        "已保存条目" => "Entry saved",
        "请填写名称和内容。" => "Enter a name and content.",
        "问问 AI…" => "Ask AI…",
        "描述要排查的任务…" => "Describe the problem to investigate…",
        "请先完成或取消当前任务。" => "Finish or cancel the current task first.",
        "选择终端会话后才能创建任务。" => {
            "Select a terminal session to create a task."
        }
        "选择 PNG、JPEG、GIF 或 WebP 图片" => "Select PNG, JPEG, GIF or WebP images",
        "无技能" => "No skill",
        "日志诊断" => "Log analysis",
        "系统状态" => "System status",
        "技能" => "Skill",
        "选择技能" => "Choose a skill",
        "排障模板" => "Playbook",
        "无模板" => "No playbook",
        "运维 AI 助手" => "DevOps AI Copilot",
        "收起 AI 助手" => "Collapse AI Copilot",
        "问问 AI 助手" => "Ask AI Copilot",
        "复制代码" => "Copy code",
        "代码已复制" => "Code copied",
        "发送" => "Send",
        "确认后在当前终端执行" => "Review and run in the current terminal",
        "此代码仅支持复制" => "This code can only be copied",
        "正在生成回复…" => "Generating a reply…",
        "聊天" => "Chat",
        "任务" => "Task",
        "关闭提示" => "Dismiss",
        "移除图片" => "Remove image",
        "AI 消息" => "AI message",
        "添加图片" => "Add image",
        "停止生成" => "Stop generating",
        "创建任务" => "Create task",
        "发送 · Enter" => "Send · Enter",
        "Java 启动排查" => "Java startup",
        "磁盘空间排查" => "Disk space",
        "端口冲突排查" => "Port conflicts",
        "Nginx 502 排查" => "Nginx 502",
        "MySQL 连接排查" => "MySQL connection",
        "容器状态排查" => "Container status",
        "单张图片不能超过 5 MiB。" => "Each image must be 5 MiB or smaller.",
        "请选择 PNG、JPEG、GIF 或 WebP 图片。" => "Choose a PNG, JPEG, GIF or WebP image.",
        "等待确认" => "Awaiting approval",
        "执行中" => "Running",
        "已暂停" => "Paused",
        "AI 任务" => "AI task",
        "未执行" => "Not run",
        "执行此命令？" => "Run this command?",
        "执行" => "Run",
        "原终端会话已关闭或更换。" => {
            "The original terminal session was closed or replaced."
        }
        "已跳过。" => "Skipped.",
        "任务报告已导出。" => "Task report exported.",
        "完成" => "Done",
        "已返回" => "Returned",
        "待执行" => "Pending",
        "收起输出" => "Hide output",
        "查看输出" => "Show output",
        "步骤" => "Step",
        "导出 Markdown 报告" => "Export Markdown report",
        "当前命令结束后暂停" => "Pausing after this command",
        "继续" => "Resume",
        "暂停" => "Pause",
        "跳过" => "Skip",
        "确认执行" => "Confirm and run",
        "退出码" => "Exit",
        "本地 CLI 命令格式无效。" => "Invalid local CLI command.",
        "未找到 Codex、Claude、Antigravity、Gemini 或 Ollama。请在 AI 设置填写本地 CLI 的可执行文件路径。" => {
            "No Codex, Claude, Antigravity, Gemini or Ollama installation was found. Enter the executable path in AI settings."
        }
        "当前本地 CLI 不支持图片输入。" => "This local CLI does not accept images.",
        "本地 CLI 的回复超限。" => "The local CLI response was too large.",
        "本地 CLI 未返回内容，请检查命令参数和模型配置。" => {
            "The CLI returned no content. Check its arguments and model settings."
        }
        "AI 请求超过 90 秒。" => "The AI request timed out after 90 seconds.",
        "请先在当前提供商设置中开启「多模态」再发送图片。" => {
            "Enable Multimodal in the current provider settings before sending images."
        }
        "请在 AI 设置填写模型和 API Key。" => {
            "Enter the model and API key in AI settings."
        }
        "OpenAI 地址无效。" => "Invalid OpenAI URL.",
        "请使用 HTTP 或 HTTPS 的 OpenAI 地址。" => "Use an HTTP or HTTPS URL for OpenAI.",
        "API Key 格式无效。" => "Invalid API key format.",
        "无法创建 AI 请求。" => "Could not create the AI request.",
        "AI 服务在生成回复时返回错误，请稍后重试。" => {
            "The AI service returned an error while generating the response. Try again later."
        }
        "AI 服务已过滤本次回复，请调整提问内容。" => {
            "The AI service filtered this response. Try rephrasing your question."
        }
        "AI 服务未返回消息。" => "The AI service returned no message.",
        "随心输入，@ 引用终端/主机，/ 使用技能" => {
            "Ask anything, @ terminal/host, / skills"
        }
        "技能与模板" => "Skills & templates",
        "通道与审计" => "Channel & audit",
        "通道与策略" => "Channel & policy",
        "AI 运维调用日志" => "AI ops call logs",
        "调用日志" => "Call logs",
        "AI 运维操作日志已独立落盘至 logs/ai/，并统一收口至「设置 / 诊断中心 / AI 运维日志」。每条记录以「链路 ID」关联当轮对话任务，支持按主机筛选与时间线回放。" => "AI ops logs are stored separately under logs/ai/ in Settings / Diagnostics / AI ops logs. Each entry uses a Trace ID mapped to its conversation task for host filtering and timeline replay.",
        "只读问答" => "Read-only Q&A",
        "严格代理" => "Strict agent",
        "标准代理" => "Standard agent",
        "放开代理" => "Open agent",
        "后台 SSH 通道" => "Background SSH",
        "后台 SSH" => "Background SSH",
        "当前终端通道" => "Current terminal",
        "当前终端" => "Current terminal",
        "后台 SSH / SFTP 通道（推荐）" => "Background SSH / SFTP channel (recommended)",
        "独立通道执行命令、读写文件与安全提权，不污染前台终端" => {
            "Run commands, read/write files, and escalate privileges without polluting your terminal"
        }
        "当前前台终端通道（PTY）" => "Current foreground terminal (PTY)",
        "在当前终端显示命令和输出，每条命令独立执行" => {
            "Run each command separately and show its output in the current terminal"
        }
        "内置工具与执行通道" => "Built-in tools and execution channel",
        "允许请求已保存的自主提权动作" => "Allow saved switch-user escalation",
        "生产主机变更 / 提权强制确认" => "Confirm production changes and elevation",
        "已开启" => "On",
        "已关闭" => "Off",
        "开启" => "On",
        "关闭" => "Off",
        "上下文" => "Context",
        "条消息" => "messages",
        "当前附带上下文" => "Attached context",
        "附带终端最近 120 行输出" => "Attach last 120 terminal lines",
        "自动注入当前主机记忆" => "Inject current host memory",
        "默认提权动作" => "Default switch-user",
        "压缩历史对话" => "Compact history",
        "新建对话" => "New chat",
        "历史会话" => "Session history",
        "记忆" => "Memory",
        "去设置" => "Settings",
        "生产" => "Prod",
        "生产主机" => "Production",
        "添加附件或技能" => "Add attachment or skill",
        "附带终端选中文本" => "Attach terminal selection",
        "选择运维技能（/）" => "Choose skill (/)",
        "移除技能" => "Remove skill",
        "移除片段" => "Remove snippet",
        "终端选中片段" => "Terminal selection",
        "引用知识" => "Knowledge",
        "请求自主提权执行" => "Privilege escalation request",
        "请求写入配置（Diff 确认）" => "Write file (Diff confirmation)",
        "高风险命令确认" => "High-risk command confirmation",
        "等待确认执行" => "Awaiting confirmation",
        "提权动作（凭据隔离）" => "Switch-user action (credentials isolated)",
        "密码由桌面端安全注入，模型不可见" => "Password injected locally; never sent to AI",
        "普通权限（不提权）" => "Standard user (no escalation)",
        "待执行命令" => "Command to run",
        "自动备份 .bak" => "Auto backup .bak",
        "拒绝" => "Reject",
        "批准执行" => "Approve & run",
        "批准备份并应用" => "Backup & apply",
        "本任务允许只读提权" => "Allow elevated reads for this task",
        "本任务允许相同命令" => "Allow this command for this task",
        "本任务允许普通命令" => "Allow routine commands for this task",
        "授权后，本任务在此主机上使用同一身份执行其他普通命令（含变更）时将不再询问。" => {
            "This also allows other routine commands, including changes, on this host with the same account for the rest of this task."
        }
        "本任务授权" => "Task approval",
        "任务已授权" => "Task approved",
        "撤销本次任务授权" => "Revoke task approvals",
        "仅允许这次" => "Allow once",
        "命令或执行身份已变化，请重新核对本次任务授权。" => {
            "The command or account changed. Review the task approval again."
        }
        "建议沉淀到主机记忆" => "Save to host memory",
        "忽略" => "Dismiss",
        "记住" => "Save",
        "自动采集画像" => "Probe host profile",
        "导入 .md" => "Import .md",
        "内置模板（可复制为自定义）" => "Built-in templates (copy to customize)",
        "复制为自定义技能" => "Copy as custom skill",
        "内置工具的执行通道与提权策略" => "Built-in tool execution and elevation policy",
        "内置 AI 独立审批和审计，不继承外部 MCP 权限。生产保护在标准模式下默认开启，放开模式下默认关闭。开启后，生产主机变更和提权需先确认，可按审批卡提示授权本次任务。" => {
            "Built-in AI approvals and auditing are independent of MCP. Production protection defaults to on in Standard and off in Open. When enabled, production changes and elevation require initial approval. Eligible requests offer approval for this task."
        }
        "常规只读探测（df / ps / read_file）" => "Read-only checks (df, ps, read_file)",
        "自主提权只读（sudo / su 查日志）" => "Elevated reads (sudo, su)",
        "文件写入（含 Diff）" => "File writes with diff",
        "高危破坏命令（rm -rf / mkfs）" => "Destructive commands",
        "逐次确认" => "Confirm",
        "强制确认" => "Required",
        "自动执行" => "Automatic",
        "可按任务授权" => "Task approval",
        "暂无审计记录。AI 通过后台通道或终端执行的操作将自动汇总于此。" => "No audit records yet. AI operations from both execution channels appear here.",
        "最近 AI 运维审计记录" => "Recent AI audit log",
        "一键主机体检" => "System health check",
        "允许只读提权" => "Read-only escalation",
        "纯只读" => "Read-only",
        "已拒绝" => "Rejected",
        "已停止" => "Stopped",
        "步" => "steps",
        "操作系统" => "OS",
        "内核" => "Kernel",
        "运行时" => "Runtime",
        "操作类型" => "Operation",
        "严格" => "Strict",
        "标准（默认）" => "Standard (default)",
        "放开" => "Open",
        "时间" => "Time",
        "本地时间" => "Local time",
        "执行命令" => "Command",
        "耗时" => "Duration",
        "条记录" => "records",
        "只读" => "Read-only",
        "标准" => "Standard",
        "点击调整" => "Click to adjust",
        "根据上一次响应实测值" => "Measured from last response",
        "根据上一次响应的估算值" => "Estimated from last response",
        "系统" => "System",
        "对话" => "Chat",
        "工具输出" => "Tools",
        "终端/记忆" => "Env/Mem",
        "单轮工具预算 24k 字符" => "Tool budget 24k chars/turn",
        "压缩历史上下文" => "Compact context",
        "已压缩历史" => "Compacted",
        "正在分析并规划下一步…" => "Analyzing and planning next step…",
        "正在汇总阶段性结论…" => "Summarizing findings…",
        "已用完本轮排查步数" => "Step budget reached",
        "已阻止第三次相似调用" => "Blocked a third similar call",
        "上次任务未完成，恢复会话时未自动执行。" => "Previous task incomplete. Restoring the conversation did not resume execution.",
        "已中止本轮排查与后台命令。" => "Turn and background commands cancelled.",
        "重试本轮" => "Retry turn",
        "重试" => "Retry",
        "执行失败，请重试。" => "Execution failed. Please retry.",
        "复制全文" => "Copy all",
        "已复制完整结论" => "Answer copied",
        "重新生成" => "Regenerate",
        "存入主机记忆" => "Save to memory",
        "继续排查" => "Continue inspection",
        "已参考" => "Referenced",
        "篇知识" => "docs",
        "忽略此篇" => "Ignore",
        "排查中" => "Inspecting",
        "排查过程" => "Inspection",
        "未完成" => "Incomplete",
        "已中止" => "Cancelled",
        "思考过程" => "Thinking",
        "复制命令" => "Copy command",
        "已复制命令" => "Command copied",
        "复制输出" => "Copy output",
        "已复制输出" => "Output copied",
        "在终端重跑" => "Rerun in terminal",
        "（等待输出…）" => "(Waiting for output…)",
        "有新输出 ↓" => "New output ↓",
        "↓ 回到底部" => "↓ Jump to bottom",
        "收起已完成步骤" => "Hide completed steps",
        "将执行结果交 AI 总结" => "Summarize results with AI",
        "已生成 AI 总结" => "Summarized",
        "确认在当前终端执行此命令？" => "Run this command in the active terminal?",
        "多步排查清单" => "Inspection checklist",
        "引用上下文（@）" => "Attach context (@)",
        "↑↓ 选择 · Enter 确认" => "↑↓ Select · Enter Apply",
        "无匹配项" => "No matches",
        "@终端最近输出" => "@terminal-tail",
        "最近 120 行" => "Last 120 lines",
        "终端输出 (120行)" => "Terminal output (120 lines)",
        "@当前选中文本" => "@terminal-selection",
        "终端选区" => "Selection",
        "@主机记忆" => "@host-memory",
        "OS 与备注" => "OS & notes",
        "知识库" => "knowledge",
        "知识" => "Doc",
        "移除上下文" => "Remove context",
        "移除知识引用" => "Remove doc",
        "停止当前任务" => "Stop active turn",
        "已中止当前排查与后台任务" => "Cancelled active turn and background task",
        "已由用户中止后台执行。" => "Background execution cancelled by user.",
        "当前没有可压缩的历史工具输出" => "No verbose tool outputs to compact",
        "已存入当前主机记忆" => "Saved to host memory",
        "已归档当前对话并开启新会话" => "Archived chat and started a new session",
        "已关联终端输出与后台通道" => "Connected to terminal output & background SSH",
        "可引用当前终端输出、后台排查或添加图片" => "Reference terminal output, inspect over SSH, or attach images",
        "诊断终端选中的报错内容" => "Diagnose selected terminal error",
        "一键后台只读体检（CPU / 内存 / 磁盘）" => "Run read-only health check (CPU / Mem / Disk)",
        "分析当前终端最近报错与日志" => "Analyze recent terminal errors & logs",
        "使用 /nginx502 排查网关与上游故障" => "Diagnose Nginx 502 & upstream with /nginx502",
        "暂无主机记忆，可在 AI 设置 → 主机记忆中自动采集或添加。" => "No host memory yet. Probe or add notes in AI Settings → Host memory.",
        "当前主机暂无已归档的历史对话" => "No archived chats for this host yet",
        "此工具需要已保存的 SSH 连接（请切换到后台 SSH 通道）。" => "This tool requires a saved SSH connection (switch to Background SSH).",
        "当前没有活跃终端会话。" => "No active terminal session.",
        "（新建文件）" => "(New file)",
        "正在读取远端原文件生成 Diff…" => "Reading remote file for diff…",
        _ => return None,
    })
}
