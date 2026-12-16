pub mod detect;

use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use kun_proto::{Connection, PortForwardRule};
use russh::{Disconnect, client};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{Mutex as AsyncMutex, oneshot, watch};

use crate::known_hosts::default_known_hosts_path;
use crate::session::CoreError;
use crate::ssh::{SshClientHandler, connect_authenticated, ssh_runtime};

pub use detect::{DetectedService, PortOutputDetector};

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum PortForwardStatus {
    #[default]
    Stopped,
    Starting,
    Running,
    Error {
        message: String,
        port_in_use: bool,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PortForwardSnapshot {
    pub rule_id: String,
    pub connection_id: String,
    pub local_host: String,
    pub local_port: u16,
    pub remote_host: String,
    pub remote_port: u16,
    pub status: PortForwardStatus,
    pub elapsed_secs: u64,
    pub bytes_up: u64,
    pub bytes_down: u64,
    pub active_connections: usize,
}

struct ActiveEntry {
    connection_id: String,
    local_host: String,
    local_port: u16,
    remote_host: String,
    remote_port: u16,
    generation: u64,
    status: PortForwardStatus,
    started_at: Option<Instant>,
    bytes_up: Arc<AtomicU64>,
    bytes_down: Arc<AtomicU64>,
    active_connections: Arc<AtomicUsize>,
    shutdown: Option<watch::Sender<bool>>,
    done: Option<oneshot::Receiver<()>>,
}

struct ActiveConnGuard(Arc<AtomicUsize>);

impl Drop for ActiveConnGuard {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Relaxed);
    }
}

pub struct PortForwardManager {
    known_hosts_path: PathBuf,
    next_generation: AtomicU64,
    entries: Arc<Mutex<HashMap<String, ActiveEntry>>>,
    ssh_pool: Arc<AsyncMutex<HashMap<String, Arc<client::Handle<SshClientHandler>>>>>,
}

impl Default for PortForwardManager {
    fn default() -> Self {
        Self::new()
    }
}

impl PortForwardManager {
    pub fn new() -> Self {
        Self::with_known_hosts_path(default_known_hosts_path())
    }

    pub fn with_known_hosts_path(known_hosts_path: impl Into<PathBuf>) -> Self {
        Self {
            known_hosts_path: known_hosts_path.into(),
            next_generation: AtomicU64::new(1),
            entries: Arc::new(Mutex::new(HashMap::new())),
            ssh_pool: Arc::new(AsyncMutex::new(HashMap::new())),
        }
    }

    pub fn start(
        &self,
        rule: &PortForwardRule,
        conn: &Connection,
        keepalive_secs: i32,
    ) -> Result<(), CoreError> {
        let rule_id = rule.id.trim().to_owned();
        if rule_id.is_empty() {
            return Err(CoreError::Validation("缺少端口转发规则 ID".into()));
        }
        if rule.local_port == 0 {
            return Err(CoreError::Validation("请输入 1–65535 之间的本地端口".into()));
        }
        if rule.remote_port == 0 {
            return Err(CoreError::Validation("请输入 1–65535 之间的远端端口".into()));
        }
        let remote_host = rule.remote_host.trim().to_owned();
        if remote_host.is_empty() {
            return Err(CoreError::Validation("远端主机地址不能为空".into()));
        }
        let local_host = {
            let trimmed = rule.local_host.trim();
            if trimmed.is_empty() {
                "127.0.0.1".to_owned()
            } else {
                trimmed.to_owned()
            }
        };
        let local_port = rule.local_port;
        let remote_port = rule.remote_port;
        let connection_id = if !rule.connection_id.trim().is_empty() {
            rule.connection_id.trim().to_owned()
        } else {
            conn.id.trim().to_owned()
        };

        // Ensure any previous listener for the same rule drops before rebinding.
        self.stop_inner(&rule_id, false);

        let generation = self.next_generation.fetch_add(1, Ordering::Relaxed);
        let bytes_up = Arc::new(AtomicU64::new(0));
        let bytes_down = Arc::new(AtomicU64::new(0));
        let active_connections = Arc::new(AtomicUsize::new(0));

        {
            let mut entries = self
                .entries
                .lock()
                .map_err(|_| CoreError::Internal("端口转发状态锁不可用".into()))?;
            entries.insert(
                rule_id.clone(),
                ActiveEntry {
                    connection_id: connection_id.clone(),
                    local_host: local_host.clone(),
                    local_port,
                    remote_host: remote_host.clone(),
                    remote_port,
                    generation,
                    status: PortForwardStatus::Starting,
                    started_at: None,
                    bytes_up: Arc::clone(&bytes_up),
                    bytes_down: Arc::clone(&bytes_down),
                    active_connections: Arc::clone(&active_connections),
                    shutdown: None,
                    done: None,
                },
            );
        }

        let rt = match ssh_runtime() {
            Ok(rt) => rt,
            Err(err) => {
                self.record_error(&rule_id, generation, err.to_string(), false);
                return Err(err);
            }
        };

        let setup_result: Result<(TcpListener, Arc<client::Handle<SshClientHandler>>), (CoreError, bool)> =
            rt.block_on(async {
                let listener = TcpListener::bind((local_host.as_str(), local_port))
                    .await
                    .map_err(|err| {
                        let in_use = err.kind() == io::ErrorKind::AddrInUse;
                        let core_err = if in_use {
                            CoreError::Validation(format!("本地端口 {local_port} 被占用"))
                        } else {
                            CoreError::Internal(format!(
                                "监听本地端口 {local_host}:{local_port} 失败：{err}"
                            ))
                        };
                        (core_err, in_use)
                    })?;

                let handle = self
                    .acquire_ssh_handle(conn, &connection_id, keepalive_secs)
                    .await
                    .map_err(|err| (err, false))?;
                Ok((listener, handle))
            });

        let (listener, handle) = match setup_result {
            Ok(pair) => pair,
            Err((err, port_in_use)) => {
                self.record_error(&rule_id, generation, err.to_string(), port_in_use);
                return Err(err);
            }
        };

        let (shutdown_tx, mut shutdown_rx) = watch::channel(false);
        let (done_tx, done_rx) = oneshot::channel();

        let should_run = {
            let mut entries = self
                .entries
                .lock()
                .map_err(|_| CoreError::Internal("端口转发状态锁不可用".into()))?;
            match entries.get_mut(&rule_id) {
                Some(entry) if entry.generation == generation => {
                    entry.status = PortForwardStatus::Running;
                    entry.started_at = Some(Instant::now());
                    entry.shutdown = Some(shutdown_tx);
                    entry.done = Some(done_rx);
                    true
                }
                _ => false,
            }
        };

        if !should_run {
            drop(listener);
            let _ = done_tx.send(());
            return Ok(());
        }

        let entries_ref = Arc::clone(&self.entries);
        let pool_ref = Arc::clone(&self.ssh_pool);
        rt.spawn(async move {
            let mut unexpected_error: Option<String> = None;
            loop {
                if *shutdown_rx.borrow() {
                    break;
                }
                tokio::select! {
                    _ = shutdown_rx.changed() => {
                        break;
                    }
                    accepted = listener.accept() => {
                        match accepted {
                            Ok((local_stream, peer_addr)) => {
                                let _ = local_stream.set_nodelay(true);
                                if handle.is_closed() {
                                    unexpected_error = Some("SSH 连接已断开".into());
                                    break;
                                }
                                let handle_clone = Arc::clone(&handle);
                                let remote_host_clone = remote_host.clone();
                                let bytes_up_clone = Arc::clone(&bytes_up);
                                let bytes_down_clone = Arc::clone(&bytes_down);
                                let active_clone = Arc::clone(&active_connections);
                                let mut conn_shutdown = shutdown_rx.clone();
                                let peer_ip = peer_addr.ip().to_string();
                                let peer_port = peer_addr.port();

                                tokio::spawn(async move {
                                    active_clone.fetch_add(1, Ordering::Relaxed);
                                    let _guard = ActiveConnGuard(active_clone);
                                    let channel = match handle_clone
                                        .channel_open_direct_tcpip(
                                            remote_host_clone,
                                            u32::from(remote_port),
                                            peer_ip,
                                            u32::from(peer_port),
                                        )
                                        .await
                                    {
                                        Ok(channel) => channel,
                                        Err(_) => return,
                                    };
                                    let _ = bridge_streams(
                                        local_stream,
                                        channel.into_stream(),
                                        bytes_up_clone,
                                        bytes_down_clone,
                                        &mut conn_shutdown,
                                    )
                                    .await;
                                });
                            }
                            Err(_) => {
                                unexpected_error = Some("本地监听套接字已关闭".into());
                                break;
                            }
                        }
                    }
                }
            }

            drop(listener);
            if let Some(message) = unexpected_error {
                if let Ok(mut guard) = entries_ref.lock()
                    && let Some(entry) = guard.get_mut(&rule_id)
                    && entry.generation == generation
                {
                    entry.status = PortForwardStatus::Error {
                        message,
                        port_in_use: false,
                    };
                    entry.started_at = None;
                    entry.shutdown = None;
                }
                if handle.is_closed() {
                    let mut pool = pool_ref.lock().await;
                    if let Some(current) = pool.get(&connection_id)
                        && Arc::ptr_eq(current, &handle)
                    {
                        pool.remove(&connection_id);
                    }
                }
            }
            let _ = done_tx.send(());
        });

        Ok(())
    }

    pub fn stop(&self, rule_id: &str) {
        self.stop_inner(rule_id, true);
    }

    pub fn stop_for_connection(&self, connection_id: &str) {
        let rule_ids: Vec<String> = {
            let Ok(entries) = self.entries.lock() else {
                return;
            };
            entries
                .iter()
                .filter(|(_, entry)| entry.connection_id == connection_id)
                .map(|(id, _)| id.clone())
                .collect()
        };
        for id in rule_ids {
            self.stop_inner(&id, false);
        }
        self.disconnect_pool_connection(connection_id);
    }

    pub fn stop_all(&self) {
        let rule_ids: Vec<String> = {
            let Ok(entries) = self.entries.lock() else {
                return;
            };
            entries.keys().cloned().collect()
        };
        for id in rule_ids {
            self.stop_inner(&id, false);
        }
        if let Ok(rt) = ssh_runtime() {
            let handles: Vec<Arc<client::Handle<SshClientHandler>>> = rt.block_on(async {
                let mut pool = self.ssh_pool.lock().await;
                pool.drain().map(|(_, handle)| handle).collect()
            });
            rt.block_on(async {
                for handle in handles {
                    let _ = tokio::time::timeout(
                        Duration::from_millis(400),
                        handle.disconnect(Disconnect::ByApplication, "port forward stopped", "en"),
                    )
                    .await;
                }
            });
        }
    }

    pub fn clear_state(&self, rule_id: &str) {
        self.stop(rule_id);
        if let Ok(mut entries) = self.entries.lock() {
            entries.remove(rule_id);
        }
    }

    pub fn snapshot(&self, rule_id: &str) -> Option<PortForwardSnapshot> {
        let entries = self.entries.lock().ok()?;
        let entry = entries.get(rule_id)?;
        Some(snapshot_from_entry(rule_id, entry))
    }

    pub fn snapshots_for_connection(&self, connection_id: &str) -> Vec<PortForwardSnapshot> {
        let Ok(entries) = self.entries.lock() else {
            return Vec::new();
        };
        entries
            .iter()
            .filter(|(_, entry)| entry.connection_id == connection_id)
            .map(|(id, entry)| snapshot_from_entry(id, entry))
            .collect()
    }

    pub fn running_count_for_connection(&self, connection_id: &str) -> usize {
        let Ok(entries) = self.entries.lock() else {
            return 0;
        };
        entries
            .values()
            .filter(|entry| {
                entry.connection_id == connection_id
                    && matches!(entry.status, PortForwardStatus::Running)
            })
            .count()
    }

    pub fn occupied_local_ports(&self) -> Vec<u16> {
        let Ok(entries) = self.entries.lock() else {
            return Vec::new();
        };
        let mut ports: Vec<u16> = entries
            .values()
            .filter(|entry| {
                matches!(
                    entry.status,
                    PortForwardStatus::Running | PortForwardStatus::Starting
                )
            })
            .map(|entry| entry.local_port)
            .collect();
        ports.sort_unstable();
        ports.dedup();
        ports
    }

    pub fn known_hosts_path(&self) -> &Path {
        &self.known_hosts_path
    }

    async fn acquire_ssh_handle(
        &self,
        conn: &Connection,
        connection_id: &str,
        keepalive_secs: i32,
    ) -> Result<Arc<client::Handle<SshClientHandler>>, CoreError> {
        let mut pool = self.ssh_pool.lock().await;
        if let Some(existing) = pool.get(connection_id) {
            if !existing.is_closed() {
                return Ok(Arc::clone(existing));
            }
            pool.remove(connection_id);
        }
        let (handle, _, _) =
            connect_authenticated(conn, keepalive_secs, &self.known_hosts_path).await?;
        let arc = Arc::new(handle);
        if !connection_id.is_empty() {
            pool.insert(connection_id.to_owned(), Arc::clone(&arc));
        }
        Ok(arc)
    }

    fn record_error(&self, rule_id: &str, generation: u64, message: String, port_in_use: bool) {
        if let Ok(mut entries) = self.entries.lock()
            && let Some(entry) = entries.get_mut(rule_id)
            && entry.generation == generation
        {
            entry.status = PortForwardStatus::Error {
                message,
                port_in_use,
            };
            entry.started_at = None;
            entry.shutdown = None;
            entry.done = None;
        }
    }

    fn stop_inner(&self, rule_id: &str, maybe_prune_pool: bool) {
        let (shutdown, done, conn_id) = {
            let Ok(mut entries) = self.entries.lock() else {
                return;
            };
            let Some(entry) = entries.get_mut(rule_id) else {
                return;
            };
            entry.generation = entry.generation.saturating_add(1);
            entry.status = PortForwardStatus::Stopped;
            entry.started_at = None;
            (
                entry.shutdown.take(),
                entry.done.take(),
                entry.connection_id.clone(),
            )
        };

        if let Some(tx) = shutdown {
            let _ = tx.send(true);
        }
        if let Some(rx) = done
            && let Ok(rt) = ssh_runtime()
        {
            let _ = rt.block_on(async { tokio::time::timeout(Duration::from_secs(1), rx).await });
        }

        if maybe_prune_pool && !conn_id.is_empty() {
            let still_active = self.entries.lock().is_ok_and(|entries| {
                entries.values().any(|entry| {
                    entry.connection_id == conn_id
                        && matches!(
                            entry.status,
                            PortForwardStatus::Starting | PortForwardStatus::Running
                        )
                })
            });
            if !still_active {
                self.disconnect_pool_connection(&conn_id);
            }
        }
    }

    fn disconnect_pool_connection(&self, connection_id: &str) {
        if let Ok(rt) = ssh_runtime() {
            let handle = rt.block_on(async { self.ssh_pool.lock().await.remove(connection_id) });
            if let Some(handle) = handle {
                rt.block_on(async {
                    let _ = tokio::time::timeout(
                        Duration::from_millis(400),
                        handle.disconnect(Disconnect::ByApplication, "port forward stopped", "en"),
                    )
                    .await;
                });
            }
        }
    }
}

fn snapshot_from_entry(rule_id: &str, entry: &ActiveEntry) -> PortForwardSnapshot {
    let elapsed_secs = match (&entry.status, entry.started_at) {
        (PortForwardStatus::Running, Some(started)) => started.elapsed().as_secs(),
        _ => 0,
    };
    PortForwardSnapshot {
        rule_id: rule_id.to_owned(),
        connection_id: entry.connection_id.clone(),
        local_host: entry.local_host.clone(),
        local_port: entry.local_port,
        remote_host: entry.remote_host.clone(),
        remote_port: entry.remote_port,
        status: entry.status.clone(),
        elapsed_secs,
        bytes_up: entry.bytes_up.load(Ordering::Relaxed),
        bytes_down: entry.bytes_down.load(Ordering::Relaxed),
        active_connections: entry.active_connections.load(Ordering::Relaxed),
    }
}

async fn bridge_streams<S>(
    local: TcpStream,
    remote: S,
    bytes_up: Arc<AtomicU64>,
    bytes_down: Arc<AtomicU64>,
    shutdown: &mut watch::Receiver<bool>,
) -> io::Result<()>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let (local_rx, local_tx) = local.into_split();
    let (remote_rx, remote_tx) = tokio::io::split(remote);
    let c2s = copy_counted(local_rx, remote_tx, bytes_up);
    let s2c = copy_counted(remote_rx, local_tx, bytes_down);
    tokio::select! {
        _ = async { tokio::join!(c2s, s2c) } => Ok(()),
        _ = async {
            while !*shutdown.borrow() {
                if shutdown.changed().await.is_err() {
                    break;
                }
            }
        } => Ok(()),
    }
}

async fn copy_counted<R, W>(
    mut reader: R,
    mut writer: W,
    counter: Arc<AtomicU64>,
) -> io::Result<()>
where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
{
    let mut buf = [0u8; 16 * 1024];
    loop {
        let n = reader.read(&mut buf).await?;
        if n == 0 {
            let _ = writer.shutdown().await;
            return Ok(());
        }
        writer.write_all(&buf[..n]).await?;
        counter.fetch_add(n as u64, Ordering::Relaxed);
    }
}

pub fn is_local_port_available(host: &str, port: u16) -> bool {
    if port == 0 {
        return false;
    }
    let host = if host.trim().is_empty() {
        "127.0.0.1"
    } else {
        host.trim()
    };
    std::net::TcpListener::bind((host, port)).is_ok()
}

pub fn next_free_local_port(host: &str, from_port: u16, excluded: &[u16]) -> Option<u16> {
    let start = from_port.saturating_add(1).max(1024);
    for port in start..=u16::MAX {
        if !excluded.contains(&port) && is_local_port_available(host, port) {
            return Some(port);
        }
    }
    for port in 1024..start {
        if port != from_port && !excluded.contains(&port) && is_local_port_available(host, port) {
            return Some(port);
        }
    }
    None
}

pub fn format_bytes(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = 1024.0 * 1024.0;
    const GB: f64 = 1024.0 * 1024.0 * 1024.0;

    if bytes < 1024 {
        format!("{bytes} B")
    } else if (bytes as f64) < MB {
        let val = bytes as f64 / KB;
        if val >= 10.0 {
            format!("{val:.0} KB")
        } else {
            format!("{val:.1} KB")
        }
    } else if (bytes as f64) < GB {
        let val = bytes as f64 / MB;
        if val >= 100.0 {
            format!("{val:.0} MB")
        } else {
            format!("{val:.1} MB")
        }
    } else {
        format!("{:.1} GB", bytes as f64 / GB)
    }
}

pub fn format_uptime(secs: u64, english: bool) -> String {
    if secs < 60 {
        return if english {
            "just now".to_owned()
        } else {
            "刚刚".to_owned()
        };
    }
    let mins = secs / 60;
    if mins < 60 {
        return if english {
            format!("{mins}m")
        } else {
            format!("{mins} 分钟")
        };
    }
    let hours = mins / 60;
    let rem = mins % 60;
    if english {
        if rem == 0 {
            format!("{hours}h")
        } else {
            format!("{hours}h {rem}m")
        }
    } else if rem == 0 {
        format!("{hours} 小时")
    } else {
        format!("{hours} 小时 {rem} 分钟")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ssh::{accept_known_host, test_ssh_connection};
    use russh::Channel;
    use russh::keys::decode_secret_key;
    use russh::server::{self, Auth, Handler as ServerHandler, Msg, Server as _, Session};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    const TEST_ED25519_ENC_PEM: &str = "-----BEGIN OPENSSH PRIVATE KEY-----
b3BlbnNzaC1rZXktdjEAAAAACmFlczI1Ni1jdHIAAAAGYmNyeXB0AAAAGAAAABD1phlku5
A2G7Q9iP+DcOc9AAAAEAAAAAEAAAAzAAAAC3NzaC1lZDI1NTE5AAAAIHeLC1lWiCYrXsf/
85O/pkbUFZ6OGIt49PX3nw8iRoXEAAAAkKRF0st5ZI7xxo9g6A4m4l6NarkQre3mycqNXQ
dP3jryYgvsCIBAA5jMWSjrmnOTXhidqcOy4xYCrAttzSnZ/cUadfBenL+DQq6neffw7j8r
0tbCxVGp6yCQlKrgSZf6c0Hy7dNEIU2bJFGxLe6/kWChcUAt/5Ll5rI7DVQPJdLgehLzvv
sJWR7W+cGvJ/vLsw==
-----END OPENSSH PRIVATE KEY-----";

    struct DirectTcpipServer;

    #[derive(Default)]
    struct DirectTcpipHandler;

    impl server::Server for DirectTcpipServer {
        type Handler = DirectTcpipHandler;

        fn new_client(&mut self, _: Option<std::net::SocketAddr>) -> Self::Handler {
            DirectTcpipHandler
        }
    }

    impl ServerHandler for DirectTcpipHandler {
        type Error = russh::Error;

        async fn auth_password(&mut self, user: &str, password: &str) -> Result<Auth, Self::Error> {
            if user == "kun" && password == "secret-pw" {
                Ok(Auth::Accept)
            } else {
                Ok(Auth::reject())
            }
        }

        async fn channel_open_direct_tcpip(
            &mut self,
            channel: Channel<Msg>,
            host_to_connect: &str,
            port_to_connect: u32,
            _originator_address: &str,
            _originator_port: u32,
            reply: server::ChannelOpenHandle,
            _session: &mut Session,
        ) -> Result<(), Self::Error> {
            reply.accept().await;
            let addr = format!("{host_to_connect}:{port_to_connect}");
            tokio::spawn(async move {
                if let Ok(mut target) = TcpStream::connect(addr).await {
                    let mut stream = channel.into_stream();
                    let _ = tokio::io::copy_bidirectional(&mut stream, &mut target).await;
                }
            });
            Ok(())
        }
    }

    fn start_test_ssh_server(kh_path: &Path) -> (Connection, tokio::task::JoinHandle<()>) {
        let host_key = decode_secret_key(TEST_ED25519_ENC_PEM, Some("test")).unwrap();
        let rt = ssh_runtime().unwrap();
        let (port, handle) = rt.block_on(async {
            let mut srv_cfg = server::Config::default();
            srv_cfg.auth_rejection_time = Duration::from_millis(20);
            srv_cfg.inactivity_timeout = Some(Duration::from_secs(30));
            srv_cfg.keys.push(host_key);
            let srv_cfg = Arc::new(srv_cfg);
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let port = listener.local_addr().unwrap().port();
            let task = tokio::spawn(async move {
                let mut srv = DirectTcpipServer;
                let _ = srv.run_on_socket(srv_cfg, &listener).await;
            });
            (port, task)
        });
        let conn = Connection {
            id: "pf-ssh-1".into(),
            name: "Loopback SSH".into(),
            host: "127.0.0.1".into(),
            port: port as i32,
            username: "kun".into(),
            password: "secret-pw".into(),
            auth_type: "password".into(),
            protocol: "ssh".into(),
            ..Default::default()
        };
        let err = test_ssh_connection(&conn, kh_path).unwrap_err();
        let CoreError::HostKeyConflict(conflict) = err else {
            panic!("expected unknown host key conflict");
        };
        accept_known_host(&conn, &conflict.fingerprint, kh_path).unwrap();
        (conn, handle)
    }

    fn reserve_free_port() -> u16 {
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        listener.local_addr().unwrap().port()
    }

    #[test]
    fn forwards_tcp_traffic_over_ssh_tracks_bytes_and_stops_cleanly() {
        let dir = tempfile::tempdir().unwrap();
        let kh_path = dir.path().join("known_hosts");
        let (conn, ssh_task) = start_test_ssh_server(&kh_path);
        let rt = ssh_runtime().unwrap();

        let (echo_port, echo_task) = rt.block_on(async {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let port = listener.local_addr().unwrap().port();
            let task = tokio::spawn(async move {
                if let Ok((mut sock, _)) = listener.accept().await {
                    let mut buf = [0u8; 64];
                    if let Ok(n) = sock.read(&mut buf).await
                        && n > 0
                    {
                        let _ = sock.write_all(&buf[..n]).await;
                    }
                }
            });
            (port, task)
        });

        let local_port = reserve_free_port();
        let manager = PortForwardManager::with_known_hosts_path(&kh_path);
        let rule = PortForwardRule {
            id: "rule-echo".into(),
            connection_id: conn.id.clone(),
            name: "Echo".into(),
            local_host: "127.0.0.1".into(),
            local_port,
            remote_host: "127.0.0.1".into(),
            remote_port: echo_port,
            auto_start: false,
            open_browser: false,
        };

        manager.start(&rule, &conn, 30).unwrap();
        let snap = manager.snapshot("rule-echo").unwrap();
        assert_eq!(snap.status, PortForwardStatus::Running);
        assert_eq!(manager.running_count_for_connection(&conn.id), 1);

        let reply = rt.block_on(async {
            let mut client = TcpStream::connect(("127.0.0.1", local_port)).await.unwrap();
            client.write_all(b"hello-tunnel").await.unwrap();
            client.shutdown().await.unwrap();
            let mut buf = Vec::new();
            client.read_to_end(&mut buf).await.unwrap();
            buf
        });
        assert_eq!(reply, b"hello-tunnel");

        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline {
            let snap = manager.snapshot("rule-echo").unwrap();
            if snap.bytes_up >= 12 && snap.bytes_down >= 12 {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let snap = manager.snapshot("rule-echo").unwrap();
        assert!(snap.bytes_up >= 12);
        assert!(snap.bytes_down >= 12);

        manager.stop("rule-echo");
        assert_eq!(
            manager.snapshot("rule-echo").unwrap().status,
            PortForwardStatus::Stopped
        );
        assert_eq!(manager.running_count_for_connection(&conn.id), 0);
        assert!(is_local_port_available("127.0.0.1", local_port));

        // Restarting cleanly on the same rule/port must succeed too.
        manager.start(&rule, &conn, 30).unwrap();
        assert_eq!(
            manager.snapshot("rule-echo").unwrap().status,
            PortForwardStatus::Running
        );
        manager.stop_all();
        assert!(is_local_port_available("127.0.0.1", local_port));

        echo_task.abort();
        ssh_task.abort();
    }

    #[test]
    fn detects_local_port_in_use_and_suggests_free_port() {
        let occupant = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let occupied_port = occupant.local_addr().unwrap().port();
        assert!(!is_local_port_available("127.0.0.1", occupied_port));

        let next = next_free_local_port("127.0.0.1", occupied_port, &[]).unwrap();
        assert_ne!(next, occupied_port);
        assert!(is_local_port_available("127.0.0.1", next));

        let manager = PortForwardManager::new();
        let conn = Connection {
            id: "c1".into(),
            host: "127.0.0.1".into(),
            port: 22,
            username: "root".into(),
            password: "pw".into(),
            ..Default::default()
        };
        let rule = PortForwardRule {
            id: "rule-conflict".into(),
            connection_id: "c1".into(),
            name: "Conflict".into(),
            local_host: "127.0.0.1".into(),
            local_port: occupied_port,
            remote_host: "127.0.0.1".into(),
            remote_port: 8000,
            ..Default::default()
        };
        let err = manager.start(&rule, &conn, 30).unwrap_err();
        assert!(err.to_string().contains(&occupied_port.to_string()));
        let snap = manager.snapshot("rule-conflict").unwrap();
        assert_eq!(
            snap.status,
            PortForwardStatus::Error {
                message: format!("本地端口 {occupied_port} 被占用"),
                port_in_use: true,
            }
        );
    }

    #[test]
    fn formats_bytes_and_uptime_in_zh_and_en() {
        assert_eq!(format_bytes(0), "0 B");
        assert_eq!(format_bytes(18 * 1024), "18 KB");
        assert_eq!(format_bytes(4_404_019), "4.2 MB");
        assert_eq!(format_uptime(12, false), "刚刚");
        assert_eq!(format_uptime(12, true), "just now");
        assert_eq!(format_uptime(12 * 60, false), "12 分钟");
        assert_eq!(format_uptime(12 * 60, true), "12m");
        assert_eq!(format_uptime(65 * 60, false), "1 小时 5 分钟");
        assert_eq!(format_uptime(65 * 60, true), "1h 5m");
    }
}
