//! Desktop-only file approvals. A preview carries neither SSH credentials nor
//! a reusable session. Its private binding is checked before reconnecting.
use std::time::Duration;

use sha2::{Digest, Sha256};

use super::*;
use crate::mcp::files::{self as transport, FileChannel, FileRevision};

mod rollback;
pub use rollback::{
    AiFileRollback, AiRollbackPreview, start_apply_file_rollback, start_file_rollback_preview,
};

#[derive(Clone, Debug)]
pub struct AiFilePreview {
    pub diff: String,
    pub exists: bool,
    binding: [u8; 32],
    revision: Option<FileRevision>,
    original_hash: Option<[u8; 32]>,
}

pub fn validate_ai_file_path(path: &str) -> Result<(), String> {
    transport::validate_path(path).map_err(|code| format!("无法访问远端文件：{code}"))
}

fn validate(call: &AiToolCall) -> Result<(), String> {
    match call {
        AiToolCall::ReadFile { remote_path, .. } => validate_ai_file_path(remote_path),
        AiToolCall::ListFiles { path, .. } if path == "/" => Ok(()),
        AiToolCall::ListFiles { path, .. } => validate_ai_file_path(path),
        AiToolCall::WriteFile {
            remote_path,
            content,
            ..
        } => {
            validate_ai_file_path(remote_path)?;
            if content.len() > transport::REVIEW_LIMIT || content.contains('\0') {
                return Err("仅支持 1 MiB 以内的文本文件。".into());
            }
            Ok(())
        }
        _ => Err("无效的文件操作。".into()),
    }
}

fn binding(target: &ToolTarget, call: &AiToolCall) -> [u8; 32] {
    let endpoints: Vec<_> = target
        .route
        .hops
        .iter()
        .chain([&target.route.target])
        .map(|conn| (&conn.id, &conn.host, conn.port, &conn.username, &conn.group))
        .collect();
    let switch = target
        .switch
        .as_ref()
        .map(|(plan, _)| (plan.strategy, &plan.target));
    let bytes = serde_json::to_vec(&(endpoints, switch, call)).expect("serializable file tool");
    Sha256::digest(bytes).into()
}

fn safe_text(target: &ToolTarget, text: &str) -> String {
    let mut clean = crate::ai::redact(text);
    let password = target
        .switch
        .as_ref()
        .and_then(|(_, password)| password.as_ref());
    for secret in target
        .route
        .hops
        .iter()
        .chain([&target.route.target])
        .flat_map(|conn| [&conn.password, &conn.passphrase, &conn.private_key_path])
        .chain(password)
        .filter(|secret| !secret.is_empty())
    {
        if clean.contains(secret) {
            clean = clean.replace(secret, "[REDACTED]");
        }
    }
    clean.retain(|c| matches!(c, '\n' | '\t' | '\r') || !crate::mcp::unsafe_char(c));
    clean
}

// A model may repeat our redaction or truncation markers verbatim. Only
// permit such lines when already present unchanged in the reviewed file.
// The private preview binding then pins both the proposal and the revision.
fn reject_placeholders(before: &str, after: &str) -> Result<(), String> {
    fn placeholder(line: &&str) -> bool {
        let lower = line.to_ascii_lowercase();
        lower.contains("[redacted")
            || lower.contains("<redacted>")
            || lower.contains("[已脱敏]")
            || lower.contains("… (file truncated)")
    }
    let mut existing = std::collections::HashMap::new();
    for line in before.lines().filter(placeholder) {
        *existing.entry(line).or_insert(0usize) += 1;
    }
    for line in after.lines().filter(placeholder) {
        let count = existing.entry(line).or_default();
        if *count == 0 {
            return Err("写入内容包含新的脱敏或截断占位符，请保留原始内容后重新预览。".into());
        }
        *count -= 1;
    }
    Ok(())
}

fn check_cancelled(cancel: &AtomicBool) -> Result<(), String> {
    if cancel.load(Ordering::Acquire) {
        Err("已取消执行。".into())
    } else {
        Ok(())
    }
}

// Cancel even if a server is waiting for a credential prompt or has stopped
// replying. Publication has separate checks at each rename boundary.
async fn cancellable<T>(
    cancel: &AtomicBool,
    work: impl Future<Output = Result<T, &'static str>>,
) -> Result<T, String> {
    check_cancelled(cancel)?;
    tokio::pin!(work);
    loop {
        tokio::select! {
            result = &mut work => {
                check_cancelled(cancel)?;
                return result.map_err(|code| format!("远端文件操作失败：{code}"));
            }
            _ = tokio::time::sleep(Duration::from_millis(100)) => check_cancelled(cancel)?,
        }
    }
}

async fn open(target: &ToolTarget, cancel: &AtomicBool) -> Result<FileChannel, String> {
    let switch = target
        .switch
        .as_ref()
        .map(|(plan, password)| (plan, password.as_deref()));
    cancellable(
        cancel,
        FileChannel::open(&target.route, &target.known_hosts, switch),
    )
    .await
}

pub fn start_read_file_preview(
    connection_id: String,
    call: AiToolCall,
    cancel: Arc<AtomicBool>,
) -> Result<tokio::task::JoinHandle<Result<AiFilePreview, String>>, crate::CoreError> {
    Ok(crate::ssh::ssh_runtime()?.spawn(async move {
        check_cancelled(&cancel)?;
        let target = ToolTarget::resolve(&ConfigStore::default_store(), &connection_id, &call)?;
        preview(&target, &call, &cancel).await
    }))
}

async fn preview(
    target: &ToolTarget,
    call: &AiToolCall,
    cancel: &AtomicBool,
) -> Result<AiFilePreview, String> {
    let AiToolCall::WriteFile {
        remote_path,
        content,
        overwrite,
        ..
    } = call
    else {
        return Err("只有写入文件需要预览。".into());
    };
    validate(call)?;
    let channel = open(target, cancel).await?;
    let original = cancellable(cancel, channel.inspect(remote_path)).await?;
    if original.is_some() && !overwrite {
        return Err("远端文件已存在，不允许覆盖。".into());
    }
    let (revision, text) = original.unzip();
    reject_placeholders(text.as_deref().unwrap_or_default(), content)?;
    let diff = safe_diff(target, text.as_deref().unwrap_or_default(), content);
    check_cancelled(cancel)?;
    Ok(AiFilePreview {
        diff,
        exists: revision.is_some(),
        binding: binding(target, call),
        revision,
        original_hash: text.as_deref().map(|t| Sha256::digest(t.as_bytes()).into()),
    })
}

fn safe_diff(target: &ToolTarget, before: &str, content: &str) -> String {
    let old = safe_text(target, before);
    let new = safe_text(target, content);
    let mut diff = compute_unified_diff(&old, &new);
    if diff.len() > 64 * 1024 {
        diff.truncate(diff.floor_char_boundary(64 * 1024));
        diff.push_str("\n… (diff truncated)");
    }
    if old != before || new != content {
        diff.push_str("\n… (sensitive data hidden)");
    }
    diff
}

pub(super) async fn execute(
    target: &ToolTarget,
    call: &AiToolCall,
    cancel: &AtomicBool,
    preview: Option<&AiFilePreview>,
) -> Result<AiToolResult, ToolExecError> {
    validate(call).map_err(ToolExecError::preflight)?;
    let expected = if matches!(call, AiToolCall::WriteFile { .. }) {
        let approved = preview
            .filter(|p| p.binding == binding(target, call))
            .ok_or_else(|| {
                ToolExecError::preflight("写入目标、身份或内容已改变，请重新预览并审批。".to_owned())
            })?;
        approved.revision.as_ref()
    } else {
        None
    };
    // Opening the channel never modifies remote files.
    let channel = open(target, cancel)
        .await
        .map_err(ToolExecError::preflight)?;
    let authorized = || !cancel.load(Ordering::Acquire);
    let mut backup_path = None;
    let mut rollback = None;
    let output = match call {
        AiToolCall::ReadFile {
            remote_path,
            max_bytes,
            ..
        } => {
            let limit = max_bytes.unwrap_or(32 * 1024).clamp(256, 65536);
            let value = cancellable(cancel, channel.read(remote_path, limit, authorized)).await?;
            let mut text = value["text"].as_str().unwrap_or_default().to_owned();
            if value["truncated"] == true {
                text.push_str("\n… (file truncated)");
            }
            text
        }
        AiToolCall::ListFiles { path, .. } => {
            let value = cancellable(cancel, channel.list(path, authorized)).await?;
            serde_json::to_string_pretty(&value).unwrap_or_default()
        }
        AiToolCall::WriteFile {
            remote_path,
            content,
            ..
        } => {
            check_cancelled(cancel)?;
            backup_path = channel
                .write_reviewed(remote_path, content, expected, authorized)
                .await
                .map_err(|code| match code {
                    "NOT_AVAILABLE" => "已取消执行。".to_owned(),
                    // The backup may already exist when the final revision check fails.
                    "DESTINATION_CHANGED" | "DESTINATION_EXISTS" => {
                        "远端文件已改变，请重新预览并审批。".to_owned()
                    }
                    _ => format!("写入远端文件失败：{code}"),
                })?;
            let mut message = format!("已写入 {remote_path}（{} 字节）", content.len());
            if let Some(path) = &backup_path {
                message.push_str(&format!("，原文件已备份至 {path}"));
                if let Some(hash) = preview.and_then(|p| p.original_hash) {
                    rollback = AiFileRollback::new(target, call, path, hash);
                }
            }
            message
        }
        _ => unreachable!("validated file tool"),
    };
    Ok(AiToolResult {
        tool: call.name().to_owned(),
        success: true,
        exit_code: Some(0),
        output: safe_text(target, &output),
        switched_user: target.switch.as_ref().map(|(plan, _)| plan.target.clone()),
        backup_path: backup_path.map(|path| safe_text(target, &path)),
        rollback,
        duration_ms: 0,
    })
}

#[cfg(test)]
mod tests;
