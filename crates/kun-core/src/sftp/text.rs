use russh_sftp::client::error::Error as SftpError;
use russh_sftp::protocol::{FileAttributes, OpenFlags, StatusCode};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use uuid::Uuid;

use super::{RemotePath, SftpConnection, file_error};
use crate::CoreError;

pub const EDITOR_FILE_LIMIT: usize = 8 * 1024 * 1024;

pub enum RemoteFileLookup {
    Found(RemotePath),
    Missing,
    Denied,
    Unavailable,
}

impl SftpConnection {
    pub fn read_text_file(&self, path: &RemotePath) -> Result<String, CoreError> {
        self.runtime.block_on(self.read_text(path))
    }

    async fn read_text(&self, path: &RemotePath) -> Result<String, CoreError> {
        let err = |err| file_error("读取远端文件", path, err);
        let meta = self.session.metadata(path).await.map_err(err)?;
        if meta.is_dir()
            || meta
                .size
                .is_some_and(|size| size > EDITOR_FILE_LIMIT as u64)
        {
            return Err(CoreError::Validation(
                "编辑器只打开 8 MiB 以内的文本文件。".into(),
            ));
        }
        let mut input = self.session.open(path).await.map_err(err)?;
        let mut content = Vec::new();
        let read = (&mut input)
            .take(EDITOR_FILE_LIMIT as u64 + 1)
            .read_to_end(&mut content)
            .await;
        let close = input.close().await;
        read.map_err(|err| file_error("读取远端文件", path, err))?;
        close.map_err(|err| file_error("关闭远端文件", path, err))?;
        if content.len() > EDITOR_FILE_LIMIT || content.contains(&0) {
            return Err(CoreError::Validation(
                "编辑器只打开 8 MiB 以内的文本文件。".into(),
            ));
        }
        String::from_utf8(content)
            .map_err(|_| CoreError::Validation("该文件不是 UTF-8 文本。".into()))
    }

    /// Read a small binary file (image preview). Bounded by [`EDITOR_FILE_LIMIT`].
    pub fn read_bytes_file(&self, path: &RemotePath) -> Result<Vec<u8>, CoreError> {
        self.runtime.block_on(self.read_bytes(path))
    }

    async fn read_bytes(&self, path: &RemotePath) -> Result<Vec<u8>, CoreError> {
        let err = |err| file_error("读取远端文件", path, err);
        let meta = self.session.metadata(path).await.map_err(err)?;
        if meta.is_dir()
            || meta
                .size
                .is_some_and(|size| size > EDITOR_FILE_LIMIT as u64)
        {
            return Err(CoreError::Validation(
                "编辑器只打开 8 MiB 以内的文件。".into(),
            ));
        }
        let mut input = self.session.open(path).await.map_err(err)?;
        let mut content = Vec::new();
        let read = (&mut input)
            .take(EDITOR_FILE_LIMIT as u64 + 1)
            .read_to_end(&mut content)
            .await;
        let close = input.close().await;
        read.map_err(|err| file_error("读取远端文件", path, err))?;
        close.map_err(|err| file_error("关闭远端文件", path, err))?;
        if content.len() > EDITOR_FILE_LIMIT {
            return Err(CoreError::Validation(
                "编辑器只打开 8 MiB 以内的文件。".into(),
            ));
        }
        Ok(content)
    }

    /// Check whether `path` is an existing file, distinguishing missing from denied.
    pub fn lookup_file(&self, path: &RemotePath) -> RemoteFileLookup {
        self.runtime.block_on(async {
            match self.session.metadata(path).await {
                Ok(meta) if !meta.is_dir() => {
                    let resolved = self
                        .session
                        .canonicalize(path)
                        .await
                        .unwrap_or_else(|_| path.clone());
                    RemoteFileLookup::Found(resolved)
                }
                Ok(_) => RemoteFileLookup::Missing,
                Err(SftpError::Status(status)) if status.status_code == StatusCode::NoSuchFile => {
                    RemoteFileLookup::Missing
                }
                Err(SftpError::Status(status))
                    if status.status_code == StatusCode::PermissionDenied =>
                {
                    RemoteFileLookup::Denied
                }
                Err(_) => RemoteFileLookup::Unavailable,
            }
        })
    }

    pub fn write_text_file(
        &self,
        path: &RemotePath,
        value: &str,
        expected: Option<&str>,
    ) -> Result<(), CoreError> {
        if value.len() > EDITOR_FILE_LIMIT {
            return Err(CoreError::Validation("文本超过 8 MiB。".into()));
        }
        self.runtime.block_on(async {
            let original = match self.session.symlink_metadata(path).await {
                Ok(meta) => Some(meta),
                Err(SftpError::Status(status)) if status.status_code == StatusCode::NoSuchFile => {
                    None
                }
                Err(err) => return Err(file_error("检查远端文件", path, err)),
            };
            if expected.is_some() != original.is_some() {
                return Err(CoreError::File(
                    "远端文件状态已改变，请刷新后再保存。".into(),
                ));
            }
            let path = if original.as_ref().is_some_and(|meta| meta.is_symlink()) {
                self.session
                    .canonicalize(path)
                    .await
                    .map_err(|err| file_error("定位远端文件", path, err))?
            } else {
                path.clone()
            };
            let parent_end = path
                .as_bytes()
                .iter()
                .rposition(|&byte| byte == b'/')
                .map_or(0, |i| i + 1);
            let mut staging = RemotePath::from(&path.as_bytes()[..parent_end]);
            staging.push_str(format!(".kunterminal-{}.part", Uuid::new_v4()));
            let result = async {
                let attrs = FileAttributes {
                    permissions: Some(0o600),
                    ..FileAttributes::default()
                };
                let flags = OpenFlags::WRITE | OpenFlags::CREATE | OpenFlags::EXCLUDE;
                let mut file = self
                    .session
                    .open_with_flags_and_attributes(&staging, flags, attrs)
                    .await
                    .map_err(|err| file_error("创建远端临时文件", &staging, err))?;
                let written = file.write_all(value.as_bytes()).await;
                let close = file.close().await;
                written.map_err(|err| file_error("写入远端文件", &staging, err))?;
                close.map_err(|err| file_error("关闭远端临时文件", &staging, err))?;
                if let Some(expected) = expected {
                    if self.read_text(&path).await? != expected {
                        return Err(CoreError::File(
                            "远端文件内容已改变，请刷新后再保存。".into(),
                        ));
                    }
                    let meta = self
                        .session
                        .metadata(&path)
                        .await
                        .map_err(|err| file_error("读取文件权限", &path, err))?;
                    let attrs = FileAttributes {
                        permissions: meta.permissions,
                        ..FileAttributes::default()
                    };
                    self.session
                        .set_metadata(&staging, attrs)
                        .await
                        .map_err(|err| file_error("设置文件权限", &staging, err))?;
                    if !self
                        .session
                        .posix_rename(&staging, &path)
                        .await
                        .map_err(|err| file_error("原子保存远端文件", &path, err))?
                    {
                        return Err(CoreError::File("服务器不支持原子覆盖。".into()));
                    }
                } else {
                    self.session
                        .rename(&staging, &path)
                        .await
                        .map_err(|err| file_error("保存远端文件", &path, err))?;
                }
                Ok(())
            }
            .await;
            if result.is_err() {
                let _ = self.session.remove_file(&staging).await;
            }
            result
        })
    }
}
