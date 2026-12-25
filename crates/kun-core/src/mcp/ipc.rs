//! Private IPC for typed MCP calls plus unified client/HTTP lifecycle management.
//! The stdio endpoint and its random token are independent of the session daemon
//! and are never sent over stdio.
use super::{
    Broker, Call, CallContext, ClientActivity, ClientSnapshot, Event, HttpStatus,
    MAX_APPROVAL_QUEUE, McpTransport, ProgressSink, ProgressUpdate, Record, http, live,
};
use crate::{ConfigStore, CoreError};
use rand::{RngCore, rngs::OsRng};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::VecDeque,
    fs,
    io::{self, BufRead, Read, Write},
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
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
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
const HTTP_ACTIVE_WINDOW: Duration = Duration::from_secs(30);
const HTTP_STATELESS_IDLE: Duration = Duration::from_secs(3 * 60);
const HTTP_SESSION_IDLE: Duration = Duration::from_secs(15 * 60);
const MAX_HTTP_SESSIONS: usize = 32;
const MAX_PRESENCE_LINE: usize = 512;
const MAX_REVOKED_STDIO_TRACES: usize = 256;
const PRESENCE_DISCONNECT_FRAME: &[u8] = b"{\"action\":\"disconnect\"}\n";

#[derive(Serialize, Deserialize)]
struct PresenceHello {
    presence: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    trace_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    client: Option<String>,
}

#[derive(Serialize, Deserialize)]
struct PresenceUpdate {
    client: String,
}

#[derive(Serialize, Deserialize)]
struct PresenceControl {
    action: String,
}

struct StdioPresenceState {
    client_name: Option<String>,
    sent_name: Option<String>,
    writer: Option<TcpStream>,
}

pub(super) struct StdioIdentity {
    pub(super) trace_id: String,
    explicit_name: Option<String>,
    state: Mutex<StdioPresenceState>,
}

impl StdioIdentity {
    fn new(explicit_name: Option<String>) -> Self {
        let resolved = explicit_name
            .and_then(|n| crate::call_logs::sanitize_label(&n, 64))
            .or_else(|| {
                std::env::var("KUN_MCP_CLIENT_NAME")
                    .ok()
                    .and_then(|n| crate::call_logs::sanitize_label(&n, 64))
            });
        Self {
            trace_id: crate::call_logs::new_mcp_trace_id(),
            explicit_name: resolved.clone(),
            state: Mutex::new(StdioPresenceState {
                client_name: resolved,
                sent_name: None,
                writer: None,
            }),
        }
    }

    pub(super) fn effective_name(&self) -> Option<String> {
        if let Some(name) = &self.explicit_name {
            return Some(name.clone());
        }
        self.state.lock().ok().and_then(|g| g.client_name.clone())
    }

    pub(super) fn has_explicit_name(&self) -> bool {
        self.explicit_name.is_some()
    }

    fn hello_bytes(&self) -> (Vec<u8>, Option<String>) {
        let name = self.effective_name();
        let bytes = serde_json::to_vec(&PresenceHello {
            presence: true,
            trace_id: Some(self.trace_id.clone()),
            client: name.clone(),
        })
        .unwrap_or_default();
        (bytes, name)
    }

    fn attach_writer(&self, mut stream: TcpStream, hello_name: Option<String>) {
        let _ = stream.set_write_timeout(Some(Duration::from_millis(500)));
        if let Ok(mut guard) = self.state.lock() {
            guard.sent_name = hello_name;
            let current = self
                .explicit_name
                .clone()
                .or_else(|| guard.client_name.clone());
            if let Some(name) = current
                && guard.sent_name.as_deref() != Some(name.as_str())
                && let Ok(mut line) = serde_json::to_vec(&PresenceUpdate {
                    client: name.clone(),
                })
            {
                line.push(b'\n');
                if stream.write_all(&line).is_ok() && stream.flush().is_ok() {
                    guard.sent_name = Some(name);
                }
            }
            guard.writer = Some(stream);
        }
    }

    fn clear_writer(&self) {
        if let Ok(mut guard) = self.state.lock() {
            guard.writer = None;
            guard.sent_name = None;
        }
    }

    pub(super) fn set_discovered_name(&self, name: String) {
        if self.explicit_name.is_some() {
            return;
        }
        let Some(clean) = crate::call_logs::sanitize_label(&name, 64) else {
            return;
        };
        if let Ok(mut guard) = self.state.lock() {
            guard.client_name = Some(clean.clone());
            if guard.sent_name.as_deref() != Some(clean.as_str())
                && let Some(stream) = guard.writer.as_mut()
                && let Ok(mut line) = serde_json::to_vec(&PresenceUpdate {
                    client: clean.clone(),
                })
            {
                line.push(b'\n');
                if stream.write_all(&line).is_ok() && stream.flush().is_ok() {
                    guard.sent_name = Some(clean);
                }
            }
        }
    }
}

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
    sse_connected: bool,
    in_flight: usize,
    last_emitted_activity: ClientActivity,
    last_emitted_idle_min: u64,
    disconnect: Option<oneshot::Sender<()>>,
}

impl ClientEntry {
    fn compute_activity(&self, idle_secs: u64) -> ClientActivity {
        match self.snapshot.transport {
            McpTransport::Stdio => ClientActivity::Active,
            McpTransport::Http => {
                if self.in_flight > 0
                    || self.sse_connected
                    || idle_secs < HTTP_ACTIVE_WINDOW.as_secs()
                {
                    ClientActivity::Active
                } else {
                    ClientActivity::Idle
                }
            }
        }
    }

    fn build_snapshot(&self, now: Instant) -> ClientSnapshot {
        let idle_secs = now.saturating_duration_since(self.last_active).as_secs();
        let activity = self.compute_activity(idle_secs);
        ClientSnapshot {
            id: self.snapshot.id.clone(),
            name: self.snapshot.name.clone(),
            transport: self.snapshot.transport,
            session: self.snapshot.session.clone(),
            status: self.snapshot.status.clone(),
            activity,
            idle_secs,
            can_disconnect: true,
            progress_pct: self.snapshot.progress_pct,
            progress_label: self.snapshot.progress_label.clone(),
        }
    }

    fn record_emitted(&mut self, now: Instant) {
        let idle_secs = now.saturating_duration_since(self.last_active).as_secs();
        self.last_emitted_activity = self.compute_activity(idle_secs);
        self.last_emitted_idle_min = idle_secs / 60;
    }
}

pub(super) struct CallGuard {
    registry: Arc<ClientRegistry>,
    id: String,
}

impl Drop for CallGuard {
    fn drop(&mut self) {
        self.registry.end_call(&self.id);
    }
}

pub(super) struct ClientRegistry {
    entries: Mutex<Vec<ClientEntry>>,
    revoked_stdio_traces: Mutex<VecDeque<String>>,
    events: async_channel::Sender<Event>,
}

impl ClientRegistry {
    fn new(events: async_channel::Sender<Event>) -> Self {
        Self {
            entries: Mutex::new(Vec::new()),
            revoked_stdio_traces: Mutex::new(VecDeque::new()),
            events,
        }
    }

    fn revoke_stdio_trace(&self, trace_id: String) {
        if let Ok(mut revoked) = self.revoked_stdio_traces.lock() {
            if revoked.iter().any(|t| t == &trace_id) {
                return;
            }
            if revoked.len() >= MAX_REVOKED_STDIO_TRACES {
                revoked.pop_front();
            }
            revoked.push_back(trace_id);
        }
    }

    fn is_stdio_trace_revoked(&self, trace_id: &str) -> bool {
        self.revoked_stdio_traces
            .lock()
            .ok()
            .is_some_and(|revoked| revoked.iter().any(|t| t == trace_id))
    }

    fn collect_and_stamp(entries: &mut [ClientEntry]) -> Vec<ClientSnapshot> {
        let now = Instant::now();
        entries
            .iter_mut()
            .map(|r| {
                r.record_emitted(now);
                r.build_snapshot(now)
            })
            .collect()
    }

    fn emit(&self, snapshots: Vec<ClientSnapshot>) {
        let _ = self.events.try_send(Event::Clients(snapshots));
    }

    pub(super) fn emit_current(&self) {
        let snaps = {
            let Ok(mut entries) = self.entries.lock() else {
                return;
            };
            Self::collect_and_stamp(&mut entries)
        };
        self.emit(snaps);
    }

    pub(super) fn snapshots(&self) -> Vec<ClientSnapshot> {
        let now = Instant::now();
        self.entries
            .lock()
            .map(|e| e.iter().map(|r| r.build_snapshot(now)).collect())
            .unwrap_or_default()
    }

    fn register_stdio(
        &self,
        id: String,
        trace_id: String,
        name: String,
        disconnect: oneshot::Sender<()>,
    ) {
        let snaps = {
            let Ok(mut entries) = self.entries.lock() else {
                return;
            };
            entries.push(ClientEntry {
                snapshot: ClientSnapshot {
                    id: id.clone(),
                    name,
                    transport: McpTransport::Stdio,
                    session: id,
                    status: "Connected".to_owned(),
                    activity: ClientActivity::Active,
                    idle_secs: 0,
                    can_disconnect: true,
                    progress_pct: None,
                    progress_label: None,
                },
                trace_id,
                last_active: Instant::now(),
                sse_connected: false,
                in_flight: 0,
                last_emitted_activity: ClientActivity::Active,
                last_emitted_idle_min: 0,
                disconnect: Some(disconnect),
            });
            Self::collect_and_stamp(&mut entries)
        };
        self.emit(snaps);
    }

    fn update_stdio_name(&self, id: &str, name: String) {
        let snaps = {
            let Ok(mut entries) = self.entries.lock() else {
                return;
            };
            let Some(entry) = entries
                .iter_mut()
                .find(|r| r.snapshot.id == id && r.snapshot.transport == McpTransport::Stdio)
            else {
                return;
            };
            if entry.snapshot.name == name {
                return;
            }
            entry.snapshot.name = name;
            entry.last_active = Instant::now();
            Self::collect_and_stamp(&mut entries)
        };
        self.emit(snaps);
    }

    fn find_stdio_for_call(&self, trace_id: Option<&str>, client: Option<&str>) -> Option<String> {
        let (matched_id, snaps) = {
            let Ok(mut entries) = self.entries.lock() else {
                return None;
            };
            let idx = if let Some(tid) = trace_id {
                entries.iter().position(|r| {
                    r.snapshot.transport == McpTransport::Stdio && r.trace_id == tid
                })
            } else {
                None
            }
            .or_else(|| {
                let stdio_indices: Vec<usize> = entries
                    .iter()
                    .enumerate()
                    .filter(|(_, r)| r.snapshot.transport == McpTransport::Stdio)
                    .map(|(i, _)| i)
                    .collect();
                (stdio_indices.len() == 1).then(|| stdio_indices[0])
            })?;

            let mut changed = false;
            if let Some(name) = client
                && entries[idx].snapshot.name == "stdio Client"
                && name != "stdio Client"
            {
                entries[idx].snapshot.name = name.to_owned();
                changed = true;
            }
            let id = entries[idx].snapshot.id.clone();
            let snaps = changed.then(|| Self::collect_and_stamp(&mut entries));
            (id, snaps)
        };
        if let Some(snaps) = snaps {
            self.emit(snaps);
        }
        Some(matched_id)
    }

    pub(super) fn register_http(
        &self,
        id: String,
        name: String,
        trace_id: String,
        has_live: impl Fn(&str) -> bool,
    ) {
        let snaps = {
            let Ok(mut entries) = self.entries.lock() else {
                return;
            };
            let now = Instant::now();
            entries.retain(|r| r.snapshot.id != id);
            // Automatically supersede idle stateless sessions from the same named client
            // so clients that reconnect without sending DELETE /mcp do not pile up.
            if name != "HTTP Client" {
                let mut remaining = Vec::with_capacity(entries.len());
                for entry in entries.drain(..) {
                    let idle_secs = now.saturating_duration_since(entry.last_active).as_secs();
                    let stale_duplicate = entry.snapshot.transport == McpTransport::Http
                        && entry.snapshot.name == name
                        && entry.in_flight == 0
                        && !entry.sse_connected
                        && idle_secs >= HTTP_ACTIVE_WINDOW.as_secs()
                        && !has_live(&entry.snapshot.id);
                    if stale_duplicate {
                        if let Some(tx) = entry.disconnect {
                            let _ = tx.send(());
                        }
                    } else {
                        remaining.push(entry);
                    }
                }
                *entries = remaining;
            }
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
                    activity: ClientActivity::Active,
                    idle_secs: 0,
                    can_disconnect: true,
                    progress_pct: None,
                    progress_label: None,
                },
                trace_id,
                last_active: now,
                sse_connected: false,
                in_flight: 0,
                last_emitted_activity: ClientActivity::Active,
                last_emitted_idle_min: 0,
                disconnect: None,
            });
            Self::collect_and_stamp(&mut entries)
        };
        self.emit(snaps);
    }

    pub(super) fn attach_http_stream(&self, id: &str) -> Option<oneshot::Receiver<()>> {
        let (rx, snaps) = {
            let mut entries = self.entries.lock().ok()?;
            let entry = entries
                .iter_mut()
                .find(|r| r.snapshot.id == id && r.snapshot.transport == McpTransport::Http)?;
            entry.last_active = Instant::now();
            entry.sse_connected = true;
            let (tx, rx) = oneshot::channel();
            if let Some(old) = entry.disconnect.replace(tx) {
                let _ = old.send(());
            }
            (rx, Self::collect_and_stamp(&mut entries))
        };
        self.emit(snaps);
        Some(rx)
    }

    pub(super) fn detach_http_stream(&self, id: &str) {
        let snaps = {
            let Ok(mut entries) = self.entries.lock() else {
                return;
            };
            let Some(entry) = entries
                .iter_mut()
                .find(|r| r.snapshot.id == id && r.snapshot.transport == McpTransport::Http)
            else {
                return;
            };
            if !entry.sse_connected {
                return;
            }
            entry.sse_connected = false;
            entry.last_active = Instant::now();
            Self::collect_and_stamp(&mut entries)
        };
        self.emit(snaps);
    }

    pub(super) fn has_http_session(&self, id: &str) -> bool {
        self.entries.lock().ok().is_some_and(|e| {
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
            let prev_activity = entry.last_emitted_activity;
            entry.last_active = Instant::now();
            let mut changed = prev_activity != entry.compute_activity(0);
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
            Self::collect_and_stamp(&mut entries)
        };
        self.emit(snaps);
    }

    pub(super) fn track_call(self: &Arc<Self>, id: &str, tool: &str) -> CallGuard {
        let snaps = {
            let Ok(mut entries) = self.entries.lock() else {
                return CallGuard {
                    registry: self.clone(),
                    id: id.to_owned(),
                };
            };
            if let Some(entry) = entries.iter_mut().find(|r| r.snapshot.id == id) {
                entry.in_flight = entry.in_flight.saturating_add(1);
                entry.last_active = Instant::now();
                entry.snapshot.status = tool.to_owned();
                Some(Self::collect_and_stamp(&mut entries))
            } else {
                None
            }
        };
        if let Some(snaps) = snaps {
            self.emit(snaps);
        }
        CallGuard {
            registry: self.clone(),
            id: id.to_owned(),
        }
    }

    fn end_call(&self, id: &str) {
        let snaps = {
            let Ok(mut entries) = self.entries.lock() else {
                return;
            };
            let Some(entry) = entries.iter_mut().find(|r| r.snapshot.id == id) else {
                return;
            };
            entry.in_flight = entry.in_flight.saturating_sub(1);
            entry.last_active = Instant::now();
            if entry.in_flight == 0 {
                entry.snapshot.progress_pct = None;
                entry.snapshot.progress_label = None;
                entry.snapshot.status = "Connected".to_owned();
            }
            Self::collect_and_stamp(&mut entries)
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
            Self::collect_and_stamp(&mut entries)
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
            if entry.in_flight == 0 {
                entry.snapshot.status = "Connected".to_owned();
            }
            Self::collect_and_stamp(&mut entries)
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
            Self::collect_and_stamp(&mut entries)
        };
        self.emit(snaps);
    }

    pub(super) fn disconnect(&self, id: &str) -> bool {
        let (removed, revoked_trace, snaps) = {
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
            let revoked_trace = (entry.snapshot.transport == McpTransport::Stdio)
                .then_some(entry.trace_id);
            if let Some(tx) = entry.disconnect {
                let _ = tx.send(());
            }
            (true, revoked_trace, Self::collect_and_stamp(&mut entries))
        };
        if let Some(trace_id) = revoked_trace {
            self.revoke_stdio_trace(trace_id);
        }
        if removed {
            self.emit(snaps);
        }
        removed
    }

    pub(super) fn disconnect_all_http(&self) -> Vec<String> {
        let (removed_ids, snaps) = {
            let Ok(mut entries) = self.entries.lock() else {
                return Vec::new();
            };
            let mut removed_ids = Vec::new();
            let mut remaining = Vec::with_capacity(entries.len());
            for entry in entries.drain(..) {
                if entry.snapshot.transport == McpTransport::Http {
                    removed_ids.push(entry.snapshot.id.clone());
                    if let Some(tx) = entry.disconnect {
                        let _ = tx.send(());
                    }
                } else {
                    remaining.push(entry);
                }
            }
            *entries = remaining;
            if removed_ids.is_empty() {
                return Vec::new();
            }
            (removed_ids, Self::collect_and_stamp(&mut entries))
        };
        self.emit(snaps);
        removed_ids
    }

    pub(super) fn disconnect_idle_http(&self) -> Vec<String> {
        let (removed_ids, snaps) = {
            let Ok(mut entries) = self.entries.lock() else {
                return Vec::new();
            };
            let now = Instant::now();
            let mut removed_ids = Vec::new();
            let mut remaining = Vec::with_capacity(entries.len());
            for entry in entries.drain(..) {
                let idle_secs = now.saturating_duration_since(entry.last_active).as_secs();
                if entry.snapshot.transport == McpTransport::Http
                    && entry.compute_activity(idle_secs) == ClientActivity::Idle
                {
                    removed_ids.push(entry.snapshot.id.clone());
                    if let Some(tx) = entry.disconnect {
                        let _ = tx.send(());
                    }
                } else {
                    remaining.push(entry);
                }
            }
            *entries = remaining;
            if removed_ids.is_empty() {
                return Vec::new();
            }
            (removed_ids, Self::collect_and_stamp(&mut entries))
        };
        self.emit(snaps);
        removed_ids
    }

    pub(super) fn tick_http(
        &self,
        stateless_idle: Duration,
        stateful_idle: Duration,
        has_live: impl Fn(&str) -> bool,
    ) -> (Vec<String>, bool) {
        let (evicted, snaps) = {
            let Ok(mut entries) = self.entries.lock() else {
                return (Vec::new(), false);
            };
            let now = Instant::now();
            let mut evicted = Vec::new();
            let mut remaining = Vec::with_capacity(entries.len());
            for entry in entries.drain(..) {
                let limit = if has_live(&entry.snapshot.id) {
                    stateful_idle
                } else {
                    stateless_idle
                };
                if entry.snapshot.transport == McpTransport::Http
                    && entry.in_flight == 0
                    && !entry.sse_connected
                    && now.saturating_duration_since(entry.last_active) >= limit
                {
                    evicted.push(entry.snapshot.id.clone());
                    if let Some(tx) = entry.disconnect {
                        let _ = tx.send(());
                    }
                } else {
                    remaining.push(entry);
                }
            }
            *entries = remaining;

            let mut changed = !evicted.is_empty();
            for entry in entries.iter_mut() {
                if entry.snapshot.transport == McpTransport::Http {
                    let idle_secs = now.saturating_duration_since(entry.last_active).as_secs();
                    let activity = entry.compute_activity(idle_secs);
                    let idle_min = idle_secs / 60;
                    if activity != entry.last_emitted_activity
                        || (activity == ClientActivity::Idle
                            && idle_min != entry.last_emitted_idle_min)
                    {
                        changed = true;
                    }
                }
            }
            if !changed {
                return (Vec::new(), false);
            }
            (evicted, Self::collect_and_stamp(&mut entries))
        };
        self.emit(snaps);
        (evicted, true)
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
    pub(super) clients: Arc<ClientRegistry>,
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

    /// Force-disconnect a connected HTTP or stdio client session and close its SSH slots.
    /// For stdio clients, this revokes its trace ID and sends a disconnect control frame
    /// so the bridge child exits cleanly instead of reconnecting.
    pub fn disconnect_client(&self, id: &str) -> bool {
        let Some(listener) = self.listener.upgrade() else {
            return false;
        };
        if !listener.clients.disconnect(id) {
            return false;
        }
        {
            let _guard = self.runtime.enter();
            listener.broker.close_sessions_for_client(id);
        }
        true
    }

    /// Force-disconnect all currently idle HTTP client sessions and close their SSH slots.
    pub fn disconnect_idle_http_clients(&self) -> usize {
        let Some(listener) = self.listener.upgrade() else {
            return 0;
        };
        let removed = listener.clients.disconnect_idle_http();
        if !removed.is_empty() {
            let _guard = self.runtime.enter();
            for sid in &removed {
                listener.broker.close_sessions_for_client(sid);
            }
        }
        removed.len()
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
            clients: Arc::new(ClientRegistry::new(events.clone())),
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
                                let mut live_changed = state.broker.sweep();
                                let (evicted, clients_emitted) = state.clients.tick_http(
                                    HTTP_STATELESS_IDLE,
                                    HTTP_SESSION_IDLE,
                                    |sid| state.broker.has_live_sessions_for_client(sid),
                                );
                                for sid in evicted {
                                    if state.broker.close_sessions_for_client(&sid) > 0 {
                                        live_changed = true;
                                    }
                                }
                                if live_changed && !clients_emitted {
                                    state.clients.emit_current();
                                }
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
        client_id: Option<&str>,
        progress: Option<ProgressSink>,
    ) -> Result<Value, &'static str> {
        let trace_id = raw_trace_id.as_deref().and_then(crate::call_logs::sanitize_id);
        let client = raw_client
            .as_deref()
            .and_then(|name| crate::call_logs::sanitize_label(name, 64));
        let mut server = None;
        let mut detail = None;
        let mut ctx = CallContext::new(client.clone(), transport, progress);
        ctx.session_id = client_id.map(str::to_owned);
        let started = Instant::now();
        let result = if self.rate_limited() {
            Err("RATE_LIMITED")
        } else {
            let _call_guard = client_id.map(|id| self.clients.track_call(id, call.name()));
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
        let presence_hello = if request.is_empty() {
            Some(PresenceHello {
                presence: true,
                trace_id: None,
                client: None,
            })
        } else {
            serde_json::from_slice::<PresenceHello>(&request)
                .ok()
                .filter(|h| h.presence)
        };
        if let Some(hello) = presence_hello {
            // One presence stream per stdio process. Closing it grants nothing.
            let id = format!("stdio_{}", &Uuid::new_v4().simple().to_string()[..8]);
            let explicit_trace_id = hello
                .trace_id
                .as_deref()
                .and_then(crate::call_logs::sanitize_id);
            if explicit_trace_id
                .as_deref()
                .is_some_and(|tid| self.clients.is_stdio_trace_revoked(tid))
            {
                let _ = tokio::time::timeout(
                    Duration::from_millis(500),
                    stream.write_all(PRESENCE_DISCONNECT_FRAME),
                )
                .await;
                let _ = stream.shutdown().await;
                return Ok(());
            }
            let trace_id = explicit_trace_id.unwrap_or_else(crate::call_logs::new_mcp_trace_id);
            let name = hello
                .client
                .as_deref()
                .and_then(|n| crate::call_logs::sanitize_label(n, 64))
                .unwrap_or_else(|| "stdio Client".to_owned());
            let (tx, mut rx) = oneshot::channel();
            self.clients.register_stdio(id.clone(), trace_id, name, tx);
            let (rd, mut wr) = stream.into_split();
            let mut reader = BufReader::new(rd);
            let mut line = Vec::new();
            let mut revoked = false;
            loop {
                line.clear();
                let mut limited = (&mut reader).take(MAX_PRESENCE_LINE as u64);
                tokio::select! {
                    res = limited.read_until(b'\n', &mut line) => {
                        match res {
                            Ok(0) | Err(_) => break,
                            Ok(_) => {
                                if !line.ends_with(b"\n") {
                                    break;
                                }
                                if let Ok(update) = serde_json::from_slice::<PresenceUpdate>(&line)
                                    && let Some(clean) = crate::call_logs::sanitize_label(&update.client, 64)
                                {
                                    self.clients.update_stdio_name(&id, clean);
                                }
                            }
                        }
                    }
                    res = &mut rx => {
                        revoked = res.is_ok();
                        break;
                    }
                }
            }
            if revoked {
                let _ = tokio::time::timeout(
                    Duration::from_millis(500),
                    wr.write_all(PRESENCE_DISCONNECT_FRAME),
                )
                .await;
                let _ = wr.shutdown().await;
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

        let stdio_id = self
            .clients
            .find_stdio_for_call(trace_id.as_deref(), client.as_deref());
        let tool_name = call.name();
        let (prog_tx, prog_rx) = mpsc::unbounded_channel::<ProgressUpdate>();
        let progress_sink: Option<ProgressSink> = wants_progress.then(|| {
            let clients_p = self.clients.clone();
            let sid_p = stdio_id.clone();
            Arc::new(move |update: ProgressUpdate| {
                if let Some(sid) = sid_p.as_deref() {
                    let pct = update.total.and_then(|t| {
                        (t > 0).then(|| ((update.progress.saturating_mul(100)) / t).min(100) as u8)
                    });
                    clients_p.set_progress(
                        sid,
                        pct,
                        Some(format!("{tool_name} · {}", update.message)),
                        Some(format!("{tool_name} · {}", update.message)),
                    );
                }
                let _ = prog_tx.send(update);
            }) as ProgressSink
        });

        let mut server = None;
        let mut detail = None;
        let mut ctx = CallContext::new(client.clone(), McpTransport::Stdio, progress_sink);
        ctx.session_id = stdio_id.clone();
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
        } else if trace_id
            .as_deref()
            .is_some_and(|tid| self.clients.is_stdio_trace_revoked(tid))
        {
            Err("SESSION_REVOKED")
        } else if self.rate_limited() {
            Err("RATE_LIMITED")
        } else {
            let _call_guard = stdio_id
                .as_deref()
                .map(|id| self.clients.track_call(id, tool_name));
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

fn wait_presence_stream(stream: TcpStream) -> bool {
    let mut reader = io::BufReader::new(stream);
    let mut line = Vec::new();
    loop {
        line.clear();
        match (&mut reader)
            .take(MAX_PRESENCE_LINE as u64)
            .read_until(b'\n', &mut line)
        {
            Ok(0) | Err(_) => return false,
            Ok(_) => {
                if serde_json::from_slice::<PresenceControl>(&line)
                    .is_ok_and(|ctrl| ctrl.action == "disconnect")
                {
                    return true;
                }
            }
        }
    }
}

pub fn serve_stdio() -> io::Result<()> {
    serve_stdio_with_client(None)
}

pub fn serve_stdio_with_client(client_name: Option<String>) -> io::Result<()> {
    // This process exits with stdin. Reconnect presence if the desktop starts
    // after the MCP client or the user toggles the service.
    let identity = Arc::new(StdioIdentity::new(client_name));
    let presence_id = identity.clone();
    thread::Builder::new()
        .name("mcp-presence".into())
        .spawn(move || {
            let config = ConfigStore::default_store();
            loop {
                let (hello, hello_name) = presence_id.hello_bytes();
                if let Ok(stream) = open(&config, &hello) {
                    if let Ok(cloned) = stream.try_clone() {
                        presence_id.attach_writer(cloned, hello_name);
                    }
                    let disconnected = wait_presence_stream(stream);
                    presence_id.clear_writer();
                    if disconnected {
                        std::process::exit(0);
                    }
                }
                thread::sleep(Duration::from_secs(2));
            }
        })?;
    super::protocol::serve_stdio_with_identity(identity)
}

#[cfg(test)]
mod tests;
