use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use async_channel::Receiver;
use kun_proto::{Connection, ConnectionTestResult, SessionInfo};
use kun_terminal::{LocalPty, PtyError, PtyEvent, TerminalTransport};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use uuid::Uuid;

use crate::jump::JumpConnectStage;
use crate::known_hosts::default_known_hosts_path;
use crate::sftp::{SftpConnection, TransferConflict};
use crate::ssh;

pub type HopProgressCallback = Arc<dyn Fn(JumpConnectStage) + Send + Sync>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum HostKeyConflictKind {
    Unknown,
    Mismatch,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostKeyConflict {
    pub kind: HostKeyConflictKind,
    pub host: String,
    pub port: u16,
    pub key_type: String,
    pub fingerprint: String,
    pub message: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub node_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hop_index: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total_hops: Option<usize>,
}

#[derive(Debug, Error)]
pub enum CoreError {
    #[error("session not found: {0}")]
    NotFound(String),
    #[error("{0}")]
    Validation(String),
    #[error("authentication failed: {0}")]
    Auth(String),
    #[error("{}", .0.message)]
    HostKeyConflict(HostKeyConflict),
    #[error("{0}")]
    Ssh(String),
    #[error("{0}")]
    File(String),
    #[error("传输已取消")]
    TransferCancelled,
    #[error("目标「{}」已存在", .0.destination)]
    TransferConflict(TransferConflict),
    #[error("pty error: {0}")]
    Pty(#[from] PtyError),
    #[error("internal error: {0}")]
    Internal(String),
}

/// Boundary trait isolating UI session orchestration from daemon/in-process transport.
pub trait SessionBackend: Send + Sync {
    fn create_local_session(
        &self,
        cols: u16,
        rows: u16,
    ) -> Result<(SessionInfo, Arc<dyn TerminalTransport>, Receiver<PtyEvent>), CoreError>;
    fn create_local_session_with(
        &self,
        cols: u16,
        rows: u16,
        _shell: Option<&str>,
        _cwd: Option<&str>,
    ) -> Result<(SessionInfo, Arc<dyn TerminalTransport>, Receiver<PtyEvent>), CoreError> {
        self.create_local_session(cols, rows)
    }
    fn create_ssh_session(
        &self,
        conn: &Connection,
        keepalive_secs: i32,
        cols: u16,
        rows: u16,
    ) -> Result<(SessionInfo, Arc<dyn TerminalTransport>, Receiver<PtyEvent>), CoreError> {
        self.create_ssh_session_with_hops(conn, &[], keepalive_secs, cols, rows, None)
    }
    fn create_ssh_session_with_hops(
        &self,
        conn: &Connection,
        hops: &[Connection],
        keepalive_secs: i32,
        cols: u16,
        rows: u16,
        on_progress: Option<HopProgressCallback>,
    ) -> Result<(SessionInfo, Arc<dyn TerminalTransport>, Receiver<PtyEvent>), CoreError>;
    fn test_connection(&self, conn: &Connection) -> Result<ConnectionTestResult, CoreError> {
        self.test_connection_with_hops(conn, &[])
    }
    fn test_connection_with_hops(
        &self,
        conn: &Connection,
        hops: &[Connection],
    ) -> Result<ConnectionTestResult, CoreError>;
    fn accept_known_host(&self, conn: &Connection, fingerprint: &str) -> Result<(), CoreError> {
        self.accept_known_host_with_hops(conn, &[], None, fingerprint)
    }
    fn accept_known_host_with_hops(
        &self,
        conn: &Connection,
        hops: &[Connection],
        hop_index: Option<usize>,
        fingerprint: &str,
    ) -> Result<(), CoreError>;
    fn open_sftp(
        &self,
        conn: &Connection,
        keepalive_secs: i32,
    ) -> Result<SftpConnection, CoreError> {
        self.open_sftp_with_hops(conn, &[], keepalive_secs)
    }
    fn open_sftp_with_hops(
        &self,
        conn: &Connection,
        hops: &[Connection],
        keepalive_secs: i32,
    ) -> Result<SftpConnection, CoreError>;
    fn write_terminal(&self, session_id: &str, data: &[u8]) -> Result<(), CoreError>;
    fn resize_terminal(&self, session_id: &str, cols: u16, rows: u16) -> Result<(), CoreError>;
    fn close_session(&self, session_id: &str) -> Result<(), CoreError>;
    fn close_by_connection_id(&self, connection_id: &str) -> usize;
    fn connected_connection_ids(&self) -> Vec<String>;
    fn list_sessions(&self) -> Vec<SessionInfo>;
    fn round_trip_ms(&self, _session_id: &str) -> Option<u32> {
        None
    }

    fn attach_terminal(&self, session_id: &str) -> Result<AttachedTerminal, CoreError> {
        Err(CoreError::NotFound(session_id.to_owned()))
    }

    fn is_daemon(&self) -> bool {
        false
    }
}

pub type AttachedTerminal = (SessionInfo, Arc<dyn TerminalTransport>, Receiver<PtyEvent>);

struct SessionRecord {
    info: SessionInfo,
    transport: Option<Arc<dyn TerminalTransport>>,
    pending_size: Option<(u16, u16)>,
}

/// M1–M3 in-process session backend. M3+ swaps in a hybrid-frame IPC client to `kun-core` daemon.
pub struct InProcessBackend {
    sessions: Mutex<HashMap<String, SessionRecord>>,
    known_hosts_path: PathBuf,
}

impl Default for InProcessBackend {
    fn default() -> Self {
        Self {
            sessions: Mutex::new(HashMap::new()),
            known_hosts_path: default_known_hosts_path(),
        }
    }
}

impl InProcessBackend {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_known_hosts_path(path: impl Into<PathBuf>) -> Self {
        Self {
            sessions: Mutex::new(HashMap::new()),
            known_hosts_path: path.into(),
        }
    }

    pub fn record_pending_resize(&self, session_id: &str, cols: u16, rows: u16) {
        if let Ok(mut guard) = self.sessions.lock()
            && let Some(rec) = guard.get_mut(session_id)
        {
            rec.pending_size = Some((cols.max(2), rows.max(1)));
        }
    }
}

impl SessionBackend for InProcessBackend {
    fn round_trip_ms(&self, session_id: &str) -> Option<u32> {
        // Never hold the session registry lock while waiting for the peer.
        let transport = self
            .sessions
            .lock()
            .ok()?
            .get(session_id)?
            .transport
            .clone()?;
        transport.round_trip_ms()
    }

    fn create_local_session(
        &self,
        cols: u16,
        rows: u16,
    ) -> Result<(SessionInfo, Arc<dyn TerminalTransport>, Receiver<PtyEvent>), CoreError> {
        self.create_local_session_with(cols, rows, None, None)
    }

    fn create_local_session_with(
        &self,
        cols: u16,
        rows: u16,
        shell: Option<&str>,
        cwd: Option<&str>,
    ) -> Result<(SessionInfo, Arc<dyn TerminalTransport>, Receiver<PtyEvent>), CoreError> {
        let cols = cols.max(2);
        let rows = rows.max(1);
        let (pty, rx) = LocalPty::spawn_with(cols, rows, shell, cwd)?;
        let transport: Arc<dyn TerminalTransport> = Arc::new(pty);

        let id = format!("local-{}", Uuid::new_v4());
        let started_at = format!(
            "{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0)
        );
        let shell_family = shell
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(kun_terminal::shell_family_for)
            .unwrap_or_else(kun_terminal::default_shell_family);
        let info = SessionInfo {
            id: id.clone(),
            ssh_port: 0,
            connection_id: String::new(),
            name: "Local Terminal".to_string(),
            host: "localhost".to_string(),
            username: std::env::var("USER")
                .or_else(|_| std::env::var("USERNAME"))
                .unwrap_or_else(|_| "local".to_string()),
            protocol: "local".to_string(),
            os_type: std::env::consts::OS.to_string(),
            mode: "local".to_string(),
            started_at,
            remote_home: String::new(),
            shell: shell_family.to_string(),
        };

        let mut guard = self
            .sessions
            .lock()
            .map_err(|_| CoreError::Internal("session map poisoned".to_string()))?;
        guard.insert(
            id,
            SessionRecord {
                info: info.clone(),
                transport: Some(Arc::clone(&transport)),
                pending_size: None,
            },
        );
        Ok((info, transport, rx))
    }

    fn create_ssh_session_with_hops(
        &self,
        conn: &Connection,
        hops: &[Connection],
        keepalive_secs: i32,
        cols: u16,
        rows: u16,
        on_progress: Option<HopProgressCallback>,
    ) -> Result<(SessionInfo, Arc<dyn TerminalTransport>, Receiver<PtyEvent>), CoreError> {
        let (info, transport, rx) = ssh::connect_ssh_session_with_hops(
            conn,
            hops,
            keepalive_secs,
            cols,
            rows,
            &self.known_hosts_path,
            on_progress,
        )?;
        let mut guard = self
            .sessions
            .lock()
            .map_err(|_| CoreError::Internal("session map poisoned".to_string()))?;
        guard.insert(
            info.id.clone(),
            SessionRecord {
                info: info.clone(),
                transport: Some(Arc::clone(&transport)),
                pending_size: None,
            },
        );
        Ok((info, transport, rx))
    }

    fn test_connection_with_hops(
        &self,
        conn: &Connection,
        hops: &[Connection],
    ) -> Result<ConnectionTestResult, CoreError> {
        ssh::test_ssh_connection_with_hops(conn, hops, &self.known_hosts_path)
    }

    fn accept_known_host_with_hops(
        &self,
        conn: &Connection,
        hops: &[Connection],
        hop_index: Option<usize>,
        fingerprint: &str,
    ) -> Result<(), CoreError> {
        ssh::accept_known_host_with_hops(conn, hops, hop_index, fingerprint, &self.known_hosts_path)
    }

    fn open_sftp_with_hops(
        &self,
        conn: &Connection,
        hops: &[Connection],
        keepalive_secs: i32,
    ) -> Result<SftpConnection, CoreError> {
        SftpConnection::connect_with_hops(conn, hops, keepalive_secs, &self.known_hosts_path)
    }

    fn write_terminal(&self, session_id: &str, data: &[u8]) -> Result<(), CoreError> {
        let transport = {
            let guard = self
                .sessions
                .lock()
                .map_err(|_| CoreError::Internal("session map poisoned".to_string()))?;
            let rec = guard
                .get(session_id)
                .ok_or_else(|| CoreError::NotFound(session_id.to_string()))?;
            rec.transport.clone()
        };

        if let Some(transport) = transport {
            transport.write(data)?;
        }
        Ok(())
    }

    fn resize_terminal(&self, session_id: &str, cols: u16, rows: u16) -> Result<(), CoreError> {
        let transport = {
            let mut guard = self
                .sessions
                .lock()
                .map_err(|_| CoreError::Internal("session map poisoned".to_string()))?;
            let rec = guard
                .get_mut(session_id)
                .ok_or_else(|| CoreError::NotFound(session_id.to_string()))?;
            if rec.transport.is_none() {
                rec.pending_size = Some((cols.max(2), rows.max(1)));
                return Ok(());
            }
            rec.transport.clone()
        };

        if let Some(transport) = transport {
            transport.resize(cols, rows)?;
        }
        Ok(())
    }

    fn close_session(&self, session_id: &str) -> Result<(), CoreError> {
        let removed = {
            let mut guard = self
                .sessions
                .lock()
                .map_err(|_| CoreError::Internal("session map poisoned".to_string()))?;
            guard.remove(session_id)
        };
        if let Some(rec) = removed {
            if let Some(transport) = rec.transport {
                transport.close();
            }
            Ok(())
        } else {
            Err(CoreError::NotFound(session_id.to_string()))
        }
    }

    fn close_by_connection_id(&self, connection_id: &str) -> usize {
        if connection_id.trim().is_empty() {
            return 0;
        }
        let removed: Vec<SessionRecord> = {
            let Ok(mut guard) = self.sessions.lock() else {
                return 0;
            };
            let ids: Vec<String> = guard
                .iter()
                .filter(|(_, rec)| rec.info.connection_id == connection_id)
                .map(|(id, _)| id.clone())
                .collect();
            ids.into_iter().filter_map(|id| guard.remove(&id)).collect()
        };
        let count = removed.len();
        for rec in removed {
            if let Some(transport) = rec.transport {
                transport.close();
            }
        }
        count
    }

    fn connected_connection_ids(&self) -> Vec<String> {
        let Ok(guard) = self.sessions.lock() else {
            return Vec::new();
        };
        let mut set = HashSet::new();
        for rec in guard.values() {
            if !rec.info.connection_id.is_empty() {
                set.insert(rec.info.connection_id.clone());
            }
        }
        set.into_iter().collect()
    }

    fn list_sessions(&self) -> Vec<SessionInfo> {
        self.sessions
            .lock()
            .map(|guard| guard.values().map(|r| r.info.clone()).collect())
            .unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn creates_writes_resizes_and_closes_local_session() {
        let backend = InProcessBackend::new();
        let (info, _transport, rx) = backend.create_local_session(80, 24).unwrap();
        assert_eq!(info.mode, "local");
        assert_eq!(backend.list_sessions().len(), 1);

        backend.resize_terminal(&info.id, 100, 30).unwrap();
        backend
            .write_terminal(&info.id, b"echo core_ok; exit\n")
            .unwrap();

        let mut buf = Vec::new();
        while let Ok(ev) = rx.recv_blocking() {
            match ev {
                PtyEvent::Replay(_) => panic!("in-process sessions have no daemon history"),
                PtyEvent::Data(bytes) => buf.extend_from_slice(&bytes),
                PtyEvent::Exit(_) => break,
            }
        }
        let text = String::from_utf8_lossy(&buf);
        assert!(text.contains("core_ok"), "output was: {text:?}");

        backend.close_session(&info.id).unwrap();
        assert!(backend.list_sessions().is_empty());
    }
}
