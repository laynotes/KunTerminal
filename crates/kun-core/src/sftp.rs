mod ftp;
mod operations;
mod switch;
mod text;
mod transfer;

use std::ffi::{OsStr, OsString};
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::SystemTime;

use kun_proto::Connection;
use russh::{ChannelMsg, client};
use russh_sftp::client::SftpSession;
use tokio::runtime::Runtime;

use crate::session::CoreError;
use crate::ssh::{
    SSH_SETUP_TIMEOUT, SshClientHandler, SshForwardHooks, connect_authenticated_with_hops,
    disconnect_jump_handles, ssh_runtime,
};

pub use ftp::FtpConnection;
pub use operations::{
    DeletePlan, create_local_dir, delete_local, preview_local_delete, rename_local,
};
pub use russh_sftp::protocol::SftpString as RemotePath;
pub use text::{EDITOR_FILE_LIMIT, RemoteFileLookup};
pub use transfer::{
    ConflictPolicy, FileEndpoint, TransferConflict, TransferOptions, TransferReceipt, copy_between,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryKind {
    Directory,
    File,
    Symlink,
    Other,
}

pub struct DirectoryEntry<P> {
    pub path: P,
    pub name: String,
    pub kind: EntryKind,
    pub bytes: Option<u64>,
    pub modified: Option<SystemTime>,
}

pub struct Directory<P> {
    pub path: P,
    pub entries: Vec<DirectoryEntry<P>>,
}

fn sort_directory<P>(entries: &mut [DirectoryEntry<P>]) {
    entries.sort_by_cached_key(|entry| {
        (
            entry.kind != EntryKind::Directory,
            entry.name.to_lowercase(),
        )
    });
}

pub fn local_home() -> PathBuf {
    dirs::home_dir()
        .or_else(|| std::env::current_dir().ok())
        .unwrap_or_else(|| PathBuf::from("."))
}

pub fn local_drives() -> Vec<PathBuf> {
    #[cfg(windows)]
    {
        use windows_sys::Win32::Storage::FileSystem::GetLogicalDrives;
        // This Win32 call returns a bit mask and does not take any pointers.
        let drives = unsafe { GetLogicalDrives() };
        return (0..26)
            .filter(|index| drives & (1 << index) != 0)
            .map(|index| PathBuf::from(format!("{}:\\", char::from(b'A' + index))))
            .collect();
    }
    #[cfg(not(windows))]
    Vec::new()
}

pub fn list_local(path: &Path) -> Result<Directory<PathBuf>, CoreError> {
    let describe_error = |err| file_error("读取本地目录", path.display(), err);
    let path = fs::canonicalize(path).map_err(describe_error)?;
    let mut entries = Vec::new();
    for entry in fs::read_dir(&path).map_err(describe_error)? {
        let entry = entry.map_err(describe_error)?;
        let metadata = entry.metadata();
        let (kind, bytes) = match &metadata {
            Ok(meta) if meta.is_dir() => (EntryKind::Directory, None),
            Ok(meta) if meta.is_file() => (EntryKind::File, Some(meta.len())),
            Ok(meta) if meta.is_symlink() => (EntryKind::Symlink, None),
            _ => (EntryKind::Other, None),
        };
        entries.push(DirectoryEntry {
            path: entry.path(),
            name: entry.file_name().to_string_lossy().into_owned(),
            kind,
            bytes,
            modified: metadata.ok().and_then(|meta| meta.modified().ok()),
        });
    }
    sort_directory(&mut entries);
    Ok(Directory { path, entries })
}

#[derive(Default)]
pub struct TransferProgress {
    bytes: AtomicU64,
    total: AtomicU64,
    cancelled: AtomicBool,
}

impl TransferProgress {
    pub fn bytes(&self) -> u64 {
        self.bytes.load(Ordering::Relaxed)
    }

    pub fn total_bytes(&self) -> Option<u64> {
        let total = self.total.load(Ordering::Relaxed);
        (total != 0).then_some(total)
    }

    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Relaxed);
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Relaxed)
    }

    fn check_cancelled(&self) -> Result<(), CoreError> {
        if self.is_cancelled() {
            Err(CoreError::TransferCancelled)
        } else {
            Ok(())
        }
    }
}

/// An authenticated SSH connection dedicated to file operations.
pub struct SftpConnection {
    session: SftpSession,
    ssh: client::Handle<SshClientHandler>,
    jump_handles: Vec<client::Handle<SshClientHandler>>,
    runtime: &'static Runtime,
    host: (String, i32),
}

impl Drop for SftpConnection {
    fn drop(&mut self) {
        let handles = std::mem::take(&mut self.jump_handles);
        if !handles.is_empty() {
            self.runtime.spawn(disconnect_jump_handles(handles));
        }
    }
}

impl SftpConnection {
    pub(crate) fn connect_with_hops(
        conn: &Connection,
        hops: &[Connection],
        keepalive_secs: i32,
        known_hosts_path: &Path,
    ) -> Result<Self, CoreError> {
        let runtime = ssh_runtime()?;
        runtime.block_on(async {
            let auth = connect_authenticated_with_hops(
                conn,
                hops,
                keepalive_secs,
                known_hosts_path,
                SshForwardHooks::default(),
                None,
            )
            .await?;
            let session_res = tokio::time::timeout(SSH_SETUP_TIMEOUT, async {
                let mut channel = auth
                    .handle
                    .channel_open_session()
                    .await
                    .map_err(|err| CoreError::Ssh(format!("打开 SFTP 通道失败：{err}")))?;
                channel
                    .request_subsystem(true, "sftp")
                    .await
                    .map_err(|err| CoreError::Ssh(format!("请求 SFTP 子系统失败：{err}")))?;
                loop {
                    match channel.wait().await {
                        Some(ChannelMsg::Success) => break,
                        Some(ChannelMsg::Failure) => {
                            return Err(CoreError::Ssh("服务器拒绝了 SFTP 子系统请求".into()));
                        }
                        Some(ChannelMsg::Eof | ChannelMsg::Close) | None => {
                            return Err(CoreError::Ssh("SFTP 通道已关闭".into()));
                        }
                        _ => {}
                    }
                }
                SftpSession::new(channel.into_stream())
                    .await
                    .map_err(|err| CoreError::Ssh(format!("初始化 SFTP 失败：{err}")))
            })
            .await
            .map_err(|_| CoreError::Ssh("启动 SFTP 子系统超时".into()));

            let session = match session_res {
                Ok(Ok(session)) => session,
                Ok(Err(err)) => {
                    disconnect_jump_handles(auth.jump_handles).await;
                    return Err(err);
                }
                Err(err) => {
                    disconnect_jump_handles(auth.jump_handles).await;
                    return Err(err);
                }
            };
            Ok(Self {
                session,
                ssh: auth.handle,
                jump_handles: auth.jump_handles,
                runtime,
                host: (conn.host.trim().to_ascii_lowercase(), conn.port),
            })
        })
    }

    pub fn is_closed(&self) -> bool {
        self.ssh.is_closed()
    }

    pub fn list(&self, path: &RemotePath) -> Result<Directory<RemotePath>, CoreError> {
        self.runtime.block_on(async {
            let canonical = self
                .session
                .canonicalize(path)
                .await
                .map_err(|err| file_error("定位远端目录", path, err))?;
            let directory = self
                .session
                .read_dir(&canonical)
                .await
                .map_err(|err| file_error("读取远端目录", &canonical, err))?;
            let mut entries = Vec::new();
            for entry in directory {
                let name = entry.file_name();
                if !is_remote_file_name(name.as_bytes()) {
                    continue;
                }
                let meta = entry.metadata();
                let kind = match meta.file_type() {
                    russh_sftp::protocol::FileType::Dir => EntryKind::Directory,
                    russh_sftp::protocol::FileType::File => EntryKind::File,
                    russh_sftp::protocol::FileType::Symlink => EntryKind::Symlink,
                    russh_sftp::protocol::FileType::Other => EntryKind::Other,
                };
                entries.push(DirectoryEntry {
                    path: entry.path(),
                    name: name.to_string_lossy().into_owned(),
                    kind,
                    bytes: if kind == EntryKind::File {
                        meta.size
                    } else {
                        None
                    },
                    modified: meta.modified().ok(),
                });
            }
            sort_directory(&mut entries);
            Ok(Directory {
                path: canonical,
                entries,
            })
        })
    }
}

fn file_error(
    action: &str,
    path: impl std::fmt::Display,
    err: impl std::fmt::Display,
) -> CoreError {
    CoreError::File(format!("{action}「{path}」失败：{err}"))
}

fn is_remote_file_name(name: &[u8]) -> bool {
    !name.is_empty() && name != b"." && name != b".." && !name.contains(&b'/') && !name.contains(&0)
}

fn local_name_as_remote(name: &OsStr) -> Result<RemotePath, CoreError> {
    #[cfg(unix)]
    let name = {
        use std::os::unix::ffi::OsStrExt;
        name.as_bytes()
    };
    #[cfg(not(unix))]
    let name = name.to_str().map(str::as_bytes).unwrap_or_default();
    if !is_remote_file_name(name) {
        return Err(CoreError::Validation("文件名无法用于远端路径".into()));
    }
    Ok(RemotePath::from(name))
}

fn remote_name_as_local(name: &[u8]) -> Result<OsString, CoreError> {
    let invalid = || CoreError::Validation("远端文件名无法用于本地路径".into());
    if !is_remote_file_name(name) {
        return Err(invalid());
    }
    #[cfg(unix)]
    let name = {
        use std::os::unix::ffi::OsStrExt;
        OsStr::from_bytes(name)
    };
    #[cfg(not(unix))]
    let name = OsStr::new(std::str::from_utf8(name).map_err(|_| invalid())?);
    #[cfg(windows)]
    if name
        .as_encoded_bytes()
        .iter()
        .any(|&byte| b"<>:\"/\\|?*".contains(&byte) || byte < 32)
        || name.as_encoded_bytes().ends_with(b".")
        || name.as_encoded_bytes().ends_with(b" ")
    {
        return Err(invalid());
    }
    let mut components = Path::new(name).components();
    match (components.next(), components.next()) {
        (Some(Component::Normal(component)), None) if component == name => Ok(name.to_owned()),
        _ => Err(invalid()),
    }
}

#[cfg(test)]
mod tests {
    use super::transfer::copy_file;
    use super::*;
    use tokio::io::AsyncWriteExt;

    #[test]
    fn lists_local_directories_before_files() {
        let root = tempfile::tempdir().unwrap();
        fs::create_dir(root.path().join("子目录")).unwrap();
        fs::write(root.path().join("a.txt"), b"hello").unwrap();

        let directory = list_local(root.path()).unwrap();
        assert_eq!(directory.path, fs::canonicalize(root.path()).unwrap());
        assert_eq!(directory.entries[0].kind, EntryKind::Directory);
        assert_eq!(directory.entries[0].name, "子目录");
        assert_eq!(directory.entries[1].kind, EntryKind::File);
        assert_eq!(directory.entries[1].bytes, Some(5));
        assert!(directory.entries[1].modified.is_some());
    }

    #[test]
    fn remote_names_cannot_escape_the_local_destination_directory() {
        for invalid in ["", ".", "..", "../file", "/file", "a/b", "nul\0byte"] {
            assert!(remote_name_as_local(invalid.as_bytes()).is_err());
        }
        assert_eq!(
            remote_name_as_local("资料.txt".as_bytes()).unwrap(),
            "资料.txt"
        );
        #[cfg(windows)]
        for invalid in [r"..\file", r"C:\file", "file:stream"] {
            assert!(remote_name_as_local(invalid.as_bytes()).is_err());
        }
    }

    #[cfg(unix)]
    #[test]
    fn transfers_keep_non_utf8_filename_bytes() {
        let name = b"file-\xff";
        let local = remote_name_as_local(name).unwrap();
        assert_eq!(local_name_as_remote(&local).unwrap().as_bytes(), name);
    }

    #[tokio::test]
    async fn copy_rejects_truncation_and_honors_cancellation() {
        let progress = TransferProgress::default();
        let mut output = Vec::new();
        let mut input = b"short".as_slice();
        assert!(matches!(
            copy_file(&mut input, &mut output, Some(10), &progress).await,
            Err(CoreError::File(_))
        ));
        assert_eq!(progress.bytes(), 5);

        let progress = TransferProgress::default();
        progress.cancel();
        let mut input = b"another block".as_slice();
        assert!(matches!(
            copy_file(&mut input, &mut output, None, &progress).await,
            Err(CoreError::TransferCancelled)
        ));
        assert_eq!(output, b"short");
    }

    #[tokio::test]
    async fn cancelling_a_running_copy_stops_after_the_current_block() {
        let (mut source, mut input) = tokio::io::duplex(32);
        let mut output = Vec::new();
        let progress = TransferProgress::default();
        let cancel_after_first_block = async {
            source.write_all(b"first block").await.unwrap();
            while progress.bytes() == 0 {
                tokio::task::yield_now().await;
            }
            progress.cancel();
            source.shutdown().await.unwrap();
        };
        let (result, _) = tokio::join!(
            copy_file(&mut input, &mut output, None, &progress),
            cancel_after_first_block,
        );
        assert!(matches!(result, Err(CoreError::TransferCancelled)));
        assert_eq!(output, b"first block");
    }
}
