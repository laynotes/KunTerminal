use std::collections::{HashMap, VecDeque};
use std::fs::{self, OpenOptions};
use std::io::{self, Read, Write};
use std::net::{IpAddr, Ipv4Addr, Shutdown, SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use kun_proto::frame::{Frame, MAX_FRAME_LEN, decode_frame, encode_frame};
use kun_proto::{Connection, ConnectionTestResult, SessionInfo};
use kun_terminal::{PtyError, PtyEvent, ReplayChunk, TerminalTransport};
use rand::{RngCore, rngs::OsRng};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::alias_echo::{AliasEcho, DONE_FALLBACK};
use crate::session::{AttachedTerminal, HopProgressCallback};
use crate::sftp::SftpConnection;
use crate::{
    CoreError, HostKeyConflict, InProcessBackend, SessionBackend, default_known_hosts_path,
};

pub const PROTOCOL_VERSION: u16 = 1;
const HISTORY_LIMIT: usize = 2 * 1024 * 1024;
// Small interactive writes can otherwise retain millions of allocations.
const HISTORY_CHUNK_LIMIT: usize = 64 * 1024;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(1);
const RESPONSE_TIMEOUT: Duration = Duration::from_secs(55);
/// Set by the UI process when it spawns the daemon. The daemon watches this
/// PID and shuts down once the UI is gone (crash, forced kill, or a quit that
/// could not reach the service).
const LEASE_PARENT_ENV: &str = "KUNTERMINAL_DAEMON_PARENT_PID";
const LEASE_POLL_INTERVAL: Duration = Duration::from_millis(500);

#[derive(Clone, Serialize, Deserialize)]
struct Endpoint {
    address: SocketAddr,
    token: String,
    version: u16,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pid: Option<u32>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DaemonStatus {
    pub running: bool,
    pub sessions: usize,
}

#[derive(Serialize, Deserialize)]
struct Envelope {
    token: String,
    request: Request,
    // Only Attach and internal alias writes carry this ID. An older v1 daemon
    // can ignore the extra JSON field without dropping or repeating input.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    alias_stream: Option<Uuid>,
}

#[derive(Serialize, Deserialize)]
enum Request {
    Hello(u16),
    Local(u16, u16),
    Ssh(Connection, i32, u16, u16),
    Test(Connection),
    AcceptHost(Connection, String),
    Attach(String, u64),
    Input(String),
    Resize(String, u16, u16),
    Close(String),
    CloseProfile(String),
    List,
    Shutdown,
    SshWithHops(Connection, Vec<Connection>, i32, u16, u16),
    TestWithHops(Connection, Vec<Connection>),
    AcceptHostWithHops(Connection, Vec<Connection>, Option<usize>, String),
    RoundTrip(String),
    LocalWithOptions(u16, u16, Option<String>, Option<String>),
}

#[derive(Serialize, Deserialize)]
enum Reply {
    Ok,
    Session(SessionInfo),
    // V1 readers ignore non-Exit JSON on the output stream. Keep the bytes
    // themselves in the same TerminalBytes frames, including their sequence.
    ReplaySize(u16, u16),
    ReplayEnd,
    Sessions(Vec<SessionInfo>),
    Test(ConnectionTestResult),
    Count(usize),
    Exit(String),
    HostKey(HostKeyConflict),
    Error(String),
    RoundTrip(Option<u32>),
}

#[derive(Clone)]
pub struct DaemonBackend {
    endpoint: Arc<Endpoint>,
}

impl DaemonBackend {
    pub fn connect_or_start(dir: &Path) -> Result<Self, CoreError> {
        if let Ok(client) = Self::connect(dir) {
            return Ok(client);
        }
        let executable = std::env::current_exe().map_err(ipc_error)?;
        let mut command = Command::new(executable);
        command
            .arg("--core-daemon")
            .arg(dir)
            .env(LEASE_PARENT_ENV, std::process::id().to_string())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            command.process_group(0);
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
            command.creation_flags(CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP);
        }
        let mut child = command.spawn().map_err(ipc_error)?;
        thread::spawn(move || {
            let _ = child.wait();
        });
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            match Self::connect(dir) {
                Ok(client) => return Ok(client),
                Err(err) if Instant::now() >= deadline => return Err(err),
                Err(_) => thread::sleep(Duration::from_millis(75)),
            }
        }
    }

    pub fn connect(dir: &Path) -> Result<Self, CoreError> {
        let file = dir.join("core.json");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if file.metadata().map_err(ipc_error)?.permissions().mode() & 0o077 != 0 {
                return Err(CoreError::Validation(
                    "会话服务凭据必须限制为当前用户访问。".into(),
                ));
            }
        }
        let endpoint: Endpoint =
            serde_json::from_slice(&fs::read(file).map_err(ipc_error)?).map_err(ipc_error)?;
        if !endpoint.address.ip().is_loopback()
            || endpoint.token.len() < 40
            || endpoint.version != PROTOCOL_VERSION
        {
            return Err(CoreError::Validation("会话服务地址或协议版本无效。".into()));
        }
        let client = Self {
            endpoint: Arc::new(endpoint),
        };
        expect_ok(client.rpc(Request::Hello(PROTOCOL_VERSION))?)?;
        Ok(client)
    }

    pub fn status(dir: &Path) -> DaemonStatus {
        let Ok(client) = Self::connect(dir) else {
            return DaemonStatus::default();
        };
        DaemonStatus {
            running: true,
            sessions: client.list_sessions().len(),
        }
    }

    pub fn shutdown(dir: &Path) -> Result<bool, CoreError> {
        let Ok(client) = Self::connect(dir) else {
            return Ok(false);
        };
        // Exclude our own PID so in-process unit tests do not wait for themselves.
        let daemon_pid = client
            .endpoint
            .pid
            .filter(|&pid| pid != std::process::id());
        match client.rpc(Request::Shutdown) {
            Ok(Reply::Ok) => {
                let deadline = Instant::now() + Duration::from_millis(3000);
                while Instant::now() < deadline {
                    let port_closed = TcpStream::connect_timeout(
                        &client.endpoint.address,
                        Duration::from_millis(50),
                    )
                    .is_err();
                    let process_exited = daemon_pid.is_none_or(|pid| !process_alive(pid));
                    if port_closed && process_exited {
                        break;
                    }
                    thread::sleep(Duration::from_millis(25));
                }
                Ok(true)
            }
            Ok(_) => Err(unexpected()),
            Err(err) => {
                if Self::connect(dir).is_ok() {
                    Err(CoreError::Validation(
                        "当前后台运行的旧版会话服务不支持远程停止，请手动结束 KunTerminal --core-daemon 进程后重启。".into(),
                    ))
                } else {
                    Err(err)
                }
            }
        }
    }

    fn socket(&self) -> Result<TcpStream, CoreError> {
        let stream = TcpStream::connect_timeout(&self.endpoint.address, CONNECT_TIMEOUT)
            .map_err(ipc_error)?;
        stream.set_nodelay(true).map_err(ipc_error)?;
        stream
            .set_read_timeout(Some(RESPONSE_TIMEOUT))
            .map_err(ipc_error)?;
        stream
            .set_write_timeout(Some(CONNECT_TIMEOUT))
            .map_err(ipc_error)?;
        Ok(stream)
    }

    fn request(
        &self,
        stream: &mut TcpStream,
        request: Request,
        alias_stream: Option<Uuid>,
    ) -> Result<(), CoreError> {
        write_json(
            stream,
            &Envelope {
                token: self.endpoint.token.clone(),
                request,
                alias_stream,
            },
        )
    }

    fn rpc(&self, request: Request) -> Result<Reply, CoreError> {
        let mut stream = self.socket()?;
        self.request(&mut stream, request, None)?;
        read_reply(&mut stream)
    }

    fn send_input(
        &self,
        id: &str,
        data: &[u8],
        alias_stream: Option<Uuid>,
    ) -> Result<(), CoreError> {
        for chunk in data.chunks(64 * 1024) {
            let mut stream = self.socket()?;
            self.request(&mut stream, Request::Input(id.into()), alias_stream)?;
            write_frame(
                &mut stream,
                &Frame::TerminalBytes {
                    session_id: id.to_owned(),
                    seq: 0,
                    data: chunk.to_vec(),
                },
            )?;
            expect_ok(read_reply(&mut stream)?)?;
        }
        Ok(())
    }

    fn create(&self, request: Request) -> Result<AttachedTerminal, CoreError> {
        let Reply::Session(info) = self.rpc(request)? else {
            return Err(unexpected());
        };
        match self.attach_terminal(&info.id) {
            Ok(session) => Ok(session),
            Err(err) => {
                let _ = self.close_session(&info.id);
                Err(err)
            }
        }
    }
}

impl SessionBackend for DaemonBackend {
    fn round_trip_ms(&self, id: &str) -> Option<u32> {
        // Older daemons don't understand the optional request.
        let mut stream = self.socket().ok()?;
        stream.set_read_timeout(Some(Duration::from_secs(5))).ok()?;
        self.request(&mut stream, Request::RoundTrip(id.into()), None)
            .ok()?;
        match read_reply(&mut stream).ok()? {
            Reply::RoundTrip(result) => result,
            _ => None,
        }
    }

    fn create_local_session(&self, cols: u16, rows: u16) -> Result<AttachedTerminal, CoreError> {
        self.create(Request::Local(cols, rows))
    }

    fn create_local_session_with(
        &self,
        cols: u16,
        rows: u16,
        shell: Option<&str>,
        cwd: Option<&str>,
    ) -> Result<AttachedTerminal, CoreError> {
        let shell = shell
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let cwd = cwd
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        if shell.is_none() && cwd.is_none() {
            self.create(Request::Local(cols, rows))
        } else {
            self.create(Request::LocalWithOptions(cols, rows, shell, cwd))
        }
    }

    fn create_ssh_session_with_hops(
        &self,
        conn: &Connection,
        hops: &[Connection],
        keepalive: i32,
        cols: u16,
        rows: u16,
        _on_progress: Option<HopProgressCallback>,
    ) -> Result<AttachedTerminal, CoreError> {
        if hops.is_empty() {
            self.create(Request::Ssh(conn.clone(), keepalive, cols, rows))
        } else {
            self.create(Request::SshWithHops(
                conn.clone(),
                hops.to_vec(),
                keepalive,
                cols,
                rows,
            ))
        }
    }

    fn test_connection_with_hops(
        &self,
        conn: &Connection,
        hops: &[Connection],
    ) -> Result<ConnectionTestResult, CoreError> {
        let req = if hops.is_empty() {
            Request::Test(conn.clone())
        } else {
            Request::TestWithHops(conn.clone(), hops.to_vec())
        };
        match self.rpc(req)? {
            Reply::Test(result) => Ok(result),
            _ => Err(unexpected()),
        }
    }

    fn accept_known_host_with_hops(
        &self,
        conn: &Connection,
        hops: &[Connection],
        hop_index: Option<usize>,
        fingerprint: &str,
    ) -> Result<(), CoreError> {
        let req = if hops.is_empty() && hop_index.is_none() {
            Request::AcceptHost(conn.clone(), fingerprint.to_owned())
        } else {
            Request::AcceptHostWithHops(
                conn.clone(),
                hops.to_vec(),
                hop_index,
                fingerprint.to_owned(),
            )
        };
        expect_ok(self.rpc(req)?)
    }

    fn open_sftp_with_hops(
        &self,
        conn: &Connection,
        hops: &[Connection],
        keepalive: i32,
    ) -> Result<SftpConnection, CoreError> {
        SftpConnection::connect_with_hops(conn, hops, keepalive, &default_known_hosts_path())
    }

    fn write_terminal(&self, session_id: &str, data: &[u8]) -> Result<(), CoreError> {
        self.send_input(session_id, data, None)
    }

    fn resize_terminal(&self, session_id: &str, cols: u16, rows: u16) -> Result<(), CoreError> {
        expect_ok(self.rpc(Request::Resize(session_id.into(), cols, rows))?)
    }

    fn close_session(&self, session_id: &str) -> Result<(), CoreError> {
        expect_ok(self.rpc(Request::Close(session_id.into()))?)
    }

    fn close_by_connection_id(&self, connection_id: &str) -> usize {
        match self.rpc(Request::CloseProfile(connection_id.into())) {
            Ok(Reply::Count(count)) => count,
            _ => 0,
        }
    }

    fn connected_connection_ids(&self) -> Vec<String> {
        let mut ids: Vec<_> = self
            .list_sessions()
            .into_iter()
            .filter_map(|session| {
                (!session.connection_id.is_empty()).then_some(session.connection_id)
            })
            .collect();
        ids.sort_unstable();
        ids.dedup();
        ids
    }

    fn list_sessions(&self) -> Vec<SessionInfo> {
        match self.rpc(Request::List) {
            Ok(Reply::Sessions(sessions)) => sessions,
            _ => Vec::new(),
        }
    }

    fn is_daemon(&self) -> bool {
        true
    }

    fn attach_terminal(&self, id: &str) -> Result<AttachedTerminal, CoreError> {
        let mut stream = self.socket()?;
        let alias_stream = Uuid::new_v4();
        self.request(
            &mut stream,
            Request::Attach(id.into(), 0),
            Some(alias_stream),
        )?;
        let Reply::Session(info) = read_reply(&mut stream)? else {
            return Err(unexpected());
        };
        stream.set_read_timeout(None).map_err(ipc_error)?;
        let reader = stream.try_clone().map_err(ipc_error)?;
        let (output, events) = async_channel::bounded(128);
        let (input, commands) = mpsc::channel();
        let transport_id = id.to_owned();
        let client = self.clone();
        thread::Builder::new()
            .name("kun-terminal-commands".into())
            .spawn(move || {
                while let Ok(command) = commands.recv() {
                    let result = match command {
                        TerminalCommand::Write(data) => client.write_terminal(&transport_id, &data),
                        TerminalCommand::Alias(data) => {
                            client.send_input(&transport_id, &data, Some(alias_stream))
                        }
                        TerminalCommand::Resize(cols, rows) => {
                            client.resize_terminal(&transport_id, cols, rows)
                        }
                        TerminalCommand::Close => {
                            let _ = client.close_session(&transport_id);
                            break;
                        }
                    };
                    if result.is_err() {
                        break;
                    }
                }
            })
            .map_err(ipc_error)?;
        let ssh = info.mode == "ssh";
        thread::Builder::new()
            .name("kun-terminal-output".into())
            .spawn(move || read_output(reader, output, ssh))
            .map_err(ipc_error)?;
        let transport: Arc<dyn TerminalTransport> = Arc::new(DaemonTransport { stream, input });
        Ok((info, transport, events))
    }
}

enum TerminalCommand {
    Write(Vec<u8>),
    Alias(Vec<u8>),
    Resize(u16, u16),
    Close,
}

struct DaemonTransport {
    stream: TcpStream,
    input: mpsc::Sender<TerminalCommand>,
}

impl TerminalTransport for DaemonTransport {
    fn write(&self, data: &[u8]) -> Result<(), PtyError> {
        self.input
            .send(TerminalCommand::Write(data.to_vec()))
            .map_err(|_| PtyError::Write("会话服务连接已关闭".into()))
    }
    fn write_alias(&self, data: &[u8]) -> Result<(), PtyError> {
        self.input
            .send(TerminalCommand::Alias(data.to_vec()))
            .map_err(|_| PtyError::Write("会话服务连接已关闭".into()))
    }
    fn resize(&self, cols: u16, rows: u16) -> Result<(), PtyError> {
        self.input
            .send(TerminalCommand::Resize(cols, rows))
            .map_err(|_| PtyError::Resize("会话服务连接已关闭".into()))
    }
    fn close(&self) {
        let _ = self.input.send(TerminalCommand::Close);
    }
}

impl Drop for DaemonTransport {
    fn drop(&mut self) {
        let _ = self.stream.shutdown(Shutdown::Both);
    }
}

fn read_output(mut stream: impl Read, output: async_channel::Sender<PtyEvent>, ssh: bool) {
    // Already-running v1 daemons can report an idle logout as "exited (0)".
    // Only use live SSH output as evidence, never a local shell or replay.
    let mut tail = ssh.then(kun_terminal::exit::SshOutputTail::default);
    loop {
        let mut event =
            read_event(&mut stream).unwrap_or_else(|err| PtyEvent::Exit(err.to_string()));
        match &mut event {
            PtyEvent::Data(bytes) => {
                if let Some(tail) = &mut tail {
                    tail.record(bytes);
                }
            }
            PtyEvent::Exit(reason) => {
                if let Some(tail) = tail.take() {
                    *reason = tail.finish(std::mem::take(reason));
                }
            }
            PtyEvent::Replay(_) => {}
        }
        let exit = matches!(event, PtyEvent::Exit(_));
        if output.send_blocking(event).is_err() || exit {
            return;
        }
    }
}

fn read_event(stream: &mut impl Read) -> Result<PtyEvent, CoreError> {
    let mut replay = Vec::<ReplayChunk>::new();
    let mut bytes = 0;
    loop {
        match read_frame(stream)? {
            Frame::TerminalBytes { data, .. } => {
                let Some(chunk) = replay.last_mut() else {
                    // Live output and older daemons both use plain byte frames.
                    return Ok(PtyEvent::Data(data));
                };
                bytes += data.len();
                if bytes > HISTORY_LIMIT {
                    return Err(unexpected());
                }
                chunk.data.extend_from_slice(&data);
            }
            Frame::Json(bytes) => match serde_json::from_slice(&bytes) {
                Ok(Reply::ReplaySize(cols, rows)) => {
                    // One trailing size marker is possible after the final byte.
                    if cols < 2 || rows == 0 || replay.len() > HISTORY_CHUNK_LIMIT {
                        return Err(unexpected());
                    }
                    replay.push(ReplayChunk {
                        cols,
                        rows,
                        data: Vec::new(),
                    });
                }
                Ok(Reply::ReplayEnd) => return Ok(PtyEvent::Replay(replay)),
                Ok(Reply::Exit(reason)) => return Ok(PtyEvent::Exit(reason)),
                _ => {}
            },
        }
    }
}

#[derive(Clone)]
struct OutputChunk {
    seq: u64,
    size: (u16, u16),
    data: Arc<[u8]>,
    // The injecting view still needs the raw response for conflict detection.
    // Other views, including later attachments to this session, must skip it.
    live_only: Option<Uuid>,
}

struct AliasCapture {
    owner: Uuid,
    deadline: Instant,
    echo: AliasEcho,
}

#[derive(Default)]
struct History {
    chunks: VecDeque<OutputChunk>,
    size: (u16, u16),
    bytes: usize,
    seq: u64,
    exit: Option<String>,
    alias: Option<Box<AliasCapture>>,
}

impl History {
    fn begin_input(&mut self, alias_stream: Option<Uuid>) {
        // Ordinary input also ends an unfinished capture, e.g. when the shell
        // changed its prompt. Never infer private writes from their contents.
        self.alias = alias_stream.map(|owner| {
            Box::new(AliasCapture {
                owner,
                deadline: Instant::now() + DONE_FALLBACK,
                echo: AliasEcho::new(),
            })
        });
    }

    fn echo_owner(&mut self, data: &[u8]) -> Option<Uuid> {
        let capture = self.alias.as_mut()?;
        if Instant::now() >= capture.deadline {
            self.alias = None;
            return None;
        }
        let owner = capture.owner;
        capture.echo.feed(data);
        // The live consumer processes conflicts. Do not retain duplicate names here.
        drop(capture.echo.drain_conflicts());
        if capture.echo.is_done() {
            self.alias = None;
        }
        Some(owner)
    }

    fn push(&mut self, data: &[u8]) {
        let live_only = self.echo_owner(data);
        for part in data.chunks(64 * 1024) {
            self.seq += 1;
            self.bytes += part.len();
            self.chunks.push_back(OutputChunk {
                seq: self.seq,
                size: self.size,
                data: Arc::from(part),
                live_only,
            });
            while self.bytes > HISTORY_LIMIT || self.chunks.len() > HISTORY_CHUNK_LIMIT {
                let dropped = self.chunks.pop_front().expect("history exceeds its limit");
                self.bytes -= dropped.data.len();
            }
        }
    }
}

struct OutputHub {
    history: Mutex<History>,
    changed: Condvar,
}

impl OutputHub {
    fn new(cols: u16, rows: u16) -> Self {
        Self {
            history: Mutex::new(History {
                size: (cols.max(2), rows.max(1)),
                ..History::default()
            }),
            changed: Condvar::new(),
        }
    }

    fn publish(&self, event: PtyEvent) {
        if let Ok(mut history) = self.history.lock() {
            match event {
                PtyEvent::Data(data) => history.push(&data),
                PtyEvent::Replay(chunks) => {
                    for chunk in chunks {
                        history.size = (chunk.cols, chunk.rows);
                        history.push(&chunk.data);
                    }
                }
                PtyEvent::Exit(reason) => history.exit = Some(reason),
            }
            self.changed.notify_all();
        }
    }

    fn stream(
        &self,
        stream: &mut impl Write,
        session_id: &str,
        mut seq: u64,
        alias_stream: Option<Uuid>,
    ) -> Result<(), CoreError> {
        let mut initial = true;
        loop {
            // Snapshot references, final size and exit atomically. Bytes arriving
            // during replay have larger sequence numbers and follow ReplayEnd.
            let (chunks, size, exit) = {
                let history = self.history.lock().map_err(ipc_error)?;
                let (history, _) = self
                    .changed
                    .wait_timeout_while(history, Duration::from_secs(10), |history| {
                        !initial && history.seq <= seq && history.exit.is_none()
                    })
                    .map_err(ipc_error)?;
                let first = history.chunks.partition_point(|chunk| chunk.seq <= seq);
                let chunks = history.chunks.range(first..).cloned().collect::<Vec<_>>();
                (chunks, history.size, history.exit.clone())
            };
            if !initial && chunks.is_empty() && exit.is_none() {
                write_json(stream, &Reply::Ok)?;
            }
            let mut previous_size = None;
            for chunk in chunks {
                seq = chunk.seq;
                if initial && previous_size != Some(chunk.size) {
                    write_json(stream, &Reply::ReplaySize(chunk.size.0, chunk.size.1))?;
                    previous_size = Some(chunk.size);
                }
                if chunk.live_only.is_some() && (initial || chunk.live_only != alias_stream) {
                    continue;
                }
                write_frame(
                    stream,
                    &Frame::TerminalBytes {
                        session_id: session_id.into(),
                        seq: chunk.seq,
                        data: chunk.data.to_vec(),
                    },
                )?;
            }
            if initial {
                if previous_size != Some(size) {
                    write_json(stream, &Reply::ReplaySize(size.0, size.1))?;
                }
                write_json(stream, &Reply::ReplayEnd)?;
                initial = false;
            }
            if let Some(reason) = exit {
                return write_json(stream, &Reply::Exit(reason));
            }
        }
    }
}

struct Server {
    token: String,
    address: SocketAddr,
    endpoint_file: PathBuf,
    shutdown: Arc<AtomicBool>,
    backend: InProcessBackend,
    hubs: Mutex<HashMap<String, (SessionInfo, Arc<OutputHub>)>>,
}

impl Server {
    fn close_all(&self) {
        let hubs = self
            .hubs
            .lock()
            .map(|mut guard| guard.drain().collect::<Vec<_>>())
            .unwrap_or_default();
        for (id, (_, hub)) in hubs {
            hub.publish(PtyEvent::Exit("会话服务已停止".into()));
            let _ = self.backend.close_session(&id);
        }
        for session in self.backend.list_sessions() {
            let _ = self.backend.close_session(&session.id);
        }
    }
    fn track(
        &self,
        (info, _, events): AttachedTerminal,
        cols: u16,
        rows: u16,
    ) -> Result<Reply, CoreError> {
        let output = Arc::new(OutputHub::new(cols, rows));
        self.hubs
            .lock()
            .map_err(ipc_error)?
            .insert(info.id.clone(), (info.clone(), output.clone()));
        thread::spawn(move || {
            while let Ok(event) = events.recv_blocking() {
                let exit = matches!(event, PtyEvent::Exit(_));
                output.publish(event);
                if exit {
                    return;
                }
            }
            output.publish(PtyEvent::Exit("终端已关闭".into()));
        });
        Ok(Reply::Session(info))
    }

    fn close(&self, id: &str) -> Result<(), CoreError> {
        self.hubs.lock().map_err(ipc_error)?.remove(id);
        self.backend.close_session(id)
    }

    fn process(
        &self,
        request: Request,
        stream: &mut TcpStream,
        alias_stream: Option<Uuid>,
    ) -> Result<Reply, CoreError> {
        match request {
            Request::Hello(version) if version == PROTOCOL_VERSION => Ok(Reply::Ok),
            Request::Hello(_) => Err(unexpected()),
            Request::Local(cols, rows) => {
                self.track(self.backend.create_local_session(cols, rows)?, cols, rows)
            }
            Request::LocalWithOptions(cols, rows, shell, cwd) => self.track(
                self.backend.create_local_session_with(
                    cols,
                    rows,
                    shell.as_deref(),
                    cwd.as_deref(),
                )?,
                cols,
                rows,
            ),
            Request::Ssh(profile, keepalive, cols, rows) => self.track(
                self.backend
                    .create_ssh_session(&profile, keepalive, cols, rows)?,
                cols,
                rows,
            ),
            Request::SshWithHops(profile, hops, keepalive, cols, rows) => self.track(
                self.backend
                    .create_ssh_session_with_hops(&profile, &hops, keepalive, cols, rows, None)?,
                cols,
                rows,
            ),
            Request::Test(profile) => self.backend.test_connection(&profile).map(Reply::Test),
            Request::TestWithHops(profile, hops) => self
                .backend
                .test_connection_with_hops(&profile, &hops)
                .map(Reply::Test),
            Request::AcceptHost(profile, fingerprint) => self
                .backend
                .accept_known_host(&profile, &fingerprint)
                .map(|()| Reply::Ok),
            Request::AcceptHostWithHops(profile, hops, hop_index, fingerprint) => self
                .backend
                .accept_known_host_with_hops(&profile, &hops, hop_index, &fingerprint)
                .map(|()| Reply::Ok),
            Request::Input(id) => {
                let Frame::TerminalBytes {
                    session_id, data, ..
                } = read_frame(stream)?
                else {
                    return Err(unexpected());
                };
                if session_id != id {
                    return Err(unexpected());
                }
                let hub = self
                    .hubs
                    .lock()
                    .map_err(ipc_error)?
                    .get(&id)
                    .map(|(_, hub)| hub.clone())
                    .ok_or_else(|| CoreError::NotFound(id.clone()))?;
                // Arm before the PTY can echo, without holding the output lock
                // during a potentially blocking write.
                hub.history
                    .lock()
                    .map_err(ipc_error)?
                    .begin_input(alias_stream);
                if let Err(err) = self.backend.write_terminal(&id, &data) {
                    let mut history = hub.history.lock().map_err(ipc_error)?;
                    if history.alias.as_ref().map(|a| a.owner) == alias_stream {
                        history.alias = None;
                    }
                    return Err(err);
                }
                Ok(Reply::Ok)
            }
            Request::Resize(id, cols, rows) => {
                let hub = self
                    .hubs
                    .lock()
                    .map_err(ipc_error)?
                    .get(&id)
                    .map(|(_, hub)| hub.clone())
                    .ok_or_else(|| CoreError::NotFound(id.clone()))?;
                // Serialize the PTY ioctl / SSH queue insertion with publication
                // so an immediate redraw cannot be tagged with the old width.
                let mut history = hub.history.lock().map_err(ipc_error)?;
                self.backend.resize_terminal(&id, cols, rows)?;
                history.size = (cols.max(2), rows.max(1));
                Ok(Reply::Ok)
            }
            Request::Close(id) => self.close(&id).map(|()| Reply::Ok),
            Request::CloseProfile(profile) => {
                let sessions = self.backend.list_sessions();
                let mut removed = 0;
                for session in sessions
                    .into_iter()
                    .filter(|session| session.connection_id == profile)
                {
                    if self.close(&session.id).is_ok() {
                        removed += 1;
                    }
                }
                Ok(Reply::Count(removed))
            }
            Request::List => Ok(Reply::Sessions(self.backend.list_sessions())),
            Request::RoundTrip(id) => Ok(Reply::RoundTrip(self.backend.round_trip_ms(&id))),
            Request::Attach(..) | Request::Shutdown => Err(unexpected()),
        }
    }

    fn handle(&self, mut stream: TcpStream) -> Result<(), CoreError> {
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .map_err(ipc_error)?;
        stream
            .set_write_timeout(Some(Duration::from_secs(5)))
            .map_err(ipc_error)?;
        let Frame::Json(bytes) = read_frame(&mut stream)? else {
            return Err(unexpected());
        };
        let Envelope {
            token,
            request,
            alias_stream,
        } = serde_json::from_slice(&bytes).map_err(ipc_error)?;
        if token != self.token {
            return Err(CoreError::Auth("会话服务令牌无效".into()));
        }
        if matches!(request, Request::Shutdown) {
            self.shutdown.store(true, Ordering::SeqCst);
            self.close_all();
            let _ = fs::remove_file(&self.endpoint_file);
            let reply_result = write_json(&mut stream, &Reply::Ok)
                .and_then(|()| stream.flush().map_err(ipc_error));
            let _ = TcpStream::connect_timeout(&self.address, Duration::from_millis(200));
            return reply_result;
        }
        if let Request::Attach(session_id, seq) = request {
            let record = self
                .hubs
                .lock()
                .map_err(ipc_error)?
                .get(&session_id)
                .cloned();
            if let Some((info, hub)) = record {
                write_json(&mut stream, &Reply::Session(info))?;
                return hub.stream(&mut stream, &session_id, seq, alias_stream);
            }
            return write_json(
                &mut stream,
                &Reply::Error(format!("会话不存在：{session_id}")),
            );
        }
        let reply = match self.process(request, &mut stream, alias_stream) {
            Ok(reply) => reply,
            Err(CoreError::HostKeyConflict(conflict)) => Reply::HostKey(conflict),
            Err(err) => Reply::Error(err.to_string()),
        };
        write_json(&mut stream, &reply)
    }
}

pub fn serve(dir: &Path) -> Result<(), CoreError> {
    let lease_parent = std::env::var(LEASE_PARENT_ENV)
        .ok()
        .and_then(|pid| pid.parse::<u32>().ok());
    serve_with_parent(dir, lease_parent)
}

fn serve_with_parent(dir: &Path, lease_parent: Option<u32>) -> Result<(), CoreError> {
    fs::create_dir_all(dir).map_err(ipc_error)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700)).map_err(ipc_error)?;
    }
    let guard = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(dir.join("core.lock"))
        .map_err(ipc_error)?;
    match guard.try_lock() {
        Ok(()) => {}
        Err(std::fs::TryLockError::WouldBlock) => return Ok(()),
        Err(err) => return Err(ipc_error(err)),
    }
    let listener = TcpListener::bind((IpAddr::V4(Ipv4Addr::LOCALHOST), 0)).map_err(ipc_error)?;
    let address = listener.local_addr().map_err(ipc_error)?;
    let mut secret = [0u8; 32];
    OsRng.fill_bytes(&mut secret);
    let endpoint = Endpoint {
        address,
        token: URL_SAFE_NO_PAD.encode(secret),
        version: PROTOCOL_VERSION,
        pid: Some(std::process::id()),
    };
    let endpoint_file = dir.join("core.json");
    let mut ready = tempfile::NamedTempFile::new_in(dir).map_err(ipc_error)?;
    serde_json::to_writer(&mut ready, &endpoint).map_err(ipc_error)?;
    ready.flush().map_err(ipc_error)?;
    ready.persist(&endpoint_file).map_err(ipc_error)?;
    let shutdown = Arc::new(AtomicBool::new(false));
    let server = Arc::new(Server {
        token: endpoint.token,
        address,
        endpoint_file: endpoint_file.clone(),
        shutdown,
        backend: InProcessBackend::new(),
        hubs: Mutex::new(HashMap::new()),
    });
    if let Some(parent) = lease_parent {
        watch_lease_parent(parent, Arc::clone(&server));
    }
    for connection in listener.incoming() {
        if server.shutdown.load(Ordering::SeqCst) {
            break;
        }
        let stream = connection.map_err(ipc_error)?;
        if server.shutdown.load(Ordering::SeqCst) {
            break;
        }
        let server = server.clone();
        thread::spawn(move || {
            let _ = server.handle(stream);
        });
    }
    server.close_all();
    let _ = fs::remove_file(&endpoint_file);
    Ok(())
}

/// Ties the daemon to the UI process that spawned it. Polling the parent PID
/// also covers crashes and forced kills, which never reach `Request::Shutdown`.
fn watch_lease_parent(parent: u32, server: Arc<Server>) {
    thread::spawn(move || {
        while !server.shutdown.load(Ordering::SeqCst) {
            if !process_alive(parent) {
                server.shutdown.store(true, Ordering::SeqCst);
                server.close_all();
                let _ = fs::remove_file(&server.endpoint_file);
                // Wake the blocking accept loop so `serve` can return.
                let _ = TcpStream::connect_timeout(&server.address, Duration::from_millis(200));
                return;
            }
            thread::sleep(LEASE_POLL_INTERVAL);
        }
    });
}

#[cfg(unix)]
fn process_alive(pid: u32) -> bool {
    unsafe extern "C" {
        fn kill(pid: i32, sig: i32) -> i32;
    }
    pid > 0 && pid <= i32::MAX as u32 && unsafe { kill(pid as i32, 0) == 0 }
}

#[cfg(windows)]
fn process_alive(pid: u32) -> bool {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn OpenProcess(access: u32, inherit: i32, pid: u32) -> *mut std::ffi::c_void;
        fn WaitForSingleObject(handle: *mut std::ffi::c_void, millis: u32) -> u32;
        fn CloseHandle(handle: *mut std::ffi::c_void) -> i32;
    }
    const SYNCHRONIZE: u32 = 0x0010_0000;
    const WAIT_TIMEOUT: u32 = 0x0000_0102;
    if pid == 0 {
        return false;
    }
    // SAFETY: the handle is checked and closed before returning.
    unsafe {
        let handle = OpenProcess(SYNCHRONIZE, 0, pid);
        if handle.is_null() {
            return false;
        }
        let result = WaitForSingleObject(handle, 0);
        CloseHandle(handle);
        result == WAIT_TIMEOUT
    }
}

fn write_json<T: Serialize>(stream: &mut impl Write, value: &T) -> Result<(), CoreError> {
    write_frame(
        stream,
        &Frame::Json(serde_json::to_vec(value).map_err(ipc_error)?),
    )
}

fn write_frame(stream: &mut impl Write, frame: &Frame) -> Result<(), CoreError> {
    stream
        .write_all(&encode_frame(frame).map_err(ipc_error)?)
        .map_err(ipc_error)
}

fn read_frame(stream: &mut impl Read) -> Result<Frame, CoreError> {
    let mut header = [0u8; 5];
    stream.read_exact(&mut header).map_err(ipc_error)?;
    let len = u32::from_le_bytes([header[0], header[1], header[2], header[3]]) as usize;
    if len > MAX_FRAME_LEN {
        return Err(ipc_error(io::Error::new(
            io::ErrorKind::InvalidData,
            "frame too large",
        )));
    }
    let mut buffer = vec![0; header.len() + len];
    buffer[..5].copy_from_slice(&header);
    stream.read_exact(&mut buffer[5..]).map_err(ipc_error)?;
    decode_frame(&buffer)
        .map(|(frame, _)| frame)
        .map_err(ipc_error)
}

fn read_reply(stream: &mut TcpStream) -> Result<Reply, CoreError> {
    let Frame::Json(bytes) = read_frame(stream)? else {
        return Err(unexpected());
    };
    match serde_json::from_slice(&bytes).map_err(ipc_error)? {
        Reply::HostKey(conflict) => Err(CoreError::HostKeyConflict(conflict)),
        Reply::Error(message) => Err(CoreError::Internal(message)),
        reply => Ok(reply),
    }
}

fn expect_ok(reply: Reply) -> Result<(), CoreError> {
    if matches!(reply, Reply::Ok) {
        Ok(())
    } else {
        Err(unexpected())
    }
}

fn unexpected() -> CoreError {
    CoreError::Internal("会话服务协议响应无效。".into())
}

fn ipc_error(error: impl std::fmt::Display) -> CoreError {
    CoreError::Internal(format!("会话服务连接失败：{error}"))
}

#[cfg(test)]
pub(crate) fn with_test_backend(backend: InProcessBackend, test: impl FnOnce(DaemonBackend)) {
    struct Stop(Arc<AtomicBool>);
    impl Drop for Stop {
        fn drop(&mut self) {
            self.0.store(true, Ordering::Relaxed);
        }
    }

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let address = listener.local_addr().unwrap();
    let endpoint = Endpoint {
        address,
        token: "isolated-test-token".into(),
        version: PROTOCOL_VERSION,
        pid: None,
    };
    let server = Arc::new(Server {
        token: endpoint.token.clone(),
        address,
        endpoint_file: PathBuf::new(),
        shutdown: Arc::new(AtomicBool::new(false)),
        backend,
        hubs: Mutex::new(HashMap::new()),
    });
    thread::scope(|scope| {
        let stop = Arc::new(AtomicBool::new(false));
        let _shutdown = Stop(stop.clone());
        scope.spawn(move || {
            while !stop.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        // macOS inherits the listener's nonblocking flag on accept.
                        stream.set_nonblocking(false).unwrap();
                        let server = server.clone();
                        thread::spawn(move || {
                            let _ = server.handle(stream);
                        });
                    }
                    Err(err) if err.kind() == io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(2))
                    }
                    Err(err) => panic!("test daemon listener: {err}"),
                }
            }
        });
        test(DaemonBackend {
            endpoint: Arc::new(endpoint),
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reattaching_during_alias_setup_hides_the_tail_and_preserves_the_grid() {
        // The first view disappears after a partial echo. The rest of the
        // script and prompt arrive as live data during the new view's replay.
        struct Reattach<'a> {
            hub: &'a OutputHub,
            bytes: Vec<u8>,
        }
        impl Write for Reattach<'_> {
            fn write(&mut self, data: &[u8]) -> io::Result<usize> {
                if self.bytes.is_empty() {
                    self.hub.publish(PtyEvent::Data(
                        b" ll; else alias ll='ls -l'; fi\r\n__KUN_ALIAS_EXISTS__ ll\r\n".to_vec(),
                    ));
                    self.hub.publish(PtyEvent::Data(b"user@host ~ % ".to_vec()));
                    self.hub
                        .publish(PtyEvent::Data(b"echo visible\r\nvisible\r\n".to_vec()));
                    self.hub.publish(PtyEvent::Exit("done".into()));
                }
                self.bytes.extend_from_slice(data);
                Ok(data.len())
            }

            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }

        let hub = OutputHub::new(80, 24);
        let owner = Uuid::new_v4();
        let prompt = b"user@host ~ % ";
        hub.publish(PtyEvent::Data(prompt.to_vec()));
        hub.history.lock().unwrap().begin_input(Some(owner));
        hub.publish(PtyEvent::Data(
            b" if type ll >/dev/null 2>&1; then echo __KUN".to_vec(),
        ));
        hub.history.lock().unwrap().size = (120, 36);
        hub.publish(PtyEvent::Data(b"_ALIAS_EXISTS__".to_vec()));
        let mut sink = Reattach {
            hub: &hub,
            bytes: Vec::new(),
        };
        hub.stream(&mut sink, "s", 0, Some(Uuid::new_v4())).unwrap();
        let mut stream = sink.bytes.as_slice();
        let PtyEvent::Replay(replay) = read_event(&mut stream).unwrap() else {
            panic!()
        };
        assert_eq!(
            replay,
            [
                ReplayChunk {
                    cols: 80,
                    rows: 24,
                    data: prompt.to_vec()
                },
                ReplayChunk {
                    cols: 120,
                    rows: 36,
                    data: vec![]
                },
            ]
        );
        assert!(
            matches!(read_event(&mut stream).unwrap(), PtyEvent::Data(bytes)
            if bytes == b"echo visible\r\nvisible\r\n")
        );
        assert!(matches!(
            read_event(&mut stream).unwrap(),
            PtyEvent::Exit(_)
        ));
        assert!(stream.is_empty());
    }

    #[test]
    fn replay_hides_internal_writes_only_and_never_matches_script_text() {
        let hub = OutputHub::new(80, 24);
        let owner = Uuid::new_v4();
        let script = b" if type ll >/dev/null 2>&1; then echo __KUN_ALIAS_EXISTS__ ll; else alias ll='ls -l'; fi\r\n";
        let prompt = b"user@host ~ % ";
        hub.publish(PtyEvent::Data(prompt.to_vec()));
        for command in [
            script.as_slice(),
            b" alias ll='ls -la'\r\n",
            b" unalias ll 2>/dev/null\r\n",
        ] {
            hub.history.lock().unwrap().begin_input(Some(owner));
            for chunk in command.chunks(7) {
                hub.publish(PtyEvent::Data(chunk.to_vec()));
            }
            hub.publish(PtyEvent::Data(prompt.to_vec()));
        }
        // An ordinary command with exactly the same text must survive.
        hub.publish(PtyEvent::Data(script.to_vec()));
        hub.publish(PtyEvent::Data(prompt.to_vec()));
        hub.publish(PtyEvent::Exit("end".into()));
        for _ in 0..2 {
            let mut bytes = Vec::new();
            hub.stream(&mut bytes, "s", 0, Some(Uuid::new_v4()))
                .unwrap();
            let PtyEvent::Replay(replay) = read_event(&mut bytes.as_slice()).unwrap() else {
                panic!()
            };
            assert_eq!(replay.len(), 1);
            assert_eq!(replay[0].data, [prompt.as_slice(), script, prompt].concat());
        }
    }

    #[test]
    fn interrupted_alias_capture_releases_live_output() {
        let mut history = History::default();
        let stream = Uuid::new_v4();
        history.begin_input(Some(stream));
        history.push(b"partial");
        assert_eq!(history.chunks.back().unwrap().live_only, Some(stream));
        history.begin_input(None);
        history.push(b"manual");
        assert!(history.chunks.back().unwrap().live_only.is_none());
        history.begin_input(Some(stream));
        history.alias.as_mut().unwrap().deadline = Instant::now();
        history.push(b"after timeout");
        assert!(history.chunks.back().unwrap().live_only.is_none());
        assert!(history.alias.is_none());
        let old: Envelope =
            serde_json::from_str(r#"{"token":"test","request":{"Input":"s"}}"#).unwrap();
        assert_eq!(old.alias_stream, None);
    }

    #[test]
    fn replay_preserves_grid_changes_and_hands_off_to_live_output_once() {
        // Inject live output during the first write, after the snapshot has
        // been taken but before the reader receives any of its contents.
        struct Sink<'a> {
            hub: &'a OutputHub,
            bytes: Vec<u8>,
        }
        impl Write for Sink<'_> {
            fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
                if self.bytes.is_empty() {
                    self.hub.publish(PtyEvent::Data(b"live".to_vec()));
                    self.hub.publish(PtyEvent::Exit("done".into()));
                }
                self.bytes.extend_from_slice(buf);
                Ok(buf.len())
            }

            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }

        let hub = OutputHub::new(100, 30);
        hub.publish(PtyEvent::Data(b"one".to_vec()));
        hub.publish(PtyEvent::Data(b"two".to_vec()));
        hub.history.lock().unwrap().size = (150, 40);
        hub.publish(PtyEvent::Data(b"wide".to_vec()));
        hub.history.lock().unwrap().size = (80, 24);
        let mut sink = Sink {
            hub: &hub,
            bytes: Vec::new(),
        };
        hub.stream(&mut sink, "s", 0, None).unwrap();

        let mut input = sink.bytes.as_slice();
        let PtyEvent::Replay(chunks) = read_event(&mut input).unwrap() else {
            panic!("missing initial replay");
        };
        assert_eq!(
            chunks,
            [
                ReplayChunk {
                    cols: 100,
                    rows: 30,
                    data: b"onetwo".to_vec(),
                },
                ReplayChunk {
                    cols: 150,
                    rows: 40,
                    data: b"wide".to_vec(),
                },
                ReplayChunk {
                    cols: 80,
                    rows: 24,
                    data: Vec::new(),
                },
            ]
        );
        assert!(matches!(read_event(&mut input).unwrap(), PtyEvent::Data(data) if data == b"live"));
        assert!(
            matches!(read_event(&mut input).unwrap(), PtyEvent::Exit(reason) if reason == "done")
        );
        assert!(input.is_empty());

        // A V1 reader ignoring the new JSON still sees the original frames.
        let mut legacy = sink.bytes.as_slice();
        let mut frames = Vec::new();
        while !legacy.is_empty() {
            if let Frame::TerminalBytes { seq, data, .. } = read_frame(&mut legacy).unwrap() {
                frames.push((seq, data));
            }
        }
        assert_eq!(
            frames,
            [
                (1, b"one".to_vec()),
                (2, b"two".to_vec()),
                (3, b"wide".to_vec()),
                (4, b"live".to_vec()),
            ]
        );
    }

    #[test]
    fn legacy_idle_detection_only_applies_to_live_ssh_bytes() {
        for (ssh, replay, expected) in [
            (true, false, kun_terminal::exit::IDLE_LOGOUT),
            (false, false, "exited (0)"),
            (true, true, "exited (0)"),
        ] {
            let mut bytes = Vec::new();
            if replay {
                write_json(&mut bytes, &Reply::ReplaySize(80, 24)).unwrap();
            }
            write_frame(
                &mut bytes,
                &Frame::TerminalBytes {
                    session_id: "test".into(),
                    seq: 1,
                    data: b"$timed out waiting for input: auto-logout\r\n".to_vec(),
                },
            )
            .unwrap();
            if replay {
                write_json(&mut bytes, &Reply::ReplayEnd).unwrap();
            }
            write_json(&mut bytes, &Reply::Exit("exited (0)".into())).unwrap();
            let (tx, rx) = async_channel::unbounded();
            read_output(bytes.as_slice(), tx, ssh);
            assert!(matches!(
                rx.try_recv().unwrap(),
                PtyEvent::Replay(_) | PtyEvent::Data(_)
            ));
            assert!(matches!(rx.try_recv().unwrap(), PtyEvent::Exit(reason) if reason == expected));
        }
    }

    #[test]
    fn older_daemons_stream_bytes_without_replay_markers() {
        let mut bytes = Vec::new();
        write_json(&mut bytes, &Reply::Ok).unwrap();
        write_frame(
            &mut bytes,
            &Frame::TerminalBytes {
                session_id: "s".into(),
                seq: 1,
                data: b"raw".to_vec(),
            },
        )
        .unwrap();
        assert!(
            matches!(read_event(&mut bytes.as_slice()).unwrap(), PtyEvent::Data(data) if data == b"raw")
        );
    }

    #[test]
    fn shutdown_returns_false_when_no_daemon_is_running() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(DaemonBackend::status(dir.path()), DaemonStatus::default());
        assert!(!DaemonBackend::shutdown(dir.path()).unwrap());
    }

    #[test]
    fn serve_and_shutdown_stops_listener_and_cleans_endpoint() {
        let dir = tempfile::tempdir().unwrap();
        let serve_dir = dir.path().to_path_buf();
        let handle = thread::spawn(move || serve(&serve_dir));

        let deadline = Instant::now() + Duration::from_secs(5);
        while !DaemonBackend::status(dir.path()).running {
            assert!(Instant::now() < deadline, "daemon did not start in time");
            thread::sleep(Duration::from_millis(20));
        }

        assert!(dir.path().join("core.json").exists());
        assert_eq!(
            DaemonBackend::status(dir.path()),
            DaemonStatus {
                running: true,
                sessions: 0,
            }
        );

        assert!(DaemonBackend::shutdown(dir.path()).unwrap());
        handle.join().unwrap().unwrap();
        assert!(!dir.path().join("core.json").exists());
        assert_eq!(DaemonBackend::status(dir.path()), DaemonStatus::default());
    }

    #[test]
    fn daemon_stops_when_its_lease_parent_is_gone() {
        let dir = tempfile::tempdir().unwrap();
        let serve_dir = dir.path().to_path_buf();
        // u32::MAX is never a live process, so the lease watcher fires promptly.
        let handle = thread::spawn(move || serve_with_parent(&serve_dir, Some(u32::MAX)));
        let deadline = Instant::now() + Duration::from_secs(5);
        while !handle.is_finished() {
            assert!(
                Instant::now() < deadline,
                "daemon did not stop after its lease parent exited"
            );
            thread::sleep(Duration::from_millis(20));
        }
        handle.join().unwrap().unwrap();
        assert!(!dir.path().join("core.json").exists());
    }

    #[test]
    fn process_alive_distinguishes_current_and_invalid_pids() {
        assert!(process_alive(std::process::id()));
        assert!(!process_alive(u32::MAX));
    }
}
