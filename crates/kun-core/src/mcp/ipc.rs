//! Private IPC for typed MCP calls plus unified client/HTTP lifecycle management.
//! The stdio endpoint and its random token are independent of the session daemon
//! and are never sent over stdio.
use super::{
    Broker, Call, CallContext, ClientSnapshot, Event, HttpStatus, MAX_APPROVAL_QUEUE, McpTransport,
    ProgressSink, ProgressUpdate, Record, http, live,
};
use crate::{ConfigStore, CoreError};
use rand::{RngCore, rngs::OsRng};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::VecDeque,
    fs,
    io::{self, Read, Write},
    net::{Ipv4Addr, TcpListener, TcpStream},
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    sync::{Semaphore, mpsc, oneshot},
};
use uuid::Uuid;

// A valid 64 KiB text payload can expand when serialized with escaped
// quotes, backslashes and control characters. Keep room for the envelope.
const MAX_REQUEST: usize = 256 * 1024;
pub(super) const MAX_RESPONSE: usize = 256 * 1024;
const HANDSHAKE: Duration = Duration::from_secs(2);
const CALL_TIMEOUT: Duration = Duration::from_secs(300);
const CALLS_PER_MINUTE: usize = 120;
const HTTP_SESSION_IDLE: Duration = Duration::from_secs(15 * 60);
const MAX_HTTP_SESSIONS: usize = 32;

#[derive(Serialize, Deserialize)]
struct Endpoint {
    port: u16,
    key: [u8; 32],
}

#[derive(Serialize, Deserialize)]
struct IpcEnvelope {
    call: Call,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    trace_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    client: Option<String>,
    #[serde(default)]
    wants_progress: bool,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum IpcFrame {
    Progress { update: ProgressUpdate },
    Done { result: Result<Value, String> },
}

fn endpoint(config: &ConfigStore) -> PathBuf {
    config.config_dir().join("run/mcp.json")
}

struct ClientEntry {
    snapshot: ClientSnapshot,
    trace_id: String,
    last_active: Instant,
    disconnect: Option<oneshot::Sender<()>>,
}

pub(super) struct ClientRegistry {
    entries: Mutex<Vec<ClientEntry>>,
    events: async_channel::Sender<Event>,
}

impl ClientRegistry {
    fn new(events: async_channel::Sender<Event>) -> Self {
        Self {
            entries: Mutex::new(Vec::new()),
            events,
        }
    }

    fn emit(&self, snapshots: Vec<ClientSnapshot>) {
        let _ = self.events.try_send(Event::Clients(snapshots));
    }

    pub(super) fn snapshots(&self) -> Vec<ClientSnapshot> {
        self.entries
            .lock()
            .map(|e| e.iter().map(|r| r.snapshot.clone()).collect())
            .unwrap_or_default()
    }

    fn register_stdio(&self, id: String, disconnect: oneshot::Sender<()>) {
        let snaps = {
            let Ok(mut entries) = self.entries.lock() else {
                return;
            };
            entries.push(ClientEntry {
                snapshot: ClientSnapshot {
                    id: id.clone(),
                    name: "stdio Client".to_owned(),
                    transport: McpTransport::Stdio,
                    session: id,
                    status: "Connected".to_owned(),
                    progress_pct: None,
                    progress_label: None,
                },
                trace_id: crate::call_logs::new_mcp_trace_id(),
                last_active: Instant::now(),
                disconnect: Some(disconnect),
            });
            entries.iter().map(|r| r.snapshot.clone()).collect()
        };
        self.emit(snaps);
    }

    pub(super) fn register_http(&self, id: String, name: String, trace_id: String) {
        let snaps = {
            let Ok(mut entries) = self.entries.lock() else {
                return;
            };
            entries.retain(|r| r.snapshot.id != id);
            while entries
                .iter()
                .filter(|r| r.snapshot.transport == McpTransport::Http)
                .count()
                >= MAX_HTTP_SESSIONS
            {
                let Some((oldest_idx, _)) = entries
                    .iter()
                    .enumerate()
                    .filter(|(_, r)| r.snapshot.transport == McpTransport::Http)
                    .min_by_key(|(_, r)| r.last_active)
                else {
                    break;
                };
                let removed = entries.remove(oldest_idx);
                if let Some(tx) = removed.disconnect {
                    let _ = tx.send(());
                }
            }
            entries.push(ClientEntry {
                snapshot: ClientSnapshot {
                    id: id.clone(),
                    name,
                    transport: McpTransport::Http,
                    session: id,
                    status: "Connected".to_owned(),
                    progress_pct: None,
                    progress_label: None,
                },
                trace_id,
                last_active: Instant::now(),
                disconnect: None,
            });
            entries.iter().map(|r| r.snapshot.clone()).collect()
        };
        self.emit(snaps);
    }

    pub(super) fn attach_http_stream(&self, id: &str) -> Option<oneshot::Receiver<()>> {
        let mut entries = self.entries.lock().ok()?;
        let entry = entries
            .iter_mut()
            .find(|r| r.snapshot.id == id && r.snapshot.transport == McpTransport::Http)?;
        entry.last_active = Instant::now();
        let (tx, rx) = oneshot::channel();
        if let Some(old) = entry.disconnect.replace(tx) {
            let _ = old.send(());
        }
        Some(rx)
    }

    pub(super) fn has_http_session(&self, id: &str) -> bool {
        self.entries
            .lock()
            .ok()
            .is_some_and(|e| {
                e.iter()
                    .any(|r| r.snapshot.id == id && r.snapshot.transport == McpTransport::Http)
            })
    }

    pub(super) fn http_session_info(&self, id: &str) -> Option<(String, String)> {
        let entries = self.entries.lock().ok()?;
        entries
            .iter()
            .find(|r| r.snapshot.id == id && r.snapshot.transport == McpTransport::Http)
            .map(|r| (r.snapshot.name.clone(), r.trace_id.clone()))
    }

    pub(super) fn touch(&self, id: &str, name: Option<String>, status: Option<String>) {
        let snaps = {
            let Ok(mut entries) = self.entries.lock() else {
                return;
            };
            let Some(entry) = entries.iter_mut().find(|r| r.snapshot.id == id) else {
                return;
            };
            entry.last_active = Instant::now();
            let mut changed = false;
            if let Some(n) = name
                && entry.snapshot.name != n
            {
                entry.snapshot.name = n;
                changed = true;
            }
            if let Some(st) = status
                && entry.snapshot.status != st
            {
                entry.snapshot.status = st;
                changed = true;
            }
            if !changed {
                return;
            }
            entries.iter().map(|r| r.snapshot.clone()).collect()
        };
        self.emit(snaps);
    }

    pub(super) fn set_progress(
        &self,
        id: &str,
        pct: Option<u8>,
        label: Option<String>,
        status: Option<String>,
    ) {
        let snaps = {
            let Ok(mut entries) = self.entries.lock() else {
                return;
            };
            let Some(entry) = entries.iter_mut().find(|r| r.snapshot.id == id) else {
                return;
            };
            entry.last_active = Instant::now();
            entry.snapshot.progress_pct = pct;
            entry.snapshot.progress_label = label;
            if let Some(st) = status {
                entry.snapshot.status = st;
            }
            entries.iter().map(|r| r.snapshot.clone()).collect()
        };
        self.emit(snaps);
    }

    pub(super) fn clear_progress(&self, id: &str) {
        let snaps = {
            let Ok(mut entries) = self.entries.lock() else {
                return;
            };
            let Some(entry) = entries.iter_mut().find(|r| r.snapshot.id == id) else {
                return;
            };
            entry.last_active = Instant::now();
            entry.snapshot.progress_pct = None;
            entry.snapshot.progress_label = None;
            entry.snapshot.status = "Connected".to_owned();
            entries.iter().map(|r| r.snapshot.clone()).collect()
        };
        self.emit(snaps);
    }

    fn unregister(&self, id: &str) {
        let snaps = {
            let Ok(mut entries) = self.entries.lock() else {
                return;
            };
            let before = entries.len();
            entries.retain(|r| r.snapshot.id != id);
            if entries.len() == before {
                return;
            }
            entries.iter().map(|r| r.snapshot.clone()).collect()
        };
        self.emit(snaps);
    }

    pub(super) fn disconnect(&self, id: &str) -> bool {
        let (removed, snaps) = {
            let Ok(mut entries) = self.entries.lock() else {
                return false;
            };
            let mut found = None;
            if let Some(pos) = entries.iter().position(|r| r.snapshot.id == id) {
                found = Some(entries.remove(pos));
            }
            let Some(entry) = found else {
                return false;
            };
            if let Some(tx) = entry.disconnect {
                let _ = tx.send(());
            }
            (true, entries.iter().map(|r| r.snapshot.clone()).collect())
        };
        if removed {
            self.emit(snaps);
        }
        removed
    }

    pub(super) fn disconnect_all_http(&self) {
        let snaps = {
            let Ok(mut entries) = self.entries.lock() else {
                return;
            };
            let before = entries.len();
            let mut remaining = Vec::with_capacity(entries.len());
            for entry in entries.drain(..) {
                if entry.snapshot.transport == McpTransport::Http {
                    if let Some(tx) = entry.disconnect {
                        let _ = tx.send(());
                    }
                } else {
                    remaining.push(entry);
                }
            }
            *entries = remaining;
            if entries.len() == before {
                return;
            }
            entries.iter().map(|r| r.snapshot.clone()).collect()
        };
        self.emit(snaps);
    }

    fn sweep_idle_http(&self, idle: Duration) {
        let snaps = {
            let Ok(mut entries) = self.entries.lock() else {
                return;
            };
            let before = entries.len();
            let mut remaining = Vec::with_capacity(entries.len());
            for entry in entries.drain(..) {
                if entry.snapshot.transport == McpTransport::Http
                    && entry.last_active.elapsed() >= idle
                {
                    if let Some(tx) = entry.disconnect {
                        let _ = tx.send(());
                    }
                } else {
                    remaining.push(entry);
                }
            }
            *entries = remaining;
            if entries.len() == before {
                return;
            }
            entries.iter().map(|r| r.snapshot.clone()).collect()
        };
        self.emit(snaps);
    }
}

pub struct Service {
    path: PathBuf,
    active: Arc<AtomicBool>,
    events: async_channel::Sender<Event>,
    http_tx: mpsc::UnboundedSender<http::HttpCommand>,
    _shutdown: oneshot::Sender<()>,
    listener: std::sync::Weak<Listener>,
    runtime: tokio::runtime::Handle,
}

impl Drop for Service {
    fn drop(&mut self) {
        self.active.store(false, Ordering::Release);
        // Wake the desktop receiver on its own thread before tearing down IPC.
        self.events.close();
        let _ = fs::remove_file(&self.path);
        // Dropping the sender immediately cancels the listener and all its tasks.
    }
}

pub(super) struct Listener {
    key: [u8; 32],
    pub(super) broker: Broker,
    pub(super) clients: ClientRegistry,
    http_status: Mutex<HttpStatus>,
    http_config: std::sync::RwLock<Arc<http::HttpConfig>>,
    calls: Mutex<VecDeque<Instant>>,
}

impl Service {
    /// Invalidate handles before a later UI action can re-grant the same profile.
    /// SSH disconnects themselves run on the dedicated broker runtime.
    pub fn refresh_access(&self) {
        if let Some(listener) = self.listener.upgrade() {
            let _guard = self.runtime.enter();
            listener.broker.sweep();
        }
    }

    /// Hot-reload the Streamable HTTP listener after settings change.
    pub fn reload_http(&self) {
        let _ = self.http_tx.send(http::HttpCommand::Reload);
    }

    /// Rotate the Bearer token, invalidate all existing HTTP sessions, and reload HTTP.
    pub fn rotate_http_token(&self) -> Result<String, CoreError> {
        let Some(listener) = self.listener.upgrade() else {
            return Err(CoreError::Internal("MCP service unavailable".to_owned()));
        };
        let token = listener.broker.config.rotate_mcp_http_token()?;
        let _ = self.http_tx.send(http::HttpCommand::TokenRotated(token.clone()));
        Ok(token)
    }

    /// Force-disconnect a connected client (HTTP session or stdio presence stream).
    pub fn disconnect_client(&self, id: &str) -> bool {
        self.listener
            .upgrade()
            .is_some_and(|listener| listener.clients.disconnect(id))
    }

    pub fn http_status(&self) -> HttpStatus {
        self.listener
            .upgrade()
            .and_then(|l| l.http_status.lock().ok().map(|s| s.clone()))
            .unwrap_or(HttpStatus::Disabled)
    }

    pub fn clients_snapshot(&self) -> Vec<ClientSnapshot> {
        self.listener
            .upgrade()
            .map(|l| l.clients.snapshots())
            .unwrap_or_default()
    }

    pub fn live_slots(&self) -> usize {
        self.listener
            .upgrade()
            .map(|l| l.broker.live_len())
            .unwrap_or(0)
    }

    pub fn start(config: ConfigStore) -> io::Result<(Self, async_channel::Receiver<Event>)> {
        Self::start_with_limits(config, live::MAX_LIVE, live::IDLE)
    }

    #[cfg(test)]
    pub(crate) fn live_count(&self) -> usize {
        self.listener.upgrade().map_or(0, |s| s.broker.live.len())
    }

    pub(crate) fn start_with_limits(
        config: ConfigStore,
        limit: usize,
        idle: Duration,
    ) -> io::Result<(Self, async_channel::Receiver<Event>)> {
        let path = endpoint(&config);
        let dir = path.parent().unwrap();
        fs::create_dir_all(dir)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?;
        }
        let socket = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        socket.set_nonblocking(true)?;
        let mut key = [0; 32];
        let mut salt = [0; 32];
        OsRng.fill_bytes(&mut key);
        OsRng.fill_bytes(&mut salt);
        let mut file = tempfile::NamedTempFile::new_in(dir)?;
        serde_json::to_writer(
            &mut file,
            &Endpoint {
                port: socket.local_addr()?.port(),
                key,
            },
        )?;
        file.flush()?;
        let (events, receiver) = async_channel::bounded(256);
        let active = Arc::new(AtomicBool::new(true));
        let state = Arc::new(Listener {
            key,
            broker: Broker {
                config,
                events: events.clone(),
                salt,
                active: active.clone(),
                action: Semaphore::new(MAX_APPROVAL_QUEUE),
                live: live::Registry::new(limit, idle),
            },
            clients: ClientRegistry::new(events.clone()),
            http_status: Mutex::new(HttpStatus::Disabled),
            http_config: std::sync::RwLock::new(Arc::new(http::HttpConfig {
                enabled: false,
                bind: kun_proto::DEFAULT_MCP_HTTP_BIND.to_owned(),
                port: kun_proto::DEFAULT_MCP_HTTP_PORT,
                origin_strict: true,
                allowed_origins: Vec::new(),
                progress_enabled: true,
                token: String::new(),
            })),
            calls: Mutex::new(VecDeque::new()),
        });
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let (shutdown, stop) = oneshot::channel();
        let (http_tx, http_rx) = mpsc::unbounded_channel();
        let listener = {
            let _guard = runtime.enter();
            tokio::net::TcpListener::from_std(socket)?
        };
        let weak = Arc::downgrade(&state);
        let handle = runtime.handle().clone();
        thread::Builder::new()
            .name("kun-mcp".into())
            .spawn(move || {
                runtime.block_on(async {
                    let http_state = state.clone();
                    tokio::select! {
                        _ = stop => (),
                        _ = state.clone().listen(listener) => (),
                        _ = http::supervise(http_state, http_rx) => (),
                        _ = async {
                            let mut timer = tokio::time::interval(idle.min(Duration::from_secs(10)));
                            timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
                            loop {
                                timer.tick().await;
                                state.broker.sweep();
                                state.clients.sweep_idle_http(HTTP_SESSION_IDLE);
                            }
                        } => (),
                    }
                });
                runtime.shutdown_background();
            })?;
        file.persist(&path)?;
        Ok((
            Self {
                path,
                active,
                events,
                http_tx,
                _shutdown: shutdown,
                listener: weak,
                runtime: handle,
            },
            receiver,
        ))
    }
}

impl Listener {
    pub(super) fn set_http_config(&self, cfg: Arc<http::HttpConfig>) {
        if let Ok(mut guard) = self.http_config.write() {
            *guard = cfg;
        }
    }

    pub(super) fn http_config(&self) -> Arc<http::HttpConfig> {
        self.http_config
            .read()
            .map(|g| g.clone())
            .unwrap_or_else(|_| {
                Arc::new(http::HttpConfig {
                    enabled: false,
                    bind: kun_proto::DEFAULT_MCP_HTTP_BIND.to_owned(),
                    port: kun_proto::DEFAULT_MCP_HTTP_PORT,
                    origin_strict: true,
                    allowed_origins: Vec::new(),
                    progress_enabled: true,
                    token: String::new(),
                })
            })
    }

    pub(super) fn set_http_status(&self, status: HttpStatus) {
        if let Ok(mut guard) = self.http_status.lock() {
            if *guard == status {
                return;
            }
            *guard = status.clone();
        }
        let _ = self.broker.events.try_send(Event::HttpStatus(status));
    }

    pub(super) fn list_snapshot_direct(&self) -> Result<Value, &'static str> {
        let state = self.broker.snapshot()?;
        self.broker.list(&state)
    }

    pub(super) fn record_security_event(
        &self,
        action: &'static str,
        code: &'static str,
        summary: String,
        client_label: String,
    ) {
        let client = crate::call_logs::sanitize_label(&client_label, 64)
            .unwrap_or_else(|| "HTTP Client".to_owned());
        let entry = crate::call_logs::CallLogEntry {
            id: Uuid::new_v4().to_string(),
            trace_id: None,
            created_at_ms: jiff::Timestamp::now().as_millisecond(),
            host: String::new(),
            action: action.to_owned(),
            summary: crate::call_logs::sanitize_label(&summary, 240).unwrap_or_default(),
            status: crate::call_logs::status_from_mcp_code(code),
            duration_ms: 1,
            client: client.clone(),
            model: None,
            switched_user: None,
            raw_status: Some(code.to_owned()),
            transport: Some(McpTransport::Http.as_str().to_owned()),
            queue_wait_ms: None,
        };
        let _ = crate::call_logs::append(
            self.broker.config.config_dir(),
            crate::call_logs::CallLogKind::Mcp,
            entry,
            self.broker.config.load_call_log_retention(),
        );
        let _ = self.broker.events.try_send(Event::Record(Record {
            trace_id: None,
            client: Some(client),
            transport: McpTransport::Http,
            tool: action,
            server: None,
            status: code,
            duration_ms: 1,
            queue_wait_ms: 0,
            detail: Some(summary),
        }));
    }

    pub(super) async fn execute_call(
        &self,
        call: &Call,
        transport: McpTransport,
        raw_trace_id: Option<String>,
        raw_client: Option<String>,
        _client_id: Option<&str>,
        progress: Option<ProgressSink>,
    ) -> Result<Value, &'static str> {
        let trace_id = raw_trace_id.as_deref().and_then(crate::call_logs::sanitize_id);
        let client = raw_client
            .as_deref()
            .and_then(|name| crate::call_logs::sanitize_label(name, 64));
        let mut server = None;
        let mut detail = None;
        let mut ctx = CallContext::new(client.clone(), transport, progress);
        let started = Instant::now();
        let result = if self.rate_limited() {
            Err("RATE_LIMITED")
        } else {
            self.broker
                .invoke(call, &mut ctx, &mut server, &mut detail)
                .await
        };
        let duration_ms = started.elapsed().as_millis().min(u64::MAX as u128) as u64;
        let queue_wait_ms = ctx.queue_wait_ms;
        self.log_call_result(
            call.name(),
            transport,
            trace_id,
            client,
            server,
            detail,
            duration_ms,
            queue_wait_ms,
            &result,
        );
        result
    }

    #[allow(clippy::too_many_arguments)]
    fn log_call_result(
        &self,
        tool: &'static str,
        transport: McpTransport,
        trace_id: Option<String>,
        client: Option<String>,
        server: Option<String>,
        detail: Option<String>,
        duration_ms: u64,
        queue_wait_ms: u64,
        result: &Result<Value, &'static str>,
    ) {
        let status = match result {
            Ok(value) if value["success"] == false => "ACTION_FAILED",
            Ok(_) => "OK",
            Err(code) => *code,
        };
        let entry = crate::call_logs::CallLogEntry {
            id: Uuid::new_v4().to_string(),
            trace_id: trace_id.clone(),
            created_at_ms: jiff::Timestamp::now().as_millisecond(),
            host: server.clone().unwrap_or_default(),
            action: tool.to_owned(),
            summary: detail.clone().unwrap_or_default(),
            status: crate::call_logs::status_from_mcp_code(status),
            duration_ms,
            client: client
                .clone()
                .unwrap_or_else(|| "MCP Client".to_owned()),
            model: None,
            switched_user: None,
            raw_status: Some(status.to_owned()),
            transport: Some(transport.as_str().to_owned()),
            queue_wait_ms: (queue_wait_ms > 0).then_some(queue_wait_ms),
        };
        let _ = crate::call_logs::append(
            self.broker.config.config_dir(),
            crate::call_logs::CallLogKind::Mcp,
            entry,
            self.broker.config.load_call_log_retention(),
        );
        let _ = self.broker.events.try_send(Event::Record(Record {
            trace_id,
            client,
            transport,
            tool,
            server,
            status,
            duration_ms,
            queue_wait_ms,
            detail,
        }));
    }

    async fn listen(self: Arc<Self>, socket: tokio::net::TcpListener) {
        let slots = Arc::new(Semaphore::new(24));
        loop {
            let Ok((stream, addr)) = socket.accept().await else {
                tokio::time::sleep(Duration::from_millis(100)).await;
                continue;
            };
            if !addr.ip().is_loopback() {
                continue;
            }
            let Ok(permit) = slots.clone().try_acquire_owned() else {
                continue;
            };
            let state = self.clone();
            tokio::spawn(async move {
                let _permit = permit;
                let _ = state.handle(stream).await;
            });
        }
    }

    fn rate_limited(&self) -> bool {
        let Ok(mut calls) = self.calls.lock() else {
            return true;
        };
        while calls
            .front()
            .is_some_and(|t| t.elapsed() >= Duration::from_secs(60))
        {
            calls.pop_front();
        }
        if calls.len() >= CALLS_PER_MINUTE {
            return true;
        }
        calls.push_back(Instant::now());
        false
    }

    async fn handle(&self, mut stream: tokio::net::TcpStream) -> io::Result<()> {
        let request = tokio::time::timeout(HANDSHAKE, async {
            let mut key = [0; 32];
            stream.read_exact(&mut key).await?;
            if key != self.key {
                return Err(io::ErrorKind::PermissionDenied.into());
            }
            let len = stream.read_u32().await? as usize;
            if len > MAX_REQUEST {
                return Err(io::ErrorKind::InvalidData.into());
            }
            let mut buf = vec![0; len];
            stream.read_exact(&mut buf).await?;
            Ok::<_, io::Error>(buf)
        })
        .await??;
        if request.is_empty() {
            // One presence stream per stdio process. Closing it grants nothing.
            let id = format!("stdio_{}", &Uuid::new_v4().simple().to_string()[..8]);
            let (tx, rx) = oneshot::channel();
            self.clients.register_stdio(id.clone(), tx);
            tokio::select! {
                _ = stream.read_u8() => (),
                _ = rx => (),
            }
            self.clients.unregister(&id);
            return Ok(());
        }
        let (call, raw_trace_id, raw_client, wants_progress) =
            match serde_json::from_slice::<IpcEnvelope>(&request) {
                Ok(envelope) => (
                    envelope.call,
                    envelope.trace_id,
                    envelope.client,
                    envelope.wants_progress,
                ),
                Err(_) => (serde_json::from_slice::<Call>(&request)?, None, None, false),
            };
        let trace_id = raw_trace_id.as_deref().and_then(crate::call_logs::sanitize_id);
        let client = raw_client
            .as_deref()
            .and_then(|name| crate::call_logs::sanitize_label(name, 64));

        // Check stdio channel switch in settings.
        let stdio_enabled = self
            .broker
            .config
            .ssh_snapshot()
            .map(|s| s.settings.mcp_enabled && s.settings.mcp_stdio_enabled)
            .unwrap_or(false);

        let (prog_tx, prog_rx) = mpsc::unbounded_channel::<ProgressUpdate>();
        let progress_sink: Option<ProgressSink> = wants_progress.then(|| {
            Arc::new(move |update: ProgressUpdate| {
                let _ = prog_tx.send(update);
            }) as ProgressSink
        });

        let mut server = None;
        let mut detail = None;
        let mut ctx = CallContext::new(client.clone(), McpTransport::Stdio, progress_sink);
        let started = Instant::now();
        let (mut rd, wr) = stream.into_split();

        enum WriteEnd {
            Direct(tokio::net::tcp::OwnedWriteHalf),
            Forwarded(tokio::task::JoinHandle<tokio::net::tcp::OwnedWriteHalf>),
        }

        let write_end = if wants_progress {
            let mut wr = wr;
            let mut prog_rx = prog_rx;
            WriteEnd::Forwarded(tokio::spawn(async move {
                while let Some(update) = prog_rx.recv().await {
                    let frame = IpcFrame::Progress { update };
                    if let Ok(mut line) = serde_json::to_vec(&frame) {
                        line.push(b'\n');
                        if tokio::time::timeout(HANDSHAKE, wr.write_all(&line))
                            .await
                            .is_err()
                        {
                            break;
                        }
                    }
                }
                wr
            }))
        } else {
            drop(prog_rx);
            WriteEnd::Direct(wr)
        };

        let result = if !stdio_enabled {
            Err("MCP_DISABLED")
        } else if self.rate_limited() {
            Err("RATE_LIMITED")
        } else {
            // A disconnected/cancelled child must not leave a live prompt or
            // dispatch a command later on. An already sent action may still run.
            tokio::select! {
                biased;
                _ = rd.read_u8() => Err("CANCELLED"),
                result = self.broker.invoke(&call, &mut ctx, &mut server, &mut detail) => result,
            }
        };
        drop(ctx.progress);
        let duration_ms = started.elapsed().as_millis().min(u64::MAX as u128) as u64;
        self.log_call_result(
            call.name(),
            McpTransport::Stdio,
            trace_id,
            client,
            server,
            detail,
            duration_ms,
            ctx.queue_wait_ms,
            &result,
        );
        if !self.broker.active.load(Ordering::Acquire) {
            return Ok(());
        }
        match write_end {
            WriteEnd::Forwarded(handle) => {
                let Ok(mut wr) = handle.await else {
                    return Ok(());
                };
                let done = IpcFrame::Done {
                    result: result.map_err(str::to_owned),
                };
                let mut data = serde_json::to_vec(&done)?;
                if data.len() > MAX_RESPONSE {
                    data = serde_json::to_vec(&IpcFrame::Done {
                        result: Err("TOO_MANY_RESULTS".to_owned()),
                    })?;
                }
                data.push(b'\n');
                tokio::time::timeout(HANDSHAKE, wr.write_all(&data)).await??;
            }
            WriteEnd::Direct(mut wr) => {
                let mut data = serde_json::to_vec(&result)?;
                if data.len() > MAX_RESPONSE {
                    data = serde_json::to_vec(&Err::<Value, _>("TOO_MANY_RESULTS"))?;
                }
                tokio::time::timeout(HANDSHAKE, wr.write_all(&data)).await??;
            }
        }
        Ok(())
    }
}

fn open(config: &ConfigStore, data: &[u8]) -> io::Result<TcpStream> {
    let file = fs::File::open(endpoint(config))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if file.metadata()?.permissions().mode() & 0o077 != 0 {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
    }
    let endpoint: Endpoint = serde_json::from_reader(file.take(1024))?;
    let mut stream =
        TcpStream::connect_timeout(&(Ipv4Addr::LOCALHOST, endpoint.port).into(), HANDSHAKE)?;
    stream.set_write_timeout(Some(HANDSHAKE))?;
    stream.write_all(&endpoint.key)?;
    stream.write_all(&(data.len() as u32).to_be_bytes())?;
    stream.write_all(data)?;
    Ok(stream)
}

#[cfg(test)]
pub(crate) fn request(
    config: &ConfigStore,
    call: Call,
    cancelled: &AtomicBool,
) -> Result<Value, String> {
    request_with_context(config, call, None, None, cancelled, None)
}

pub(crate) fn request_with_context(
    config: &ConfigStore,
    call: Call,
    trace_id: Option<String>,
    client: Option<String>,
    cancelled: &AtomicBool,
    progress: Option<ProgressSink>,
) -> Result<Value, String> {
    if cancelled.load(Ordering::Acquire) {
        return Err("CANCELLED".into());
    }
    let wants_progress = progress.is_some();
    let envelope = IpcEnvelope {
        call,
        trace_id,
        client,
        wants_progress,
    };
    let data = serde_json::to_vec(&envelope).map_err(|_| "INVALID_ARGUMENTS")?;
    let mut stream = open(config, &data).map_err(|_| "APP_UNAVAILABLE")?;
    stream
        .set_read_timeout(Some(Duration::from_millis(150)))
        .map_err(|_| "IPC_ERROR")?;
    let mut output = Vec::new();
    let mut buf = [0; 4096];
    let start = Instant::now();
    while output.len() <= MAX_RESPONSE && start.elapsed() < CALL_TIMEOUT {
        if cancelled.load(Ordering::Acquire) {
            return Err("CANCELLED".into());
        }
        match stream.read(&mut buf) {
            Ok(0) => {
                if wants_progress {
                    if let Some(done) = drain_ipc_frames(&mut output, progress.as_ref())? {
                        return done;
                    }
                    return Err("IPC_ERROR".into());
                }
                return serde_json::from_slice(&output).map_err(|_| "IPC_ERROR")?;
            }
            Ok(n) => {
                output.extend_from_slice(&buf[..n]);
                if wants_progress
                    && let Some(done) = drain_ipc_frames(&mut output, progress.as_ref())?
                {
                    return done;
                }
            }
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::WouldBlock
                        | io::ErrorKind::TimedOut
                        | io::ErrorKind::Interrupted
                ) =>
            {
                continue;
            }
            Err(_) => break,
        }
    }
    Err("IPC_ERROR".into())
}

fn drain_ipc_frames(
    buf: &mut Vec<u8>,
    progress: Option<&ProgressSink>,
) -> Result<Option<Result<Value, String>>, String> {
    while let Some(pos) = buf.iter().position(|&b| b == b'\n') {
        let line: Vec<u8> = buf.drain(..=pos).collect();
        let frame = serde_json::from_slice::<IpcFrame>(&line).map_err(|_| "IPC_ERROR".to_owned())?;
        match frame {
            IpcFrame::Progress { update } => {
                if let Some(sink) = progress {
                    sink(update);
                }
            }
            IpcFrame::Done { result } => return Ok(Some(result)),
        }
    }
    Ok(None)
}

pub fn serve_stdio() -> io::Result<()> {
    // This process exits with stdin. Reconnect presence if the desktop starts
    // after the MCP client or the user toggles the service.
    thread::Builder::new()
        .name("mcp-presence".into())
        .spawn(|| {
            let config = ConfigStore::default_store();
            loop {
                if let Ok(mut stream) = open(&config, &[]) {
                    let _ = stream.read(&mut [0]);
                }
                thread::sleep(Duration::from_secs(2));
            }
        })?;
    super::protocol::serve_stdio()
}

#[cfg(test)]
mod tests;
