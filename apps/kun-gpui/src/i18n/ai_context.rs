pub(super) fn translate(label: &str) -> Option<&'static str> {
    Some(match label {
        "历史对话" => "Previous chat",
        "无法启动历史会话服务，本次对话暂时只在窗口内保留。" => {
            "Chat storage could not start. This chat will stay in this window only."
        }
        "降低上限后，超出数量的旧记录会在打开该主机或保存对话时删除。" => {
            "Lowering the limit removes older chats when you open that host or save a chat."
        }
        "本地 CLI 的命令行长度超限，请压缩历史或调低上下文与会话中的工具预算和历史轮数。" => {
            "The prompt exceeds the local CLI command-line limit. Compact the history or reduce tool and history limits under Context & chats."
        }
        "原图或编辑器附件未保存，请重新附加后提问。" => {
            "Images and editor attachments are not saved. Reattach them to ask again."
        }
        "搜索标题或对话内容" => "Search titles or messages",
        "正在读取会话…" => "Loading chats…",
        "没有匹配的会话" => "No matching chats",
        "会话名称" => "Chat name",
        "删除会话" => "Delete chat",
        "请先结束当前任务，再切换会话。" => {
            "Finish the current task before switching chats."
        }
        "请先结束当前任务并清空待发消息。" => {
            "Finish the current task and clear queued messages first."
        }
        "已压缩历史上下文，原始输出已保留" => {
            "History compacted. Original output kept."
        }
        "已压缩历史上下文" => "History compacted",
        "AI 会话历史读写失败" => "Could not access chat history",
        "AI 会话记录不可用" => "This chat is unavailable",
        "AI 会话记录超过存储上限" => "The chat exceeds the storage limit",
        "AI 会话已更新或删除，请刷新历史记录后重试。" => {
            "The chat was updated or deleted. Refresh the chat list and try again."
        }
        "上下文与会话" => "Context & chats",
        "会话历史" => "Chat history",
        "自动保存对话" => "Save chats automatically",
        "脱敏记录仅在本机加密保存，不含原图、未发送的消息或临时授权。" => {
            "Redacted chats are encrypted on this device. Original images, unsent messages and temporary permissions are excluded."
        }
        "重新打开时恢复上次对话" => "Restore the last chat on reopen",
        "每台主机保留的对话数" => "Chats kept per host",
        "模型上下文" => "Model context",
        "自动模式按模型估算窗口，并根据窗口大小分配历史轮数与工具输出预算。" => {
            "Auto estimates the context window from the model name and adjusts the history and tool output budgets to fit."
        }
        "默认上下文窗口（tokens）" => "Default context window (tokens)",
        "每轮工具输出预算（字符）" => "Tool output per turn (characters)",
        "发送给模型的历史轮数" => "Previous turns sent to the model",
        "附带的终端输出行数" => "Lines of terminal output to include",
        "按模型设置窗口" => "Per-model context windows",
        "模型名称不区分大小写，同名模型共用设置。单独设置优先于默认窗口。" => {
            "Overrides take priority over the default. Models with the same name share a setting, regardless of case."
        }
        "模型名称" => "Model name",
        "窗口 tokens" => "Window tokens",
        "填入当前模型" => "Use current model",
        "使用默认值" => "Use default",
        "已保存模型上下文窗口。" => "Model window saved.",
        "请输入单个模型名称。" => "Enter a single model name.",
        "请输入范围内的整数" => "Enter a whole number in this range",
        "自动" => "Auto",
        "历史上下文压缩" => "History compaction",
        "自动压缩历史上下文" => "Compact history automatically",
        "压缩阈值（%）" => "Compact at (%)",
        "保留历史工具输出" => "Keep original tool output",
        "开启后只压缩发给模型的内容，仍可在对话中查看原始脱敏输出。" => {
            "When enabled, only the model input is compacted. Original redacted output remains visible in the chat."
        }
        "此模型的上下文窗口" => "Context window for this model",
        "此模型的上下文窗口（tokens）" => "Context window for this model (tokens)",
        "默认" => "Default",
        "留空使用默认窗口" => "Leave blank to use the default window",
        "模型窗口已更改，请重新打开编辑器。" => {
            "The model window changed. Reopen the editor to review the new value."
        }
        _ => return None,
    })
}
