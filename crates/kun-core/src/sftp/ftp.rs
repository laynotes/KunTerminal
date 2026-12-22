use std::fs;
use std::io::{self, Read, Write};
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, atomic::Ordering};
use std::time::Duration;

use kun_proto::Connection;
use suppaftp::{
    FtpError, FtpStream,
    list::{File, ListParser},
    types::FileType,
};
use uuid::Uuid;

use super::operations::{delete_result, validate_name};
use super::transfer::alternate_name;
use super::{
    ConflictPolicy, DeletePlan, Directory, DirectoryEntry, EntryKind, FileEndpoint, RemotePath,
    TransferConflict, TransferOptions, TransferProgress, TransferReceipt, copy_between, file_error,
    is_remote_file_name, local_name_as_remote, remote_name_as_local, sort_directory,
};
use crate::CoreError;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const IO_TIMEOUT: Duration = Duration::from_secs(30);
static COMMIT_LOCK: Mutex<()> = Mutex::new(());

/// Each operation gets its own control connection, so browsing and transfers can run concurrently.
pub struct FtpConnection {
    address: SocketAddr,
    username: String,
    password: String,
}

impl FtpConnection {
    pub fn connect(profile: &Connection) -> Result<(Self, RemotePath), CoreError> {
        let host = profile.host.trim().trim_matches(['[', ']']);
        let port = u16::try_from(profile.port)
            .ok()
            .filter(|port| *port != 0)
            .unwrap_or(21);
        checked(&profile.username)?;
        checked(&profile.password)?;
        let addresses = (host, port)
            .to_socket_addrs()
            .map_err(|err| file_error("解析 FTP 主机", host, err))?;
        let mut last = CoreError::File("FTP 主机无可用地址。".into());
        for address in addresses {
            let client = Self {
                address,
                username: profile.username.clone(),
                password: profile.password.clone(),
            };
            match client.open() {
                Ok(mut ftp) => {
                    let home = ftp
                        .pwd()
                        .map_err(|err| file_error("读取 FTP 主目录", host, err))?;
                    checked(&home)?;
                    let _ = ftp.quit();
                    return Ok((client, home.into()));
                }
                Err(err) => last = err,
            }
        }
        Err(last)
    }

    fn open(&self) -> Result<FtpStream, CoreError> {
        let socket =
            ftp_socket(self.address).map_err(|err| file_error("连接 FTP", self.address, err))?;
        let peer = self.address.ip();
        let mut ftp = FtpStream::connect_with_stream(socket)
            .map_err(|err| file_error("连接 FTP", self.address, err))?
            .passive_stream_builder(move |mut address| {
                address.set_ip(peer);
                ftp_socket(address).map_err(FtpError::ConnectionError)
            });
        ftp.login(&self.username, &self.password)
            .map_err(|err| CoreError::Auth(err.to_string()))?;
        ftp.transfer_type(FileType::Binary)
            .map_err(|err| file_error("设置 FTP 传输模式", self.address, err))?;
        Ok(ftp)
    }

    pub fn list(&self, path: &RemotePath) -> Result<Directory<RemotePath>, CoreError> {
        let mut ftp = self.open()?;
        ftp.cwd(path_text(path)?)
            .map_err(|err| file_error("定位 FTP 目录", path, err))?;
        let canonical = ftp
            .pwd()
            .map_err(|err| file_error("读取 FTP 路径", path, err))?;
        list_dir(&mut ftp, &canonical.into())
    }

    pub fn create_dir(&self, parent: &RemotePath, name: &str) -> Result<(), CoreError> {
        validate_name(name, false)?;
        let path = parent.join(name);
        self.open()?
            .mkdir(path_text(&path)?)
            .map_err(|err| file_error("创建 FTP 目录", path, err))
    }

    pub fn rename(&self, path: &RemotePath, name: &str) -> Result<(), CoreError> {
        validate_name(name, false)?;
        let (parent, old) = parent_and_name(path)?;
        if old == name {
            return Ok(());
        }
        let mut ftp = self.open()?;
        let _lock = COMMIT_LOCK
            .lock()
            .map_err(|_| CoreError::Internal("FTP 保存锁不可用".into()))?;
        if list_dir(&mut ftp, &parent)?
            .entries
            .iter()
            .any(|item| item.name == name)
        {
            return Err(CoreError::Validation("目标文件名已存在。".into()));
        }
        let target = parent.join(name);
        ftp.rename(path_text(path)?, path_text(&target)?)
            .map_err(|err| file_error("重命名 FTP 条目", path, err))
    }

    pub fn preview_delete(
        &self,
        paths: &[RemotePath],
    ) -> Result<DeletePlan<RemotePath>, CoreError> {
        let mut ftp = self.open()?;
        let mut items = paths
            .iter()
            .map(|path| stat(&mut ftp, path))
            .collect::<Result<Vec<_>, _>>()?;
        let mut plan = DeletePlan {
            entries: Vec::new(),
            bytes: 0,
        };
        while let Some(item) = items.pop() {
            let directory = item.kind == EntryKind::Directory;
            if directory {
                items.extend(list_dir(&mut ftp, &item.path)?.entries);
            }
            plan.bytes = plan.bytes.saturating_add(item.bytes.unwrap_or_default());
            plan.entries.push((item.path, directory));
        }
        Ok(plan)
    }

    pub fn delete(&self, plan: DeletePlan<RemotePath>) -> Result<usize, CoreError> {
        let mut ftp = self.open()?;
        let mut removed = 0;
        let mut errors = Vec::new();
        for (path, directory) in plan.entries.into_iter().rev() {
            let name = path_text(&path)?;
            match if directory {
                ftp.rmdir(name)
            } else {
                ftp.rm(name)
            } {
                Ok(()) => removed += 1,
                Err(err) => errors.push(file_error("删除 FTP 条目", &path, err)),
            }
        }
        delete_result(removed, errors)
    }

    fn download(
        &self,
        root: &RemotePath,
        staging: &Path,
        options: TransferOptions,
        progress: &TransferProgress,
    ) -> Result<PathBuf, CoreError> {
        let mut ftp = self.open()?;
        let root = stat(&mut ftp, root)?;
        let local = staging.join(remote_name_as_local(root.name.as_bytes())?);
        let mut pending = vec![(root, local.clone())];
        while let Some((entry, path)) = pending.pop() {
            progress.check_cancelled()?;
            match entry.kind {
                EntryKind::Directory => {
                    fs::create_dir(&path)
                        .map_err(|err| file_error("创建本地临时目录", path.display(), err))?;
                    for child in list_dir(&mut ftp, &entry.path)?.entries {
                        if options.include_hidden || !child.name.starts_with('.') {
                            let target = path.join(remote_name_as_local(child.name.as_bytes())?);
                            pending.push((child, target));
                        }
                    }
                }
                EntryKind::File => {
                    let mut output = fs::File::create_new(&path)
                        .map_err(|err| file_error("创建本地临时文件", path.display(), err))?;
                    let mut input = ftp
                        .retr_as_stream(path_text(&entry.path)?)
                        .map_err(|err| file_error("下载 FTP 文件", &entry.path, err))?;
                    let bytes = copy_data(&mut input, &mut output, progress)?;
                    input
                        .finish()
                        .map_err(|err| file_error("结束 FTP 下载", &entry.path, err))?;
                    if entry.bytes.is_some_and(|expected| expected != bytes) {
                        return Err(CoreError::File(format!(
                            "FTP 文件大小发生变化：{}",
                            entry.path
                        )));
                    }
                }
                _ => {
                    return Err(CoreError::Validation(format!(
                        "无法传输 FTP 条目「{}」",
                        entry.path
                    )));
                }
            }
        }
        Ok(local)
    }

    fn upload(
        &self,
        source: &Path,
        directory: &RemotePath,
        options: TransferOptions,
        progress: &TransferProgress,
    ) -> Result<TransferReceipt, CoreError> {
        let name = local_name_as_remote(
            source
                .file_name()
                .ok_or_else(|| CoreError::Validation("请选择要传输的文件或目录".into()))?,
        )?;
        let info = fs::symlink_metadata(source)
            .map_err(|err| file_error("读取本地条目", source.display(), err))?;
        let unique = directory.join(format!(".kunterminal-{}.part", Uuid::new_v4()));
        let mut ftp = self.open()?;
        ftp.mkdir(path_text(&unique)?)
            .map_err(|err| file_error("创建 FTP 临时目录", &unique, err))?;
        let contents = unique.join("contents");
        let result = (|| {
            let mut pending = vec![(source.to_owned(), contents.clone())];
            while let Some((path, target)) = pending.pop() {
                progress.check_cancelled()?;
                let metadata = fs::symlink_metadata(&path)
                    .map_err(|err| file_error("读取本地条目", path.display(), err))?;
                if metadata.is_dir() {
                    ftp.mkdir(path_text(&target)?)
                        .map_err(|err| file_error("创建 FTP 目录", &target, err))?;
                    for child in super::list_local(&path)?.entries {
                        let name = local_name_as_remote(
                            child.path.file_name().expect("directory entry has a name"),
                        )?;
                        if options.include_hidden || !name.as_bytes().starts_with(b".") {
                            pending.push((child.path, target.join(&name)));
                        }
                    }
                } else if metadata.is_file() {
                    let mut input = fs::File::open(&path)
                        .map_err(|err| file_error("打开本地文件", path.display(), err))?;
                    let mut output = ftp
                        .put_with_stream(path_text(&target)?)
                        .map_err(|err| file_error("上传 FTP 文件", &target, err))?;
                    copy_data(&mut input, &mut output, progress)?;
                    output
                        .finish()
                        .map_err(|err| file_error("结束 FTP 上传", &target, err))?;
                } else {
                    return Err(CoreError::Validation(format!(
                        "无法上传文件「{}」",
                        path.display()
                    )));
                }
            }
            let _lock = COMMIT_LOCK
                .lock()
                .map_err(|_| CoreError::Internal("FTP 保存锁不可用".into()))?;
            let listed = list_dir(&mut ftp, directory)?;
            let existing = listed
                .entries
                .iter()
                .find(|entry| entry.path == directory.join(&name));
            let dest = if let Some(old) = existing
                && !(old.kind == EntryKind::File
                    && info.is_file()
                    && options.conflict == ConflictPolicy::Replace)
            {
                let alternate = (1..)
                    .map(|offset| alternate_name(&name, offset))
                    .find(|candidate| {
                        !listed
                            .entries
                            .iter()
                            .any(|item| item.path == directory.join(candidate))
                    })
                    .expect("finite number of entries");
                if options.conflict != ConflictPolicy::KeepBoth {
                    return Err(CoreError::TransferConflict(TransferConflict {
                        destination: directory.join(&name).to_string(),
                        suggested_name: alternate.to_string(),
                        can_replace: old.kind == EntryKind::File && info.is_file(),
                    }));
                }
                alternate
            } else {
                name
            };
            progress.check_cancelled()?;
            let target = directory.join(&dest);
            ftp.rename(path_text(&contents)?, path_text(&target)?)
                .map_err(|err| file_error("保存 FTP 文件", target, err))?;
            Ok(TransferReceipt {
                name: dest.to_string(),
                bytes: progress.bytes(),
                cleanup_warning: None,
            })
        })();
        drop(ftp);
        let cleanup = self
            .preview_delete(std::slice::from_ref(&unique))
            .and_then(|plan| self.delete(plan));
        match (result, cleanup) {
            (Ok(mut receipt), Err(err)) => {
                receipt.cleanup_warning = Some(err.to_string());
                Ok(receipt)
            }
            (Err(err), Err(cleanup))
                if !matches!(
                    err,
                    CoreError::TransferCancelled | CoreError::TransferConflict(_)
                ) =>
            {
                Err(CoreError::File(format!("{err}。{cleanup}")))
            }
            (result, _) => result,
        }
    }
}

fn ftp_socket(address: SocketAddr) -> io::Result<TcpStream> {
    let socket = TcpStream::connect_timeout(&address, CONNECT_TIMEOUT)?;
    socket.set_read_timeout(Some(IO_TIMEOUT))?;
    socket.set_write_timeout(Some(IO_TIMEOUT))?;
    Ok(socket)
}

fn checked(input: &str) -> Result<&str, CoreError> {
    if input.contains(['\r', '\n', '\0']) {
        Err(CoreError::Validation("FTP 参数包含非法字符。".into()))
    } else {
        Ok(input)
    }
}

fn path_text(path: &RemotePath) -> Result<&str, CoreError> {
    checked(
        path.to_str()
            .map_err(|_| CoreError::Validation("FTP 路径必须为 UTF-8。".into()))?,
    )
}

fn parent_and_name(path: &RemotePath) -> Result<(RemotePath, &str), CoreError> {
    let (parent, name) = path_text(path)?
        .rsplit_once('/')
        .ok_or_else(|| CoreError::Validation("请从 FTP 目录选择条目。".into()))?;
    if !is_remote_file_name(name.as_bytes()) {
        return Err(CoreError::Validation("无法操作 FTP 根目录。".into()));
    }
    Ok((format!("{parent}/").into(), name))
}

fn list_dir(ftp: &mut FtpStream, path: &RemotePath) -> Result<Directory<RemotePath>, CoreError> {
    let dir = path_text(path)?;
    let files = match ftp.mlsd(Some(dir)) {
        Ok(lines) => lines
            .iter()
            .filter_map(|line| ListParser::parse_mlsd(line).ok())
            .collect::<Vec<_>>(),
        Err(_) => ftp
            .list(Some(dir))
            .map_err(|err| file_error("读取 FTP 目录", path, err))?
            .iter()
            .filter_map(|line| File::try_from(line.as_str()).ok())
            .collect(),
    };
    let mut entries = Vec::new();
    for file in files {
        let name = file.name();
        if !is_remote_file_name(name.as_bytes()) || checked(name).is_err() {
            continue;
        }
        let kind = if file.is_directory() {
            EntryKind::Directory
        } else if file.is_file() {
            EntryKind::File
        } else {
            EntryKind::Symlink
        };
        entries.push(DirectoryEntry {
            path: path.join(name),
            name: name.into(),
            kind,
            bytes: file.is_file().then(|| file.size() as u64),
            modified: Some(file.modified()),
        });
    }
    sort_directory(&mut entries);
    Ok(Directory {
        path: path.clone(),
        entries,
    })
}

fn stat(ftp: &mut FtpStream, path: &RemotePath) -> Result<DirectoryEntry<RemotePath>, CoreError> {
    let (parent, name) = parent_and_name(path)?;
    list_dir(ftp, &parent)?
        .entries
        .into_iter()
        .find(|file| file.name == name)
        .ok_or_else(|| CoreError::NotFound(path.to_string()))
}

fn copy_data(
    input: &mut impl Read,
    output: &mut impl Write,
    progress: &TransferProgress,
) -> Result<u64, CoreError> {
    let mut buffer = [0; 64 * 1024];
    let mut bytes = 0;
    loop {
        progress.check_cancelled()?;
        let read = input
            .read(&mut buffer)
            .map_err(|err| file_error("读取传输数据", "FTP", err))?;
        if read == 0 {
            return Ok(bytes);
        }
        output
            .write_all(&buffer[..read])
            .map_err(|err| file_error("写入传输数据", "FTP", err))?;
        bytes += read as u64;
        progress.bytes.fetch_add(read as u64, Ordering::Relaxed);
    }
}

pub(super) fn copy_with_ftp(
    source: FileEndpoint<'_>,
    target: FileEndpoint<'_>,
    options: TransferOptions,
    progress: &TransferProgress,
) -> Result<TransferReceipt, CoreError> {
    progress.check_cancelled()?;
    if let FileEndpoint::Ftp(client, path) = source {
        let staging =
            tempfile::tempdir().map_err(|err| file_error("创建传输临时目录", "FTP", err))?;
        let path = client.download(path, staging.path(), options, progress)?;
        return copy_between(FileEndpoint::Local(&path), target, options, progress);
    }
    let FileEndpoint::Ftp(client, directory) = target else {
        unreachable!("checked FTP endpoints")
    };
    match source {
        FileEndpoint::Local(path) => {
            progress.bytes.store(0, Ordering::Relaxed);
            client.upload(path, directory, options, progress)
        }
        FileEndpoint::Sftp(ssh, path) => {
            let staging =
                tempfile::tempdir().map_err(|err| file_error("创建传输临时目录", "FTP", err))?;
            ssh.download_with_options(path, staging.path(), options, progress)?;
            let name = path
                .as_bytes()
                .rsplit(|&ch| ch == b'/')
                .next()
                .unwrap_or_default();
            let staged = staging.path().join(remote_name_as_local(name)?);
            progress.bytes.store(0, Ordering::Relaxed);
            client.upload(&staged, directory, options, progress)
        }
        FileEndpoint::Ftp(_, _) => unreachable!("FTP source was staged above"),
    }
}
