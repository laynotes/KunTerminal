//! Approved remote file operations for MCP. Each call opens a fresh SFTP
//! channel and never exposes raw protocol errors or server handles.
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use russh::Disconnect;
use russh_sftp::client::SftpSession;
use russh_sftp::protocol::StatusCode;
use serde_json::{Value, json};
use tokio::io::AsyncReadExt;
use tokio::time::timeout;

pub(crate) use super::upload::FileRevision;
use super::upload::{self, local::Download};
use crate::config::SavedSshRoute;
use crate::session::CoreError;
use crate::sftp::SftpConnection;
use crate::ssh::{
    AuthenticatedSsh, SshForwardHooks, connect_authenticated_with_hops, disconnect_jump_handles,
};
use crate::switch_user::SwitchPlan;

type Result<T> = std::result::Result<T, &'static str>;

const FAILED: &str = "SFTP_FAILED";
const REVOKED: &str = "NOT_AVAILABLE";
#[cfg(test)]
const SENSITIVE: &str = "SENSITIVE_REMOTE_PATH";
const TOO_LARGE: &str = "FILE_TOO_LARGE";
const NOT_TEXT: &str = "NOT_TEXT";
const LOCAL_FAILED: &str = "LOCAL_WRITE_FAILED";
const DEFAULT_FILES: usize = 500;

fn connect_error(err: CoreError) -> &'static str {
    match err {
        CoreError::HostKeyConflict(_) => "HOST_KEY_REQUIRED",
        CoreError::Auth(_) => "AUTH_FAILED",
        _ => "SSH_FAILED",
    }
}

async fn connect(
    route: SavedSshRoute,
    known_hosts: &Path,
) -> Result<(AuthenticatedSsh, SftpSession)> {
    connect_as(&route, known_hosts, None).await
}

async fn connect_as(
    route: &SavedSshRoute,
    known_hosts: &Path,
    switch: Option<(&SwitchPlan, Option<&str>)>,
) -> Result<(AuthenticatedSsh, SftpSession)> {
    let ssh = connect_authenticated_with_hops(
        &route.target,
        &route.hops,
        route.keepalive,
        known_hosts,
        SshForwardHooks::default(),
        None,
    )
    .await
    .map_err(connect_error)?;
    let result = match switch {
        Some((plan, password)) => SftpConnection::switched_session(&ssh, plan, password)
            .await
            .map_err(connect_error),
        None => upload::open_session(&ssh).await,
    };
    match result {
        Ok(sftp) => Ok((ssh, sftp)),
        Err(err) => {
            close(ssh);
            Err(err)
        }
    }
}

fn close(ssh: AuthenticatedSsh) {
    tokio::spawn(async move {
        let _ = timeout(Duration::from_millis(400), async {
            let _ = ssh
                .handle
                .disconnect(Disconnect::ByApplication, "done", "en")
                .await;
            disconnect_jump_handles(ssh.jump_handles).await;
        })
        .await;
    });
}

// A bounded read may end inside a UTF-8 sequence. Only tolerate an
// incomplete suffix when the file still has more bytes. Never substitute a
// replacement character that could exceed the caller's byte limit.
fn bounded_text(data: &[u8], limit: usize, size: u64) -> Result<(&str, bool)> {
    if data.contains(&0) {
        return Err(NOT_TEXT);
    }
    let truncated = data.len() > limit;
    let valid = match std::str::from_utf8(data) {
        Ok(text) => text,
        Err(err) if truncated && err.error_len().is_none() && size > data.len() as u64 => {
            std::str::from_utf8(&data[..err.valid_up_to()]).map_err(|_| NOT_TEXT)?
        }
        Err(_) => return Err(NOT_TEXT),
    };
    Ok((&valid[..valid.floor_char_boundary(limit)], truncated))
}

pub(crate) async fn read(
    route: SavedSshRoute,
    known_hosts: &Path,
    remote: &str,
    max_bytes: usize,
    authorized: impl Fn() -> bool,
) -> Result<Value> {
    upload::validate_remote_access(remote)?;
    if !authorized() {
        return Err(REVOKED);
    }
    let (ssh, sftp) = timeout(Duration::from_secs(30), connect(route, known_hosts))
        .await
        .map_err(|_| "TIMEOUT")??;
    let result = timeout(
        Duration::from_secs(30),
        read_on(&sftp, remote, max_bytes, authorized),
    )
    .await
    .unwrap_or(Err("TIMEOUT"));
    close(ssh);
    result
}

async fn read_on(
    sftp: &SftpSession,
    remote: &str,
    max_bytes: usize,
    authorized: impl Fn() -> bool,
) -> Result<Value> {
    upload::check_resolved_path(sftp, remote).await?;
    let meta = sftp
        .symlink_metadata(remote)
        .await
        .map_err(|err| match err {
            russh_sftp::client::error::Error::Status(s)
                if s.status_code == StatusCode::NoSuchFile =>
            {
                "NOT_FOUND"
            }
            _ => FAILED,
        })?;
    if !meta.is_regular() {
        return Err("INVALID_REMOTE_PATH");
    }
    let size = meta.size.unwrap_or(0);
    if !authorized() {
        return Err(REVOKED);
    }
    let mut file = sftp.open(remote).await.map_err(|_| FAILED)?;
    let mut data = Vec::new();
    let read = (&mut file)
        .take(max_bytes as u64 + 4)
        .read_to_end(&mut data)
        .await;
    let _ = file.close().await;
    read.map_err(|_| FAILED)?;
    let (text, truncated) = bounded_text(&data, max_bytes, size)?;
    Ok(json!({"success": true, "size": size, "text": text, "truncated": truncated}))
}

pub(crate) async fn write(
    route: SavedSshRoute,
    known_hosts: &Path,
    remote: &str,
    content: &str,
    overwrite: bool,
    authorized: impl Fn() -> bool,
) -> Result<Value> {
    upload::validate_remote_access(remote)?;
    if !authorized() {
        return Err(REVOKED);
    }
    let mut committing = false;
    timeout(Duration::from_secs(120), async {
        upload::send(
            route,
            known_hosts,
            content.as_bytes(),
            remote,
            overwrite,
            authorized,
            &mut committing,
        )
        .await?;
        Ok(json!({"success": true, "bytes": content.len()}))
    })
    .await
    .unwrap_or(Err(if committing {
        "UPLOAD_RESULT_UNKNOWN"
    } else {
        "TIMEOUT"
    }))
}

pub(crate) async fn list(
    route: SavedSshRoute,
    known_hosts: &Path,
    path: &str,
    authorized: impl Fn() -> bool,
) -> Result<Value> {
    if path != "/" {
        upload::validate_remote_access(path)?;
    }
    if !authorized() {
        return Err(REVOKED);
    }
    let (ssh, sftp) = timeout(Duration::from_secs(30), connect(route, known_hosts))
        .await
        .map_err(|_| "TIMEOUT")??;
    let result = timeout(Duration::from_secs(30), list_on(&sftp, path, authorized))
        .await
        .unwrap_or(Err("TIMEOUT"));
    close(ssh);
    result
}

async fn list_on(sftp: &SftpSession, path: &str, authorized: impl Fn() -> bool) -> Result<Value> {
    upload::check_resolved_path(sftp, path).await?;
    if !authorized() {
        return Err(REVOKED);
    }
    let mut entries = Vec::new();
    let mut total = 0usize;
    let dir = sftp.read_dir(path).await.map_err(|err| match err {
        russh_sftp::client::error::Error::Status(s) if s.status_code == StatusCode::NoSuchFile => {
            "NOT_FOUND"
        }
        _ => FAILED,
    })?;
    for entry in dir {
        total += 1;
        if entries.len() == DEFAULT_FILES {
            continue;
        }
        let meta = entry.metadata();
        let kind = if meta.is_dir() {
            "dir"
        } else if meta.is_symlink() {
            "symlink"
        } else if meta.is_regular() {
            "file"
        } else {
            "other"
        };
        let raw = entry.file_name();
        let raw = raw.to_string_lossy();
        let name: String = raw
            .chars()
            .take(512)
            .map(|c| if c.is_control() { '?' } else { c })
            .collect();
        entries.push(json!({
            "name": name,
            "type": kind,
            "size": meta.size.unwrap_or(0),
            "mtime": meta.mtime,
        }));
    }
    entries.sort_by(|a, b| {
        (a["type"] != "dir", a["name"].as_str()).cmp(&(b["type"] != "dir", b["name"].as_str()))
    });
    Ok(json!({
        "success": true,
        "path": path,
        "entries": entries,
        "total": total,
        "truncated": total > entries.len(),
    }))
}

pub(crate) fn validate_path(path: &str) -> Result<()> {
    upload::validate_remote_access(path)
}

pub(crate) const REVIEW_LIMIT: usize = upload::REVIEW_LIMIT;

/// A single account and connection for a whole reviewed write, including the
/// backup and final pre-rename check. No writable session escapes the desktop.
pub(crate) struct FileChannel {
    ssh: Option<AuthenticatedSsh>,
    sftp: Arc<SftpSession>,
}

impl Drop for FileChannel {
    fn drop(&mut self) {
        if let Some(ssh) = self.ssh.take() {
            close(ssh);
        }
    }
}

impl FileChannel {
    pub(crate) async fn open(
        route: &SavedSshRoute,
        known_hosts: &Path,
        switch: Option<(&SwitchPlan, Option<&str>)>,
    ) -> Result<Self> {
        let (ssh, sftp) = timeout(
            Duration::from_secs(30),
            connect_as(route, known_hosts, switch),
        )
        .await
        .map_err(|_| "TIMEOUT")??;
        Ok(Self {
            ssh: Some(ssh),
            sftp: Arc::new(sftp),
        })
    }

    pub(crate) async fn read(
        &self,
        path: &str,
        max: usize,
        authorized: impl Fn() -> bool,
    ) -> Result<Value> {
        validate_path(path)?;
        timeout(
            Duration::from_secs(30),
            read_on(&self.sftp, path, max, authorized),
        )
        .await
        .unwrap_or(Err("TIMEOUT"))
    }

    pub(crate) async fn list(&self, path: &str, authorized: impl Fn() -> bool) -> Result<Value> {
        if path != "/" {
            validate_path(path)?;
        }
        timeout(
            Duration::from_secs(30),
            list_on(&self.sftp, path, authorized),
        )
        .await
        .unwrap_or(Err("TIMEOUT"))
    }

    pub(crate) async fn inspect(&self, path: &str) -> Result<Option<(FileRevision, String)>> {
        timeout(Duration::from_secs(30), upload::inspect(&self.sftp, path))
            .await
            .unwrap_or(Err("TIMEOUT"))
    }

    pub(crate) async fn write_reviewed(
        &self,
        path: &str,
        content: &str,
        expected: Option<&FileRevision>,
        authorized: impl Fn() -> bool,
    ) -> Result<Option<String>> {
        let mut committing = false;
        timeout(Duration::from_secs(120), async {
            if !authorized() {
                return Err(REVOKED);
            }
            let current = upload::inspect(&self.sftp, path).await?;
            if current.as_ref().map(|(rev, _)| rev) != expected {
                return Err("DESTINATION_CHANGED");
            }
            let mut backup = None;
            if let Some((_, original)) = current {
                // Never overwrite an existing backup, copy permissions from it,
                // or publish a partial/truncated/redacted version of the source.
                let mut bak = format!("{path}.bak");
                for attempt in 0..2 {
                    validate_path(&bak)?;
                    let result = upload::transfer(
                        self.sftp.clone(),
                        original.as_bytes(),
                        &bak,
                        false,
                        &authorized,
                        &mut committing,
                        None,
                    )
                    .await;
                    if result == Err("DESTINATION_EXISTS") && attempt == 0 {
                        bak = format!("{path}.{}.bak", uuid::Uuid::new_v4());
                        continue;
                    }
                    result?;
                    committing = false;
                    backup = Some(bak);
                    break;
                }
            }
            upload::transfer(
                self.sftp.clone(),
                content.as_bytes(),
                path,
                expected.is_some(),
                &authorized,
                &mut committing,
                expected,
            )
            .await?;
            Ok(backup)
        })
        .await
        .unwrap_or(Err(if committing {
            "UPLOAD_RESULT_UNKNOWN"
        } else {
            "TIMEOUT"
        }))
    }
}

#[cfg(test)]
pub(super) async fn download(
    route: SavedSshRoute,
    known_hosts: &Path,
    remote: &str,
    local: &str,
    overwrite: bool,
    authorized: impl Fn() -> bool,
) -> Result<Value> {
    download_with_progress(route, known_hosts, remote, local, overwrite, authorized, None).await
}

pub(super) async fn download_with_progress(
    route: SavedSshRoute,
    known_hosts: &Path,
    remote: &str,
    local: &str,
    overwrite: bool,
    authorized: impl Fn() -> bool,
    progress: Option<&super::ProgressSink>,
) -> Result<Value> {
    upload::validate(local, remote)?;
    upload::validate_remote_access(remote)?;
    if !authorized() {
        return Err(REVOKED);
    }
    let (ssh, sftp) = timeout(Duration::from_secs(30), connect(route, known_hosts))
        .await
        .map_err(|_| "TIMEOUT")??;
    let result = timeout(Duration::from_secs(120), async {
        upload::check_resolved_path(&sftp, remote).await?;
        let meta = sftp
            .symlink_metadata(remote)
            .await
            .map_err(|err| match err {
                russh_sftp::client::error::Error::Status(s)
                    if s.status_code == StatusCode::NoSuchFile =>
                {
                    "NOT_FOUND"
                }
                _ => FAILED,
            })?;
        if !meta.is_regular() {
            return Err("INVALID_REMOTE_PATH");
        }
        let size = meta.size.unwrap_or(0);
        if size > upload_limit() {
            return Err(TOO_LARGE);
        }
        let path = PathBuf::from(local);
        let mut destination = tokio::task::spawn_blocking(move || Download::new(&path, overwrite))
            .await
            .map_err(|_| LOCAL_FAILED)??;
        if !authorized() {
            return Err(REVOKED);
        }
        let mut file = sftp.open(remote).await.map_err(|_| FAILED)?;
        // Bound memory use independently of the file size. Preparing one
        // chunk at a time also bounds how long a cancelled worker can linger.
        const CHUNK: usize = 1024 * 1024;
        let mut bytes = Vec::with_capacity(CHUNK);
        let mut written = 0u64;
        let total = meta.size;
        if let Some(sink) = progress {
            sink(super::ProgressUpdate {
                progress: 0,
                total,
                message: "downloading".to_owned(),
            });
        }
        loop {
            bytes.clear();
            let count = (&mut file)
                .take(CHUNK as u64)
                .read_to_end(&mut bytes)
                .await
                .map_err(|_| FAILED)?;
            if count == 0 {
                break;
            }
            written += count as u64;
            if written > upload_limit() {
                return Err(TOO_LARGE);
            }
            if !authorized() {
                return Err(REVOKED);
            }
            // Only the request itself can publish. A worker that outlives
            // its request drops the private staging file on completion.
            (destination, bytes) = tokio::task::spawn_blocking(move || {
                destination.stage(&bytes).map(|staged| (staged, bytes))
            })
            .await
            .map_err(|_| LOCAL_FAILED)??;
            if let Some(sink) = progress {
                sink(super::ProgressUpdate {
                    progress: written,
                    total,
                    message: "downloading".to_owned(),
                });
            }
            if count < CHUNK {
                break;
            }
        }
        let _ = file.close().await;
        if meta.size.is_some_and(|length| length != written) {
            return Err("SOURCE_CHANGED");
        }
        // Give the IPC cancellation branch an opportunity to observe EOF.
        tokio::task::yield_now().await;
        destination.commit(authorized)?;
        Ok(json!({"success": true, "bytes": written}))
    })
    .await
    .unwrap_or(Err("TIMEOUT"));
    close(ssh);
    result
}

fn upload_limit() -> u64 {
    64 * 1024 * 1024
}

#[cfg(test)]
pub(crate) use tests::rollback_fixture;

#[cfg(test)]
mod tests {
    use std::collections::{HashMap, HashSet};
    use std::sync::{Arc, Mutex};

    use kun_proto::Connection;
    use russh::keys::{PrivateKey, ssh_key::private::Ed25519Keypair};
    use russh::server::{self, Auth, Msg, Server as _, Session};
    use russh::{Channel, ChannelId};
    use russh_sftp::extensions::{POSIX_RENAME, PosixRenameExtension};
    use russh_sftp::protocol::{
        Attrs, Data, File, FileAttributes, Handle, Name, OpenFlags, Packet, SftpHandle, SftpString,
        Status, StatusCode as Code, Version,
    };
    use tokio::net::TcpListener;

    use super::*;
    use crate::known_hosts::accept_known_host_at;
    use std::result::Result as StdResult;

    #[derive(Default)]
    struct Store {
        files: HashMap<String, Vec<u8>>,
        dirs: HashSet<String>,
        listed: HashSet<String>,
        links: HashSet<String>,
    }

    #[derive(Clone, Default)]
    struct Disk(Arc<Mutex<Store>>);

    struct Peer {
        disk: Disk,
        channel: Option<Channel<server::Msg>>,
    }

    impl server::Server for Disk {
        type Handler = Peer;
        fn new_client(&mut self, _: Option<std::net::SocketAddr>) -> Peer {
            Peer {
                disk: self.clone(),
                channel: None,
            }
        }
    }

    fn ok(id: u32) -> Status {
        Status {
            id,
            status_code: Code::Ok,
            error_message: String::new(),
            language_tag: String::new(),
        }
    }

    fn file(name: &str, attrs: FileAttributes) -> File {
        File {
            filename: name.into(),
            longname: String::new(),
            attrs,
        }
    }

    impl server::Handler for Peer {
        type Error = russh::Error;

        async fn auth_password(&mut self, _: &str, _: &str) -> StdResult<Auth, Self::Error> {
            Ok(Auth::Accept)
        }

        async fn channel_open_session(
            &mut self,
            channel: Channel<Msg>,
            reply: server::ChannelOpenHandle,
            _: &mut Session,
        ) -> StdResult<(), Self::Error> {
            self.channel = Some(channel);
            reply.accept().await;
            Ok(())
        }

        // Emulate passwordless sudo and a verified SFTP launch without
        // executing the command received from the client.
        async fn exec_request(
            &mut self,
            id: ChannelId,
            command: &[u8],
            session: &mut Session,
        ) -> StdResult<(), Self::Error> {
            let text = std::str::from_utf8(command).unwrap();
            assert!(text.starts_with("sudo -S") && text.contains("sftp-server"));
            let nonce = &text.split_once("KunSu;").unwrap().1[..32];
            session.channel_success(id)?;
            session.data(
                id,
                format!("\x1b]777;KunSu;{nonce};A\x07\x1b]777;KunSu;{nonce};V;deploy\x07"),
            )?;
            let stream = self.channel.take().unwrap().into_stream();
            russh_sftp::server::run(stream, self.disk.clone()).await;
            Ok(())
        }

        async fn subsystem_request(
            &mut self,
            id: ChannelId,
            subsystem: &str,
            session: &mut Session,
        ) -> StdResult<(), Self::Error> {
            assert_eq!(subsystem, "sftp");
            session.channel_success(id)?;
            let stream = self.channel.take().unwrap().into_stream();
            russh_sftp::server::run(stream, self.disk.clone()).await;
            Ok(())
        }
    }

    impl russh_sftp::server::Handler for Disk {
        type Error = Code;

        fn unimplemented(&self) -> Code {
            Code::OpUnsupported
        }

        async fn init(&mut self, _: u32, _: HashMap<String, String>) -> StdResult<Version, Code> {
            let mut version = Version::new();
            version.extensions.insert(POSIX_RENAME.into(), "1".into());
            Ok(version)
        }

        async fn realpath(&mut self, id: u32, path: SftpString) -> StdResult<Name, Code> {
            let resolved = path.to_string().replace("/linked", "/srv");
            let path = SftpString::from(resolved);
            Ok(Name {
                id,
                files: vec![File::dummy(path)],
            })
        }

        async fn lstat(&mut self, id: u32, path: SftpString) -> StdResult<Attrs, Code> {
            let store = self.0.lock().unwrap();
            let path = path.to_string();
            let mut attrs = FileAttributes {
                permissions: Some(0o600),
                ..Default::default()
            };
            if let Some(data) = store.files.get(&path) {
                attrs.size = Some(data.len() as u64);
                attrs.set_regular(true);
            } else if store.dirs.contains(&path) {
                attrs.permissions = Some(0o755);
                attrs.set_dir(true);
            } else if store.links.contains(&path) {
                attrs.set_symlink(true);
            } else {
                return Err(Code::NoSuchFile);
            }
            Ok(Attrs { id, attrs })
        }

        async fn open(
            &mut self,
            id: u32,
            path: SftpString,
            flags: OpenFlags,
            _: FileAttributes,
        ) -> StdResult<Handle, Code> {
            let mut store = self.0.lock().unwrap();
            let path = path.to_string();
            if flags.contains(OpenFlags::WRITE) {
                if store.dirs.contains(&path) {
                    return Err(Code::Failure);
                }
                store.files.insert(path.clone(), Vec::new());
            } else if !store.files.contains_key(&path) {
                return Err(Code::NoSuchFile);
            }
            Ok(Handle {
                id,
                handle: path.into(),
            })
        }

        async fn read(
            &mut self,
            id: u32,
            handle: SftpHandle,
            offset: u64,
            len: u32,
        ) -> StdResult<Data, Code> {
            let store = self.0.lock().unwrap();
            let path = String::from_utf8(handle.into_bytes()).unwrap();
            let data = store.files.get(&path).ok_or(Code::NoSuchFile)?;
            let start = offset as usize;
            if start >= data.len() {
                return Err(Code::Eof);
            }
            let end = (start + len as usize).min(data.len());
            Ok(Data {
                id,
                data: data[start..end].to_vec(),
            })
        }

        async fn write(
            &mut self,
            id: u32,
            handle: SftpHandle,
            offset: u64,
            data: Vec<u8>,
        ) -> StdResult<Status, Code> {
            let mut store = self.0.lock().unwrap();
            let path = String::from_utf8(handle.into_bytes()).unwrap();
            let file = store.files.get_mut(&path).ok_or(Code::NoSuchFile)?;
            assert_eq!(offset, file.len() as u64);
            file.extend(data);
            Ok(ok(id))
        }

        async fn close(&mut self, id: u32, _: SftpHandle) -> StdResult<Status, Code> {
            Ok(ok(id))
        }

        async fn fsetstat(
            &mut self,
            id: u32,
            _: SftpHandle,
            _: FileAttributes,
        ) -> StdResult<Status, Code> {
            Ok(ok(id))
        }

        async fn opendir(&mut self, id: u32, path: SftpString) -> StdResult<Handle, Code> {
            let store = self.0.lock().unwrap();
            let path = path.to_string();
            if !store.dirs.contains(&path) {
                return Err(Code::NoSuchFile);
            }
            Ok(Handle {
                id,
                handle: path.into(),
            })
        }

        async fn readdir(&mut self, id: u32, handle: SftpHandle) -> StdResult<Name, Code> {
            let mut store = self.0.lock().unwrap();
            let path = String::from_utf8(handle.into_bytes()).unwrap();
            if !store.listed.insert(path.clone()) {
                return Err(Code::Eof);
            }
            let prefix = if path == "/" {
                "/".to_owned()
            } else {
                format!("{path}/")
            };
            let mut files = vec![];
            for (name, data) in &store.files {
                if let Some(rest) = name.strip_prefix(&prefix)
                    && !rest.contains('/')
                {
                    let mut attrs = FileAttributes {
                        permissions: Some(0o600),
                        size: Some(data.len() as u64),
                        ..Default::default()
                    };
                    attrs.set_regular(true);
                    files.push(file(rest, attrs));
                }
            }
            for dir in &store.dirs {
                if let Some(rest) = dir.strip_prefix(&prefix)
                    && !rest.contains('/')
                {
                    let mut attrs = FileAttributes {
                        permissions: Some(0o755),
                        ..Default::default()
                    };
                    attrs.set_dir(true);
                    files.push(file(rest, attrs));
                }
            }
            Ok(Name { id, files })
        }

        async fn remove(&mut self, id: u32, path: SftpString) -> StdResult<Status, Code> {
            self.0.lock().unwrap().files.remove(&path.to_string());
            Ok(ok(id))
        }

        async fn rename(
            &mut self,
            id: u32,
            from: SftpString,
            to: SftpString,
        ) -> StdResult<Status, Code> {
            let mut store = self.0.lock().unwrap();
            if store.files.contains_key(&to.to_string()) {
                return Err(Code::Failure);
            }
            let data = store
                .files
                .remove(&from.to_string())
                .ok_or(Code::NoSuchFile)?;
            store.files.insert(to.to_string(), data);
            Ok(ok(id))
        }

        async fn extended(
            &mut self,
            id: u32,
            request: String,
            data: Vec<u8>,
        ) -> StdResult<Packet, Code> {
            assert_eq!(request, POSIX_RENAME);
            let cmd: PosixRenameExtension = russh_sftp::de::from_bytes(&mut data.into()).unwrap();
            let mut store = self.0.lock().unwrap();
            let bytes = store
                .files
                .remove(&cmd.oldpath.to_string())
                .ok_or(Code::NoSuchFile)?;
            store.files.insert(cmd.newpath.to_string(), bytes);
            Ok(ok(id).into())
        }
    }

    fn route(port: u16) -> SavedSshRoute {
        SavedSshRoute {
            target: Connection {
                host: "127.0.0.1".into(),
                username: "test".into(),
                password: "mock".into(),
                port: port.into(),
                protocol: "ssh".into(),
                auth_type: "password".into(),
                ..Default::default()
            },
            hops: vec![],
            keepalive: 0,
            port_forwards: vec![],
        }
    }

    pub(crate) async fn rollback_fixture(known: &Path, original: &str) -> SavedSshRoute {
        let (port, _) = serve(known, |store| {
            store.dirs.insert("/srv".into());
            store.files.insert("/srv/app.conf".into(), original.as_bytes().to_vec());
            store.files.insert("/srv/app.conf.bak".into(), b"earlier backup".to_vec());
        }).await;
        route(port)
    }

    async fn serve(known: &Path, seed: impl FnOnce(&mut Store)) -> (u16, Disk) {
        let key = PrivateKey::from(Ed25519Keypair::from_seed(&rand::random()));
        let public = key.public_key().clone();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let cfg = Arc::new(server::Config {
            keys: vec![key],
            ..Default::default()
        });
        let disk = Disk::default();
        seed(&mut disk.0.lock().unwrap());
        let mut peer = disk.clone();
        tokio::spawn(async move {
            peer.run_on_socket(cfg, &listener).await.unwrap();
        });
        accept_known_host_at(known, "127.0.0.1", port, &public).unwrap();
        (port, disk)
    }

    #[tokio::test]
    async fn read_download_and_list_are_bounded_and_reject_unapproved_paths() {
        let dir = tempfile::tempdir().unwrap();
        let known = dir.path().join("known_hosts");
        let (port, disk) = serve(&known, |store| {
            store.dirs.insert("/".into());
            store.dirs.insert("/srv".into());
            store
                .files
                .insert("/srv/hello.txt".into(), b"hello world\n".to_vec());
            store.files.insert("/srv/data.bin".into(), b"a\0b".to_vec());
            store
                .files
                .insert("/srv/secret.key".into(), b"key".to_vec());
        })
        .await;
        let read = |remote: &'static str, max: usize| {
            let known = known.clone();
            async move { super::read(route(port), &known, remote, max, || true).await }
        };
        let partial = read("/srv/hello.txt", 5).await.unwrap();
        assert_eq!(partial["text"], "hello");
        assert_eq!(partial["truncated"], true);
        assert_eq!(partial["size"], 12);
        let full = read("/srv/hello.txt", 1024).await.unwrap();
        assert_eq!(full["text"], "hello world\n");
        assert_eq!(full["truncated"], false);
        assert_eq!(read("/srv/data.bin", 1024).await, Err(NOT_TEXT));
        assert_eq!(read("/srv/absent", 1024).await, Err("NOT_FOUND"));
        assert_eq!(read("/srv", 1024).await, Err("INVALID_REMOTE_PATH"));
        assert_eq!(read("/srv/secret.key", 1024).await, Err(SENSITIVE));
        assert_eq!(
            read("/linked/hello.txt", 1024).await,
            Err("INVALID_REMOTE_PATH")
        );
        assert_eq!(
            super::list(route(port), &known, "/linked", || true).await,
            Err("INVALID_REMOTE_PATH")
        );
        assert_eq!(
            super::read(route(port), &known, "/srv/hello.txt", 1024, || false).await,
            Err(REVOKED)
        );

        let listed = super::list(route(port), &known, "/srv", || true)
            .await
            .unwrap();
        assert_eq!(listed["total"], 3);
        assert_eq!(listed["truncated"], false);
        let names: Vec<_> = listed["entries"]
            .as_array()
            .unwrap()
            .iter()
            .map(|entry| entry["name"].as_str().unwrap())
            .collect();
        assert_eq!(names, ["data.bin", "hello.txt", "secret.key"]);
        assert_eq!(
            super::list(route(port), &known, "/srv/.ssh", || true).await,
            Err(SENSITIVE)
        );
        assert_eq!(
            super::list(route(port), &known, "/missing", || true).await,
            Err("NOT_FOUND")
        );

        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("saved.txt");
        let save = super::download(
            route(port),
            &known,
            "/srv/hello.txt",
            target.to_str().unwrap(),
            false,
            || true,
        )
        .await
        .unwrap();
        assert_eq!(save["bytes"], 12);
        assert_eq!(std::fs::read(&target).unwrap(), b"hello world\n");
        assert_eq!(
            super::download(
                route(port),
                &known,
                "/srv/hello.txt",
                target.to_str().unwrap(),
                false,
                || true,
            )
            .await,
            Err("DESTINATION_EXISTS")
        );
        assert_eq!(
            super::download(
                route(port),
                &known,
                "/srv/hello.txt",
                target.to_str().unwrap(),
                true,
                || true,
            )
            .await
            .unwrap()["bytes"],
            12
        );
        assert!(disk.0.lock().unwrap().files.contains_key("/srv/hello.txt"));
    }

    #[tokio::test]
    async fn write_creates_new_files_and_replaces_only_when_allowed() {
        let dir = tempfile::tempdir().unwrap();
        let known = dir.path().join("known_hosts");
        let (port, disk) = serve(&known, |store| {
            store.dirs.insert("/".into());
            store.dirs.insert("/srv".into());
        })
        .await;
        let write = |content: &'static str, overwrite: bool| {
            let known = known.clone();
            async move {
                super::write(
                    route(port),
                    &known,
                    "/srv/app.conf",
                    content,
                    overwrite,
                    || true,
                )
                .await
            }
        };
        let created = write("first\n", false).await.unwrap();
        assert_eq!(created["bytes"], 6);
        assert_eq!(
            disk.0
                .lock()
                .unwrap()
                .files
                .get("/srv/app.conf")
                .map(Vec::as_slice),
            Some(b"first\n".as_slice())
        );
        assert_eq!(write("second\n", false).await, Err("DESTINATION_EXISTS"));
        assert_eq!(
            disk.0
                .lock()
                .unwrap()
                .files
                .get("/srv/app.conf")
                .map(Vec::as_slice),
            Some(b"first\n".as_slice())
        );
        assert_eq!(write("second\n", true).await.unwrap()["bytes"], 7);
        assert_eq!(
            disk.0
                .lock()
                .unwrap()
                .files
                .get("/srv/app.conf")
                .map(Vec::as_slice),
            Some(b"second\n".as_slice())
        );
        assert!(write("x", true).await.is_ok());
    }

    #[tokio::test]
    async fn reviewed_switch_session_rechecks_exact_content_and_preserves_full_backup() {
        const PATH: &str = "/srv/app.conf";
        let directory = tempfile::tempdir().unwrap();
        let known = directory.path().join("known_hosts");
        let original = "token=unredacted\n".repeat(18_000);
        let (port, disk) = serve(&known, |store| {
            store.dirs.insert("/srv".into());
            store
                .files
                .insert(PATH.into(), original.as_bytes().to_vec());
            store.files.insert(format!("{PATH}.bak"), b"prior".to_vec());
        })
        .await;
        let plan = SwitchPlan::new(kun_proto::SwitchStrategy::Sudo, "deploy");
        let channel = FileChannel::open(&route(port), &known, Some((&plan, None)))
            .await
            .unwrap();
        assert!(channel.inspect("/srv/missing").await.unwrap().is_none());
        assert_eq!(
            channel.inspect("/linked/app.conf").await,
            Err("INVALID_REMOTE_PATH")
        );
        assert_eq!(channel.inspect("/srv/.env").await, Err(SENSITIVE));
        assert_eq!(
            channel.read(PATH, 16, || true).await.unwrap()["truncated"],
            true
        );
        assert_eq!(channel.list("/srv", || true).await.unwrap()["total"], 2);
        let (reviewed, old) = channel.inspect(PATH).await.unwrap().unwrap();
        assert_eq!(old, original);
        // The server reports identical size, mtime and permissions after this edit.
        disk.0.lock().unwrap().files.get_mut(PATH).unwrap()[0] = b'!';
        let publish =
            |allowed| channel.write_reviewed(PATH, "new", Some(&reviewed), move || allowed);
        assert_eq!(publish(true).await, Err("DESTINATION_CHANGED"));
        assert_eq!(publish(false).await, Err(REVOKED));
        assert_eq!(disk.0.lock().unwrap().files.len(), 2);
        disk.0.lock().unwrap().files.get_mut(PATH).unwrap()[0] = b't';
        let backup = publish(true).await.unwrap().unwrap();
        let store = disk.0.lock().unwrap();
        assert_eq!(store.files[PATH], b"new");
        assert_eq!(store.files["/srv/app.conf.bak"], b"prior");
        assert_eq!(store.files[&backup], original.as_bytes());
        assert_eq!(store.files.len(), 3);
    }

    #[tokio::test]
    async fn reviewed_create_fails_if_destination_appears_and_skips_backup_when_absent() {
        let directory = tempfile::tempdir().unwrap();
        let known = directory.path().join("known_hosts");
        let (port, disk) = serve(&known, |store| {
            store.dirs.insert("/srv".into());
        })
        .await;
        let channel = FileChannel::open(&route(port), &known, None).await.unwrap();
        let create = || channel.write_reviewed("/srv/file", "new", None, || true);
        assert_eq!(create().await, Ok(None));
        assert_eq!(create().await, Err("DESTINATION_CHANGED"));
        assert_eq!(disk.0.lock().unwrap().files.len(), 1);
    }

    #[test]
    fn text_limits_never_split_utf8_and_preserve_original_text() {
        let text = "a测界\n\t🙂🙂";
        for max_bytes in 1..=text.len() {
            let end = text.len().min(max_bytes + 4);
            let (value, truncated) =
                bounded_text(&text.as_bytes()[..end], max_bytes, text.len() as u64).unwrap();
            assert_eq!(value, &text[..text.floor_char_boundary(max_bytes)]);
            assert_eq!(truncated, max_bytes < text.len());
        }
        assert_eq!(bounded_text(b"bad\xff", 7, 4), Err(NOT_TEXT));
        assert_eq!(bounded_text(b"bad\xe4", 2, 4), Err(NOT_TEXT));
    }

    #[test]
    fn local_staging_only_publishes_on_approved_commit() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("report.bin");
        let prepare = || {
            Download::new(&target, true)
                .unwrap()
                .stage(b"first")
                .unwrap()
        };
        let staged = prepare();
        assert!(!target.exists());
        std::fs::write(&target, b"other").unwrap();
        assert_eq!(staged.commit(|| true), Err("DESTINATION_EXISTS"));
        assert_eq!(std::fs::read(&target).unwrap(), b"other");
        let staged = prepare();
        assert_eq!(staged.commit(|| false), Err(REVOKED));
        assert_eq!(std::fs::read(&target).unwrap(), b"other");
        let staged = prepare();
        std::fs::write(&target, b"modified").unwrap();
        assert_eq!(staged.commit(|| true), Err("DESTINATION_CHANGED"));
        assert_eq!(std::fs::read(&target).unwrap(), b"modified");
        drop(prepare());
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[cfg(unix)]
    #[test]
    fn local_staging_is_private_and_preserves_existing_permissions() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("download.bin");
        let mode = |file: &Path| file.metadata().unwrap().permissions().mode() & 0o777;
        let prepare = || {
            Download::new(&target, true)
                .unwrap()
                .stage(b"data")
                .unwrap()
        };
        let staged = prepare();
        let part = std::fs::read_dir(dir.path())
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        assert_eq!(mode(&part), 0o600);
        staged.commit(|| true).unwrap();
        assert_eq!(mode(&target), 0o600);
        std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o640)).unwrap();
        prepare().commit(|| true).unwrap();
        assert_eq!(mode(&target), 0o640);
        let alias = dir.path().join("alias");
        symlink(dir.path(), &alias).unwrap();
        assert!(matches!(
            Download::new(&alias.join("download.bin"), true),
            Err("INVALID_LOCAL_PATH")
        ));
        let original = dir.path().join("sub");
        std::fs::create_dir(&original).unwrap();
        let staged = Download::new(&original.join("replaced.bin"), true)
            .unwrap()
            .stage(b"data")
            .unwrap();
        let previous = dir.path().join("old");
        std::fs::rename(&original, &previous).unwrap();
        symlink(dir.path(), &original).unwrap();
        assert_eq!(staged.commit(|| true), Err("INVALID_LOCAL_PATH"));
        assert!(!dir.path().join("replaced.bin").exists());
        assert_eq!(std::fs::read_dir(previous).unwrap().count(), 0);
    }

    #[tokio::test]
    async fn download_streams_multiple_chunks_and_revocation_aborts_commit() {
        let dir = tempfile::tempdir().unwrap();
        let known = dir.path().join("known_hosts");
        let target = dir.path().join("received");
        let remote = "/srv/artifact";
        let contents = vec![42u8; 1024 * 1024 + 128];
        let (port, _disk) = serve(&known, |store| {
            store.files.insert(remote.into(), contents.clone());
        })
        .await;
        let save = || {
            super::download(
                route(port),
                &known,
                remote,
                target.to_str().unwrap(),
                true,
                || true,
            )
        };
        let result = save().await.unwrap();
        assert_eq!(result["bytes"], contents.len());
        assert_eq!(std::fs::read(&target).unwrap(), contents);
        std::fs::write(&target, b"untouched").unwrap();
        let checks = std::cell::Cell::new(0usize);
        let revoked = super::download(
            route(port),
            &known,
            remote,
            target.to_str().unwrap(),
            true,
            || {
                checks.set(checks.get() + 1);
                checks.get() < 5
            },
        )
        .await;
        assert_eq!(revoked, Err(REVOKED));
        assert_eq!(std::fs::read(&target).unwrap(), b"untouched");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 2);
    }

    #[test]
    fn local_writes_never_follow_symlinks_or_replace_without_permission() {
        let write_local = |path: &Path, bytes: &[u8], overwrite| {
            Download::new(path, overwrite)?
                .stage(bytes)?
                .commit(|| true)
        };
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("saved.bin");
        write_local(&target, b"one", false).unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), b"one");
        assert_eq!(
            write_local(&target, b"two", false),
            Err("DESTINATION_EXISTS")
        );
        assert_eq!(std::fs::read(&target).unwrap(), b"one");
        write_local(&target, b"two", true).unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), b"two");
        let missing_parent = dir.path().join("absent/file");
        assert_eq!(
            write_local(&missing_parent, b"x", false),
            Err("INVALID_LOCAL_PATH")
        );
        let nested = dir.path().join("nested");
        std::fs::create_dir(&nested).unwrap();
        assert_eq!(write_local(&nested, b"x", true), Err("INVALID_LOCAL_PATH"));
        #[cfg(unix)]
        {
            let link = dir.path().join("link");
            let other = dir.path().join("other");
            std::fs::write(&other, b"keep").unwrap();
            std::os::unix::fs::symlink(&other, &link).unwrap();
            assert_eq!(write_local(&link, b"x", true), Err("INVALID_LOCAL_PATH"));
            assert_eq!(std::fs::read(&other).unwrap(), b"keep");
        }
    }

    async fn next_confirm(
        events: &async_channel::Receiver<crate::mcp::Event>,
    ) -> crate::mcp::Approval {
        loop {
            match events.recv().await {
                Ok(crate::mcp::Event::Confirm(approval)) => return approval,
                Ok(_) => continue,
                Err(_) => panic!("missing approval"),
            }
        }
    }

    #[tokio::test]
    async fn ipc_file_tools_confirm_mutations_and_reject_sensitive_paths() {
        use crate::mcp::{ApprovalKind, Call, Event, Service, request};
        use crate::{ConfigStore, ConnectionChange};
        use std::sync::atomic::AtomicBool;

        let dir = tempfile::tempdir().unwrap();
        let known = dir.path().join("known_hosts");
        let (port, disk) = serve(&known, |store| {
            store.dirs.insert("/".into());
            store.dirs.insert("/srv".into());
            store
                .files
                .insert("/srv/app.conf".into(), b"hello\n".to_vec());
            store
                .files
                .insert("/srv/secret.key".into(), b"key".to_vec());
        })
        .await;
        let store = ConfigStore::at(dir.path().join("config.json"));
        let mut target = route(port).target;
        target.name = "Files".into();
        let profile = store.save_connection(target).unwrap();
        store
            .apply_connection_change(&ConnectionChange::Mcp(vec![profile.id.clone()], true))
            .unwrap();
        store
            .save_preferences(
                &kun_proto::Settings {
                    mcp_enabled: true,
                    mcp_policy: kun_proto::McpPolicy::Strict,
                    ..Default::default()
                },
                &["mcpEnabled", "mcpPolicy"],
            )
            .unwrap();
        let (_service, events) = Service::start(store.clone()).unwrap();
        let call = |method| {
            let store = store.clone();
            tokio::task::spawn_blocking(move || request(&store, method, &AtomicBool::new(false)))
        };
        let list = call(Call::ListServers).await.unwrap().unwrap();
        let id = list["servers"][0]["id"].as_str().unwrap().to_owned();
        let _ = events.recv().await;

        // Listing is read-only and needs no confirmation.
        let listed = call(Call::ListFiles {
            server_id: id.clone(),
            path: "/srv".into(),
        })
        .await
        .unwrap()
        .unwrap();
        assert_eq!(listed["total"], 2);
        assert_eq!(
            call(Call::ListFiles {
                server_id: id.clone(),
                path: "/srv/.ssh".into(),
            })
            .await
            .unwrap(),
            Err("SENSITIVE_REMOTE_PATH".into())
        );
        assert!(
            call(Call::ReadFile {
                server_id: id.clone(),
                remote_path: "/srv/secret.key".into(),
                max_bytes: 1024,
            })
            .await
            .unwrap()
            .is_err()
        );
        assert!(matches!(events.try_recv(), Ok(Event::Record(r)) if r.tool == "list_files"));

        let pending = call(Call::ReadFile {
            server_id: id.clone(),
            remote_path: "/srv/app.conf".into(),
            max_bytes: 1024,
        });
        let approval = next_confirm(&events).await;
        assert!(
            matches!(&approval.kind, ApprovalKind::ReadFile { remote_path, max_bytes: 1024 } if remote_path == "/srv/app.conf")
        );
        approval.respond(true);
        let read = pending.await.unwrap().unwrap();
        assert_eq!(read["text"], "hello\n");

        let pending = call(Call::WriteFile {
            server_id: id.clone(),
            remote_path: "/srv/app.conf".into(),
            content: "next\n".into(),
            overwrite: false,
        });
        let approval = next_confirm(&events).await;
        assert!(matches!(
            &approval.kind,
            ApprovalKind::WriteFile { remote_path, bytes: 5, preview, overwrite:false }
                if remote_path == "/srv/app.conf" && preview == "next\n"
        ));
        approval.respond(false);
        assert_eq!(pending.await.unwrap(), Err("DENIED".into()));
        assert_eq!(
            disk.0
                .lock()
                .unwrap()
                .files
                .get("/srv/app.conf")
                .map(Vec::as_slice),
            Some(b"hello\n".as_slice())
        );

        let pending = call(Call::WriteFile {
            server_id: id.clone(),
            remote_path: "/srv/app.conf".into(),
            content: "next\n".into(),
            overwrite: true,
        });
        let approval = next_confirm(&events).await;
        assert!(matches!(
            &approval.kind,
            ApprovalKind::WriteFile {
                overwrite: true,
                ..
            }
        ));
        approval.respond(true);
        let written = pending.await.unwrap().unwrap();
        assert_eq!(written["bytes"], 5);
        assert_eq!(
            disk.0
                .lock()
                .unwrap()
                .files
                .get("/srv/app.conf")
                .map(Vec::as_slice),
            Some(b"next\n".as_slice())
        );

        let local = dir.path().join("downloaded.conf");
        let pending = call(Call::DownloadFile {
            server_id: id,
            remote_path: "/srv/app.conf".into(),
            local_path: local.to_str().unwrap().into(),
            overwrite: false,
        });
        let approval = next_confirm(&events).await;
        assert!(matches!(&approval.kind, ApprovalKind::Download { .. }));
        approval.respond(true);
        let downloaded = pending.await.unwrap().unwrap();
        assert_eq!(downloaded["bytes"], 5);
        assert_eq!(std::fs::read(&local).unwrap(), b"next\n");
    }

    #[tokio::test]
    async fn standard_transfers_new_files_automatically_and_open_can_replace_them() {
        use crate::mcp::{ApprovalKind, Call, Event, Service, request};
        use crate::{ConfigStore, ConnectionChange};
        use kun_proto::{McpPolicy, Settings};
        use std::sync::atomic::AtomicBool;

        let dir = tempfile::tempdir().unwrap();
        let store = ConfigStore::at(dir.path().join("settings/config.json"));
        let (port, disk) = serve(&store.config_dir().join("known_hosts"), |store| {
            store.dirs.insert("/srv".into());
        })
        .await;
        let mut target = route(port).target;
        target.name = "File server".into();
        let profile = store.save_connection(target).unwrap();
        store
            .apply_connection_change(&ConnectionChange::Mcp(vec![profile.id], true))
            .unwrap();
        store
            .save_preferences(
                &Settings {
                    mcp_enabled: true,
                    ..Default::default()
                },
                &["mcpEnabled"],
            )
            .unwrap();
        // A profile from before presets were introduced should default to Standard.
        assert_eq!(
            store.load_readonly().state.settings.mcp_policy,
            McpPolicy::Standard
        );
        let (service, events) = Service::start(store.clone()).unwrap();
        let call = |method| {
            let config = store.clone();
            tokio::task::spawn_blocking(move || request(&config, method, &AtomicBool::new(false)))
        };
        let no_prompt = async |method| {
            let result = timeout(Duration::from_secs(5), call(method))
                .await
                .expect("expected an automatic file operation")
                .unwrap();
            while let Ok(event) = events.try_recv() {
                assert!(
                    !matches!(event, Event::Confirm(_)),
                    "unexpected file prompt"
                );
            }
            result
        };
        let list = no_prompt(Call::ListServers).await.unwrap();
        let id = list["servers"][0]["id"].as_str().unwrap();
        let write = |content: &str, overwrite| Call::WriteFile {
            server_id: id.into(),
            remote_path: "/srv/report.txt".into(),
            content: content.into(),
            overwrite,
        };
        let local = dir.path().join("local.txt").to_str().unwrap().to_owned();
        let download = |overwrite| Call::DownloadFile {
            server_id: id.into(),
            remote_path: "/srv/report.txt".into(),
            local_path: local.clone(),
            overwrite,
        };
        let upload = |overwrite| Call::UploadFile {
            server_id: id.into(),
            remote_path: "/srv/upload.txt".into(),
            local_path: local.clone(),
            overwrite,
        };
        no_prompt(write("first", false)).await.unwrap();
        no_prompt(download(false)).await.unwrap();
        assert_eq!(std::fs::read(&local).unwrap(), b"first");
        no_prompt(upload(false)).await.unwrap();
        let read = no_prompt(Call::ReadFile {
            server_id: id.into(),
            remote_path: "/srv/upload.txt".into(),
            max_bytes: 100,
        })
        .await
        .unwrap();
        assert_eq!(read["text"], "first");
        assert_eq!(
            no_prompt(write("must not replace", false)).await,
            Err("DESTINATION_EXISTS".into())
        );

        for method in [write("second", true), download(true), upload(true)] {
            let pending = call(method);
            let review = timeout(Duration::from_secs(5), next_confirm(&events))
                .await
                .unwrap();
            assert!(matches!(
                review.kind,
                ApprovalKind::WriteFile {
                    overwrite: true,
                    ..
                } | ApprovalKind::Download {
                    overwrite: true,
                    ..
                } | ApprovalKind::Upload {
                    overwrite: true,
                    ..
                }
            ));
            review.respond(false);
            assert_eq!(pending.await.unwrap(), Err("DENIED".into()));
        }
        assert_eq!(disk.0.lock().unwrap().files["/srv/report.txt"], b"first");
        store
            .save_preferences(
                &Settings {
                    mcp_policy: McpPolicy::Open,
                    ..Default::default()
                },
                &["mcpPolicy"],
            )
            .unwrap();
        service.refresh_access();
        no_prompt(write("second", true)).await.unwrap();
        no_prompt(download(true)).await.unwrap();
        no_prompt(upload(true)).await.unwrap();
        assert_eq!(std::fs::read(&local).unwrap(), b"second");
        assert_eq!(disk.0.lock().unwrap().files["/srv/upload.txt"], b"second");
        assert_eq!(
            no_prompt(write("third", false)).await,
            Err("DESTINATION_EXISTS".into())
        );
        assert_eq!(
            no_prompt(Call::ReadFile {
                server_id: id.into(),
                remote_path: "/srv/private.key".into(),
                max_bytes: 100
            })
            .await,
            Err("SENSITIVE_REMOTE_PATH".into())
        );
    }
}
