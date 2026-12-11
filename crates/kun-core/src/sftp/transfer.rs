use std::fmt;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;

use russh_sftp::client::error::Error as SftpError;
use russh_sftp::protocol::{FileType, OpenFlags, StatusCode};
use tokio::fs;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use uuid::Uuid;

use super::{
    EntryKind, RemotePath, SftpConnection, TransferProgress, file_error, is_remote_file_name,
    local_name_as_remote, remote_name_as_local,
};
use crate::CoreError;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ConflictPolicy {
    #[default]
    Ask,
    KeepBoth,
    Replace,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct TransferOptions {
    pub conflict: ConflictPolicy,
    pub include_hidden: bool,
}

#[derive(Debug)]
pub struct TransferConflict {
    pub destination: String,
    pub suggested_name: String,
    pub can_replace: bool,
}

#[derive(Debug)]
pub struct TransferReceipt {
    pub name: String,
    pub bytes: u64,
    pub cleanup_warning: Option<String>,
}

#[derive(Clone)]
enum FilePath {
    Local(PathBuf),
    Remote(RemotePath),
}

impl fmt::Display for FilePath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Local(path) => write!(f, "{}", path.display()),
            Self::Remote(path) => write!(f, "{path}"),
        }
    }
}

impl FilePath {
    fn join(&self, name: &RemotePath) -> Result<Self, CoreError> {
        if !is_remote_file_name(name.as_bytes()) {
            return Err(CoreError::Validation("无法使用该文件名作为目标路径".into()));
        }
        Ok(match self {
            Self::Local(path) => Self::Local(path.join(remote_name_as_local(name.as_bytes())?)),
            Self::Remote(path) => Self::Remote(path.join(name)),
        })
    }

    fn name(&self) -> Result<RemotePath, CoreError> {
        match self {
            Self::Local(path) => {
                local_name_as_remote(path.file_name().ok_or_else(|| {
                    CoreError::Validation("请从列表选择要传输的文件或目录".into())
                })?)
            }
            Self::Remote(path) => {
                let name = path
                    .as_bytes()
                    .rsplit(|byte| *byte == b'/')
                    .next()
                    .unwrap_or_default();
                if !is_remote_file_name(name) {
                    return Err(CoreError::Validation(
                        "请从列表选择要传输的文件或目录".into(),
                    ));
                }
                Ok(RemotePath::from(name))
            }
        }
    }
}

#[derive(Clone, Copy)]
struct FileInfo {
    kind: EntryKind,
    bytes: Option<u64>,
}

impl From<&std::fs::Metadata> for FileInfo {
    fn from(meta: &std::fs::Metadata) -> Self {
        let kind = if meta.is_dir() {
            EntryKind::Directory
        } else if meta.is_file() {
            EntryKind::File
        } else if meta.is_symlink() {
            EntryKind::Symlink
        } else {
            EntryKind::Other
        };
        Self {
            kind,
            bytes: (kind == EntryKind::File).then(|| meta.len()),
        }
    }
}

impl From<russh_sftp::protocol::FileAttributes> for FileInfo {
    fn from(meta: russh_sftp::protocol::FileAttributes) -> Self {
        let kind = match meta.file_type() {
            FileType::Dir => EntryKind::Directory,
            FileType::File => EntryKind::File,
            FileType::Symlink => EntryKind::Symlink,
            FileType::Other => EntryKind::Other,
        };
        Self {
            kind,
            bytes: meta.size.filter(|_| kind == EntryKind::File),
        }
    }
}

struct CopyEntry {
    source: FilePath,
    target: FilePath,
    info: FileInfo,
}

struct Destination {
    path: FilePath,
    name: RemotePath,
    replace: bool,
}

enum Stage {
    Local(tempfile::TempDir),
    Remote(RemotePath),
}

impl Stage {
    fn contents(&self) -> FilePath {
        match self {
            Self::Local(dir) => FilePath::Local(dir.path().join("contents")),
            Self::Remote(dir) => FilePath::Remote(dir.join("contents")),
        }
    }
}

impl SftpConnection {
    pub fn upload(
        &self,
        source: &Path,
        destination_dir: &RemotePath,
        progress: &TransferProgress,
    ) -> Result<u64, CoreError> {
        self.upload_with_options(
            source,
            destination_dir,
            TransferOptions::default(),
            progress,
        )
        .map(|receipt| receipt.bytes)
    }

    pub fn download(
        &self,
        source: &RemotePath,
        destination_dir: &Path,
        progress: &TransferProgress,
    ) -> Result<u64, CoreError> {
        self.download_with_options(
            source,
            destination_dir,
            TransferOptions {
                include_hidden: true,
                ..TransferOptions::default()
            },
            progress,
        )
        .map(|receipt| receipt.bytes)
    }

    pub fn upload_with_options(
        &self,
        source: &Path,
        destination_dir: &RemotePath,
        options: TransferOptions,
        progress: &TransferProgress,
    ) -> Result<TransferReceipt, CoreError> {
        self.runtime.block_on(self.transfer(
            FilePath::Local(source.to_path_buf()),
            FilePath::Remote(destination_dir.clone()),
            options,
            progress,
        ))
    }

    pub fn download_with_options(
        &self,
        source: &RemotePath,
        destination_dir: &Path,
        options: TransferOptions,
        progress: &TransferProgress,
    ) -> Result<TransferReceipt, CoreError> {
        self.runtime.block_on(self.transfer(
            FilePath::Remote(source.clone()),
            FilePath::Local(destination_dir.to_path_buf()),
            options,
            progress,
        ))
    }

    async fn transfer(
        &self,
        source: FilePath,
        directory: FilePath,
        options: TransferOptions,
        progress: &TransferProgress,
    ) -> Result<TransferReceipt, CoreError> {
        progress.check_cancelled()?;
        progress.bytes.store(0, Ordering::Relaxed);
        progress.total.store(0, Ordering::Relaxed);
        let name = source.name()?;
        let info = self.stat_source(&source).await?;
        if options.conflict != ConflictPolicy::KeepBoth {
            self.resolve_destination(&directory, &name, info.kind, options.conflict, progress)
                .await?;
        }
        progress.check_cancelled()?;

        let stage = self.stage(&directory).await?;
        let content = stage.contents();
        let result = async {
            let plan = self
                .copy_plan(
                    CopyEntry {
                        source,
                        target: content.clone(),
                        info,
                    },
                    options.include_hidden,
                    progress,
                )
                .await?;
            let total = plan.iter().try_fold(0u64, |bytes, entry| {
                if entry.info.kind == EntryKind::File {
                    bytes.checked_add(entry.info.bytes?)
                } else {
                    Some(bytes)
                }
            });
            progress
                .total
                .store(total.unwrap_or_default(), Ordering::Relaxed);

            for entry in plan {
                progress.check_cancelled()?;
                match entry.info.kind {
                    EntryKind::Directory => self.create_dir(&entry.target).await?,
                    EntryKind::File => self.copy_entry(&entry, progress).await?,
                    _ => {
                        return Err(CoreError::Validation(format!(
                            "「{}」不是普通文件或目录",
                            entry.source
                        )));
                    }
                }
            }
            let saved = self
                .commit(
                    &content,
                    &directory,
                    &name,
                    info.kind,
                    options.conflict,
                    progress,
                )
                .await?;
            Ok(TransferReceipt {
                name: saved.to_string(),
                bytes: progress.bytes(),
                cleanup_warning: None,
            })
        }
        .await;

        if let Stage::Remote(root) = stage
            && let Err(cleanup) = self.remove_staging(&root).await
        {
            let warning = format!("清理远端临时目录「{root}」失败：{cleanup}");
            return match result {
                Ok(mut receipt) => {
                    receipt.cleanup_warning = Some(warning);
                    Ok(receipt)
                }
                Err(err) => Err(CoreError::File(format!("{err}。{warning}"))),
            };
        }
        result
    }

    async fn stage(&self, dir: &FilePath) -> Result<Stage, CoreError> {
        match dir {
            FilePath::Local(path) => tempfile::Builder::new()
                .prefix(".kunterminal-")
                .tempdir_in(path)
                .map(Stage::Local)
                .map_err(|err| file_error("创建本地临时目录", path.display(), err)),
            FilePath::Remote(path) => {
                let root = path.join(format!(".kunterminal-{}.part", Uuid::new_v4()));
                self.create_dir(&FilePath::Remote(root.clone())).await?;
                Ok(Stage::Remote(root))
            }
        }
    }

    async fn stat_source(&self, path: &FilePath) -> Result<FileInfo, CoreError> {
        match path {
            FilePath::Local(path) => fs::metadata(path)
                .await
                .map(|meta| FileInfo::from(&meta))
                .map_err(|err| file_error("读取本地文件", path.display(), err)),
            FilePath::Remote(path) => self
                .session
                .metadata(path)
                .await
                .map(FileInfo::from)
                .map_err(|err| file_error("读取远端文件", path, err)),
        }
    }

    async fn target_kind(&self, path: &FilePath) -> Result<Option<EntryKind>, CoreError> {
        match path {
            FilePath::Local(local) => match fs::symlink_metadata(local).await {
                Ok(meta) => Ok(Some(FileInfo::from(&meta).kind)),
                Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(None),
                Err(err) => Err(file_error("检查本地目标", path, err)),
            },
            FilePath::Remote(remote) => match self.session.symlink_metadata(remote).await {
                Ok(meta) => Ok(Some(FileInfo::from(meta).kind)),
                Err(SftpError::Status(status)) if status.status_code == StatusCode::NoSuchFile => {
                    Ok(None)
                }
                Err(err) => Err(file_error("检查远端目标", path, err)),
            },
        }
    }

    async fn resolve_destination(
        &self,
        dir: &FilePath,
        name: &RemotePath,
        source_kind: EntryKind,
        policy: ConflictPolicy,
        progress: &TransferProgress,
    ) -> Result<Destination, CoreError> {
        let path = dir.join(name)?;
        let Some(existing) = self.target_kind(&path).await? else {
            return Ok(Destination {
                path,
                name: name.clone(),
                replace: false,
            });
        };
        let can_replace = source_kind == EntryKind::File
            && matches!(existing, EntryKind::File | EntryKind::Symlink);
        if policy == ConflictPolicy::Replace && can_replace {
            return Ok(Destination {
                path,
                name: name.clone(),
                replace: true,
            });
        }
        for suffix in 1.. {
            progress.check_cancelled()?;
            let candidate = alternate_name(name, suffix);
            let candidate_path = dir.join(&candidate)?;
            if self.target_kind(&candidate_path).await?.is_none() {
                return if policy == ConflictPolicy::KeepBoth {
                    Ok(Destination {
                        path: candidate_path,
                        name: candidate,
                        replace: false,
                    })
                } else {
                    Err(CoreError::TransferConflict(TransferConflict {
                        destination: path.to_string(),
                        suggested_name: candidate.to_string(),
                        can_replace,
                    }))
                };
            }
        }
        unreachable!()
    }

    async fn copy_plan(
        &self,
        root: CopyEntry,
        include_hidden: bool,
        progress: &TransferProgress,
    ) -> Result<Vec<CopyEntry>, CoreError> {
        let mut pending = vec![root];
        let mut plan = Vec::new();
        while let Some(entry) = pending.pop() {
            progress.check_cancelled()?;
            if entry.info.kind == EntryKind::Directory {
                for (name, mut info) in self.children(&entry.source).await? {
                    progress.check_cancelled()?;
                    if !include_hidden && name.starts_with(b".") {
                        continue;
                    }
                    let source = entry.source.join(&name)?;
                    if info.kind == EntryKind::Symlink {
                        info = self.stat_source(&source).await?;
                        if info.kind == EntryKind::Directory {
                            return Err(CoreError::Validation(format!(
                                "目录包含指向目录的符号链接「{source}」"
                            )));
                        }
                    }
                    pending.push(CopyEntry {
                        source,
                        target: entry.target.join(&name)?,
                        info,
                    });
                }
            }
            plan.push(entry);
        }
        Ok(plan)
    }

    async fn children(
        &self,
        directory: &FilePath,
    ) -> Result<Vec<(RemotePath, FileInfo)>, CoreError> {
        match directory {
            FilePath::Local(path) => {
                let error = |err| file_error("读取本地目录", directory, err);
                let mut dir = fs::read_dir(path).await.map_err(error)?;
                let mut entries = Vec::new();
                while let Some(entry) = dir.next_entry().await.map_err(error)? {
                    let name = local_name_as_remote(&entry.file_name())?;
                    let meta = entry.metadata().await.map_err(error)?;
                    entries.push((name, FileInfo::from(&meta)));
                }
                Ok(entries)
            }
            FilePath::Remote(path) => {
                let dir = self
                    .session
                    .read_dir(path)
                    .await
                    .map_err(|err| file_error("读取远端目录", directory, err))?;
                Ok(dir
                    .map(|entry| (entry.file_name(), FileInfo::from(entry.metadata())))
                    .collect())
            }
        }
    }

    async fn create_dir(&self, directory: &FilePath) -> Result<(), CoreError> {
        match directory {
            FilePath::Local(dir) => fs::create_dir(dir)
                .await
                .map_err(|err| file_error("创建本地目录", directory, err)),
            FilePath::Remote(dir) => self
                .session
                .create_dir(dir)
                .await
                .map_err(|err| file_error("创建远端目录", directory, err)),
        }
    }

    async fn copy_entry(
        &self,
        entry: &CopyEntry,
        progress: &TransferProgress,
    ) -> Result<(), CoreError> {
        match (&entry.source, &entry.target) {
            (FilePath::Local(source), FilePath::Remote(target)) => {
                let mut input = fs::File::open(source)
                    .await
                    .map_err(|err| file_error("打开本地文件", source.display(), err))?;
                let flags = OpenFlags::WRITE | OpenFlags::CREATE | OpenFlags::EXCLUDE;
                let mut output = self
                    .session
                    .open_with_flags(target, flags)
                    .await
                    .map_err(|err| file_error("创建远端临时文件", target, err))?;
                let result = copy_file(&mut input, &mut output, entry.info.bytes, progress).await;
                let close = output.close().await;
                result?;
                close.map_err(|err| file_error("关闭远端临时文件", target, err))?;
            }
            (FilePath::Remote(source), FilePath::Local(target)) => {
                let mut input = self
                    .session
                    .open(source)
                    .await
                    .map_err(|err| file_error("打开远端文件", source, err))?;
                let mut output = fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(target)
                    .await
                    .map_err(|err| file_error("创建本地临时文件", target.display(), err))?;
                let result = copy_file(&mut input, &mut output, entry.info.bytes, progress).await;
                let close = input.close().await;
                result?;
                close.map_err(|err| file_error("关闭远端文件", source, err))?;
            }
            _ => return Err(CoreError::Internal("SFTP 传输的端点不匹配".into())),
        }
        Ok(())
    }

    async fn commit(
        &self,
        staged: &FilePath,
        dir: &FilePath,
        name: &RemotePath,
        kind: EntryKind,
        policy: ConflictPolicy,
        progress: &TransferProgress,
    ) -> Result<RemotePath, CoreError> {
        for _ in 0..8 {
            let destination = self
                .resolve_destination(dir, name, kind, policy, progress)
                .await?;
            progress.check_cancelled()?;
            let result = match (staged, &destination.path) {
                (FilePath::Local(from), FilePath::Local(to)) => {
                    let renamed = if destination.replace {
                        fs::rename(from, to).await
                    } else {
                        rename_noreplace(from, to)
                    };
                    renamed.map_err(|err| file_error("保存本地文件", &destination.path, err))
                }
                (FilePath::Remote(from), FilePath::Remote(to)) if destination.replace => {
                    match self.session.posix_rename(from, to).await {
                        Ok(true) => Ok(()),
                        Ok(false) => Err(CoreError::File(
                            "服务器不支持原子覆盖，请选择保留两者".into(),
                        )),
                        Err(err) => Err(file_error("覆盖远端文件", to, err)),
                    }
                }
                (FilePath::Remote(from), FilePath::Remote(to)) => self
                    .session
                    .rename(from, to)
                    .await
                    .map_err(|err| file_error("保存远端文件", to, err)),
                _ => Err(CoreError::Internal("SFTP 传输的目标路径不匹配".into())),
            };
            match result {
                Ok(()) => return Ok(destination.name),
                Err(err) => {
                    if destination.replace || self.target_kind(&destination.path).await?.is_none() {
                        return Err(err);
                    }
                }
            }
        }
        Err(CoreError::File("目标文件名持续变化，请重新传输".into()))
    }

    async fn remove_staging(&self, root: &RemotePath) -> Result<(), CoreError> {
        let mut directories = vec![root.clone()];
        let mut index = 0;
        while index < directories.len() {
            let directory = directories[index].clone();
            index += 1;
            match self.session.read_dir(&directory).await {
                Ok(entries) => {
                    for entry in entries {
                        if !is_remote_file_name(entry.file_name().as_bytes()) {
                            return Err(CoreError::File("远端临时目录包含无效文件名".into()));
                        }
                        if entry.file_type().is_dir() {
                            directories.push(entry.path());
                        } else {
                            self.session
                                .remove_file(entry.path())
                                .await
                                .map_err(|err| file_error("移除远端临时文件", entry.path(), err))?;
                        }
                    }
                }
                Err(SftpError::Status(status))
                    if status.status_code == StatusCode::NoSuchFile && index == 1 =>
                {
                    return Ok(());
                }
                Err(err) => return Err(file_error("读取远端临时目录", &directory, err)),
            }
        }
        for path in directories.into_iter().rev() {
            self.session
                .remove_dir(&path)
                .await
                .map_err(|err| file_error("移除远端临时目录", &path, err))?;
        }
        Ok(())
    }
}

fn alternate_name(name: &RemotePath, suffix: usize) -> RemotePath {
    let ext_start = name
        .iter()
        .rposition(|&byte| byte == b'.')
        .filter(|&index| index != 0)
        .unwrap_or(name.len());
    let mut candidate = RemotePath::from(&name[..ext_start]);
    candidate.push_str(format!(" ({suffix})"));
    candidate.push_str(&name[ext_start..]);
    candidate
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn rename_noreplace(from: &Path, to: &Path) -> io::Result<()> {
    use rustix::fs::{CWD, RenameFlags, renameat_with};
    renameat_with(CWD, from, CWD, to, RenameFlags::NOREPLACE).map_err(Into::into)
}

#[cfg(windows)]
fn rename_noreplace(from: &Path, to: &Path) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::MoveFileExW;

    let wide = |path: &Path| {
        path.as_os_str()
            .encode_wide()
            .chain([0])
            .collect::<Vec<_>>()
    };
    let from = wide(from);
    let to = wide(to);
    // Both names are valid NUL-terminated filesystem paths for this call.
    if unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), 0) } == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
fn rename_noreplace(from: &Path, to: &Path) -> io::Result<()> {
    std::fs::hard_link(from, to)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn alternate_names_use_the_original_extension_and_bytes() {
        assert_eq!(
            alternate_name(&RemotePath::from("svc.jar"), 2),
            "svc (2).jar"
        );
        assert_eq!(alternate_name(&RemotePath::from(".env"), 1), ".env (1)");
        assert_eq!(
            alternate_name(&RemotePath::from(b"a\xff.txt"), 3).as_bytes(),
            b"a\xff (3).txt"
        );
    }

    #[test]
    fn publishing_a_new_file_preserves_any_existing_target() {
        let dir = tempfile::tempdir().unwrap();
        let from = dir.path().join("staged");
        let to = dir.path().join("target");
        std::fs::write(&from, b"new").unwrap();
        std::fs::write(&to, b"existing").unwrap();

        assert_eq!(
            rename_noreplace(&from, &to).unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
        assert_eq!(std::fs::read(&to).unwrap(), b"existing");
        assert_eq!(std::fs::read(&from).unwrap(), b"new");
    }
}
pub(super) async fn copy_file<R: AsyncRead + Unpin, W: AsyncWrite + Unpin>(
    input: &mut R,
    output: &mut W,
    expected_size: Option<u64>,
    progress: &TransferProgress,
) -> Result<u64, CoreError> {
    let mut buffer = vec![0; 128 * 1024];
    let mut bytes = 0;
    loop {
        progress.check_cancelled()?;
        let count = input
            .read(&mut buffer)
            .await
            .map_err(|err| CoreError::File(format!("读取文件失败：{err}")))?;
        progress.check_cancelled()?;
        if count == 0 {
            break;
        }
        output
            .write_all(&buffer[..count])
            .await
            .map_err(|err| CoreError::File(format!("写入文件失败：{err}")))?;
        bytes += count as u64;
        progress.bytes.fetch_add(count as u64, Ordering::Relaxed);
    }
    if expected_size.is_some_and(|expected| expected != bytes) {
        return Err(CoreError::File("传输字节数与源文件大小不一致".into()));
    }
    output
        .flush()
        .await
        .map_err(|err| CoreError::File(format!("刷新文件失败：{err}")))?;
    Ok(bytes)
}
