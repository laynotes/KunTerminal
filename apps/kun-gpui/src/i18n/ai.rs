pub(super) fn translate(label: &str) -> Option<&'static str> {
    Some(match label {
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
        "读取 AI 回复失败或回复超限。" => {
            "The AI response was unreadable or too large."
        }
        "AI 服务未返回消息。" => "The AI service returned no message.",
        _ => return None,
    })
}
