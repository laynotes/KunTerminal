use std::fmt::Display;

use super::{english, tr};

// Core errors cross the daemon boundary as text. Translate known application
// messages on the UI thread, keeping paths, server responses and tool output intact.
pub(crate) fn error(err: &(impl Display + ?Sized)) -> String {
    let raw = err.to_string();
    let mut message = raw.as_str();
    for prefix in ["internal error: ", "authentication failed: "] {
        if let Some(detail) = message.strip_prefix(prefix) {
            message = detail;
        }
    }
    if !english() {
        return if let Some(detail) = raw.strip_prefix("authentication failed: ") {
            format!("认证失败。{detail}")
        } else {
            message.to_owned()
        };
    }
    translated_message(message).unwrap_or(raw)
}

fn translated_message(message: &str) -> Option<String> {
    let label = tr(message);
    if label != message {
        return Some(label.to_owned());
    }
    // Both manifest checks and downloads append the mirror count to the
    // original GitHub error only after all fallback attempts fail.
    if let Some((reason, count)) = message
        .strip_suffix(" 个加速镜像）")
        .and_then(|s| s.rsplit_once("（已尝试 "))
        && let Ok(count) = count.parse::<usize>()
    {
        let noun = if count == 1 { "mirror" } else { "mirrors" };
        return Some(format!("{} (Tried {count} {noun})", tr(reason)));
    }
    if let Some(target) = message
        .strip_prefix("本次发布没有适用于 ")
        .and_then(|s| s.strip_suffix(" 的更新包。"))
    {
        return Some(format!("This release has no update package for {target}."));
    }
    if let Some((action, tail)) = message.split_once('「') {
        if let Some((path, detail)) = tail.rsplit_once("」失败：") {
            let translated = tr(action);
            if translated != action {
                return Some(format!("{translated} “{path}” failed. {detail}"));
            }
        }
        if let Some((value, suffix)) = tail.rsplit_once('」') {
            match (action, suffix) {
                ("目标", "已存在") => return Some(format!("“{value}” already exists.")),
                ("找不到本地 CLI", "。请在 AI 设置检查命令或填写可执行文件的完整路径。") =>
                {
                    return Some(format!(
                        "Local CLI “{value}” was not found. Check the command or enter its full path in AI settings."
                    ));
                }
                ("无法启动本地 CLI", detail) if detail.starts_with('：') => {
                    return Some(format!(
                        "Could not start local CLI “{value}”. {}",
                        detail.trim_start_matches('：')
                    ));
                }
                ("", "不是普通文件或目录") => {
                    return Some(format!("“{value}” is not a regular file or folder."));
                }
                (_, "") if tr(action) != action => {
                    return Some(format!("{} “{value}”", tr(action)));
                }
                _ => {}
            }
        }
    }
    if let Some((prefix, detail)) = message
        .split_once('：')
        .or_else(|| message.split_once(": "))
    {
        let label = tr(prefix);
        if prefix != label {
            let detail = if prefix == "AI 会话历史读写失败" {
                tr(detail)
            } else {
                detail
            };
            return Some(format!("{label}: {detail}"));
        }
    }
    if let Some(value) = message.strip_prefix("SSH 连接测试成功 ") {
        return Some(format!("SSH connection successful {value}"));
    }
    if let Some(value) = message.strip_prefix("加载私钥失败 (") {
        return Some(format!("Could not load private key ({value}"));
    }
    for (prefix, label) in [
        ("本地 CLI 退出（", "Local CLI exited"),
        ("AI 请求失败（", "AI request failed"),
        ("AI 服务返回无效数据（", "Invalid AI service response"),
        ("拉取模型失败（", "Could not fetch models"),
    ] {
        if let Some((status, detail)) = message
            .strip_prefix(prefix)
            .and_then(|s| s.split_once("）。"))
        {
            return Some(
                format!("{label} ({status}). {detail}")
                    .trim_end()
                    .to_owned(),
            );
        }
    }
    if let Some(rest) = message.strip_prefix("跳板机「") {
        if let Some((name, detail)) = rest.split_once("」：") {
            let inner = translated_message(detail).unwrap_or_else(|| detail.to_owned());
            return Some(format!("Jump host “{name}”: {inner}"));
        }
        if let Some((name, tail)) = rest.split_once('」') {
            if let Some(target_rest) = tail.strip_prefix("拒绝转发到 ") {
                return Some(format!(
                    "Jump host “{name}” refused forwarding to {target_rest}"
                ));
            }
            if let Some(target_rest) = tail.strip_prefix("无法连接到 ") {
                return Some(format!("Jump host “{name}” could not reach {target_rest}"));
            }
            if tail == "不是 SSH 连接，不支持作为跳板转发。" {
                return Some(format!(
                    "Jump host “{name}” does not use SSH and cannot forward connections."
                ));
            }
        }
    }
    if let Some(rest) = message.strip_prefix("经由跳板机「")
        && let Some((name, detail)) = rest.split_once('」')
    {
        return Some(format!("Via jump host “{name}”{detail}"));
    }
    if let Some(limit) = message
        .strip_prefix("跳板机级数超过上限（最多支持 ")
        .and_then(|s| s.strip_suffix(" 级跳板）。"))
    {
        return Some(format!("Jump chain exceeds maximum depth ({limit} hops)."));
    }
    if let Some((deleted, rest)) = message
        .strip_prefix("已删除 ")
        .and_then(|s| s.split_once(" 项，"))
        && let Some((failed, detail)) = rest.split_once(" 项失败。")
    {
        return Some(format!(
            "Deleted {deleted} items. {failed} failed. {detail}"
        ));
    }
    None
}

pub(super) fn translate(label: &str) -> Option<&'static str> {
    Some(match label {
        "主题必须为 dark 或 light" => "Theme must be dark or light",
        "终端已关闭" => "Terminal closed",
        "传输已取消" => "Transfer canceled",
        "图片为空或超过 5 MiB。" => "The image is empty or exceeds 5 MiB.",
        "图片数据格式无效。" => "Invalid image format.",
        "图片数据解码失败。" => "Could not decode the image.",
        "每次最多可添加 4 张图片。" => "Add up to four images at a time.",
        "连接或分组配置已变化，请刷新后重试。" => {
            "Connections or groups changed. Refresh and try again."
        }
        "此设置仅适用于 SSH 连接。" => {
            "This setting is only available for SSH connections."
        }
        "请在同一分组和置顶区域内排序。" => {
            "Reorder within the same group and pin section."
        }
        "配置写入锁不可用" => "Configuration is locked",
        "解析配置文件失败" => "Could not parse the configuration file",
        "读取配置文件失败" => "Could not read the configuration file",
        "创建配置目录失败" => "Could not create the configuration folder",
        "序列化配置失败" => "Could not serialize settings",
        "打开临时配置失败" => "Could not open the temporary configuration file",
        "写入临时配置失败" => "Could not write the temporary configuration file",
        "刷新临时配置失败" => "Could not flush the temporary configuration file",
        "更新配置文件失败" => "Could not update the configuration file",
        "读取命令配置失败" => "Could not read command settings",
        "读取 AI 配置失败" => "Could not read AI settings",
        "无法读取已保存的 API Key" => "Could not read the saved API key",
        "无法加密 API Key" => "Could not encrypt the API key",
        "AI 配置集合必须为数组。" => "AI settings must be an array.",
        "配置中的 settings 必须为对象" => "The settings field must be an object",
        "配置中的 connections 必须为数组" => "The connections field must be an array",
        "配置必须为 JSON 对象" => "The configuration must be a JSON object",
        "别名、主机和用户名不能为空" => "Name, host and username are required",
        "加密密码失败" => "Could not encrypt the password",
        "加密口令失败" => "Could not encrypt the passphrase",
        "写入临时图片失败" => "Could not save the temporary image",
        "无法读取当前目录" => "Could not read the current directory",
        "处理本地图片失败" => "Could not process the local image",
        "无法加载系统证书" => "Could not load system certificates",
        "无法加载系统证书。" => "Could not load system certificates.",
        "请输入有效的 HTTPS 镜像地址，不含账号、参数或片段。" => {
            "Enter an HTTPS mirror URL without credentials, query parameters or fragments."
        }
        "该地址已由 GitHub 或内置镜像提供。" => {
            "This address belongs to GitHub or a built-in mirror."
        }
        "该镜像已添加。" => "This mirror is already on the list.",
        "最多可添加 8 个自定义镜像。" => "You can add up to 8 custom mirrors.",
        "该镜像已被移除，请重新添加。" => "This mirror was removed. Add it again.",
        "该更新源没有提供更新清单。" => "No update manifest was found on this source.",
        "无法保存更新设置" => "Could not save update settings",
        "无法创建更新临时目录" => "Could not create a temporary folder for the update",
        "当前构建没有有效的更新公钥，请使用 GitHub 发布版。" => {
            "Missing update verification key. Use a GitHub release build."
        }
        "未配置有效的更新公钥，已禁用在线更新。" => {
            "Online updates are disabled because the update verification key is missing or invalid."
        }
        "当前平台暂不支持在线更新，请从 GitHub Releases 手动安装。" => {
            "Online updates are unavailable on this platform. Install manually from GitHub Releases."
        }
        "无法启动更新任务。" => "Could not start the update task.",
        "连接 GitHub 超时，请检查网络或代理。" => {
            "The connection to GitHub timed out. Check your network or proxy."
        }
        "无法连接 GitHub，请检查网络、系统证书或代理。" => {
            "Could not connect to GitHub. Check your network, system certificates or proxy."
        }
        "在线更新仅支持 HTTP 或 HTTPS 代理。" => {
            "Online updates only support HTTP or HTTPS proxies."
        }
        "GitHub 更新重定向地址不受信任。" => {
            "GitHub redirected the update request to an untrusted URL."
        }
        "GitHub 更新重定向次数过多。" => {
            "Too many redirects while fetching the update from GitHub."
        }
        "GitHub 发布文件不存在，请稍后再试。" => {
            "GitHub release file not found. Try again later."
        }
        "GitHub 拒绝了访问请求，请检查网络或访问权限。" => {
            "GitHub denied access. Check your network or permissions."
        }
        "GitHub 请求过于频繁，请稍后再试。" => {
            "GitHub rate limit reached. Try again later."
        }
        "GitHub 暂时不可用，请稍后再试。" => {
            "GitHub is temporarily unavailable. Try again later."
        }
        "GitHub 更新请求失败。" => "The update request to GitHub failed.",
        "GitHub 返回文件超过大小限制。" => {
            "The file returned by GitHub exceeds the size limit."
        }
        "更新清单过大。" => "The update manifest is too large.",
        "GitHub 缺少更新清单签名。" => {
            "The update manifest signature is missing from GitHub."
        }
        "更新清单签名验证失败。" => "Update manifest signature verification failed.",
        "更新签名格式无效。" => "Invalid update signature format.",
        "更新清单格式不正确。" => "Invalid update manifest format.",
        "无法识别当前应用版本。" => "Could not identify the installed app version.",
        "无法识别更新版本。" => "Could not identify the update version.",
        "稳定版更新清单包含非正式版本。" => {
            "The stable update manifest lists a non-stable version."
        }
        "更新清单中的发布日期无效。" => {
            "The release date in the update manifest is invalid."
        }
        "更新包格式或大小不受支持。" => "Unsupported update package format or size.",
        "更新包 SHA-256 格式无效。" => "Invalid SHA-256 format for the update package.",
        "更新包下载地址与版本或平台不匹配。" => {
            "The download URL does not match the update version or platform."
        }
        "GitHub 上找不到该版本的更新包。" => {
            "GitHub has no update package for this version."
        }
        "已取消下载" => "Download canceled",
        "更新服务器不支持从当前位置续传。" => {
            "The server cannot resume the download at this position."
        }
        "更新下载中断，请稍后重试。" => {
            "Update download interrupted. Please try again later."
        }
        "更新文件过大，内存不足。" => "Not enough memory for the update file.",
        "更新包大小或 SHA-256 校验失败。" => {
            "Update package size or SHA-256 verification failed."
        }
        "更新包签名验证失败。" => "Update package signature verification failed.",
        "无法创建更新临时文件。" => "Could not create a temporary update file.",
        "无法保存更新包，请检查磁盘空间。" => {
            "Could not save the update package. Check available disk space."
        }
        "无法保存更新包，请检查目录权限。" => {
            "Could not save the update package. Check folder permissions."
        }
        "应用正在退出。" => "The app is quitting.",
        "请先完成所有窗口中的文件传输和文件操作。" => {
            "Finish file transfers and file operations in all windows first."
        }
        "请先保存所有窗口中的 Cloud IDE 文件并完成当前操作。" => {
            "Finish Cloud IDE operations and save your files in all windows first."
        }
        "后台会话服务正在停止，请稍候再安装更新。" => {
            "The background session service is still stopping. Try again shortly."
        }
        "连接或分组编辑窗口尚未关闭，请先保存或关闭后再安装更新。" => {
            "A connection or group editor is still open. Save or close it before updating."
        }
        "有连接确认窗口尚未处理，请先确认或取消后再安装更新。" => {
            "A connection confirmation dialog is still open. Confirm or cancel it before updating."
        }
        "有连接操作正在进行，请等待完成后再安装更新。" => {
            "A connection operation is in progress. Wait for it to finish before updating."
        }
        "端口转发配置窗口尚未关闭，请先关闭后再安装更新。" => {
            "The port forwarding dialog is still open. Close it before updating."
        }
        "快捷命令面板有未保存的草稿，请先保存或按 Esc 取消草稿。" => {
            "The command drawer has an unsaved draft. Save it or press Esc to discard it."
        }
        "AI 助手正在回滚文件更改，请等待完成后再安装更新。" => {
            "AI is rolling back file changes. Wait for it to finish before updating."
        }
        "AI 助手有正在执行的任务或回复，请先停止或等待完成后再安装更新。" => {
            "An AI task or reply is still running. Stop it or wait for it to finish before updating."
        }
        "有 SSH 会话正在建立连接，请稍候连接完成或关闭该标签后再安装更新。" => {
            "An SSH session is still connecting. Wait for it or close its tab before updating."
        }
        "有会话正在执行自动重连，请稍候或取消重连后再安装更新。" => {
            "A session is retrying its connection. Wait for it or cancel reconnecting first."
        }
        "文件连接正在建立，请稍后再试。" => {
            "A file connection is opening. Try again later."
        }
        "没有可用于安装更新的窗口。" => {
            "No application window is available for this update."
        }
        "请先保存工作，并在「基础设置」中停止后台会话服务后重试。" => {
            "Save your work and stop the background session service in General settings before retrying."
        }
        "窗口、会话或端口转发已变化，请重新确认安装。" => {
            "Windows, sessions or forwards changed. Confirm installation again."
        }
        "保存布局失败" => "Could not save window layout",
        "连接 AI 服务失败" => "Could not connect to the AI service",
        "拉取模型列表超时。" => "Fetching models timed out.",
        "模型列表返回无效 JSON。" => "The model list response is not valid JSON.",
        "模型列表格式不受支持。" => "Unsupported model list format.",
        "读取模型列表超时。" => "Reading the model list timed out.",
        "读取模型列表失败或数据超限。" => {
            "Could not read the model list or it was too large."
        }
        "会话不存在" => "Session not found",
        "会话服务连接失败" => "Could not connect to the session service",
        "会话服务连接已关闭" => "Session service connection closed",
        "会话服务协议响应无效。" => "Invalid response from the session service.",
        "会话服务令牌无效" => "Invalid session service token",
        "会话服务地址或协议版本无效。" => {
            "Invalid session service address or protocol version."
        }
        "会话服务凭据必须限制为当前用户访问。" => {
            "Only the current user may access the session service credentials."
        }
        "主机地址不能为空" => "Host is required",
        "用户名不能为空" => "Username is required",
        "端口超出范围" => "Port out of range",
        "请填写私钥文件路径" => "Enter the private key path",
        "找不到私钥文件" => "Private key file not found",
        "SSH 握手失败" => "SSH handshake failed",
        "连接超时 (12s)" => "Connection timed out (12s)",
        "私钥已加密，请填写正确的私钥口令" => {
            "Enter the passphrase for the encrypted private key"
        }
        "公钥认证请求失败" => "Public key authentication failed",
        "服务器拒绝了该公钥认证" => "The server rejected the public key",
        "请填写密码" => "Enter the password",
        "密码认证请求失败" => "Password authentication failed",
        "交互式认证失败" => "Interactive authentication failed",
        "交互式认证响应失败" => "Interactive authentication response failed",
        "用户名或密码不正确" => "Incorrect username or password",
        "SSH 用户认证超时" => "SSH authentication timed out",
        "服务器拒绝分配远程 PTY" => "The server refused to allocate a remote PTY",
        "服务器拒绝启动远程 Shell" => "The server refused to start a remote shell",
        "分配远程 PTY时 SSH 通道已关闭" => "SSH channel closed while allocating the PTY",
        "启动远程 Shell时 SSH 通道已关闭" => {
            "SSH channel closed while starting the shell"
        }
        "终端接收通道已关闭" => "Terminal output channel closed",
        "缺少主机指纹" => "Missing host fingerprint",
        "未能写入主机指纹到 known_hosts" => {
            "Could not save the host fingerprint in known_hosts"
        }
        "打开 SSH 会话通道失败" => "Could not open an SSH channel",
        "请求远程 PTY 失败" => "Could not request a remote PTY",
        "启动远程 Shell 失败" => "Could not start a remote shell",
        "启动远程终端超时" => "Remote terminal startup timed out",
        "清理远端临时目录" => "Clean up remote temporary directory",
        "FTP 文件大小发生变化" => "FTP file size changed",
        "跳板索引超出链路范围" => "Jump host index is out of range",
        "默认分组不支持设置默认跳板机" => {
            "The default group does not support a default jump host"
        }
        "找不到指定的跳板机连接" => "Jump host connection not found",
        "跳板机必须是 SSH 协议连接，不支持 FTP" => {
            "Jump hosts must use SSH (FTP is not supported)"
        }
        "跳板机不是 SSH 协议连接，不支持 FTP。" => {
            "Jump hosts must use SSH (FTP is not supported)."
        }
        "所选跳板机不是 SSH 连接，不支持转发" => {
            "Jump hosts must use SSH (forwarding is not supported)"
        }
        "指定跳板机模式下请选择跳板主机" => {
            "Select a jump host when custom jump mode is active"
        }
        "不能将当前连接设为自身的跳板机" => {
            "A connection cannot jump through itself"
        }
        "跳板机引用不能构成循环" => "Jump host references cannot form a cycle",
        "跳板机配置存在循环引用，请检查分组或连接跳板设置。" => {
            "Jump host configuration forms a cycle. Check your group or connection jump settings."
        }
        "指定的跳板机连接不存在，请重新选择。" => {
            "The selected jump host does not exist. Select another host."
        }
        "将该连接设为分组默认跳板机会形成循环引用" => {
            "Setting this connection as the group default jump host would form a cycle"
        }
        "找不到该转发规则对应的 SSH 连接配置。" => {
            "SSH profile for this port forward rule was not found."
        }
        "找不到指定的 SSH 连接配置" => "SSH connection profile not found",
        "跳板机配置存在循环引用" => "Jump host configuration forms a cycle",
        "解密跳板机凭据失败" => "Could not decrypt jump host credentials",
        _ => return None,
    })
}
