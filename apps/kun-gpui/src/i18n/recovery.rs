pub(super) fn translate(label: &str) -> Option<&'static str> {
    Some(match label {
        "SSH 自动重连" => "SSH auto-reconnect",
        "SSH 连接或自动重连设置已更改" => {
            "The SSH target or reconnect settings changed"
        }
        "无法读取 SSH 凭据" => "Cannot read SSH credentials",
        "仅在网络中断或心跳超时后重试，间隔逐次加倍。可在单个 SSH 连接中覆盖开关。" => {
            "Retry after network loss or a missed keepalive. The delay doubles after each failure. Individual SSH profiles can override this switch."
        }
        "跟随全局" => "Use global",
        "开启" => "On",
        "最多重试次数" => "Retry limit",
        "初始间隔（秒）" => "Initial delay (s)",
        "最大间隔（秒）" => "Max delay (s)",
        "重试次数须为 1–20，间隔须为 1–300 秒。" => {
            "Enter 1–20 attempts and delays of 1–300 seconds."
        }
        "最大间隔不能小于初始间隔。" => {
            "The maximum delay must be at least the initial delay."
        }
        "立即重试" => "Retry now",
        "自动重连次数已用完，可按 Enter 手动重连" => {
            "Retry limit reached. Press Enter to reconnect."
        }
        "主机指纹需要确认，已停止自动重连" => {
            "Host key verification required. Auto-reconnect stopped."
        }
        "已取消自动重连" => "Auto-reconnect canceled",
        "自动重连失败。" => "Auto-reconnect failed.",
        "开始自动重连" => "Starting auto-reconnect",
        "诊断中心" => "Diagnostics",
        "崩溃记录、连接事件与诊断报告" => "Crashes, connection events and reports",
        "进程启动" => "Process started",
        "正常退出" => "Normal shutdown",
        "检测到上次进程未正常退出" => "Previous process ended unexpectedly",
        "Rust 运行异常" => "Rust panic",
        "配置加载失败" => "Could not load configuration",
        "后台服务异常" => "Session service error",
        "SSH 连接失败" => "SSH connection failed",
        "认证失败" => "Authentication failed",
        "主机指纹需要确认" => "Host key verification required",
        "文件连接失败" => "File connection failed",
        "读取诊断日志失败" => "Could not read diagnostics",
        "诊断报告已导出" => "Report exported",
        "诊断报告导出失败" => "Could not export report",
        "诊断日志已清空" => "Diagnostic logs cleared",
        "清空诊断日志失败" => "Could not clear diagnostic logs",
        "进程内会话" => "In-process sessions",
        "终端标签" => "Terminal tabs",
        "本地记录事件类型、时间和异常代码位置，可导出最近 300 条。报告不含主机地址、终端内容或凭据。" => {
            "Up to 300 recent events with timestamps and fault locations can be exported. Host addresses, terminal contents and credentials are excluded."
        }
        "刷新" => "Refresh",
        "复制报告" => "Copy report",
        "导出报告" => "Export report",
        "诊断报告已复制" => "Report copied",
        "确认清空全部日志" => "Clear all logs?",
        "清空日志" => "Clear logs",
        "全部事件" => "All events",
        "崩溃与异常退出" => "Crashes and unexpected exits",
        "正在加载…" => "Loading…",
        "暂无诊断记录" => "No diagnostics yet",
        "桌面端" => "Desktop",
        "列表显示前 50 条，导出可查看全部筛选记录。" => {
            "Showing 50 events. Export for all matching records."
        }
        "时间" => "Time",
        "事件" => "Event",
        "来源" => "Source",
        "运行模式" => "Runtime",
        "已记录事件" => "Recorded events",
        "无异常记录" => "No anomalies",
        "暂无崩溃或异常退出记录" => "No crashes or unexpected exits",
        "切换到「全部事件」查看其他诊断记录。" => {
            "Switch to All events to see the remaining diagnostics."
        }
        "进程启动、异常退出与连接事件会记录在这里。" => {
            "Process starts, unexpected exits and connection events are recorded here."
        }
        _ => return None,
    })
}
