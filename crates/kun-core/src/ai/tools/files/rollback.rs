//! A restore is an explicit, local user action. No model tool accepts a backup
//! path. Both the target and the backup must match the observed write.
use super::*;

const CHANGED: &str = "远端文件已不再是本次写入的版本，已阻止回滚。";
const BACKUP_CHANGED: &str = "原备份已改变或不存在，已阻止回滚。";
const IDENTITY_CHANGED: &str = "写入时的主机、路由或文件身份已变化，已阻止回滚。";

#[derive(Clone)]
pub struct AiFileRollback {
    connection_id: String,
    path: String,
    backup_path: String,
    action: Option<String>,
    user: String,
    identity: [u8; 32],
    original: [u8; 32],
    written: [u8; 32],
}

impl std::fmt::Debug for AiFileRollback {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AiFileRollback").finish_non_exhaustive()
    }
}

impl AiFileRollback {
    pub(super) fn new(
        target: &ToolTarget,
        call: &AiToolCall,
        backup_path: &str,
        original: [u8; 32],
    ) -> Option<Self> {
        let AiToolCall::WriteFile {
            remote_path,
            content,
            ..
        } = call
        else {
            return None;
        };
        let written: [u8; 32] = Sha256::digest(content.as_bytes()).into();
        // Do not display a path that the transport would redact, or a
        // meaningless restore that would only produce another identical backup.
        if written == original
            || remote_path == backup_path
            || safe_text(target, remote_path) != *remote_path
            || safe_text(target, backup_path) != backup_path
        {
            return None;
        }
        let profile = &target.route.target;
        let user = target
            .switch
            .as_ref()
            .map_or(profile.username.as_str(), |(plan, _)| plan.target.as_str());
        let mut receipt = Self {
            connection_id: profile.id.clone(),
            path: remote_path.clone(),
            backup_path: backup_path.to_owned(),
            action: call.switch_action_id().map(str::to_owned),
            user: safe_text(target, user),
            identity: [0; 32],
            original,
            written,
        };
        receipt.identity = binding(target, &receipt.read_call());
        Some(receipt)
    }

    pub fn connection_id(&self) -> &str {
        &self.connection_id
    }
    pub fn path(&self) -> &str {
        &self.path
    }
    pub fn backup_path(&self) -> &str {
        &self.backup_path
    }
    pub fn user(&self) -> &str {
        &self.user
    }

    /// Reuse the ordinary desktop file access checks before both phases.
    pub fn read_call(&self) -> AiToolCall {
        AiToolCall::ReadFile {
            remote_path: self.path.clone(),
            switch_action_id: self.action.clone(),
            max_bytes: None,
            reason: String::new(),
        }
    }

    fn resolve(&self, store: &ConfigStore) -> Result<ToolTarget, String> {
        validate_ai_file_path(&self.path)?;
        validate_ai_file_path(&self.backup_path)?;
        let call = self.read_call();
        let target = ToolTarget::resolve(store, &self.connection_id, &call)?;
        self.check_target(&target)?;
        Ok(target)
    }

    fn check_target(&self, target: &ToolTarget) -> Result<(), String> {
        if binding(target, &self.read_call()) != self.identity {
            return Err(IDENTITY_CHANGED.into());
        }
        Ok(())
    }

    async fn inspect(
        &self,
        channel: &FileChannel,
        cancel: &AtomicBool,
    ) -> Result<((FileRevision, String), (FileRevision, String)), String> {
        let current = cancellable(cancel, channel.inspect(&self.path))
            .await?
            .ok_or(CHANGED)?;
        let backup = cancellable(cancel, channel.inspect(&self.backup_path))
            .await?
            .ok_or(BACKUP_CHANGED)?;
        self.check_versions(&current.1, &backup.1)?;
        Ok((current, backup))
    }

    fn check_versions(&self, current: &str, backup: &str) -> Result<(), String> {
        if Sha256::digest(current.as_bytes())[..] != self.written {
            return Err(CHANGED.into());
        }
        if Sha256::digest(backup.as_bytes())[..] != self.original {
            return Err(BACKUP_CHANGED.into());
        }
        Ok(())
    }
}

/// Revision metadata and a redacted display diff, never the raw backup.
#[derive(Clone, Debug)]
pub struct AiRollbackPreview {
    receipt: AiFileRollback,
    current: FileRevision,
    backup: FileRevision,
    diff: String,
}

impl AiRollbackPreview {
    pub fn diff(&self) -> &str {
        &self.diff
    }
}

type Task<T> = Result<tokio::task::JoinHandle<Result<T, String>>, crate::CoreError>;

pub fn start_file_rollback_preview(
    receipt: AiFileRollback,
    cancel: Arc<AtomicBool>,
) -> Task<AiRollbackPreview> {
    Ok(crate::ssh::ssh_runtime()?.spawn(async move {
        check_cancelled(&cancel)?;
        let target = receipt.resolve(&ConfigStore::default_store())?;
        review(&target, receipt, &cancel).await
    }))
}

async fn review(
    target: &ToolTarget,
    receipt: AiFileRollback,
    cancel: &AtomicBool,
) -> Result<AiRollbackPreview, String> {
    receipt.check_target(target)?;
    let channel = open(target, cancel).await?;
    let ((current, installed), (backup, original)) = receipt.inspect(&channel, cancel).await?;
    let diff = safe_diff(target, &installed, &original);
    check_cancelled(cancel)?;
    Ok(AiRollbackPreview {
        receipt,
        current,
        backup,
        diff,
    })
}

// This is not an AI tool. The only entry point consumes a user-reviewed
// preview and returns the backup location of the version being replaced.
pub fn start_apply_file_rollback(
    preview: AiRollbackPreview,
    cancel: Arc<AtomicBool>,
) -> Task<String> {
    Ok(crate::ssh::ssh_runtime()?.spawn(async move {
        check_cancelled(&cancel)?;
        let target = preview.receipt.resolve(&ConfigStore::default_store())?;
        apply(&target, &preview, &cancel).await
    }))
}

async fn apply(
    target: &ToolTarget,
    preview: &AiRollbackPreview,
    cancel: &AtomicBool,
) -> Result<String, String> {
    let receipt = &preview.receipt;
    receipt.check_target(target)?;
    let channel = open(target, cancel).await?;
    let ((current, _), (backup, original)) = receipt.inspect(&channel, cancel).await?;
    if current != preview.current {
        return Err(CHANGED.into());
    }
    if backup != preview.backup {
        return Err(BACKUP_CHANGED.into());
    }
    check_cancelled(cancel)?;
    // Keep the existing publication checks and never abort the task
    // between the server's final rename and its acknowledgement.
    let saved = channel
        .write_reviewed(&receipt.path, &original, Some(&current), || {
            !cancel.load(Ordering::Acquire)
        })
        .await
        .map_err(|code| match code {
            "NOT_AVAILABLE" => "已取消执行。".to_owned(),
            "DESTINATION_CHANGED" | "DESTINATION_EXISTS" => CHANGED.to_owned(),
            "UPLOAD_RESULT_UNKNOWN" => "回滚结果未知，请先核对远端文件。".to_owned(),
            _ => format!("写入远端文件失败：{code}"),
        })?
        .ok_or("回滚结果未知，请先核对远端文件。")?;
    Ok(safe_text(target, &saved))
}

#[cfg(test)]
mod tests;
