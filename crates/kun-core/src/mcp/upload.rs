//! One approved local file, one fresh SFTP channel. Never expose raw I/O errors,
//! file contents or remote handle names to the bridge.
pub(super) mod local;
mod source;
#[cfg(test)]
mod tests;

pub(in crate::mcp) use source::{validate, validate_remote, validate_remote_access};

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use russh::{ChannelMsg, Disconnect};
use russh_sftp::client::{SftpSession, error::Error};
use russh_sftp::protocol::{FileAttributes, OpenFlags, StatusCode};
use serde_json::{Value, json};
use tokio::io::AsyncWriteExt;
use tokio::time::timeout;
use uuid::Uuid;

use crate::config::SavedSshRoute;
use crate::session::CoreError;
use crate::ssh::{
    AuthenticatedSsh, SshForwardHooks, connect_authenticated_with_hops, disconnect_jump_handles,
};

type Result<T> = std::result::Result<T, &'static str>;
const FAILED: &str = "SFTP_FAILED";
const UNKNOWN: &str = "UPLOAD_RESULT_UNKNOWN";
const REVOKED: &str = "NOT_AVAILABLE";
const UNSAFE: &str = "UNSAFE_DESTINATION_PERMISSIONS";

pub(super) async fn execute(
    route: SavedSshRoute,
    known_hosts: &Path,
    local: &str,
    remote: &str,
    overwrite: bool,
    authorized: impl Fn() -> bool,
) -> Result<Value> {
    validate(local, remote)?;
    validate_remote_access(remote)?;
    if !authorized() {
        return Err(REVOKED);
    }
    let mut committing = false;
    timeout(Duration::from_secs(120), async {
        let (bytes, route) = source::snapshot(local, known_hosts, route).await?;
        if !authorized() {
            return Err(REVOKED);
        }
        send(
            route,
            known_hosts,
            &bytes,
            remote,
            overwrite,
            authorized,
            &mut committing,
        )
        .await?;
        Ok(json!({"success": true, "bytes": bytes.len()}))
    })
    .await
    .unwrap_or(Err(if committing { UNKNOWN } else { "TIMEOUT" }))
}

pub(in crate::mcp) async fn send(
    route: SavedSshRoute,
    known_hosts: &Path,
    bytes: &[u8],
    remote: &str,
    overwrite: bool,
    authorized: impl Fn() -> bool,
    committing: &mut bool,
) -> Result<()> {
    validate_remote_access(remote)?;
    let ssh = connect_authenticated_with_hops(
        &route.target,
        &route.hops,
        route.keepalive,
        known_hosts,
        SshForwardHooks::default(),
        None,
    )
    .await
    .map_err(|err| match err {
        CoreError::HostKeyConflict(_) => "HOST_KEY_REQUIRED",
        CoreError::Auth(_) => "AUTH_FAILED",
        _ => "SSH_FAILED",
    })?;
    drop(route);
    let sftp = open_session(&ssh).await?;
    let result = transfer(sftp, bytes, remote, overwrite, authorized, committing).await;
    // Do not turn a successful rename into a timeout during SSH shutdown.
    tokio::spawn(async move {
        let _ = ssh
            .handle
            .disconnect(Disconnect::ByApplication, "done", "en")
            .await;
        disconnect_jump_handles(ssh.jump_handles).await;
    });
    result
}

pub(in crate::mcp) async fn open_session(ssh: &AuthenticatedSsh) -> Result<SftpSession> {
    let mut channel = ssh
        .handle
        .channel_open_session()
        .await
        .map_err(|_| FAILED)?;
    channel
        .request_subsystem(true, "sftp")
        .await
        .map_err(|_| FAILED)?;
    loop {
        match channel.wait().await {
            Some(ChannelMsg::Success) => break,
            Some(ChannelMsg::WindowAdjusted { .. }) => continue,
            _ => return Err(FAILED),
        }
    }
    SftpSession::new(channel.into_stream())
        .await
        .map_err(|_| FAILED)
}

// Keep a snapshot of the original regular file across the upload. SFTP v3
// doesn't offer a compare-and-swap operation, so recheck just before rename.
#[derive(PartialEq)]
struct Destination {
    size: Option<u64>,
    owner: Option<u32>,
    group: Option<u32>,
    mtime: Option<u32>,
    permissions: u32,
}

/// Reject redirection through a symlink anywhere in a remote path. SFTP v3
/// REALPATH resolves the entire path, unlike LSTAT which checks the leaf only.
pub(super) async fn check_resolved_path(session: &SftpSession, path: &str) -> Result<()> {
    let resolved = session.canonicalize(path).await.map_err(|err| match err {
        Error::Status(s) if s.status_code == StatusCode::NoSuchFile => "NOT_FOUND",
        _ => FAILED,
    })?;
    if resolved.as_bytes() != path.as_bytes() {
        return Err("INVALID_REMOTE_PATH");
    }
    Ok(())
}

async fn destination(
    session: &SftpSession,
    parent: &str,
    path: &str,
    overwrite: bool,
) -> Result<Option<Destination>> {
    check_resolved_path(session, parent).await?;
    match session.symlink_metadata(path).await {
        Err(Error::Status(s)) if s.status_code == StatusCode::NoSuchFile => Ok(None),
        Err(_) => Err(FAILED),
        Ok(_) if !overwrite => Err("DESTINATION_EXISTS"),
        Ok(meta) if !meta.is_regular() => Err("INVALID_REMOTE_PATH"),
        Ok(meta) => {
            let permissions = meta.permissions.ok_or(FAILED)?;
            // Do not publish data writable by another account, or transfer
            // group access rights without a verifiable group identity.
            if permissions & 0o022 != 0 || (permissions & 0o070 != 0 && meta.gid.is_none()) {
                return Err(UNSAFE);
            }
            Ok(Some(Destination {
                size: meta.size,
                owner: meta.uid,
                group: meta.gid,
                mtime: meta.mtime,
                permissions,
            }))
        }
    }
}

fn check_staged(
    meta: &FileAttributes,
    original: Option<&Destination>,
    size: u64,
    restored: bool,
) -> Result<()> {
    if !meta.is_regular() || meta.size != Some(size) {
        return Err(FAILED);
    }
    let mode = meta.permissions.ok_or(FAILED)? & 0o7777;
    if let Some(old) = original {
        if old.owner != meta.uid || old.group != meta.gid {
            return Err(UNSAFE);
        }
        if restored {
            return if mode == old.permissions & 0o777 {
                Ok(())
            } else {
                Err(UNSAFE)
            };
        }
    }
    if mode & !0o600 != 0 {
        return Err(FAILED);
    }
    Ok(())
}

// Cancellation drops the IPC request future, including this guard. Attempt to
// remove only the random file whose exclusive creation was acknowledged.
struct Staging {
    session: Arc<SftpSession>,
    path: Option<String>,
}

impl Drop for Staging {
    fn drop(&mut self) {
        if let Some(path) = self.path.take()
            && let Ok(runtime) = tokio::runtime::Handle::try_current()
        {
            let session = self.session.clone();
            runtime.spawn(async move {
                let _ = timeout(Duration::from_secs(2), session.remove_file(path)).await;
            });
        }
    }
}

async fn transfer(
    session: SftpSession,
    bytes: &[u8],
    remote: &str,
    overwrite: bool,
    authorized: impl Fn() -> bool,
    committing: &mut bool,
) -> Result<()> {
    let (directory, _) = remote.rsplit_once('/').ok_or("INVALID_REMOTE_PATH")?;
    let parent = if directory.is_empty() { "/" } else { directory };
    let original = destination(&session, parent, remote, overwrite).await?;
    if !authorized() {
        return Err(REVOKED);
    }
    let path = format!("{directory}/.kunterminal-{}.part", Uuid::new_v4());
    let attrs = |mode| FileAttributes {
        permissions: Some(mode),
        ..Default::default()
    };
    let mut file = session
        .open_with_flags_and_attributes(
            path.as_str(),
            OpenFlags::WRITE | OpenFlags::CREATE | OpenFlags::EXCLUDE,
            attrs(0o600),
        )
        .await
        .map_err(|_| FAILED)?;
    let session = Arc::new(session);
    let mut guard = Staging {
        session: session.clone(),
        path: Some(path.clone()),
    };
    let result = async {
        // Some SFTP servers ignore OPEN attributes. Confirm the staging file is
        // private and empty before sending the first data packet.
        let empty = session
            .symlink_metadata(path.as_str())
            .await
            .map_err(|_| FAILED)?;
        check_staged(&empty, original.as_ref(), 0, false)?;
        for chunk in bytes.chunks(1024 * 1024) {
            if !authorized() {
                return Err(REVOKED);
            }
            file.write_all(chunk).await.map_err(|_| FAILED)?;
        }
        file.flush().await.map_err(|_| FAILED)?;
        // Keep the temporary file private while writes are pending. Only
        // restore the original mode on this handle after rechecking both paths.
        let written = session
            .symlink_metadata(path.as_str())
            .await
            .map_err(|_| FAILED)?;
        check_staged(&written, original.as_ref(), bytes.len() as u64, false)?;
        let recheck = async || {
            if destination(&session, parent, remote, overwrite).await? != original {
                return Err("DESTINATION_CHANGED");
            }
            if !authorized() {
                return Err(REVOKED);
            }
            Ok(())
        };
        if let Some(old) = &original
            && old.permissions & 0o777 != written.permissions.ok_or(FAILED)? & 0o777
        {
            recheck().await?;
            // Preserve ordinary access bits only, never setuid/setgid.
            file.set_metadata(attrs(old.permissions & 0o777))
                .await
                .map_err(|_| FAILED)?;
        }
        file.close().await.map_err(|_| FAILED)?;
        let staged = session
            .symlink_metadata(path.as_str())
            .await
            .map_err(|_| FAILED)?;
        check_staged(&staged, original.as_ref(), bytes.len() as u64, true)?;
        recheck().await?;
        *committing = true;
        let rename = if original.is_some() {
            session.posix_rename(path.as_str(), remote).await
        } else {
            // SFTP v3 RENAME must fail if the destination appeared meanwhile.
            session.rename(path.as_str(), remote).await.map(|()| true)
        };
        match rename {
            Ok(true) => Ok(()),
            Ok(false) => Err("ATOMIC_REPLACE_UNSUPPORTED"),
            Err(Error::Status(_)) => Err(FAILED),
            Err(_) => Err(UNKNOWN),
        }
    }
    .await;
    if result.is_err() {
        let _ = timeout(Duration::from_secs(2), session.remove_file(path)).await;
    }
    guard.path = None;
    result
}
