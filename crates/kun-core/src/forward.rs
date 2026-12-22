pub mod detect;
mod socks5;

use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use kun_proto::{Connection, PortForwardDirection, PortForwardKind, PortForwardRule};
use russh::{ChannelOpenFailure, Disconnect, client};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{Mutex as AsyncMutex, oneshot, watch};

use crate::known_hosts::default_known_hosts_path;
use crate::session::CoreError;
use crate::ssh::{
    SSH_SETUP_TIMEOUT, SshClientHandler, SshForwardHooks, connect_authenticated_with_hops,
    disconnect_jump_handles, exec_remote_probe, ssh_runtime,
};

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
    pub direction: PortForwardDirection,
    pub local_host: String,
    pub local_port: u16,
    pub remote_host: String,
    pub remote_port: u16,
    pub status: PortForwardStatus,
    pub warning: Option<String>,
    pub elapsed_secs: u64,
    pub bytes_up: u64,
    pub bytes_down: u64,
    pub active_connections: usize,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PortForwardRuleSummary {
    pub running: usize,
    pub starting: usize,
    pub error: usize,
}

struct PooledSshHandle {
    generation: u64,
    route_signature: String,
    handle: Arc<client::Handle<SshClientHandler>>,
    jump_handles: Vec<client::Handle<SshClientHandler>>,
}

fn compute_route_signature(conn: &Connection, hops: &[Connection]) -> String {
    let mut sig = format!(
        "{}@{}:{};",
        conn.username.trim(),
        conn.host.trim(),
        conn.port
    );
    for hop in hops {
        sig.push_str(&format!(
            "{}:{}@{}:{};",
            hop.id.trim(),
            hop.username.trim(),
            hop.host.trim(),
            hop.port
        ));
    }
    sig
}

struct RemoteCancelHandle {
    handle: Arc<client::Handle<SshClientHandler>>,
    remote_host: String,
    remote_port: u16,
}

#[derive(Clone)]
struct RemoteForwardRoute {
    connection_id: String,
    ssh_generation: u64,
    remote_host: String,
    remote_port: u16,
    local_host: String,
    local_port: u16,
    socks5: bool,
    bytes_up: Arc<AtomicU64>,
    bytes_down: Arc<AtomicU64>,
    active_connections: Arc<AtomicUsize>,
    shutdown: watch::Receiver<bool>,
}

struct ActiveEntry {
    connection_id: String,
    direction: PortForwardDirection,
    local_host: String,
    local_port: u16,
    remote_host: String,
    remote_port: u16,
    generation: u64,
    ssh_generation: Option<u64>,
    status: PortForwardStatus,
    warning: Option<String>,
    started_at: Option<Instant>,
    bytes_up: Arc<AtomicU64>,
    bytes_down: Arc<AtomicU64>,
    active_connections: Arc<AtomicUsize>,
    shutdown: Option<watch::Sender<bool>>,
    done: Option<oneshot::Receiver<()>>,
    remote_cancel: Option<RemoteCancelHandle>,
}

struct ActiveConnGuard(Arc<AtomicUsize>);

impl Drop for ActiveConnGuard {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Relaxed);
    }
}

type ForwardInstanceKey = (String, String);

pub struct PortForwardManager {
    known_hosts_path: PathBuf,
    next_generation: AtomicU64,
    next_ssh_generation: AtomicU64,
    entries: Arc<Mutex<HashMap<ForwardInstanceKey, ActiveEntry>>>,
    ssh_pool: Arc<AsyncMutex<HashMap<String, PooledSshHandle>>>,
    remote_routes: Arc<Mutex<HashMap<ForwardInstanceKey, RemoteForwardRoute>>>,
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
            next_ssh_generation: AtomicU64::new(1),
            entries: Arc::new(Mutex::new(HashMap::new())),
            ssh_pool: Arc::new(AsyncMutex::new(HashMap::new())),
            remote_routes: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    pub fn start(
        &self,
        rule: &PortForwardRule,
        conn: &Connection,
        keepalive_secs: i32,
    ) -> Result<(), CoreError> {
        self.start_with_hops(rule, conn, &[], keepalive_secs)
    }

    pub fn start_with_hops(
        &self,
        rule: &PortForwardRule,
        conn: &Connection,
        hops: &[Connection],
        keepalive_secs: i32,
    ) -> Result<(), CoreError> {
        let rule_id = rule.id.trim().to_owned();
        if rule_id.is_empty() {
            return Err(CoreError::Validation("缺少端口转发规则 ID".into()));
        }
        let direction = rule.direction;
        let is_socks =
            direction == PortForwardDirection::Remote && rule.kind == PortForwardKind::Socks5;
        if rule.local_port == 0 && !is_socks {
            return Err(CoreError::Validation(
                "请输入 1–65535 之间的本地端口".into(),
            ));
        }
        if rule.remote_port == 0 {
            return Err(CoreError::Validation(
                "请输入 1–65535 之间的远端端口".into(),
            ));
        }
        let remote_host = rule.remote_host.trim().to_owned();
        if remote_host.is_empty() {
            return Err(CoreError::Validation("远端主机地址不能为空".into()));
        }
        if is_socks && normalize_bind_host(&remote_host) != BindScope::Loopback {
            return Err(CoreError::Validation(
                "反向 SOCKS5 仅支持服务器回环地址（127.0.0.1 / localhost / ::1）".into(),
            ));
        }
        let local_host = if is_socks {
            "127.0.0.1".to_owned()
        } else {
            let trimmed = rule.local_host.trim();
            if trimmed.is_empty() {
                "127.0.0.1".to_owned()
            } else {
                trimmed.to_owned()
            }
        };
        let local_port = if is_socks { 0 } else { rule.local_port };
        let remote_port = rule.remote_port;
        let connection_id = if !conn.id.trim().is_empty() {
            conn.id.trim().to_owned()
        } else {
            rule.connection_id.trim().to_owned()
        };
        let entry_key = (rule_id.clone(), connection_id.clone());

        // Ensure any previous listener for the same rule on this connection drops before rebinding.
        self.stop_inner(&entry_key, false);

        let generation = self.next_generation.fetch_add(1, Ordering::Relaxed);
        let bytes_up = Arc::new(AtomicU64::new(0));
        let bytes_down = Arc::new(AtomicU64::new(0));
        let active_connections = Arc::new(AtomicUsize::new(0));

        let duplicate_remote = {
            let mut entries = self
                .entries
                .lock()
                .map_err(|_| CoreError::Internal("端口转发状态锁不可用".into()))?;
            let dup = direction == PortForwardDirection::Remote
                && entries.iter().any(|(key, existing)| {
                    key != &entry_key
                        && existing.connection_id == connection_id
                        && existing.direction == PortForwardDirection::Remote
                        && matches!(
                            existing.status,
                            PortForwardStatus::Starting | PortForwardStatus::Running
                        )
                        && existing.remote_port == remote_port
                        && bind_hosts_overlap(&existing.remote_host, &remote_host)
                });
            entries.insert(
                entry_key.clone(),
                ActiveEntry {
                    connection_id: connection_id.clone(),
                    direction,
                    local_host: local_host.clone(),
                    local_port,
                    remote_host: remote_host.clone(),
                    remote_port,
                    generation,
                    ssh_generation: None,
                    status: PortForwardStatus::Starting,
                    warning: None,
                    started_at: None,
                    bytes_up: Arc::clone(&bytes_up),
                    bytes_down: Arc::clone(&bytes_down),
                    active_connections: Arc::clone(&active_connections),
                    shutdown: None,
                    done: None,
                    remote_cancel: None,
                },
            );
            dup
        };

        if duplicate_remote {
            let msg = format!("远端端口 {remote_port} 被占用或服务器拒绝转发");
            self.record_error(&entry_key, generation, msg.clone(), true);
            return Err(CoreError::Validation(msg));
        }

        let rt = match ssh_runtime() {
            Ok(rt) => rt,
            Err(err) => {
                self.record_error(&entry_key, generation, err.to_string(), false);
                return Err(err);
            }
        };

        if direction == PortForwardDirection::Remote {
            return self.start_remote(
                entry_key,
                connection_id,
                local_host,
                local_port,
                remote_host,
                remote_port,
                is_socks,
                generation,
                bytes_up,
                bytes_down,
                active_connections,
                conn,
                hops,
                keepalive_secs,
                rt,
            );
        }

        let setup_result: Result<
            (TcpListener, u64, Arc<client::Handle<SshClientHandler>>),
            (CoreError, bool),
        > = rt.block_on(async {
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

            let (ssh_gen, handle) = self
                .acquire_ssh_handle(conn, hops, &connection_id, keepalive_secs)
                .await
                .map_err(|err| (err, false))?;
            Ok((listener, ssh_gen, handle))
        });

        let (listener, ssh_gen, handle) = match setup_result {
            Ok(tuple) => tuple,
            Err((err, port_in_use)) => {
                self.record_error(&entry_key, generation, err.to_string(), port_in_use);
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
            match entries.get_mut(&entry_key) {
                Some(entry) if entry.generation == generation => {
                    entry.status = PortForwardStatus::Running;
                    entry.started_at = Some(Instant::now());
                    entry.ssh_generation = Some(ssh_gen);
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
                    && let Some(entry) = guard.get_mut(&entry_key)
                    && entry.generation == generation
                {
                    entry.status = PortForwardStatus::Error {
                        message,
                        port_in_use: false,
                    };
                    entry.started_at = None;
                    entry.ssh_generation = None;
                    entry.shutdown = None;
                }
                if handle.is_closed() {
                    let removed = {
                        let mut pool = pool_ref.lock().await;
                        if let Some(current) = pool.get(&connection_id)
                            && current.generation == ssh_gen
                        {
                            pool.remove(&connection_id)
                        } else {
                            None
                        }
                    };
                    if let Some(pooled) = removed {
                        disconnect_jump_handles(pooled.jump_handles).await;
                    }
                }
            }
            let _ = done_tx.send(());
        });

        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn start_remote(
        &self,
        entry_key: ForwardInstanceKey,
        connection_id: String,
        local_host: String,
        local_port: u16,
        remote_host: String,
        remote_port: u16,
        socks5: bool,
        generation: u64,
        bytes_up: Arc<AtomicU64>,
        bytes_down: Arc<AtomicU64>,
        active_connections: Arc<AtomicUsize>,
        conn: &Connection,
        hops: &[Connection],
        keepalive_secs: i32,
        rt: &'static tokio::runtime::Runtime,
    ) -> Result<(), CoreError> {
        let (shutdown_tx, shutdown_rx) = watch::channel(false);

        let setup_result: Result<
            (u64, Arc<client::Handle<SshClientHandler>>, Option<String>),
            (CoreError, bool),
        > = rt.block_on(async {
            let (ssh_gen, handle) = self
                .acquire_ssh_handle(conn, hops, &connection_id, keepalive_secs)
                .await
                .map_err(|err| (err, false))?;

            {
                let mut routes = self
                    .remote_routes
                    .lock()
                    .map_err(|_| (CoreError::Internal("远端转发路由锁不可用".into()), false))?;
                routes.insert(
                    entry_key.clone(),
                    RemoteForwardRoute {
                        connection_id: connection_id.clone(),
                        ssh_generation: ssh_gen,
                        remote_host: remote_host.clone(),
                        remote_port,
                        local_host: local_host.clone(),
                        local_port,
                        socks5,
                        bytes_up: Arc::clone(&bytes_up),
                        bytes_down: Arc::clone(&bytes_down),
                        active_connections: Arc::clone(&active_connections),
                        shutdown: shutdown_rx,
                    },
                );
            }

            let fwd_res = tokio::time::timeout(
                SSH_SETUP_TIMEOUT,
                handle.tcpip_forward(remote_host.clone(), u32::from(remote_port)),
            )
            .await;

            match fwd_res {
                Ok(Ok(_allocated)) => {
                    let warning = if normalize_bind_host(&remote_host) != BindScope::Loopback {
                        let cmd = build_remote_listen_probe_cmd(remote_port);
                        let out =
                            exec_remote_probe(&handle, &cmd, Duration::from_millis(1200)).await;
                        gateway_ports_downgraded(&remote_host, out.as_deref(), remote_port)
                            .then(|| "仅服务器本机可访问（服务器未开启 GatewayPorts）".to_owned())
                    } else {
                        None
                    };
                    Ok((ssh_gen, handle, warning))
                }
                Ok(Err(russh::Error::RequestDenied)) => {
                    if let Ok(mut routes) = self.remote_routes.lock() {
                        routes.remove(&entry_key);
                    }
                    let cmd = build_remote_denied_probe_cmd(remote_port);
                    let probe = exec_remote_probe(&handle, &cmd, Duration::from_millis(1500)).await;
                    Err(diagnose_denied_output(probe.as_deref(), remote_port))
                }
                Ok(Err(err)) => {
                    if let Ok(mut routes) = self.remote_routes.lock() {
                        routes.remove(&entry_key);
                    }
                    Err((CoreError::Ssh(format!("远端端口转发失败：{err}")), false))
                }
                Err(_) => {
                    if let Ok(mut routes) = self.remote_routes.lock() {
                        routes.remove(&entry_key);
                    }
                    Err((
                        CoreError::Ssh(format!("请求远端监听 {remote_host}:{remote_port} 超时")),
                        false,
                    ))
                }
            }
        });

        let (ssh_gen, handle, warning) = match setup_result {
            Ok(tuple) => tuple,
            Err((err, port_in_use)) => {
                self.record_error(&entry_key, generation, err.to_string(), port_in_use);
                return Err(err);
            }
        };

        let should_run = {
            let mut entries = self
                .entries
                .lock()
                .map_err(|_| CoreError::Internal("端口转发状态锁不可用".into()))?;
            match entries.get_mut(&entry_key) {
                Some(entry) if entry.generation == generation => {
                    entry.status = PortForwardStatus::Running;
                    entry.warning = warning;
                    entry.started_at = Some(Instant::now());
                    entry.ssh_generation = Some(ssh_gen);
                    entry.shutdown = Some(shutdown_tx.clone());
                    entry.remote_cancel = Some(RemoteCancelHandle {
                        handle: Arc::clone(&handle),
                        remote_host: remote_host.clone(),
                        remote_port,
                    });
                    true
                }
                _ => false,
            }
        };

        if !should_run {
            if let Ok(mut routes) = self.remote_routes.lock() {
                routes.remove(&entry_key);
            }
            let _ = shutdown_tx.send(true);
            rt.block_on(async {
                let _ = tokio::time::timeout(
                    Duration::from_millis(800),
                    handle.cancel_tcpip_forward(remote_host, u32::from(remote_port)),
                )
                .await;
            });
        }

        Ok(())
    }

    pub fn stop(&self, rule_id: &str) {
        let keys: Vec<ForwardInstanceKey> = {
            let Ok(entries) = self.entries.lock() else {
                return;
            };
            entries
                .keys()
                .filter(|(id, _)| id == rule_id)
                .cloned()
                .collect()
        };
        for key in keys {
            self.stop_inner(&key, true);
        }
    }

    pub fn stop_for_rule_on_connection(&self, rule_id: &str, connection_id: &str) {
        let key = (rule_id.to_owned(), connection_id.to_owned());
        self.stop_inner(&key, true);
    }

    pub fn stop_for_connection(&self, connection_id: &str) {
        let keys: Vec<ForwardInstanceKey> = {
            let Ok(entries) = self.entries.lock() else {
                return;
            };
            entries
                .iter()
                .filter(|(_, entry)| entry.connection_id == connection_id)
                .map(|(key, _)| key.clone())
                .collect()
        };
        for key in keys {
            self.stop_inner(&key, false);
        }
        self.disconnect_pool_connection(connection_id);
    }

    pub fn stop_all(&self) {
        let keys: Vec<ForwardInstanceKey> = {
            let Ok(entries) = self.entries.lock() else {
                return;
            };
            entries.keys().cloned().collect()
        };
        for key in keys {
            self.stop_inner(&key, false);
        }
        if let Ok(mut routes) = self.remote_routes.lock() {
            routes.clear();
        }
        if let Ok(rt) = ssh_runtime() {
            let pooled_list: Vec<PooledSshHandle> = rt.block_on(async {
                let mut pool = self.ssh_pool.lock().await;
                pool.drain().map(|(_, pooled)| pooled).collect()
            });
            rt.block_on(async {
                for pooled in pooled_list {
                    let _ = tokio::time::timeout(
                        Duration::from_millis(400),
                        pooled.handle.disconnect(
                            Disconnect::ByApplication,
                            "port forward stopped",
                            "en",
                        ),
                    )
                    .await;
                    disconnect_jump_handles(pooled.jump_handles).await;
                }
            });
        }
    }

    pub fn clear_state(&self, rule_id: &str) {
        self.stop(rule_id);
        if let Ok(mut entries) = self.entries.lock() {
            entries.retain(|(id, _), _| id != rule_id);
        }
    }

    pub fn clear_state_for_connection(&self, rule_id: &str, connection_id: &str) {
        let key = (rule_id.to_owned(), connection_id.to_owned());
        self.stop_inner(&key, true);
        if let Ok(mut entries) = self.entries.lock() {
            entries.remove(&key);
        }
    }

    pub fn snapshot(&self, rule_id: &str) -> Option<PortForwardSnapshot> {
        let entries = self.entries.lock().ok()?;
        let ((id, _), entry) = entries.iter().find(|((id, _), _)| id == rule_id)?;
        Some(snapshot_from_entry(id, entry))
    }

    pub fn snapshot_for(&self, rule_id: &str, connection_id: &str) -> Option<PortForwardSnapshot> {
        let entries = self.entries.lock().ok()?;
        let key = (rule_id.to_owned(), connection_id.to_owned());
        let entry = entries.get(&key)?;
        Some(snapshot_from_entry(rule_id, entry))
    }

    pub fn active_connection_ids_for_rule(&self, rule_id: &str) -> Vec<String> {
        let Ok(entries) = self.entries.lock() else {
            return Vec::new();
        };
        entries
            .iter()
            .filter(|((id, _), entry)| {
                id == rule_id
                    && matches!(
                        entry.status,
                        PortForwardStatus::Starting | PortForwardStatus::Running
                    )
            })
            .map(|((_, conn_id), _)| conn_id.clone())
            .collect()
    }

    /// A restart confirmation also needs to detect a changed target, even
    /// when a new forward has replaced another and the count is unchanged.
    pub fn active_forward_ids(&self) -> Vec<(String, String)> {
        let Ok(entries) = self.entries.lock() else {
            return Vec::new();
        };
        let mut ids: Vec<_> = entries
            .iter()
            .filter(|(_, entry)| {
                matches!(
                    entry.status,
                    PortForwardStatus::Starting | PortForwardStatus::Running
                )
            })
            .map(|(key, _)| key.clone())
            .collect();
        ids.sort();
        ids
    }

    pub fn has_any_active(&self) -> bool {
        let Ok(entries) = self.entries.lock() else {
            return false;
        };
        entries.values().any(|entry| {
            matches!(
                entry.status,
                PortForwardStatus::Starting | PortForwardStatus::Running
            )
        })
    }

    pub fn rule_summary(&self, rule_id: &str) -> PortForwardRuleSummary {
        let Ok(entries) = self.entries.lock() else {
            return PortForwardRuleSummary::default();
        };
        let mut summary = PortForwardRuleSummary::default();
        for ((id, _), entry) in entries.iter() {
            if id == rule_id {
                match entry.status {
                    PortForwardStatus::Running => summary.running += 1,
                    PortForwardStatus::Starting => summary.starting += 1,
                    PortForwardStatus::Error { .. } => summary.error += 1,
                    PortForwardStatus::Stopped => {}
                }
            }
        }
        summary
    }

    pub fn snapshots_for_connection(&self, connection_id: &str) -> Vec<PortForwardSnapshot> {
        let Ok(entries) = self.entries.lock() else {
            return Vec::new();
        };
        entries
            .iter()
            .filter(|(_, entry)| entry.connection_id == connection_id)
            .map(|((id, _), entry)| snapshot_from_entry(id, entry))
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
                entry.direction == PortForwardDirection::Local
                    && matches!(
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

    pub fn occupied_remote_ports_for_connection(&self, connection_id: &str) -> Vec<u16> {
        let Ok(entries) = self.entries.lock() else {
            return Vec::new();
        };
        let mut ports: Vec<u16> = entries
            .values()
            .filter(|entry| {
                entry.connection_id == connection_id
                    && entry.direction == PortForwardDirection::Remote
                    && matches!(
                        entry.status,
                        PortForwardStatus::Running | PortForwardStatus::Starting
                    )
            })
            .map(|entry| entry.remote_port)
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
        hops: &[Connection],
        connection_id: &str,
        keepalive_secs: i32,
    ) -> Result<(u64, Arc<client::Handle<SshClientHandler>>), CoreError> {
        let route_signature = compute_route_signature(conn, hops);
        let mut pool = self.ssh_pool.lock().await;
        if let Some(existing) = pool.get(connection_id) {
            if !existing.handle.is_closed() && existing.route_signature == route_signature {
                return Ok((existing.generation, Arc::clone(&existing.handle)));
            }
            if let Some(stale) = pool.remove(connection_id) {
                let _ = tokio::time::timeout(
                    Duration::from_millis(250),
                    stale
                        .handle
                        .disconnect(Disconnect::ByApplication, "route changed", "en"),
                )
                .await;
                disconnect_jump_handles(stale.jump_handles).await;
            }
        }

        let ssh_gen = self.next_ssh_generation.fetch_add(1, Ordering::Relaxed);
        let hook_conn_id = connection_id.to_owned();
        let routes_ref = Arc::clone(&self.remote_routes);
        let on_forwarded_tcpip = Arc::new(
            move |channel: russh::Channel<client::Msg>,
                  connected_address: String,
                  connected_port: u32,
                  _originator_address: String,
                  _originator_port: u32,
                  reply: client::ChannelOpenHandle| {
                let maybe_route = routes_ref.lock().ok().and_then(|routes| {
                    find_remote_route(
                        &routes,
                        &hook_conn_id,
                        ssh_gen,
                        &connected_address,
                        connected_port,
                    )
                });
                let Some(route) = maybe_route else {
                    // Dropping `reply` sends AdministrativelyProhibited rejection.
                    return;
                };
                tokio::spawn(async move {
                    if route.socks5 {
                        if *route.shutdown.borrow() {
                            reply
                                .reject(ChannelOpenFailure::AdministrativelyProhibited)
                                .await;
                            return;
                        }
                        reply.accept().await;
                        let mut channel_stream = channel.into_stream();
                        let mut shutdown = route.shutdown.clone();
                        let target_result = {
                            let negotiate = socks5::negotiate(&mut channel_stream);
                            tokio::pin!(negotiate);
                            let mut wait_shutdown = shutdown.clone();
                            tokio::select! {
                                result = &mut negotiate => result,
                                _ = async move {
                                    while !*wait_shutdown.borrow() {
                                        if wait_shutdown.changed().await.is_err() {
                                            break;
                                        }
                                    }
                                } => return,
                            }
                        };
                        let Ok(local_stream) = target_result else {
                            return;
                        };
                        if *route.shutdown.borrow() {
                            return;
                        }
                        route.active_connections.fetch_add(1, Ordering::Relaxed);
                        let _guard = ActiveConnGuard(Arc::clone(&route.active_connections));
                        let _ = bridge_streams(
                            local_stream,
                            channel_stream,
                            Arc::clone(&route.bytes_up),
                            Arc::clone(&route.bytes_down),
                            &mut shutdown,
                        )
                        .await;
                        return;
                    }
                    let connect_res = tokio::time::timeout(
                        Duration::from_secs(5),
                        TcpStream::connect((route.local_host.as_str(), route.local_port)),
                    )
                    .await;
                    let Ok(Ok(local_stream)) = connect_res else {
                        reply.reject(ChannelOpenFailure::ConnectFailed).await;
                        return;
                    };
                    if *route.shutdown.borrow() {
                        reply
                            .reject(ChannelOpenFailure::AdministrativelyProhibited)
                            .await;
                        return;
                    }
                    let _ = local_stream.set_nodelay(true);
                    reply.accept().await;
                    route.active_connections.fetch_add(1, Ordering::Relaxed);
                    let _guard = ActiveConnGuard(Arc::clone(&route.active_connections));
                    let mut shutdown = route.shutdown.clone();
                    let _ = bridge_streams(
                        local_stream,
                        channel.into_stream(),
                        Arc::clone(&route.bytes_up),
                        Arc::clone(&route.bytes_down),
                        &mut shutdown,
                    )
                    .await;
                });
            },
        );

        let disc_conn_id = connection_id.to_owned();
        let disc_routes = Arc::clone(&self.remote_routes);
        let disc_entries = Arc::clone(&self.entries);
        let disc_pool = Arc::clone(&self.ssh_pool);
        let on_disconnect = Arc::new(move || {
            if let Ok(mut routes) = disc_routes.lock() {
                routes.retain(|_, route| {
                    !(route.connection_id == disc_conn_id && route.ssh_generation == ssh_gen)
                });
            }
            if let Ok(mut entries) = disc_entries.lock() {
                for entry in entries.values_mut() {
                    if entry.connection_id == disc_conn_id
                        && entry.ssh_generation == Some(ssh_gen)
                        && matches!(entry.status, PortForwardStatus::Running)
                    {
                        entry.status = PortForwardStatus::Error {
                            message: "SSH 连接已断开".into(),
                            port_in_use: false,
                        };
                        entry.warning = None;
                        entry.started_at = None;
                        entry.ssh_generation = None;
                        entry.remote_cancel = None;
                        if let Some(tx) = entry.shutdown.take() {
                            let _ = tx.send(true);
                        }
                    }
                }
            }
            let pool_ref = Arc::clone(&disc_pool);
            let pool_conn_id = disc_conn_id.clone();
            tokio::spawn(async move {
                let removed = {
                    let mut guard = pool_ref.lock().await;
                    if let Some(current) = guard.get(&pool_conn_id)
                        && current.generation == ssh_gen
                    {
                        guard.remove(&pool_conn_id)
                    } else {
                        None
                    }
                };
                if let Some(pooled) = removed {
                    disconnect_jump_handles(pooled.jump_handles).await;
                }
            });
        });

        let hooks = SshForwardHooks {
            on_forwarded_tcpip: Some(on_forwarded_tcpip),
            on_disconnect: Some(on_disconnect),
        };
        let auth = connect_authenticated_with_hops(
            conn,
            hops,
            keepalive_secs,
            &self.known_hosts_path,
            hooks,
            None,
        )
        .await?;
        let arc = Arc::new(auth.handle);
        if !connection_id.is_empty() {
            pool.insert(
                connection_id.to_owned(),
                PooledSshHandle {
                    generation: ssh_gen,
                    route_signature,
                    handle: Arc::clone(&arc),
                    jump_handles: auth.jump_handles,
                },
            );
        } else {
            tokio::spawn(disconnect_jump_handles(auth.jump_handles));
        }
        Ok((ssh_gen, arc))
    }

    fn record_error(
        &self,
        entry_key: &ForwardInstanceKey,
        generation: u64,
        message: String,
        port_in_use: bool,
    ) {
        if let Ok(mut entries) = self.entries.lock()
            && let Some(entry) = entries.get_mut(entry_key)
            && entry.generation == generation
        {
            entry.status = PortForwardStatus::Error {
                message,
                port_in_use,
            };
            entry.warning = None;
            entry.started_at = None;
            entry.ssh_generation = None;
            entry.shutdown = None;
            entry.done = None;
            entry.remote_cancel = None;
        }
    }

    fn stop_inner(&self, entry_key: &ForwardInstanceKey, maybe_prune_pool: bool) {
        let (shutdown, done, remote_cancel, conn_id) = {
            let Ok(mut entries) = self.entries.lock() else {
                return;
            };
            let Some(entry) = entries.get_mut(entry_key) else {
                return;
            };
            entry.generation = entry.generation.saturating_add(1);
            entry.status = PortForwardStatus::Stopped;
            entry.warning = None;
            entry.started_at = None;
            entry.ssh_generation = None;
            (
                entry.shutdown.take(),
                entry.done.take(),
                entry.remote_cancel.take(),
                entry.connection_id.clone(),
            )
        };

        if let Ok(mut routes) = self.remote_routes.lock() {
            routes.remove(entry_key);
        }
        if let Some(tx) = shutdown {
            let _ = tx.send(true);
        }
        if let Some(cancel) = remote_cancel
            && !cancel.handle.is_closed()
            && let Ok(rt) = ssh_runtime()
        {
            let _ = rt.block_on(async {
                tokio::time::timeout(
                    Duration::from_millis(800),
                    cancel
                        .handle
                        .cancel_tcpip_forward(cancel.remote_host, u32::from(cancel.remote_port)),
                )
                .await
            });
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
            let pooled = rt.block_on(async { self.ssh_pool.lock().await.remove(connection_id) });
            if let Some(pooled) = pooled {
                rt.block_on(async {
                    let _ = tokio::time::timeout(
                        Duration::from_millis(400),
                        pooled.handle.disconnect(
                            Disconnect::ByApplication,
                            "port forward stopped",
                            "en",
                        ),
                    )
                    .await;
                    disconnect_jump_handles(pooled.jump_handles).await;
                });
            }
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
enum BindScope {
    Any,
    Loopback,
    Specific(String),
}

fn normalize_bind_host(host: &str) -> BindScope {
    match host.trim().to_ascii_lowercase().as_str() {
        "" | "0.0.0.0" | "::" | "[::]" | "*" => BindScope::Any,
        "127.0.0.1" | "localhost" | "::1" | "[::1]" => BindScope::Loopback,
        other => BindScope::Specific(other.to_owned()),
    }
}

pub fn bind_hosts_overlap(a: &str, b: &str) -> bool {
    let na = normalize_bind_host(a);
    let nb = normalize_bind_host(b);
    na == BindScope::Any || nb == BindScope::Any || na == nb
}

fn find_remote_route(
    routes: &HashMap<ForwardInstanceKey, RemoteForwardRoute>,
    connection_id: &str,
    ssh_generation: u64,
    connected_address: &str,
    connected_port: u32,
) -> Option<RemoteForwardRoute> {
    let candidates: Vec<&RemoteForwardRoute> = routes
        .values()
        .filter(|route| {
            route.connection_id == connection_id
                && route.ssh_generation == ssh_generation
                && u32::from(route.remote_port) == connected_port
                && !*route.shutdown.borrow()
        })
        .collect();
    if candidates.is_empty() {
        return None;
    }

    let target = normalize_bind_host(connected_address);
    if let Some(route) = candidates
        .iter()
        .find(|route| normalize_bind_host(&route.remote_host) == target)
    {
        return Some((*route).clone());
    }
    if let Some(route) = candidates
        .iter()
        .find(|route| normalize_bind_host(&route.remote_host) == BindScope::Any)
    {
        return Some((*route).clone());
    }
    if candidates.len() == 1 {
        return Some(candidates[0].clone());
    }
    None
}

fn build_remote_listen_probe_cmd(port: u16) -> String {
    format!(
        "if command -v ss >/dev/null 2>&1; then ss -tlnH \"sport = :{port}\" 2>/dev/null; \
         elif command -v netstat >/dev/null 2>&1; then netstat -tln 2>/dev/null | grep -E '[:.]{port}([[:space:]]|$)'; \
         elif [ -r /proc/net/tcp ]; then \
           awk 'NR>1 && $4==\"0A\" {{print \"PROC4 \" $2}}' /proc/net/tcp 2>/dev/null; \
           [ -r /proc/net/tcp6 ] && awk 'NR>1 && $4==\"0A\" {{print \"PROC6 \" $2}}' /proc/net/tcp6 2>/dev/null; \
         fi"
    )
}

fn build_remote_denied_probe_cmd(port: u16) -> String {
    format!(
        "printf 'UID=%s\\n' \"$(id -u 2>/dev/null)\"; \
         echo LISTEN_BEGIN; {}; echo LISTEN_END; \
         echo SSHD_BEGIN; \
         out=$(sshd -T 2>/dev/null); \
         if [ -n \"$out\" ]; then \
           echo SSHD_SRC=effective; \
           printf '%s\\n' \"$out\" | grep -iE '^(allowtcpforwarding|gatewayports|permitlisten) '; \
         else \
           echo SSHD_SRC=file; \
           grep -hsiE '^[[:space:]]*(AllowTcpForwarding|GatewayPorts|PermitListen)[[:space:]]' \
             $(find /etc/ssh/sshd_config.d -maxdepth 1 -type f -name '*.conf' 2>/dev/null) \
             /etc/ssh/sshd_config 2>/dev/null; \
         fi; \
         echo SSHD_END",
        build_remote_listen_probe_cmd(port),
    )
}

fn normalize_listen_host(raw: &str) -> BindScope {
    let mut host = raw.trim();
    host = host
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or(host);
    if let Some((before_zone, _)) = host.split_once('%') {
        host = before_zone;
    }
    let lower = host.to_ascii_lowercase();
    let host = lower.strip_prefix("::ffff:").unwrap_or(&lower);
    if host.starts_with("127.") {
        return BindScope::Loopback;
    }
    normalize_bind_host(host)
}

fn parse_proc_ipv4(ip_hex: &str) -> BindScope {
    if ip_hex == "00000000" {
        BindScope::Any
    } else if ip_hex.eq_ignore_ascii_case("0100007F")
        || ip_hex.eq_ignore_ascii_case("7F000001")
        || (ip_hex.len() == 8 && ip_hex[6..8].eq_ignore_ascii_case("7F"))
    {
        BindScope::Loopback
    } else {
        BindScope::Specific(ip_hex.to_ascii_lowercase())
    }
}

fn parse_proc_ipv6(ip_hex: &str) -> BindScope {
    if ip_hex.len() == 32 && ip_hex.bytes().all(|b| b == b'0') {
        BindScope::Any
    } else if ip_hex.eq_ignore_ascii_case("00000000000000000000000001000000")
        || ip_hex.eq_ignore_ascii_case("00000000000000000000000000000001")
        || ip_hex.eq_ignore_ascii_case("0000000000000000FFFF00000100007F")
    {
        BindScope::Loopback
    } else {
        BindScope::Specific(ip_hex.to_ascii_lowercase())
    }
}

fn parse_listening_scopes(output: &str, target_port: u16) -> Vec<BindScope> {
    let mut scopes = Vec::new();
    for raw_line in output.lines() {
        let line = raw_line.trim();
        if line.is_empty() {
            continue;
        }
        if let Some(addr) = line.strip_prefix("PROC4 ") {
            if let Some((ip_hex, port_hex)) = addr.trim().rsplit_once(':')
                && u16::from_str_radix(port_hex, 16) == Ok(target_port)
            {
                scopes.push(parse_proc_ipv4(ip_hex));
            }
            continue;
        }
        if let Some(addr) = line.strip_prefix("PROC6 ") {
            if let Some((ip_hex, port_hex)) = addr.trim().rsplit_once(':')
                && u16::from_str_radix(port_hex, 16) == Ok(target_port)
            {
                scopes.push(parse_proc_ipv6(ip_hex));
            }
            continue;
        }
        let parts: Vec<&str> = line.split_whitespace().collect();
        if parts.len() < 4 || !parts.contains(&"LISTEN") {
            continue;
        }
        let local = parts[3];
        let (raw_host, port_str) = if let Some((h, p)) = local.rsplit_once(':')
            && p.parse::<u16>().is_ok()
        {
            (h, p)
        } else if let Some((h, p)) = local.rsplit_once('.')
            && p.parse::<u16>().is_ok()
        {
            (h, p)
        } else {
            continue;
        };
        if port_str.parse::<u16>() == Ok(target_port) {
            scopes.push(normalize_listen_host(raw_host));
        }
    }
    scopes
}

fn extract_section<'a>(output: &'a str, begin_marker: &str, end_marker: &str) -> String {
    let mut in_section = false;
    let mut lines = Vec::new();
    for line in output.lines() {
        let trimmed = line.trim();
        if trimmed == begin_marker {
            in_section = true;
            continue;
        }
        if trimmed == end_marker {
            break;
        }
        if in_section {
            lines.push(line);
        }
    }
    lines.join("\n")
}

fn diagnose_denied_output(output: Option<&str>, remote_port: u16) -> (CoreError, bool) {
    let fallback = (
        CoreError::Validation(format!(
            "远端端口 {remote_port} 被占用或服务器拒绝转发（请检查 AllowTcpForwarding）"
        )),
        true,
    );
    let Some(output) = output else {
        return fallback;
    };

    let uid = output
        .lines()
        .find_map(|line| line.trim().strip_prefix("UID="))
        .and_then(|val| val.trim().parse::<u32>().ok());
    let listen_section = extract_section(output, "LISTEN_BEGIN", "LISTEN_END");
    let sshd_section = extract_section(output, "SSHD_BEGIN", "SSHD_END");

    let mut is_effective = false;
    let mut allow_tcp_vals: Vec<String> = Vec::new();
    let mut permit_listen_vals: Vec<String> = Vec::new();
    for raw in sshd_section.lines() {
        let trimmed = raw.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if let Some(src) = trimmed.strip_prefix("SSHD_SRC=") {
            is_effective = src.trim() == "effective";
            continue;
        }
        let mut parts = trimmed.split_whitespace();
        let Some(key) = parts.next() else {
            continue;
        };
        let Some(val) = parts.next() else {
            continue;
        };
        match key.to_ascii_lowercase().as_str() {
            "allowtcpforwarding" => allow_tcp_vals.push(val.to_ascii_lowercase()),
            "permitlisten" => permit_listen_vals.push(val.to_ascii_lowercase()),
            _ => {}
        }
    }

    if is_effective {
        if let Some(val) = allow_tcp_vals
            .iter()
            .find(|v| matches!(v.as_str(), "no" | "local"))
        {
            return (
                CoreError::Validation(format!("服务器未开启远端转发（AllowTcpForwarding={val}）")),
                false,
            );
        }
        if permit_listen_vals.iter().any(|v| v == "none") {
            return (
                CoreError::Validation("服务器禁止远端端口监听（PermitListen=none）".into()),
                false,
            );
        }
    } else {
        let disallowed = allow_tcp_vals
            .iter()
            .find(|v| matches!(v.as_str(), "no" | "local"));
        let has_allowed = allow_tcp_vals
            .iter()
            .any(|v| matches!(v.as_str(), "yes" | "all" | "remote"));
        if let Some(val) = disallowed
            && !has_allowed
        {
            return (
                CoreError::Validation(format!("服务器未开启远端转发（AllowTcpForwarding={val}）")),
                false,
            );
        }
        if permit_listen_vals.iter().any(|v| v == "none")
            && !permit_listen_vals.iter().any(|v| v != "none")
        {
            return (
                CoreError::Validation("服务器禁止远端端口监听（PermitListen=none）".into()),
                false,
            );
        }
    }

    if remote_port < 1024 && uid.is_some_and(|u| u != 0) {
        return (
            CoreError::Validation(format!(
                "非 root 用户无法监听 1024 以下远端端口（{remote_port}）"
            )),
            true,
        );
    }

    if !parse_listening_scopes(&listen_section, remote_port).is_empty() {
        return (
            CoreError::Validation(format!("远端端口 {remote_port} 已被远端进程占用")),
            true,
        );
    }

    fallback
}

fn gateway_ports_downgraded(
    requested_host: &str,
    listen_output: Option<&str>,
    remote_port: u16,
) -> bool {
    if normalize_bind_host(requested_host) == BindScope::Loopback {
        return false;
    }
    let Some(output) = listen_output else {
        return false;
    };
    let scopes = parse_listening_scopes(output, remote_port);
    !scopes.is_empty() && scopes.iter().all(|scope| *scope == BindScope::Loopback)
}

fn snapshot_from_entry(rule_id: &str, entry: &ActiveEntry) -> PortForwardSnapshot {
    let elapsed_secs = match (&entry.status, entry.started_at) {
        (PortForwardStatus::Running, Some(started)) => started.elapsed().as_secs(),
        _ => 0,
    };
    PortForwardSnapshot {
        rule_id: rule_id.to_owned(),
        connection_id: entry.connection_id.clone(),
        direction: entry.direction,
        local_host: entry.local_host.clone(),
        local_port: entry.local_port,
        remote_host: entry.remote_host.clone(),
        remote_port: entry.remote_port,
        status: entry.status.clone(),
        warning: entry.warning.clone(),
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

async fn copy_counted<R, W>(mut reader: R, mut writer: W, counter: Arc<AtomicU64>) -> io::Result<()>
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

pub fn next_free_remote_port(from_port: u16, excluded: &[u16]) -> Option<u16> {
    let start = from_port.saturating_add(1).max(1024);
    for port in start..=u16::MAX {
        if !excluded.contains(&port) {
            return Some(port);
        }
    }
    for port in 1024..start {
        if port != from_port && !excluded.contains(&port) {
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

    #[derive(Clone, Default)]
    struct TestServerBehavior {
        deny_tcpip_forward: bool,
        exec_reply: Option<String>,
    }

    #[derive(Default)]
    struct DirectTcpipServer {
        behavior: TestServerBehavior,
    }

    #[derive(Default)]
    struct DirectTcpipHandler {
        behavior: TestServerBehavior,
        remote_listeners:
            HashMap<(String, u32), (watch::Sender<bool>, tokio::task::JoinHandle<()>)>,
    }

    impl Drop for DirectTcpipHandler {
        fn drop(&mut self) {
            for (_, (tx, _)) in self.remote_listeners.drain() {
                let _ = tx.send(true);
            }
        }
    }

    impl server::Server for DirectTcpipServer {
        type Handler = DirectTcpipHandler;

        fn new_client(&mut self, _: Option<std::net::SocketAddr>) -> Self::Handler {
            DirectTcpipHandler {
                behavior: self.behavior.clone(),
                remote_listeners: HashMap::new(),
            }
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

        async fn channel_open_session(
            &mut self,
            _channel: Channel<Msg>,
            reply: server::ChannelOpenHandle,
            _session: &mut Session,
        ) -> Result<(), Self::Error> {
            if self.behavior.exec_reply.is_some() {
                reply.accept().await;
            }
            Ok(())
        }

        async fn exec_request(
            &mut self,
            channel: russh::ChannelId,
            _data: &[u8],
            session: &mut Session,
        ) -> Result<(), Self::Error> {
            if let Some(reply_text) = &self.behavior.exec_reply {
                let _ = session.channel_success(channel);
                let _ = session.data(channel, reply_text.as_bytes().to_vec());
                let _ = session.eof(channel);
                let _ = session.exit_status_request(channel, 0);
                let _ = session.close(channel);
                Ok(())
            } else {
                session.channel_failure(channel)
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

        async fn tcpip_forward(
            &mut self,
            address: &str,
            port: &mut u32,
            session: &mut Session,
        ) -> Result<bool, Self::Error> {
            if self.behavior.deny_tcpip_forward {
                return Ok(false);
            }
            let bind_host = match address.trim() {
                "" | "localhost" | "0.0.0.0" => "127.0.0.1",
                other => other,
            };
            let Ok(bind_port) = u16::try_from(*port) else {
                return Ok(false);
            };
            let Ok(listener) = TcpListener::bind((bind_host, bind_port)).await else {
                return Ok(false);
            };
            if *port == 0 {
                *port = u32::from(listener.local_addr().map(|a| a.port()).unwrap_or(0));
            }
            let listen_port = *port;
            let connected_addr = if address.trim().is_empty() {
                "127.0.0.1".to_owned()
            } else {
                address.to_owned()
            };
            let (tx, mut rx) = watch::channel(false);
            let session_handle = session.handle();
            let join = tokio::spawn(async move {
                loop {
                    tokio::select! {
                        _ = rx.changed() => break,
                        accepted = listener.accept() => {
                            let Ok((mut peer_stream, peer_addr)) = accepted else {
                                break;
                            };
                            let handle_clone = session_handle.clone();
                            let addr_clone = connected_addr.clone();
                            tokio::spawn(async move {
                                if let Ok(channel) = handle_clone
                                    .channel_open_forwarded_tcpip(
                                        addr_clone,
                                        listen_port,
                                        peer_addr.ip().to_string(),
                                        u32::from(peer_addr.port()),
                                    )
                                    .await
                                {
                                    let mut ch_stream = channel.into_stream();
                                    let _ = tokio::io::copy_bidirectional(
                                        &mut peer_stream,
                                        &mut ch_stream,
                                    )
                                    .await;
                                }
                            });
                        }
                    }
                }
            });
            if let Some((old_tx, old_join)) = self
                .remote_listeners
                .insert((address.to_owned(), listen_port), (tx, join))
            {
                let _ = old_tx.send(true);
                let _ = old_join.await;
            }
            Ok(true)
        }

        async fn cancel_tcpip_forward(
            &mut self,
            address: &str,
            port: u32,
            _session: &mut Session,
        ) -> Result<bool, Self::Error> {
            if let Some((tx, join)) = self.remote_listeners.remove(&(address.to_owned(), port)) {
                let _ = tx.send(true);
                let _ = join.await;
                Ok(true)
            } else {
                Ok(false)
            }
        }
    }

    fn start_test_ssh_server_with(
        kh_path: &Path,
        behavior: TestServerBehavior,
    ) -> (Connection, tokio::task::JoinHandle<()>) {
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
                let mut srv = DirectTcpipServer { behavior };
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

    fn start_test_ssh_server(kh_path: &Path) -> (Connection, tokio::task::JoinHandle<()>) {
        start_test_ssh_server_with(kh_path, TestServerBehavior::default())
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
            direction: PortForwardDirection::Local,
            kind: PortForwardKind::Fixed,
            local_host: "127.0.0.1".into(),
            local_port,
            remote_host: "127.0.0.1".into(),
            remote_port: echo_port,
            auto_start: false,
            open_browser: false,
            ..Default::default()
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
    fn forwards_reverse_tcp_traffic_over_ssh_tracks_bytes_and_cancels_cleanly() {
        let dir = tempfile::tempdir().unwrap();
        let kh_path = dir.path().join("known_hosts");
        let (conn, ssh_task) = start_test_ssh_server(&kh_path);
        let rt = ssh_runtime().unwrap();

        let (local_service_port, echo_task) = rt.block_on(async {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let port = listener.local_addr().unwrap().port();
            let task = tokio::spawn(async move {
                while let Ok((mut sock, _)) = listener.accept().await {
                    tokio::spawn(async move {
                        let mut buf = [0u8; 256];
                        loop {
                            match sock.read(&mut buf).await {
                                Ok(0) | Err(_) => break,
                                Ok(n) => {
                                    if sock.write_all(&buf[..n]).await.is_err() {
                                        break;
                                    }
                                }
                            }
                        }
                    });
                }
            });
            (port, task)
        });

        let remote_port = reserve_free_port();
        let manager = PortForwardManager::with_known_hosts_path(&kh_path);
        let rule = PortForwardRule {
            id: "rule-remote".into(),
            connection_id: conn.id.clone(),
            name: "Reverse Echo".into(),
            direction: PortForwardDirection::Remote,
            local_host: "127.0.0.1".into(),
            local_port: local_service_port,
            remote_host: "127.0.0.1".into(),
            remote_port,
            auto_start: false,
            open_browser: false,
            ..Default::default()
        };

        manager.start(&rule, &conn, 30).unwrap();
        let snap = manager.snapshot("rule-remote").unwrap();
        assert_eq!(snap.status, PortForwardStatus::Running);
        assert_eq!(snap.direction, PortForwardDirection::Remote);
        assert_eq!(
            manager.occupied_remote_ports_for_connection(&conn.id),
            vec![remote_port]
        );
        assert!(!manager.occupied_local_ports().contains(&local_service_port));

        let reply = rt.block_on(async {
            let mut client = TcpStream::connect(("127.0.0.1", remote_port))
                .await
                .unwrap();
            client.write_all(b"reverse-tunnel").await.unwrap();
            client.shutdown().await.unwrap();
            let mut buf = Vec::new();
            client.read_to_end(&mut buf).await.unwrap();
            buf
        });
        assert_eq!(reply, b"reverse-tunnel");

        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline {
            let snap = manager.snapshot("rule-remote").unwrap();
            if snap.bytes_up >= 14 && snap.bytes_down >= 14 {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let snap = manager.snapshot("rule-remote").unwrap();
        assert!(snap.bytes_up >= 14);
        assert!(snap.bytes_down >= 14);

        let occupant = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let busy_remote_port = occupant.local_addr().unwrap().port();
        let busy_rule = PortForwardRule {
            id: "rule-remote-busy".into(),
            connection_id: conn.id.clone(),
            name: "Busy Remote".into(),
            direction: PortForwardDirection::Remote,
            local_host: "127.0.0.1".into(),
            local_port: local_service_port,
            remote_host: "127.0.0.1".into(),
            remote_port: busy_remote_port,
            auto_start: false,
            open_browser: false,
            ..Default::default()
        };
        let err = manager.start(&busy_rule, &conn, 30).unwrap_err();
        assert!(err.to_string().contains(&busy_remote_port.to_string()));
        assert!(matches!(
            manager.snapshot("rule-remote-busy").unwrap().status,
            PortForwardStatus::Error {
                port_in_use: true,
                ..
            }
        ));
        drop(occupant);

        manager.stop("rule-remote");
        assert_eq!(
            manager.snapshot("rule-remote").unwrap().status,
            PortForwardStatus::Stopped
        );
        let free_deadline = Instant::now() + Duration::from_secs(1);
        while Instant::now() < free_deadline && !is_local_port_available("127.0.0.1", remote_port) {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(is_local_port_available("127.0.0.1", remote_port));

        manager.start(&rule, &conn, 30).unwrap();
        assert_eq!(
            manager.snapshot("rule-remote").unwrap().status,
            PortForwardStatus::Running
        );
        manager.stop_all();
        assert!(is_local_port_available("127.0.0.1", remote_port));

        echo_task.abort();
        ssh_task.abort();
    }

    #[test]
    fn reverse_socks5_tunnels_tcp_and_enforces_loopback_binding() {
        let dir = tempfile::tempdir().unwrap();
        let kh_path = dir.path().join("known_hosts");
        let (conn, ssh_task) = start_test_ssh_server(&kh_path);
        let rt = ssh_runtime().unwrap();

        let (echo_port, echo_task) = rt.block_on(async {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let port = listener.local_addr().unwrap().port();
            let task = tokio::spawn(async move {
                while let Ok((mut sock, _)) = listener.accept().await {
                    tokio::spawn(async move {
                        let mut buf = [0u8; 256];
                        loop {
                            match sock.read(&mut buf).await {
                                Ok(0) | Err(_) => break,
                                Ok(n) => {
                                    if sock.write_all(&buf[..n]).await.is_err() {
                                        break;
                                    }
                                }
                            }
                        }
                    });
                }
            });
            (port, task)
        });

        let remote_port = reserve_free_port();
        let manager = PortForwardManager::with_known_hosts_path(&kh_path);
        let rule = PortForwardRule {
            id: "rule-reverse-socks".into(),
            connection_id: conn.id.clone(),
            name: "Reverse SOCKS".into(),
            direction: PortForwardDirection::Remote,
            kind: PortForwardKind::Socks5,
            local_host: "127.0.0.1".into(),
            local_port: 0,
            remote_host: "127.0.0.1".into(),
            remote_port,
            auto_start: false,
            open_browser: false,
            ..Default::default()
        };
        manager.start(&rule, &conn, 30).unwrap();
        let snap = manager.snapshot("rule-reverse-socks").unwrap();
        assert_eq!(snap.status, PortForwardStatus::Running);
        assert_eq!(snap.direction, PortForwardDirection::Remote);
        assert!(manager.occupied_local_ports().is_empty());

        let reply = rt.block_on(async {
            let mut client = TcpStream::connect(("127.0.0.1", remote_port))
                .await
                .unwrap();
            client.write_all(&[0x05, 0x01, 0xa0]).await.unwrap();
            let mut method = [0u8; 2];
            client.read_exact(&mut method).await.unwrap();
            assert_eq!(method, [0x05, 0xff]);

            let mut client = TcpStream::connect(("127.0.0.1", remote_port))
                .await
                .unwrap();
            client.write_all(&[0x05, 0x01, 0x00]).await.unwrap();
            let mut method = [0u8; 2];
            client.read_exact(&mut method).await.unwrap();
            assert_eq!(method, [0x05, 0x00]);

            // BIND is not supported by this minimal SOCKS5 server.
            client
                .write_all(&[0x05, 0x02, 0x00, 0x01, 127, 0, 0, 1, 0, 80])
                .await
                .unwrap();
            let mut unsupported = [0u8; 10];
            client.read_exact(&mut unsupported).await.unwrap();
            assert_eq!(&unsupported[..2], &[0x05, 0x07]);
            drop(client);

            let mut client = TcpStream::connect(("127.0.0.1", remote_port))
                .await
                .unwrap();
            client.write_all(&[0x05, 0x01, 0x00]).await.unwrap();
            let mut method = [0u8; 2];
            client.read_exact(&mut method).await.unwrap();
            assert_eq!(method, [0x05, 0x00]);
            let port = echo_port.to_be_bytes();
            client
                .write_all(&[0x05, 0x01, 0x00, 0x01, 127, 0, 0, 1, port[0], port[1]])
                .await
                .unwrap();
            let mut response = [0u8; 10];
            client.read_exact(&mut response).await.unwrap();
            assert_eq!(&response[..2], &[0x05, 0x00]);
            client.write_all(b"reverse-socks").await.unwrap();
            let mut echoed = [0u8; 13];
            client.read_exact(&mut echoed).await.unwrap();
            assert_eq!(&echoed, b"reverse-socks");
            drop(client);

            // Domain requests resolve locally on the client machine.
            let mut client = TcpStream::connect(("127.0.0.1", remote_port))
                .await
                .unwrap();
            client.write_all(&[0x05, 0x01, 0x00]).await.unwrap();
            let mut method = [0u8; 2];
            client.read_exact(&mut method).await.unwrap();
            let mut request = vec![0x05, 0x01, 0x00, 0x03, 9];
            request.extend_from_slice(b"127.0.0.1");
            request.extend_from_slice(&port);
            client.write_all(&request).await.unwrap();
            let mut response = [0u8; 10];
            client.read_exact(&mut response).await.unwrap();
            assert_eq!(&response[..2], &[0x05, 0x00]);
            client.write_all(b"domain").await.unwrap();
            let mut echoed = [0u8; 6];
            client.read_exact(&mut echoed).await.unwrap();
            assert_eq!(&echoed, b"domain");
            drop(client);

            // A failed local dial is reported as SOCKS5 connection refused.
            let closed_port = reserve_free_port().to_be_bytes();
            let mut client = TcpStream::connect(("127.0.0.1", remote_port))
                .await
                .unwrap();
            client.write_all(&[0x05, 0x01, 0x00]).await.unwrap();
            let mut method = [0u8; 2];
            client.read_exact(&mut method).await.unwrap();
            client
                .write_all(&[
                    0x05,
                    0x01,
                    0x00,
                    0x01,
                    127,
                    0,
                    0,
                    1,
                    closed_port[0],
                    closed_port[1],
                ])
                .await
                .unwrap();
            let mut response = [0u8; 10];
            client.read_exact(&mut response).await.unwrap();
            assert_eq!(&response[..2], &[0x05, 0x05]);
            drop(client);
            b"reverse-socks".to_vec()
        });
        assert_eq!(reply, b"reverse-socks");

        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline {
            let snap = manager.snapshot("rule-reverse-socks").unwrap();
            if snap.bytes_up >= 13 && snap.bytes_down >= 13 {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let snap = manager.snapshot("rule-reverse-socks").unwrap();
        assert!(snap.bytes_up >= 13);
        assert!(snap.bytes_down >= 13);

        let invalid = PortForwardRule {
            id: "rule-reverse-socks-public".into(),
            remote_host: "0.0.0.0".into(),
            ..rule.clone()
        };
        let err = manager.start(&invalid, &conn, 30).unwrap_err();
        assert!(err.to_string().contains("回环地址"), "{err}");

        manager.stop("rule-reverse-socks");
        assert_eq!(
            manager.snapshot("rule-reverse-socks").unwrap().status,
            PortForwardStatus::Stopped
        );
        manager.stop_all();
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
    fn parses_listening_scopes_from_ss_netstat_and_proc_net() {
        let sample = "\
LISTEN 0 128 127.0.0.1:3000 0.0.0.0:*
LISTEN 0 128 127.0.0.1:30001 0.0.0.0:*
LISTEN 0 128 [::1]:3000 [::]:*
LISTEN 0 128 127.0.0.1%lo:3000 0.0.0.0:*
LISTEN 0 128 [::ffff:127.0.0.1]:3000 [::ffff:*]:*
tcp        0      0 0.0.0.0:3000            0.0.0.0:*               LISTEN
tcp4       0      0 127.0.0.1.3000          *.*                     LISTEN
tcp6       0      0 :::3000                 :::*                    LISTEN
PROC4 0100007F:0BB8
PROC4 00000000:0BB8
PROC4 0100007F:7531
PROC6 00000000000000000000000001000000:0BB8
PROC6 00000000000000000000000000000000:0BB8
";
        assert_eq!(
            parse_listening_scopes(sample, 3000),
            vec![
                BindScope::Loopback,
                BindScope::Loopback,
                BindScope::Loopback,
                BindScope::Loopback,
                BindScope::Any,
                BindScope::Loopback,
                BindScope::Any,
                BindScope::Loopback,
                BindScope::Any,
                BindScope::Loopback,
                BindScope::Any,
            ]
        );
    }

    #[test]
    fn diagnoses_remote_forward_denied_reasons_and_avoids_ambiguous_file_override() {
        let (err, suggest) = diagnose_denied_output(
            Some(
                "UID=1000\nLISTEN_BEGIN\nLISTEN_END\nSSHD_BEGIN\nSSHD_SRC=effective\nallowtcpforwarding no\nSSHD_END\n",
            ),
            3000,
        );
        assert!(err.to_string().contains("AllowTcpForwarding=no"));
        assert!(!suggest);

        let (err, suggest) = diagnose_denied_output(
            Some(
                "UID=1000\nLISTEN_BEGIN\nLISTEN_END\nSSHD_BEGIN\nSSHD_SRC=effective\nallowtcpforwarding local\nSSHD_END\n",
            ),
            3000,
        );
        assert!(err.to_string().contains("AllowTcpForwarding=local"));
        assert!(!suggest);

        let (err, suggest) = diagnose_denied_output(
            Some(
                "UID=1000\nLISTEN_BEGIN\nLISTEN_END\nSSHD_BEGIN\nSSHD_SRC=file\nAllowTcpForwarding no\nSSHD_END\n",
            ),
            3000,
        );
        assert!(err.to_string().contains("AllowTcpForwarding=no"));
        assert!(!suggest);

        let (err, suggest) = diagnose_denied_output(
            Some(
                "UID=1000\nLISTEN_BEGIN\nLISTEN_END\nSSHD_BEGIN\nSSHD_SRC=file\nAllowTcpForwarding no\nAllowTcpForwarding yes\nSSHD_END\n",
            ),
            3000,
        );
        assert!(err.to_string().contains("请检查 AllowTcpForwarding"));
        assert!(suggest);

        let (err, suggest) = diagnose_denied_output(
            Some(
                "UID=1000\nLISTEN_BEGIN\nLISTEN_END\nSSHD_BEGIN\nSSHD_SRC=effective\npermitlisten none\nSSHD_END\n",
            ),
            3000,
        );
        assert!(err.to_string().contains("PermitListen=none"));
        assert!(!suggest);

        let (err, suggest) = diagnose_denied_output(
            Some("UID=1000\nLISTEN_BEGIN\nLISTEN_END\nSSHD_BEGIN\nSSHD_SRC=file\nSSHD_END\n"),
            80,
        );
        assert!(err.to_string().contains("1024 以下"));
        assert!(suggest);

        let (err, suggest) = diagnose_denied_output(
            Some(
                "UID=1000\nLISTEN_BEGIN\nLISTEN 0 128 127.0.0.1:3000 0.0.0.0:*\nLISTEN_END\nSSHD_BEGIN\nSSHD_SRC=file\nSSHD_END\n",
            ),
            3000,
        );
        assert!(err.to_string().contains("已被远端进程占用"));
        assert!(suggest);

        let (err, suggest) = diagnose_denied_output(None, 3000);
        assert!(err.to_string().contains("请检查 AllowTcpForwarding"));
        assert!(suggest);
    }

    #[test]
    fn detects_gateway_ports_silent_downgrade_only_for_non_loopback_binds() {
        let loopback_only = Some("LISTEN 0 128 127.0.0.1:3000 0.0.0.0:*\n");
        let any_bind = Some("LISTEN 0 128 0.0.0.0:3000 0.0.0.0:*\n");
        assert!(gateway_ports_downgraded("0.0.0.0", loopback_only, 3000));
        assert!(!gateway_ports_downgraded("0.0.0.0", any_bind, 3000));
        assert!(!gateway_ports_downgraded("0.0.0.0", Some(""), 3000));
        assert!(!gateway_ports_downgraded("127.0.0.1", loopback_only, 3000));
    }

    #[test]
    fn diagnoses_allow_tcp_forwarding_and_gateway_ports_over_ssh() {
        // Case A: AllowTcpForwarding=no diagnosed on RequestDenied without port suggestion.
        let dir_a = tempfile::tempdir().unwrap();
        let kh_a = dir_a.path().join("known_hosts");
        let (conn_a, task_a) = start_test_ssh_server_with(
            &kh_a,
            TestServerBehavior {
                deny_tcpip_forward: true,
                exec_reply: Some(
                    "UID=1000\nLISTEN_BEGIN\nLISTEN_END\nSSHD_BEGIN\nSSHD_SRC=effective\nallowtcpforwarding no\nSSHD_END\n"
                        .into(),
                ),
            },
        );
        let mgr_a = PortForwardManager::with_known_hosts_path(&kh_a);
        let rule_a = PortForwardRule {
            id: "rule-denied-allow".into(),
            connection_id: conn_a.id.clone(),
            name: "Denied Remote".into(),
            direction: PortForwardDirection::Remote,
            local_host: "127.0.0.1".into(),
            local_port: 3000,
            remote_host: "127.0.0.1".into(),
            remote_port: 13000,
            auto_start: false,
            open_browser: false,
            ..Default::default()
        };
        let err = mgr_a.start(&rule_a, &conn_a, 30).unwrap_err();
        assert!(err.to_string().contains("AllowTcpForwarding=no"));
        assert_eq!(
            mgr_a.snapshot("rule-denied-allow").unwrap().status,
            PortForwardStatus::Error {
                message: "服务器未开启远端转发（AllowTcpForwarding=no）".into(),
                port_in_use: false,
            }
        );
        mgr_a.stop_all();
        task_a.abort();

        // Case B: Non-loopback 0.0.0.0 request downgraded to 127.0.0.1 attaches GatewayPorts warning.
        let dir_b = tempfile::tempdir().unwrap();
        let kh_b = dir_b.path().join("known_hosts");
        let remote_port = reserve_free_port();
        let (conn_b, task_b) = start_test_ssh_server_with(
            &kh_b,
            TestServerBehavior {
                deny_tcpip_forward: false,
                exec_reply: Some(format!("LISTEN 0 128 127.0.0.1:{remote_port} 0.0.0.0:*\n")),
            },
        );
        let mgr_b = PortForwardManager::with_known_hosts_path(&kh_b);
        let rule_b = PortForwardRule {
            id: "rule-gateway-warn".into(),
            connection_id: conn_b.id.clone(),
            name: "Exposed Remote".into(),
            direction: PortForwardDirection::Remote,
            local_host: "127.0.0.1".into(),
            local_port: 3000,
            remote_host: "0.0.0.0".into(),
            remote_port,
            auto_start: false,
            open_browser: false,
            ..Default::default()
        };
        mgr_b.start(&rule_b, &conn_b, 30).unwrap();
        let snap_b = mgr_b.snapshot("rule-gateway-warn").unwrap();
        assert_eq!(snap_b.status, PortForwardStatus::Running);
        assert!(
            snap_b
                .warning
                .as_deref()
                .is_some_and(|w| w.contains("GatewayPorts"))
        );
        mgr_b.stop_all();
        task_b.abort();
    }

    #[test]
    fn isolates_shared_rule_runtime_state_per_connection() {
        let dir = tempfile::tempdir().unwrap();
        let kh_path = dir.path().join("known_hosts");
        let (mut conn_a, task_a) = start_test_ssh_server(&kh_path);
        conn_a.id = "conn-a".into();
        let (mut conn_b, task_b) = start_test_ssh_server(&kh_path);
        conn_b.id = "conn-b".into();

        let local_port = reserve_free_port();
        let manager = PortForwardManager::with_known_hosts_path(&kh_path);
        let shared_rule = PortForwardRule {
            id: "pf-shared-1".into(),
            scope: kun_proto::PortForwardScope::Shared,
            connection_id: String::new(),
            group: "Cluster".into(),
            name: "App".into(),
            direction: PortForwardDirection::Local,
            kind: PortForwardKind::Fixed,
            local_host: "127.0.0.1".into(),
            local_port,
            remote_host: "127.0.0.1".into(),
            remote_port: 8080,
            auto_start: false,
            open_browser: false,
        };

        manager.start(&shared_rule, &conn_a, 30).unwrap();
        assert_eq!(
            manager
                .snapshot_for("pf-shared-1", "conn-a")
                .unwrap()
                .status,
            PortForwardStatus::Running
        );
        assert!(manager.snapshot_for("pf-shared-1", "conn-b").is_none());
        assert_eq!(manager.running_count_for_connection("conn-a"), 1);
        assert_eq!(manager.running_count_for_connection("conn-b"), 0);
        assert_eq!(
            manager.rule_summary("pf-shared-1"),
            PortForwardRuleSummary {
                running: 1,
                starting: 0,
                error: 0,
            }
        );

        // Starting the same local-port shared rule on conn-b fails with port-in-use
        // without clobbering conn-a's running state.
        let err = manager.start(&shared_rule, &conn_b, 30).unwrap_err();
        assert!(err.to_string().contains(&local_port.to_string()));
        assert_eq!(
            manager
                .snapshot_for("pf-shared-1", "conn-a")
                .unwrap()
                .status,
            PortForwardStatus::Running
        );
        assert!(matches!(
            manager
                .snapshot_for("pf-shared-1", "conn-b")
                .unwrap()
                .status,
            PortForwardStatus::Error {
                port_in_use: true,
                ..
            }
        ));
        assert_eq!(
            manager.rule_summary("pf-shared-1"),
            PortForwardRuleSummary {
                running: 1,
                starting: 0,
                error: 1,
            }
        );

        manager.stop_for_rule_on_connection("pf-shared-1", "conn-a");
        assert_eq!(
            manager
                .snapshot_for("pf-shared-1", "conn-a")
                .unwrap()
                .status,
            PortForwardStatus::Stopped
        );
        assert_eq!(
            manager.rule_summary("pf-shared-1"),
            PortForwardRuleSummary {
                running: 0,
                starting: 0,
                error: 1,
            }
        );
        // Now conn-b can start the shared rule cleanly.
        manager.start(&shared_rule, &conn_b, 30).unwrap();
        assert_eq!(
            manager
                .snapshot_for("pf-shared-1", "conn-b")
                .unwrap()
                .status,
            PortForwardStatus::Running
        );
        assert_eq!(
            manager.active_connection_ids_for_rule("pf-shared-1"),
            vec!["conn-b".to_string()]
        );
        assert_eq!(
            manager.rule_summary("pf-shared-1"),
            PortForwardRuleSummary {
                running: 1,
                starting: 0,
                error: 0,
            }
        );

        manager.stop_all();
        task_a.abort();
        task_b.abort();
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

    #[test]
    fn forwards_local_tcp_traffic_through_jump_host() {
        let dir = tempfile::tempdir().unwrap();
        let kh_path = dir.path().join("known_hosts");
        let (mut bastion, b_task) = start_test_ssh_server(&kh_path);
        bastion.id = "pf-bastion".into();
        let (mut target, t_task) = start_test_ssh_server(&kh_path);
        target.id = "pf-target".into();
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
            id: "rule-jump-echo".into(),
            connection_id: target.id.clone(),
            name: "Jump Echo".into(),
            direction: PortForwardDirection::Local,
            kind: PortForwardKind::Fixed,
            local_host: "127.0.0.1".into(),
            local_port,
            remote_host: "127.0.0.1".into(),
            remote_port: echo_port,
            ..Default::default()
        };

        manager
            .start_with_hops(&rule, &target, &[bastion], 30)
            .unwrap();
        assert_eq!(
            manager.snapshot("rule-jump-echo").unwrap().status,
            PortForwardStatus::Running
        );

        let reply = rt.block_on(async {
            let mut client = TcpStream::connect(("127.0.0.1", local_port)).await.unwrap();
            client.write_all(b"via-bastion").await.unwrap();
            client.shutdown().await.unwrap();
            let mut buf = Vec::new();
            client.read_to_end(&mut buf).await.unwrap();
            buf
        });
        assert_eq!(reply, b"via-bastion");

        manager.stop_all();
        echo_task.abort();
        b_task.abort();
        t_task.abort();
    }
}
