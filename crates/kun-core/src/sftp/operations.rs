use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use russh_sftp::client::error::Error as SftpError;
use russh_sftp::protocol::{FileType, StatusCode};

use super::{RemotePath, SftpConnection, file_error, is_remote_file_name};
use crate::CoreError;

/// The exact entries listed during confirmation, with parent directories ordered before children.
pub struct DeletePlan<P> {
    pub(super) entries: Vec<(P, bool)>,
    pub bytes: u64,
}

impl<P> DeletePlan<P> {
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

pub(super) fn validate_name(name: &str, windows: bool) -> Result<(), CoreError> {
    if name.trim().is_empty()
        || !is_remote_file_name(name.as_bytes())
        || name.contains('\\')
        || (windows
            && (name.contains([':', '*', '?', '"', '<', '>', '|']) || name.ends_with([' ', '.'])))
    {
        return Err(CoreError::Validation(
            "请输入一个有效的文件或目录名。".into(),
        ));
    }
    Ok(())
}

pub fn create_local_dir(parent: &Path, name: &str) -> Result<(), CoreError> {
    validate_name(name, cfg!(windows))?;
    let path = parent.join(name);
    fs::create_dir(&path).map_err(|err| file_error("创建本地目录", path.display(), err))
}

pub fn rename_local(path: &Path, name: &str) -> Result<(), CoreError> {
    validate_name(name, cfg!(windows))?;
    if path.file_name().is_none() {
        return Err(CoreError::Validation("无法重命名根目录。".into()));
    }
    let target = path.with_file_name(name);
    if target == path {
        return Ok(());
    }
    super::transfer::rename_noreplace(path, &target)
        .map_err(|err| file_error("重命名本地条目", path.display(), err))
}

pub fn preview_local_delete(paths: &[PathBuf]) -> Result<DeletePlan<PathBuf>, CoreError> {
    let mut pending = paths.to_vec();
    let mut plan = DeletePlan {
        entries: Vec::new(),
        bytes: 0,
    };
    while let Some(path) = pending.pop() {
        if path.file_name().is_none() {
            return Err(CoreError::Validation("无法删除根目录。".into()));
        }
        let error = |err| file_error("预览本地删除", path.display(), err);
        let meta = fs::symlink_metadata(&path).map_err(error)?;
        if meta.is_dir() {
            for entry in fs::read_dir(&path).map_err(error)? {
                pending.push(entry.map_err(error)?.path());
            }
        } else if meta.is_file() {
            plan.bytes = plan.bytes.saturating_add(meta.len());
        }
        plan.entries.push((path, meta.is_dir()));
    }
    Ok(plan)
}

pub fn delete_local(plan: DeletePlan<PathBuf>) -> Result<usize, CoreError> {
    let mut removed = 0;
    let mut errors = Vec::new();
    for (path, directory) in plan.entries.into_iter().rev() {
        match remove_local_entry(&path, directory) {
            Ok(()) => removed += 1,
            Err(err) if err.kind() == io::ErrorKind::NotFound => {}
            Err(err) => errors.push(file_error("删除本地条目", path.display(), err)),
        }
    }
    delete_result(removed, errors)
}

fn remove_local_entry(path: &Path, directory: bool) -> io::Result<()> {
    #[cfg(windows)]
    if !directory {
        use std::os::windows::fs::FileTypeExt;
        if fs::symlink_metadata(path)?.file_type().is_symlink_dir() {
            return fs::remove_dir(path);
        }
    }
    if directory {
        fs::remove_dir(path)
    } else {
        fs::remove_file(path)
    }
}

pub(super) fn delete_result(removed: usize, errors: Vec<CoreError>) -> Result<usize, CoreError> {
    if let Some(error) = errors.first() {
        Err(CoreError::File(format!(
            "已删除 {removed} 项，{} 项失败。{error}",
            errors.len()
        )))
    } else {
        Ok(removed)
    }
}

fn remote_name(path: &RemotePath) -> Result<(&[u8], &[u8]), CoreError> {
    let bytes = path.as_bytes();
    let split = bytes
        .iter()
        .rposition(|&byte| byte == b'/')
        .map_or(0, |i| i + 1);
    let (parent, name) = bytes.split_at(split);
    if !is_remote_file_name(name) {
        return Err(CoreError::Validation("无法操作根目录或无效路径。".into()));
    }
    Ok((parent, name))
}

impl SftpConnection {
    pub fn create_remote_dir(&self, parent: &RemotePath, name: &str) -> Result<(), CoreError> {
        validate_name(name, false)?;
        let path = parent.join(name);
        self.runtime
            .block_on(self.session.create_dir(&path))
            .map_err(|err| file_error("创建远端目录", &path, err))
    }

    pub fn rename(&self, path: &RemotePath, name: &str) -> Result<(), CoreError> {
        validate_name(name, false)?;
        let (parent, existing) = remote_name(path)?;
        if existing == name.as_bytes() {
            return Ok(());
        }
        let mut target = RemotePath::from(parent);
        target.push_str(name);
        self.runtime.block_on(async {
            match self.session.symlink_metadata(&target).await {
                Err(SftpError::Status(status)) if status.status_code == StatusCode::NoSuchFile => {}
                Ok(_) => return Err(CoreError::Validation("目标文件名已存在。".into())),
                Err(err) => return Err(file_error("检查远端目标", &target, err)),
            }
            self.session
                .rename(path, &target)
                .await
                .map_err(|err| file_error("重命名远端条目", path, err))
        })
    }

    pub fn preview_delete(
        &self,
        paths: &[RemotePath],
    ) -> Result<DeletePlan<RemotePath>, CoreError> {
        self.runtime.block_on(async {
            let mut pending = paths.to_vec();
            let mut plan = DeletePlan {
                entries: Vec::new(),
                bytes: 0,
            };
            while let Some(path) = pending.pop() {
                remote_name(&path)?;
                let error = |err| file_error("预览远端删除", &path, err);
                let meta = self.session.symlink_metadata(&path).await.map_err(error)?;
                if meta.is_dir() {
                    for entry in self.session.read_dir(&path).await.map_err(error)? {
                        if !is_remote_file_name(entry.file_name().as_bytes()) {
                            return Err(CoreError::File("远端目录包含无效文件名。".into()));
                        }
                        pending.push(entry.path());
                    }
                } else if meta.file_type() == FileType::File {
                    plan.bytes = plan.bytes.saturating_add(meta.size.unwrap_or_default());
                }
                plan.entries.push((path, meta.is_dir()));
            }
            Ok(plan)
        })
    }

    pub fn delete(&self, plan: DeletePlan<RemotePath>) -> Result<usize, CoreError> {
        self.runtime.block_on(async {
            let mut removed = 0;
            let mut errors = Vec::new();
            for (path, directory) in plan.entries.into_iter().rev() {
                let result = if directory {
                    self.session.remove_dir(&path).await
                } else {
                    self.session.remove_file(&path).await
                };
                match result {
                    Ok(()) => removed += 1,
                    Err(SftpError::Status(status))
                        if status.status_code == StatusCode::NoSuchFile => {}
                    Err(err) => errors.push(file_error("删除远端条目", &path, err)),
                }
            }
            delete_result(removed, errors)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_rename_keeps_an_existing_target() {
        let dir = tempfile::tempdir().unwrap();
        create_local_dir(dir.path(), "folder").unwrap();
        let file = dir.path().join("source");
        let target = dir.path().join("target");
        fs::write(&file, b"source").unwrap();
        fs::write(&target, b"target").unwrap();
        assert!(rename_local(&file, "target").is_err());
        assert!(create_local_dir(dir.path(), "../outside").is_err());
        rename_local(&file, "renamed").unwrap();
        assert_eq!(fs::read(target).unwrap(), b"target");
        assert_eq!(fs::read(dir.path().join("renamed")).unwrap(), b"source");
    }

    #[test]
    fn deletion_leaves_entries_added_after_preview() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("folder");
        fs::create_dir(&folder).unwrap();
        fs::write(folder.join("old"), b"abc").unwrap();
        let plan = preview_local_delete(&[folder.clone()]).unwrap();
        assert_eq!((plan.len(), plan.bytes), (2, 3));
        fs::write(folder.join("new"), b"keep").unwrap();
        assert!(delete_local(plan).is_err());
        assert!(!folder.join("old").exists());
        assert_eq!(fs::read(folder.join("new")).unwrap(), b"keep");
    }
}
