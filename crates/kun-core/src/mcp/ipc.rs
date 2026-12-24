//! Private IPC for typed MCP calls only. This endpoint and its random
//! token are independent of the session daemon and are never sent over stdio.
use super::{Broker, Call, Event, Record, live};
use crate::ConfigStore;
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
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    thread,
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    sync::{Semaphore, oneshot},
};

// A valid 64 KiB text payload can expand when serialized with escaped
// quotes, backslashes and control characters. Keep room for the envelope.
const MAX_REQUEST: usize = 256 * 1024;
pub(super) const MAX_RESPONSE: usize = 256 * 1024;
const HANDSHAKE: Duration = Duration::from_secs(2);
const CALL_TIMEOUT: Duration = Duration::from_secs(300);
const CALLS_PER_MINUTE: usize = 120;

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
}

fn endpoint(config: &ConfigStore) -> PathBuf {
    config.config_dir().join("run/mcp.json")
}

pub struct Service {
    path: PathBuf,
    active: Arc<AtomicBool>,
    events: async_channel::Sender<Event>,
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

struct Listener {
    key: [u8; 32],
    broker: Broker,
    clients: AtomicUsize,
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
        let (events, receiver) = async_channel::bounded(128);
        let active = Arc::new(AtomicBool::new(true));
        let state = Arc::new(Listener {
            key,
            broker: Broker {
                config,
                events: events.clone(),
                salt,
                active: active.clone(),
                action: Semaphore::new(1),
                live: live::Registry::new(limit, idle),
            },
            clients: AtomicUsize::new(0),
            calls: Mutex::new(VecDeque::new()),
        });
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let (shutdown, stop) = oneshot::channel();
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
                    tokio::select! {
                        _ = stop => (),
                        _ = state.clone().listen(listener) => (),
                        _ = async {
                            let mut timer = tokio::time::interval(idle.min(Duration::from_secs(10)));
                            timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
                            loop {
                                timer.tick().await;
                                state.broker.sweep();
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
                _shutdown: shutdown,
                listener: weak,
                runtime: handle,
            },
            receiver,
        ))
    }
}

impl Listener {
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
            let count = self.clients.fetch_add(1, Ordering::Relaxed) + 1;
            let _ = self.broker.events.try_send(Event::Clients(count));
            let _ = stream.read_u8().await;
            let count = self.clients.fetch_sub(1, Ordering::Relaxed) - 1;
            let _ = self.broker.events.try_send(Event::Clients(count));
            return Ok(());
        }
        let (call, raw_trace_id, raw_client) =
            match serde_json::from_slice::<IpcEnvelope>(&request) {
                Ok(envelope) => (envelope.call, envelope.trace_id, envelope.client),
                Err(_) => (serde_json::from_slice::<Call>(&request)?, None, None),
            };
        let trace_id = raw_trace_id.as_deref().and_then(crate::call_logs::sanitize_id);
        let client = raw_client
            .as_deref()
            .and_then(|name| crate::call_logs::sanitize_label(name, 64));
        let mut server = None;
        let mut detail = None;
        let started = Instant::now();
        let result = if self.rate_limited() {
            Err("RATE_LIMITED")
        } else {
            // A disconnected/cancelled child must not leave a live prompt or
            // dispatch a command later on. An already sent action may still run.
            tokio::select! {
                biased;
                _ = stream.read_u8() => Err("CANCELLED"),
                result = self.broker.invoke(&call, &mut server, &mut detail) => result,
            }
        };
        let duration_ms = started.elapsed().as_millis().min(u64::MAX as u128) as u64;
        let status = match &result {
            Ok(value) if value["success"] == false => "ACTION_FAILED",
            Ok(_) => "OK",
            Err(code) => *code,
        };
        let entry = crate::call_logs::CallLogEntry {
            id: uuid::Uuid::new_v4().to_string(),
            trace_id: trace_id.clone(),
            created_at_ms: jiff::Timestamp::now().as_millisecond(),
            host: server.clone().unwrap_or_default(),
            action: call.name().to_owned(),
            summary: detail.clone().unwrap_or_default(),
            status: crate::call_logs::status_from_mcp_code(status),
            duration_ms,
            client: client
                .clone()
                .unwrap_or_else(|| "MCP Client".to_owned()),
            model: None,
            switched_user: None,
            raw_status: Some(status.to_owned()),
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
            tool: call.name(),
            server,
            status,
            duration_ms,
            detail,
        }));
        if !self.broker.active.load(Ordering::Acquire) {
            return Ok(());
        }
        let mut data = serde_json::to_vec(&result)?;
        if data.len() > MAX_RESPONSE {
            data = serde_json::to_vec(&Err::<Value, _>("TOO_MANY_RESULTS"))?;
        }
        tokio::time::timeout(HANDSHAKE, stream.write_all(&data)).await??;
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
    request_with_context(config, call, None, None, cancelled)
}

pub(crate) fn request_with_context(
    config: &ConfigStore,
    call: Call,
    trace_id: Option<String>,
    client: Option<String>,
    cancelled: &AtomicBool,
) -> Result<Value, String> {
    if cancelled.load(Ordering::Acquire) {
        return Err("CANCELLED".into());
    }
    let envelope = IpcEnvelope {
        call,
        trace_id,
        client,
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
            Ok(0) => return serde_json::from_slice(&output).map_err(|_| "IPC_ERROR")?,
            Ok(n) => output.extend_from_slice(&buf[..n]),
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
