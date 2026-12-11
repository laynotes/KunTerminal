use std::collections::{HashMap, VecDeque};
use std::fs::{self, OpenOptions};
use std::io::{self, Read, Write};
use std::net::{IpAddr, Ipv4Addr, Shutdown, SocketAddr, TcpListener, TcpStream};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::{Arc, Condvar, Mutex, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use kun_proto::frame::{Frame, MAX_FRAME_LEN, decode_frame, encode_frame};
use kun_proto::{Connection, ConnectionTestResult, SessionInfo};
use kun_terminal::{PtyError, PtyEvent, TerminalTransport};
use rand::{RngCore, rngs::OsRng};
use serde::{Deserialize, Serialize};

use crate::session::AttachedTerminal;
use crate::sftp::SftpConnection;
use crate::{
    CoreError, HostKeyConflict, InProcessBackend, SessionBackend, default_known_hosts_path,
};

const PROTOCOL_VERSION: u16 = 1;
const HISTORY_LIMIT: usize = 2 * 1024 * 1024;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(1);
const RESPONSE_TIMEOUT: Duration = Duration::from_secs(55);

#[derive(Clone, Serialize, Deserialize)]
struct Endpoint {
    address: SocketAddr,
    token: String,
    version: u16,
}

#[derive(Serialize, Deserialize)]
struct Envelope {
    token: String,
    request: Request,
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
}

#[derive(Serialize, Deserialize)]
enum Reply {
    Ok,
    Session(SessionInfo),
    Sessions(Vec<SessionInfo>),
    Test(ConnectionTestResult),
    Count(usize),
    Exit(String),
    HostKey(HostKeyConflict),
    Error(String),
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
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            command.process_group(0);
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
        expect_ok(client.rpc(Request::Hello(PROTOCOL_VERSION), None)?)?;
        Ok(client)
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

    fn request(&self, stream: &mut TcpStream, request: Request) -> Result<(), CoreError> {
        write_json(
            stream,
            &Envelope {
                token: self.endpoint.token.clone(),
                request,
            },
        )
    }

    fn rpc(&self, request: Request, bytes: Option<(&str, &[u8])>) -> Result<Reply, CoreError> {
        let mut stream = self.socket()?;
        self.request(&mut stream, request)?;
        if let Some((id, data)) = bytes {
            write_frame(
                &mut stream,
                &Frame::TerminalBytes {
                    session_id: id.to_owned(),
                    seq: 0,
                    data: data.to_vec(),
                },
            )?;
        }
        read_reply(&mut stream)
    }

    fn create(&self, request: Request) -> Result<AttachedTerminal, CoreError> {
        let Reply::Session(info) = self.rpc(request, None)? else {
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
    fn create_local_session(&self, cols: u16, rows: u16) -> Result<AttachedTerminal, CoreError> {
        self.create(Request::Local(cols, rows))
    }

    fn create_ssh_session(
        &self,
        conn: &Connection,
        keepalive: i32,
        cols: u16,
        rows: u16,
    ) -> Result<AttachedTerminal, CoreError> {
        self.create(Request::Ssh(conn.clone(), keepalive, cols, rows))
    }

    fn test_connection(&self, conn: &Connection) -> Result<ConnectionTestResult, CoreError> {
        match self.rpc(Request::Test(conn.clone()), None)? {
            Reply::Test(result) => Ok(result),
            _ => Err(unexpected()),
        }
    }

    fn accept_known_host(&self, conn: &Connection, fingerprint: &str) -> Result<(), CoreError> {
        expect_ok(self.rpc(
            Request::AcceptHost(conn.clone(), fingerprint.to_owned()),
            None,
        )?)
    }

    fn open_sftp(&self, conn: &Connection, keepalive: i32) -> Result<SftpConnection, CoreError> {
        SftpConnection::connect(conn, keepalive, &default_known_hosts_path())
    }

    fn write_terminal(&self, session_id: &str, data: &[u8]) -> Result<(), CoreError> {
        for chunk in data.chunks(64 * 1024) {
            expect_ok(self.rpc(Request::Input(session_id.into()), Some((session_id, chunk)))?)?;
        }
        Ok(())
    }

    fn resize_terminal(&self, session_id: &str, cols: u16, rows: u16) -> Result<(), CoreError> {
        expect_ok(self.rpc(Request::Resize(session_id.into(), cols, rows), None)?)
    }

    fn close_session(&self, session_id: &str) -> Result<(), CoreError> {
        expect_ok(self.rpc(Request::Close(session_id.into()), None)?)
    }

    fn close_by_connection_id(&self, connection_id: &str) -> usize {
        match self.rpc(Request::CloseProfile(connection_id.into()), None) {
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
        match self.rpc(Request::List, None) {
            Ok(Reply::Sessions(sessions)) => sessions,
            _ => Vec::new(),
        }
    }

    fn is_daemon(&self) -> bool {
        true
    }

    fn attach_terminal(&self, id: &str) -> Result<AttachedTerminal, CoreError> {
        let mut stream = self.socket()?;
        self.request(&mut stream, Request::Attach(id.into(), 0))?;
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
        thread::Builder::new()
            .name("kun-terminal-output".into())
            .spawn(move || read_output(reader, output))
            .map_err(ipc_error)?;
        let transport: Arc<dyn TerminalTransport> = Arc::new(DaemonTransport { stream, input });
        Ok((info, transport, events))
    }
}

enum TerminalCommand {
    Write(Vec<u8>),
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

fn read_output(mut stream: TcpStream, output: async_channel::Sender<PtyEvent>) {
    loop {
        match read_frame(&mut stream) {
            Ok(Frame::TerminalBytes { data, .. }) => {
                if output.send_blocking(PtyEvent::Data(data)).is_err() {
                    return;
                }
            }
            Ok(Frame::Json(bytes)) => {
                if let Ok(Reply::Exit(reason)) = serde_json::from_slice(&bytes) {
                    let _ = output.send_blocking(PtyEvent::Exit(reason));
                    return;
                }
            }
            Err(err) => {
                let _ = output.send_blocking(PtyEvent::Exit(err.to_string()));
                return;
            }
        }
    }
}

#[derive(Default)]
struct History {
    chunks: VecDeque<(u64, Arc<[u8]>)>,
    bytes: usize,
    seq: u64,
    exit: Option<String>,
}

#[derive(Default)]
struct OutputHub {
    history: Mutex<History>,
    changed: Condvar,
}

impl OutputHub {
    fn publish(&self, event: PtyEvent) {
        if let Ok(mut history) = self.history.lock() {
            match event {
                PtyEvent::Data(data) => {
                    for part in data.chunks(64 * 1024) {
                        history.seq += 1;
                        let seq = history.seq;
                        history.bytes += part.len();
                        history.chunks.push_back((seq, Arc::from(part)));
                        while history.bytes > HISTORY_LIMIT {
                            if let Some((_, dropped)) = history.chunks.pop_front() {
                                history.bytes -= dropped.len();
                            }
                        }
                    }
                }
                PtyEvent::Exit(reason) => history.exit = Some(reason),
            }
            self.changed.notify_all();
        }
    }

    fn stream(
        &self,
        stream: &mut TcpStream,
        session_id: &str,
        mut seq: u64,
    ) -> Result<(), CoreError> {
        loop {
            let (chunks, exit) = {
                let history = self.history.lock().map_err(ipc_error)?;
                let (history, _) = self
                    .changed
                    .wait_timeout_while(history, Duration::from_secs(10), |history| {
                        history.seq <= seq && history.exit.is_none()
                    })
                    .map_err(ipc_error)?;
                let chunks = history
                    .chunks
                    .iter()
                    .filter(|(index, _)| *index > seq)
                    .cloned()
                    .collect::<Vec<_>>();
                (chunks, history.exit.clone())
            };
            if chunks.is_empty() && exit.is_none() {
                write_json(stream, &Reply::Ok)?;
            }
            for (index, data) in chunks {
                write_frame(
                    stream,
                    &Frame::TerminalBytes {
                        session_id: session_id.into(),
                        seq: index,
                        data: data.to_vec(),
                    },
                )?;
                seq = index;
            }
            if let Some(reason) = exit {
                return write_json(stream, &Reply::Exit(reason));
            }
        }
    }
}

struct Server {
    token: String,
    backend: InProcessBackend,
    hubs: Mutex<HashMap<String, (SessionInfo, Arc<OutputHub>)>>,
}

impl Server {
    fn track(&self, (info, _, events): AttachedTerminal) -> Result<Reply, CoreError> {
        let output = Arc::new(OutputHub::default());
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

    fn process(&self, request: Request, stream: &mut TcpStream) -> Result<Reply, CoreError> {
        match request {
            Request::Hello(version) if version == PROTOCOL_VERSION => Ok(Reply::Ok),
            Request::Hello(_) => Err(unexpected()),
            Request::Local(cols, rows) => {
                self.track(self.backend.create_local_session(cols, rows)?)
            }
            Request::Ssh(profile, keepalive, cols, rows) => self.track(
                self.backend
                    .create_ssh_session(&profile, keepalive, cols, rows)?,
            ),
            Request::Test(profile) => self.backend.test_connection(&profile).map(Reply::Test),
            Request::AcceptHost(profile, fingerprint) => self
                .backend
                .accept_known_host(&profile, &fingerprint)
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
                self.backend.write_terminal(&id, &data).map(|()| Reply::Ok)
            }
            Request::Resize(id, cols, rows) => self
                .backend
                .resize_terminal(&id, cols, rows)
                .map(|()| Reply::Ok),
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
            Request::Attach(..) => Err(unexpected()),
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
        let Envelope { token, request } = serde_json::from_slice(&bytes).map_err(ipc_error)?;
        if token != self.token {
            return Err(CoreError::Auth("会话服务令牌无效".into()));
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
                return hub.stream(&mut stream, &session_id, seq);
            }
            return write_json(
                &mut stream,
                &Reply::Error(format!("会话不存在：{session_id}")),
            );
        }
        let reply = match self.process(request, &mut stream) {
            Ok(reply) => reply,
            Err(CoreError::HostKeyConflict(conflict)) => Reply::HostKey(conflict),
            Err(err) => Reply::Error(err.to_string()),
        };
        write_json(&mut stream, &reply)
    }
}

pub fn serve(dir: &Path) -> Result<(), CoreError> {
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
    let mut secret = [0u8; 32];
    OsRng.fill_bytes(&mut secret);
    let endpoint = Endpoint {
        address: listener.local_addr().map_err(ipc_error)?,
        token: URL_SAFE_NO_PAD.encode(secret),
        version: PROTOCOL_VERSION,
    };
    let mut ready = tempfile::NamedTempFile::new_in(dir).map_err(ipc_error)?;
    serde_json::to_writer(&mut ready, &endpoint).map_err(ipc_error)?;
    ready.flush().map_err(ipc_error)?;
    ready.persist(dir.join("core.json")).map_err(ipc_error)?;
    let server = Arc::new(Server {
        token: endpoint.token,
        backend: InProcessBackend::new(),
        hubs: Mutex::new(HashMap::new()),
    });
    for connection in listener.incoming() {
        let stream = connection.map_err(ipc_error)?;
        let server = server.clone();
        thread::spawn(move || {
            let _ = server.handle(stream);
        });
    }
    Ok(())
}

fn write_json<T: Serialize>(stream: &mut TcpStream, value: &T) -> Result<(), CoreError> {
    write_frame(
        stream,
        &Frame::Json(serde_json::to_vec(value).map_err(ipc_error)?),
    )
}

fn write_frame(stream: &mut TcpStream, frame: &Frame) -> Result<(), CoreError> {
    stream
        .write_all(&encode_frame(frame).map_err(ipc_error)?)
        .map_err(ipc_error)
}

fn read_frame(stream: &mut TcpStream) -> Result<Frame, CoreError> {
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
    use std::sync::atomic::{AtomicBool, Ordering};

    struct Stop(Arc<AtomicBool>);
    impl Drop for Stop {
        fn drop(&mut self) {
            self.0.store(true, Ordering::Relaxed);
        }
    }

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let endpoint = Endpoint {
        address: listener.local_addr().unwrap(),
        token: "isolated-test-token".into(),
        version: PROTOCOL_VERSION,
    };
    let server = Arc::new(Server {
        token: endpoint.token.clone(),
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
