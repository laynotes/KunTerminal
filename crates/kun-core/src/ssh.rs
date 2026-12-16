use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use async_channel::{Receiver, Sender};
use kun_proto::{Connection, ConnectionTestResult, SessionInfo};
use kun_terminal::exit::{self, SshOutputTail};
use kun_terminal::{PtyError, PtyEvent, TerminalTransport};
use russh::client::{self, AuthResult, DisconnectReason, KeyboardInteractiveAuthResponse};
use russh::keys::{PrivateKeyWithHashAlg, PublicKeyOrCertificate, load_secret_key};
use russh::{Channel, ChannelMsg, ChannelOpenFailure, Disconnect, MethodKind};
use tokio::runtime::{Builder, Runtime};
use tokio::sync::mpsc::{self, UnboundedSender};
use uuid::Uuid;

use crate::known_hosts::{
    HostKeyCheckResult, accept_known_host_at, check_known_host_at, format_fingerprint,
    normalize_fingerprint,
};
use crate::session::{CoreError, HostKeyConflict, HostKeyConflictKind};

static SSH_RUNTIME: OnceLock<Runtime> = OnceLock::new();
pub(crate) const SSH_SETUP_TIMEOUT: Duration = Duration::from_secs(12);

pub(crate) fn ssh_runtime() -> Result<&'static Runtime, CoreError> {
    if let Some(rt) = SSH_RUNTIME.get() {
        return Ok(rt);
    }
    let rt = Builder::new_multi_thread()
        .enable_all()
        .worker_threads(2)
        .thread_name("kun-ssh-rt")
        .build()
        .map_err(|err| CoreError::Internal(format!("failed to start ssh tokio runtime: {err}")))?;
    let _ = SSH_RUNTIME.set(rt);
    Ok(SSH_RUNTIME.get().expect("runtime initialized"))
}

enum SshCommand {
    Data(Vec<u8>),
    Resize { cols: u16, rows: u16 },
    Close,
}

pub struct SshTransport {
    cmd_tx: UnboundedSender<SshCommand>,
}

impl TerminalTransport for SshTransport {
    fn write(&self, data: &[u8]) -> Result<(), PtyError> {
        if data.is_empty() {
            return Ok(());
        }
        self.cmd_tx
            .send(SshCommand::Data(data.to_vec()))
            .map_err(|_| PtyError::Write("ssh channel closed".to_string()))
    }

    fn resize(&self, cols: u16, rows: u16) -> Result<(), PtyError> {
        self.cmd_tx
            .send(SshCommand::Resize {
                cols: cols.max(2),
                rows: rows.max(1),
            })
            .map_err(|_| PtyError::Resize("ssh channel closed".to_string()))
    }

    fn close(&self) {
        let _ = self.cmd_tx.send(SshCommand::Close);
    }
}

impl Drop for SshTransport {
    fn drop(&mut self) {
        self.close();
    }
}

pub(crate) type ForwardedTcpipCallback = Arc<
    dyn Fn(
            Channel<client::Msg>,
            String,
            u32,
            String,
            u32,
            client::ChannelOpenHandle,
        ) + Send
        + Sync,
>;

pub(crate) type DisconnectCallback = Arc<dyn Fn() + Send + Sync>;

#[derive(Clone, Default)]
pub(crate) struct SshForwardHooks {
    pub on_forwarded_tcpip: Option<ForwardedTcpipCallback>,
    pub on_disconnect: Option<DisconnectCallback>,
}

pub(crate) struct SshClientHandler {
    host: String,
    port: u16,
    known_hosts_path: PathBuf,
    accept_fingerprint: Option<String>,
    conflict: Arc<Mutex<Option<HostKeyConflict>>>,
    accepted: Arc<AtomicBool>,
    forward_hooks: SshForwardHooks,
}

impl client::Handler for SshClientHandler {
    type Error = russh::Error;

    async fn check_server_key(
        &mut self,
        server_public_key: &PublicKeyOrCertificate,
    ) -> Result<bool, Self::Error> {
        let pubkey = server_public_key.public_key();
        let fingerprint = format_fingerprint(&pubkey);
        let key_type = pubkey.algorithm().as_str().to_string();

        if let Some(expected_fp) = &self.accept_fingerprint {
            if normalize_fingerprint(expected_fp) != normalize_fingerprint(&fingerprint) {
                if let Ok(mut guard) = self.conflict.lock() {
                    *guard = Some(HostKeyConflict {
                        kind: HostKeyConflictKind::Mismatch,
                        host: self.host.clone(),
                        port: self.port,
                        key_type,
                        fingerprint: fingerprint.clone(),
                        message: format!(
                            "knownhosts: fingerprint mismatch for {}:{} (got {}, want {})",
                            self.host, self.port, fingerprint, expected_fp
                        ),
                    });
                }
                return Ok(false);
            }
            if accept_known_host_at(&self.known_hosts_path, &self.host, self.port, &pubkey).is_err()
            {
                return Ok(false);
            }
            self.accepted.store(true, Ordering::SeqCst);
            return Ok(true);
        }

        match check_known_host_at(&self.known_hosts_path, &self.host, self.port, &pubkey) {
            Ok(HostKeyCheckResult::Matched) => Ok(true),
            Ok(HostKeyCheckResult::Unknown {
                host,
                port,
                key_type,
                fingerprint,
            }) => {
                if let Ok(mut guard) = self.conflict.lock() {
                    *guard = Some(HostKeyConflict {
                        kind: HostKeyConflictKind::Unknown,
                        message: format!(
                            "knownhosts: unknown host key for {}:{} ({} {})",
                            host, port, key_type, fingerprint
                        ),
                        host,
                        port,
                        key_type,
                        fingerprint,
                    });
                }
                Ok(false)
            }
            Ok(HostKeyCheckResult::Mismatch {
                host,
                port,
                key_type,
                fingerprint,
            }) => {
                if let Ok(mut guard) = self.conflict.lock() {
                    *guard = Some(HostKeyConflict {
                        kind: HostKeyConflictKind::Mismatch,
                        message: format!(
                            "knownhosts: key mismatch for {}:{} ({} {})",
                            host, port, key_type, fingerprint
                        ),
                        host,
                        port,
                        key_type,
                        fingerprint,
                    });
                }
                Ok(false)
            }
            Err(_) => Ok(false),
        }
    }

    async fn server_channel_open_forwarded_tcpip(
        &mut self,
        channel: Channel<client::Msg>,
        connected_address: &str,
        connected_port: u32,
        originator_address: &str,
        originator_port: u32,
        reply: client::ChannelOpenHandle,
        _session: &mut client::Session,
    ) -> Result<(), Self::Error> {
        if let Some(hook) = self.forward_hooks.on_forwarded_tcpip.as_ref() {
            hook(
                channel,
                connected_address.to_owned(),
                connected_port,
                originator_address.to_owned(),
                originator_port,
                reply,
            );
        } else {
            reply
                .reject(ChannelOpenFailure::AdministrativelyProhibited)
                .await;
        }
        Ok(())
    }

    async fn disconnected(
        &mut self,
        reason: DisconnectReason<Self::Error>,
    ) -> Result<(), Self::Error> {
        if let Some(hook) = self.forward_hooks.on_disconnect.as_ref() {
            hook();
        }
        match reason {
            DisconnectReason::ReceivedDisconnect(_) => Ok(()),
            DisconnectReason::Error(e) => Err(e),
        }
    }
}

fn normalized_host_port(conn: &Connection) -> Result<(String, u16, String), CoreError> {
    let host = conn.host.trim();
    let host = host
        .strip_prefix('[')
        .and_then(|value| value.strip_suffix(']'))
        .unwrap_or(host);
    let username = conn.username.trim().to_string();
    if host.is_empty() {
        return Err(CoreError::Validation("主机地址不能为空".to_string()));
    }
    if username.is_empty() {
        return Err(CoreError::Validation("用户名不能为空".to_string()));
    }
    let port = if conn.port <= 0 {
        22
    } else {
        u16::try_from(conn.port)
            .map_err(|_| CoreError::Validation(format!("端口超出范围: {}", conn.port)))?
    };
    Ok((host.to_owned(), port, username))
}

fn resolve_private_key_path(conn: &Connection) -> Result<PathBuf, CoreError> {
    let raw = if !conn.private_key_path.trim().is_empty() {
        conn.private_key_path.trim()
    } else {
        conn.private_key_name.trim()
    };
    if raw.is_empty() {
        return Err(CoreError::Validation("请填写私钥文件路径".to_string()));
    }

    let expanded = expand_tilde(raw);
    if expanded.exists() {
        return Ok(expanded);
    }
    if !raw.contains('/') && !raw.contains('\\') {
        if let Some(home) = dirs::home_dir() {
            let candidate = home.join(".ssh").join(raw);
            if candidate.exists() {
                return Ok(candidate);
            }
        }
    }
    Err(CoreError::Validation(format!(
        "找不到私钥文件: {}",
        expanded.display()
    )))
}

fn expand_tilde(raw: &str) -> PathBuf {
    if raw == "~" {
        return dirs::home_dir().unwrap_or_else(|| PathBuf::from(raw));
    }
    if let Some(rest) = raw.strip_prefix("~/")
        && let Some(home) = dirs::home_dir()
    {
        return home.join(rest);
    }
    PathBuf::from(raw)
}

async fn dial_handle(
    host: &str,
    port: u16,
    keepalive_secs: i32,
    known_hosts_path: &Path,
    accept_fingerprint: Option<String>,
    forward_hooks: SshForwardHooks,
) -> Result<(client::Handle<SshClientHandler>, Arc<AtomicBool>), CoreError> {
    let conflict = Arc::new(Mutex::new(None));
    let accepted = Arc::new(AtomicBool::new(false));
    let handler = SshClientHandler {
        host: host.to_string(),
        port,
        known_hosts_path: known_hosts_path.to_path_buf(),
        accept_fingerprint,
        conflict: Arc::clone(&conflict),
        accepted: Arc::clone(&accepted),
        forward_hooks,
    };

    let mut config = client::Config::default();
    config.nodelay = true;
    config.inactivity_timeout = None;
    if keepalive_secs > 0 {
        config.keepalive_interval = Some(Duration::from_secs(keepalive_secs as u64));
        config.keepalive_max = 3;
    }

    let connect_res = tokio::time::timeout(
        SSH_SETUP_TIMEOUT,
        client::connect(Arc::new(config), (host, port), handler),
    )
    .await;

    if let Ok(mut guard) = conflict.lock()
        && let Some(c) = guard.take()
    {
        return Err(CoreError::HostKeyConflict(c));
    }

    match connect_res {
        Ok(Ok(handle)) => Ok((handle, accepted)),
        Ok(Err(err)) => Err(CoreError::Ssh(format!("SSH 握手失败: {err}"))),
        Err(_) => Err(CoreError::Ssh(format!("连接超时 (12s): {host}:{port}"))),
    }
}

async fn authenticate_handle(
    handle: &mut client::Handle<SshClientHandler>,
    conn: &Connection,
    username: &str,
) -> Result<(), CoreError> {
    if conn.auth_type.trim().eq_ignore_ascii_case("key") {
        let key_path = resolve_private_key_path(conn)?;
        let passphrase = (!conn.passphrase.is_empty()).then_some(conn.passphrase.as_str());
        let key = load_secret_key(&key_path, passphrase).map_err(|err| {
            let msg = err.to_string();
            if msg.to_lowercase().contains("encrypted") {
                CoreError::Auth("私钥已加密，请填写正确的私钥口令".to_string())
            } else {
                CoreError::Auth(format!("加载私钥失败 ({}): {err}", key_path.display()))
            }
        })?;

        let rsa_hash = if key.algorithm().is_rsa() {
            handle
                .best_supported_rsa_hash()
                .await
                .ok()
                .flatten()
                .flatten()
        } else {
            None
        };
        let key_with_alg = PrivateKeyWithHashAlg::new(Arc::new(key), rsa_hash);
        let auth_res = handle
            .authenticate_publickey(username, key_with_alg)
            .await
            .map_err(|err| CoreError::Auth(format!("公钥认证请求失败: {err}")))?;
        return match auth_res {
            AuthResult::Success => Ok(()),
            AuthResult::Failure { .. } => {
                Err(CoreError::Auth("服务器拒绝了该公钥认证".to_string()))
            }
        };
    }

    if conn.password.is_empty() {
        return Err(CoreError::Validation("请填写密码".to_string()));
    }

    let auth_res = handle
        .authenticate_password(username, &conn.password)
        .await
        .map_err(|err| CoreError::Auth(format!("密码认证请求失败: {err}")))?;

    match auth_res {
        AuthResult::Success => Ok(()),
        AuthResult::Failure {
            remaining_methods, ..
        } => {
            if remaining_methods.contains(&MethodKind::KeyboardInteractive) {
                let mut kbi = handle
                    .authenticate_keyboard_interactive_start(username, None::<String>)
                    .await
                    .map_err(|err| CoreError::Auth(format!("交互式认证失败: {err}")))?;
                for _ in 0..4 {
                    match kbi {
                        KeyboardInteractiveAuthResponse::Success => return Ok(()),
                        KeyboardInteractiveAuthResponse::InfoRequest { prompts, .. } => {
                            let answers = vec![conn.password.clone(); prompts.len()];
                            kbi = handle
                                .authenticate_keyboard_interactive_respond(answers)
                                .await
                                .map_err(|err| {
                                    CoreError::Auth(format!("交互式认证响应失败: {err}"))
                                })?;
                        }
                        KeyboardInteractiveAuthResponse::Failure { .. } => break,
                    }
                }
            }
            Err(CoreError::Auth("用户名或密码不正确".to_string()))
        }
    }
}

async fn authenticate_with_timeout(
    handle: &mut client::Handle<SshClientHandler>,
    conn: &Connection,
    username: &str,
) -> Result<(), CoreError> {
    tokio::time::timeout(
        SSH_SETUP_TIMEOUT,
        authenticate_handle(handle, conn, username),
    )
    .await
    .map_err(|_| CoreError::Ssh("SSH 用户认证超时".to_string()))?
}

pub(crate) async fn connect_authenticated_with_hooks(
    conn: &Connection,
    keepalive_secs: i32,
    known_hosts_path: &Path,
    forward_hooks: SshForwardHooks,
) -> Result<(client::Handle<SshClientHandler>, String, String), CoreError> {
    let (host, port, username) = normalized_host_port(conn)?;
    let (mut handle, _) = dial_handle(
        &host,
        port,
        keepalive_secs,
        known_hosts_path,
        None,
        forward_hooks,
    )
    .await?;
    if let Err(err) = authenticate_with_timeout(&mut handle, conn, &username).await {
        let _ = handle
            .disconnect(Disconnect::ByApplication, "auth failed", "en")
            .await;
        return Err(err);
    }
    Ok((handle, host, username))
}

pub(crate) async fn connect_authenticated(
    conn: &Connection,
    keepalive_secs: i32,
    known_hosts_path: &Path,
) -> Result<(client::Handle<SshClientHandler>, String, String), CoreError> {
    connect_authenticated_with_hooks(
        conn,
        keepalive_secs,
        known_hosts_path,
        SshForwardHooks::default(),
    )
    .await
}

async fn wait_for_channel_reply(
    channel: &mut Channel<client::Msg>,
    events: &Sender<PtyEvent>,
    request: &str,
) -> Result<(), CoreError> {
    loop {
        match channel.wait().await {
            Some(ChannelMsg::Success) => return Ok(()),
            Some(ChannelMsg::Failure) => {
                return Err(CoreError::Ssh(format!("服务器拒绝{request}")));
            }
            Some(ChannelMsg::Eof | ChannelMsg::Close) | None => {
                return Err(CoreError::Ssh(format!("{request}时 SSH 通道已关闭")));
            }
            Some(ChannelMsg::Data { data } | ChannelMsg::ExtendedData { data, .. }) => {
                events
                    .send(PtyEvent::Data(data.to_vec()))
                    .await
                    .map_err(|_| CoreError::Ssh("终端接收通道已关闭".to_string()))?;
            }
            _ => {}
        }
    }
}

async fn probe_remote_shell(handle: &client::Handle<SshClientHandler>, command: &str) -> Option<String> {
    let deadline = Duration::from_millis(750);
    let mut channel = tokio::time::timeout(deadline, handle.channel_open_session()).await.ok()?.ok()?;
    let response = tokio::time::timeout(deadline, async {
        channel.exec(true, command).await.ok()?;
        let mut bytes = Vec::new();
        while let Some(message) = channel.wait().await {
            match message {
                ChannelMsg::Data { data } if bytes.len() + data.len() <= 8192 => bytes.extend_from_slice(&data),
                ChannelMsg::Data { .. } | ChannelMsg::Failure | ChannelMsg::ExitStatus { exit_status: 1.. } => return None,
                ChannelMsg::Eof | ChannelMsg::Close => break,
                _ => {},
            }
        }
        String::from_utf8(bytes).ok()
    }).await.ok().flatten();
    let _ = channel.close().await;
    response
}

pub(crate) async fn exec_remote_probe(
    handle: &client::Handle<SshClientHandler>,
    command: &str,
    timeout: Duration,
) -> Option<String> {
    let mut channel = tokio::time::timeout(timeout, handle.channel_open_session())
        .await
        .ok()?
        .ok()?;
    let response = tokio::time::timeout(timeout, async {
        channel.exec(true, command).await.ok()?;
        let mut bytes = Vec::new();
        const MAX_PROBE_BYTES: usize = 16 * 1024;
        while let Some(message) = channel.wait().await {
            match message {
                ChannelMsg::Data { data } => {
                    if bytes.len() < MAX_PROBE_BYTES {
                        let remaining = MAX_PROBE_BYTES - bytes.len();
                        let take = data.len().min(remaining);
                        bytes.extend_from_slice(&data[..take]);
                    }
                }
                ChannelMsg::Failure => return None,
                ChannelMsg::Eof | ChannelMsg::Close => break,
                _ => {}
            }
        }
        Some(String::from_utf8_lossy(&bytes).into_owned())
    })
    .await
    .ok()
    .flatten();
    let _ = channel.close().await;
    response
}

async fn remote_environment(handle: &client::Handle<SshClientHandler>, configured: &str) -> (String, String) {
    let mut detected = "auto";
    let mut home = String::new();
    if let Some(output) = probe_remote_shell(handle, "printf '%s\\n%s\\n' \"$(uname -s)\" \"$HOME\"").await {
        let mut lines = output.lines();
        detected = match lines.next().unwrap_or_default().trim().to_ascii_lowercase().as_str() {
            "linux" => "linux",
            "darwin" => "macos",
            value if value.starts_with("mingw") || value.starts_with("msys") || value.starts_with("cygwin") => "windows",
            _ => "auto",
        };
        home = lines.next().unwrap_or_default().trim_end().to_owned();
    }
    let configured = configured.trim().to_ascii_lowercase();
    if detected == "auto" && matches!(configured.as_str(), "" | "auto" | "windows")
        && let Some(path) = probe_remote_shell(handle, "cmd.exe /d /c echo %USERPROFILE%").await
    {
        let path = path.trim();
        if path.as_bytes().get(1) == Some(&b':') || path.starts_with("\\\\") {
            detected = "windows";
            home = path.to_owned();
        }
    }
    let os = if matches!(configured.as_str(), "" | "auto") { detected.to_owned() } else { configured };
    (os, home)
}

pub fn accept_known_host(
    conn: &Connection,
    fingerprint: &str,
    known_hosts_path: &Path,
) -> Result<(), CoreError> {
    if normalize_fingerprint(fingerprint).is_empty() {
        return Err(CoreError::Validation("缺少主机指纹".to_string()));
    }
    let (host, port, _) = normalized_host_port(conn)?;
    let rt = ssh_runtime()?;
    rt.block_on(async {
        let (handle, accepted) = dial_handle(
            &host,
            port,
            0,
            known_hosts_path,
            Some(fingerprint.to_string()),
            SshForwardHooks::default(),
        )
        .await?;
        let _ = handle
            .disconnect(Disconnect::ByApplication, "host key accepted", "en")
            .await;
        if accepted.load(Ordering::SeqCst) {
            Ok(())
        } else {
            Err(CoreError::Ssh("未能写入主机指纹到 known_hosts".to_string()))
        }
    })
}

pub fn test_ssh_connection(
    conn: &Connection,
    known_hosts_path: &Path,
) -> Result<ConnectionTestResult, CoreError> {
    let (host, port, username) = normalized_host_port(conn)?;
    let rt = ssh_runtime()?;
    let started = Instant::now();

    rt.block_on(async {
        let (mut handle, _) = dial_handle(
            &host,
            port,
            0,
            known_hosts_path,
            None,
            SshForwardHooks::default(),
        )
        .await?;
        let auth_res = authenticate_with_timeout(&mut handle, conn, &username).await;
        let _ = handle
            .disconnect(Disconnect::ByApplication, "test complete", "en")
            .await;
        auth_res?;
        let ms = started.elapsed().as_millis();
        Ok(ConnectionTestResult {
            ok: true,
            message: format!("SSH 连接测试成功 ({}@{}:{})", username, host, port),
            latency: format!("{ms}ms"),
            protocol: "ssh".to_string(),
        })
    })
}

fn transport_exit(err: &russh::Error) -> &'static str {
    use std::io::ErrorKind;

    match err {
        russh::Error::KeepaliveTimeout => exit::KEEPALIVE_TIMEOUT,
        russh::Error::ConnectionTimeout => exit::NETWORK_LOST,
        russh::Error::IO(err)
            if matches!(
                err.kind(),
                ErrorKind::TimedOut
                    | ErrorKind::ConnectionReset
                    | ErrorKind::ConnectionAborted
                    | ErrorKind::BrokenPipe
                    | ErrorKind::NetworkDown
                    | ErrorKind::NetworkUnreachable
                    | ErrorKind::HostUnreachable
                    | ErrorKind::NotConnected
            ) => exit::NETWORK_LOST,
        russh::Error::HUP => exit::REMOTE_CLOSED,
        _ => "disconnected",
    }
}

pub fn connect_ssh_session(
    conn: &Connection,
    keepalive_secs: i32,
    cols: u16,
    rows: u16,
    known_hosts_path: &Path,
) -> Result<(SessionInfo, Arc<dyn TerminalTransport>, Receiver<PtyEvent>), CoreError> {
    let cols = cols.max(2);
    let rows = rows.max(1);
    let rt = ssh_runtime()?;
    let (event_tx, event_rx) = async_channel::bounded::<PtyEvent>(512);

    let (handle, mut channel, host, username, os_type, remote_home) = rt.block_on(async {
        let (handle, host, username) =
            connect_authenticated(conn, keepalive_secs, known_hosts_path).await?;
        let (os_type, remote_home) = remote_environment(&handle, &conn.os_type).await;

        let channel = tokio::time::timeout(SSH_SETUP_TIMEOUT, async {
            let mut channel = handle
                .channel_open_session()
                .await
                .map_err(|err| CoreError::Ssh(format!("打开 SSH 会话通道失败: {err}")))?;
            channel
                .request_pty(true, "xterm-256color", cols.into(), rows.into(), 0, 0, &[])
                .await
                .map_err(|err| CoreError::Ssh(format!("请求远程 PTY 失败: {err}")))?;
            wait_for_channel_reply(&mut channel, &event_tx, "分配远程 PTY").await?;

            channel
                .request_shell(true)
                .await
                .map_err(|err| CoreError::Ssh(format!("启动远程 Shell 失败: {err}")))?;
            wait_for_channel_reply(&mut channel, &event_tx, "启动远程 Shell").await?;
            Ok::<_, CoreError>(channel)
        })
        .await
        .map_err(|_| CoreError::Ssh("启动远程终端超时".to_string()))??;

        Ok::<_, CoreError>((handle, channel, host, username, os_type, remote_home))
    })?;

    let (cmd_tx, mut cmd_rx) = mpsc::unbounded_channel::<SshCommand>();

    rt.spawn(async move {
        let mut status = None;
        let mut tail = SshOutputTail::default();
        // SSH EOF ends the data stream. The server can send the process
        // status afterwards. Drain the channel before checking the transport.
        let mut draining = false;
        let finish = tokio::time::sleep(Duration::ZERO);
        tokio::pin!(finish);
        let channel_end = loop {
            tokio::select! {
                _ = &mut finish, if draining => break None,
                maybe_cmd = cmd_rx.recv(), if !draining => {
                    let result = match maybe_cmd {
                        Some(SshCommand::Data(bytes)) => channel.data_bytes(bytes).await,
                        Some(SshCommand::Resize { cols, rows }) => {
                            channel.window_change(cols as u32, rows as u32, 0, 0).await
                        }
                        Some(SshCommand::Close) | None => {
                            let _ = channel.eof().await;
                            let _ = handle.disconnect(Disconnect::ByApplication, "closed", "en").await;
                            break Some("closed");
                        }
                    };
                    if result.is_ok() {
                        continue;
                    }
                    // A failed write alone does not distinguish network loss
                    // from a remote shell that has just exited.
                }
                msg = channel.wait() => match msg {
                    Some(ChannelMsg::Data { data }) | Some(ChannelMsg::ExtendedData { data, .. }) => {
                        tail.record(&data);
                        if event_tx.send(PtyEvent::Data(data.to_vec())).await.is_err() {
                            return;
                        }
                        if draining {
                            // Apply the grace period to silence, not to the total
                            // time spent delivering a large final output burst.
                            finish.as_mut().reset(tokio::time::Instant::now() + Duration::from_secs(1));
                        }
                        continue;
                    }
                    Some(ChannelMsg::ExitStatus { exit_status }) => {
                        status = Some(format!("exited ({exit_status})"));
                    }
                    Some(ChannelMsg::ExitSignal { signal_name, .. }) => {
                        let signal = match signal_name {
                            russh::Sig::Custom(name) => name.chars().take(32).collect(),
                            signal => format!("{signal:?}"),
                        };
                        status = Some(format!("{}{signal}", exit::SIGNAL_PREFIX));
                    }
                    Some(ChannelMsg::Eof) => {}
                    Some(ChannelMsg::Close) => break Some(exit::REMOTE_CLOSED),
                    None => break None,
                    _ => continue,
                }
            }
            if !draining {
                draining = true;
                finish.as_mut().reset(tokio::time::Instant::now() + Duration::from_secs(1));
            }
        };

        let reason = match (status, channel_end) {
            (Some(reason), _) => reason,
            (None, Some(reason)) => reason.into(),
            (None, None) => {
                // The channel sender can disappear just before the SSH task
                // completes. The handle carries the underlying keepalive/I/O error.
                match tokio::time::timeout(Duration::from_millis(250), handle).await {
                    Ok(Err(err)) => transport_exit(&err).into(),
                    Ok(Ok(())) => exit::REMOTE_CLOSED.into(),
                    Err(_) => "closed".into(),
                }
            }
        };
        let _ = event_tx.send(PtyEvent::Exit(tail.finish(reason))).await;
    });

    let id = format!("ssh-{}", Uuid::new_v4());
    let started_at = format!(
        "{}",
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0)
    );
    let display_name = if conn.name.trim().is_empty() {
        format!("{username}@{host}")
    } else {
        conn.name.trim().to_string()
    };

    let info = SessionInfo {
        id,
        connection_id: conn.id.clone(),
        name: display_name,
        host,
        username,
        protocol: "ssh".to_string(),
        os_type,
        mode: "ssh".to_string(),
        started_at,
        remote_home,
    };

    let transport: Arc<dyn TerminalTransport> = Arc::new(SshTransport { cmd_tx });
    Ok((info, transport, event_rx))
}

#[cfg(test)]
mod tests {
    use super::*;
    use russh::keys::decode_secret_key;
    use russh::server::{self, Auth, Handler as ServerHandler, Msg, Server as _, Session};
    use russh::{Channel, ChannelId};
    use tokio::net::TcpListener;

    const TEST_HOST_ED25519_PEM: &str = "-----BEGIN OPENSSH PRIVATE KEY-----
b3BlbnNzaC1rZXktdjEAAAAABG5vbmUAAAAEbm9uZQAAAAAAAAABAAAAMwAAAAtzc2gtZW
QyNTUxOQAAACDf3o5+PuBXL5diZYaYIE/sAkcaUr7aqqVa0KyjdfwNtgAAAJBxwy52Gb2E
uh/UN0tzZOK4t0dowGZUJQW1KLOVZB6WIDcOuSglgk17T+8ntnMzAt8459q/fKSS6G7C2E
IEYhyL/wlHQHbKm7zDxAgfsJf1EvvibYkquumehiLfPNJ7JD4dtI8TjtxedkqF9SHjuQ
+T132a30mZcOkvHO28MqdFR8Q3sEcff8DbJwzNE+5y7/0=
-----END OPENSSH PRIVATE KEY-----";

    // Valid key copied from russh::keys tests (unencrypted RSA or decryptable Ed25519).
    const TEST_ED25519_ENC_PEM: &str = "-----BEGIN OPENSSH PRIVATE KEY-----
b3BlbnNzaC1rZXktdjEAAAAACmFlczI1Ni1jdHIAAAAGYmNyeXB0AAAAGAAAABD1phlku5
A2G7Q9iP+DcOc9AAAAEAAAAAEAAAAzAAAAC3NzaC1lZDI1NTE5AAAAIHeLC1lWiCYrXsf/
85O/pkbUFZ6OGIt49PX3nw8iRoXEAAAAkKRF0st5ZI7xxo9g6A4m4l6NarkQre3mycqNXQ
dP3jryYgvsCIBAA5jMWSjrmnOTXhidqcOy4xYCrAttzSnZ/cUadfBenL+DQq6neffw7j8r
0tbCxVGp6yCQlKrgSZf6c0Hy7dNEIU2bJFGxLe6/kWChcUAt/5Ll5rI7DVQPJdLgehLzvv
sJWR7W+cGvJ/vLsw==
-----END OPENSSH PRIVATE KEY-----";

    struct TestServer;

    #[derive(Default)]
    struct TestSessionHandler {
        refuse_shell: bool,
    }

    impl server::Server for TestServer {
        type Handler = TestSessionHandler;

        fn new_client(&mut self, _: Option<std::net::SocketAddr>) -> Self::Handler {
            TestSessionHandler::default()
        }
    }

    impl ServerHandler for TestSessionHandler {
        type Error = russh::Error;

        async fn auth_password(&mut self, user: &str, password: &str) -> Result<Auth, Self::Error> {
            if matches!(user, "kun" | "no-shell") && password == "secret-pw" {
                self.refuse_shell = user == "no-shell";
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
            reply.accept().await;
            Ok(())
        }

        async fn pty_request(
            &mut self,
            channel: ChannelId,
            _term: &str,
            _col_width: u32,
            _row_height: u32,
            _pix_width: u32,
            _pix_height: u32,
            _modes: &[(russh::Pty, u32)],
            session: &mut Session,
        ) -> Result<(), Self::Error> {
            let _ = session.channel_success(channel);
            Ok(())
        }

        async fn exec_request(
            &mut self,
            channel: ChannelId,
            _command: &[u8],
            session: &mut Session,
        ) -> Result<(), Self::Error> {
            // Reject environment probes so they don't consume the idle timeout.
            session.channel_failure(channel)
        }

        async fn shell_request(
            &mut self,
            channel: ChannelId,
            session: &mut Session,
        ) -> Result<(), Self::Error> {
            if self.refuse_shell {
                session.channel_failure(channel)?;
                return Ok(());
            }
            let _ = session.channel_success(channel);
            let _ = session.data(channel, "welcome-kun-ssh\r\n");
            Ok(())
        }

        async fn data(
            &mut self,
            channel: ChannelId,
            data: &[u8],
            session: &mut Session,
        ) -> Result<(), Self::Error> {
            if matches!(data, b"test-idle" | b"test-exit" | b"test-failure") {
                if data == b"test-idle" {
                    session.data(channel, "[user@host ~]$\x07timed out waiting for ")?;
                    session.data(channel, "input: auto-logout\r\n")?;
                }
                // OpenSSH can report the exit code after the last data and EOF.
                session.eof(channel)?;
                session.exit_status_request(channel, if data == b"test-failure" { 7 } else { 0 })?;
                session.close(channel)?;
                return Ok(());
            }
            let _ = session.data(channel, data.to_vec());
            Ok(())
        }
    }

    #[test]
    fn transport_errors_require_evidence_before_reporting_network_loss() {
        let reset = std::io::Error::from(std::io::ErrorKind::ConnectionReset);
        assert_eq!(transport_exit(&russh::Error::IO(reset)), exit::NETWORK_LOST);
        assert_eq!(transport_exit(&russh::Error::KeepaliveTimeout), exit::KEEPALIVE_TIMEOUT);
        assert_eq!(transport_exit(&russh::Error::ConnectionTimeout), exit::NETWORK_LOST);
        assert_eq!(transport_exit(&russh::Error::HUP), exit::REMOTE_CLOSED);
        assert_eq!(transport_exit(&russh::Error::SendError), "disconnected");
        assert_eq!(transport_exit(&russh::Error::Disconnect), "disconnected");
    }

    async fn read_until_exit(rx: &Receiver<PtyEvent>) -> (Vec<u8>, String) {
        tokio::time::timeout(Duration::from_secs(5), async {
            let mut output = Vec::new();
            loop {
                match rx.recv().await.unwrap() {
                    PtyEvent::Data(bytes) => output.extend(bytes),
                    PtyEvent::Exit(reason) => break (output, reason),
                    PtyEvent::Replay(_) => {}
                }
            }
        })
        .await
        .expect("missing SSH exit event")
    }

    async fn read_exit(rx: &Receiver<PtyEvent>) -> String {
        read_until_exit(rx).await.1
    }

    fn start_loopback_ssh(
        kh_path: &Path,
        inactivity_timeout: Duration,
    ) -> (Connection, tokio::task::JoinHandle<()>) {
        let _ = TEST_HOST_ED25519_PEM;
        let host_key = decode_secret_key(TEST_ED25519_ENC_PEM, Some("test")).unwrap();

        let rt = ssh_runtime().unwrap();
        let (port, server) = rt.block_on(async {
            let mut srv_cfg = server::Config::default();
            srv_cfg.auth_rejection_time = Duration::from_millis(50);
            srv_cfg.inactivity_timeout = Some(inactivity_timeout);
            srv_cfg.keys.push(host_key);
            let srv_cfg = Arc::new(srv_cfg);

            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let port = listener.local_addr().unwrap().port();
            let server = tokio::spawn(async move {
                let mut srv = TestServer;
                let running = srv.run_on_socket(srv_cfg, &listener);
                let _ = running.await;
            });
            (port, server)
        });

        let conn = Connection {
            id: "test-1".to_string(),
            name: "Local SSH".to_string(),
            host: "127.0.0.1".to_string(),
            port: port as i32,
            username: "kun".to_string(),
            password: "secret-pw".to_string(),
            auth_type: "password".to_string(),
            protocol: "ssh".to_string(),
            ..Default::default()
        };

        // Unknown hosts must fail with a structured HostKeyConflict.
        let err = test_ssh_connection(&conn, kh_path).unwrap_err();
        let fp = match err {
            CoreError::HostKeyConflict(c) => {
                assert_eq!(c.kind, HostKeyConflictKind::Unknown);
                c.fingerprint
            }
            other => panic!("expected HostKeyConflict, got {other:?}"),
        };

        accept_known_host(&conn, &fp, kh_path).unwrap();
        (conn, server)
    }

    #[test]
    fn keepalive_keeps_ssh_connected_without_typing_into_the_shell() {
        let dir = tempfile::tempdir().unwrap();
        let kh_path = dir.path().join("known_hosts");
        let (conn, server) = start_loopback_ssh(&kh_path, Duration::from_secs(3));
        let rt = ssh_runtime().unwrap();

        let (_, transport, rx) = connect_ssh_session(&conn, 1, 80, 24, &kh_path).unwrap();
        // Let the server close an otherwise identical idle connection without
        // keepalives. The first shell must still be usable and echo no input.
        let (_, _control, control_rx) = connect_ssh_session(&conn, 0, 80, 24, &kh_path).unwrap();
        let (control_output, control_reason) = rt.block_on(read_until_exit(&control_rx));
        assert_eq!(control_output, b"welcome-kun-ssh\r\n");
        assert_ne!(control_reason, exit::IDLE_LOGOUT);

        // A healthy transport can still carry a shell's auto-logout diagnostic.
        transport.write(b"test-idle").unwrap();
        let (output, reason) = rt.block_on(read_until_exit(&rx));
        assert_eq!(reason, exit::IDLE_LOGOUT);
        assert_eq!(
            output,
            b"welcome-kun-ssh\r\n[user@host ~]$\x07timed out waiting for input: auto-logout\r\n"
        );
        server.abort();
    }

    #[test]
    fn loopback_ssh_handles_unknown_host_accept_test_and_shell_io() {
        let dir = tempfile::tempdir().unwrap();
        let kh_path = dir.path().join("known_hosts");
        let (conn, server) = start_loopback_ssh(&kh_path, Duration::from_secs(60));
        let rt = ssh_runtime().unwrap();

        // The host key is now trusted.
        let test_res = test_ssh_connection(&conn, &kh_path).unwrap();
        assert!(test_res.ok);

        let denied = Connection {
            username: "no-shell".to_string(),
            ..conn.clone()
        };
        assert!(test_ssh_connection(&denied, &kh_path).unwrap().ok);
        assert!(matches!(
            connect_ssh_session(&denied, 30, 80, 24, &kh_path),
            Err(CoreError::Ssh(message)) if message.contains("服务器拒绝启动远程 Shell")
        ));

        // Open an interactive SSH shell session and verify echo IO.
        let (info, transport, rx) = connect_ssh_session(&conn, 30, 80, 24, &kh_path).unwrap();
        assert_eq!(info.mode, "ssh");
        assert_eq!(info.connection_id, "test-1");

        transport.resize(100, 32).unwrap();
        transport.write(b"ping-ssh").unwrap();

        let mut received = String::new();
        for _ in 0..20 {
            if let Ok(PtyEvent::Data(bytes)) = rx.recv_blocking() {
                received.push_str(&String::from_utf8_lossy(&bytes));
                if received.contains("welcome-kun-ssh") && received.contains("ping-ssh") {
                    break;
                }
            }
        }
        assert!(
            received.contains("welcome-kun-ssh") && received.contains("ping-ssh"),
            "received: {received:?}"
        );
        transport.write(b"test-idle").unwrap();
        assert_eq!(rt.block_on(read_exit(&rx)), exit::IDLE_LOGOUT);

        use crate::{InProcessBackend, SessionBackend};
        crate::daemon::with_test_backend(InProcessBackend::with_known_hosts_path(kh_path.clone()), |daemon| {
            let (session, original_transport, original_events) = daemon.create_ssh_session(&conn, 30, 80, 24).unwrap();
            // Splitting the same profile must create an independently closable shell.
            let (split, _split_transport, split_events) =
                daemon.create_ssh_session(&conn, 30, 40, 24).unwrap();
            assert_eq!(split.connection_id, session.connection_id);
            assert_ne!(split.id, session.id);
            daemon.write_terminal(&split.id, b"test-exit").unwrap();
            assert_eq!(rt.block_on(read_exit(&split_events)), "exited (0)");
            daemon.close_session(&split.id).unwrap();
            assert_eq!(daemon.list_sessions(), vec![session.clone()]);

            drop(original_transport);
            drop(original_events);
            daemon.resize_terminal(&session.id, 136, 39).unwrap();
            daemon.write_terminal(&session.id, b"while-detached-ssh").unwrap();
            let (restored, _transport, events) = daemon.attach_terminal(&session.id).unwrap();
            assert_eq!(restored, session);
            rt.block_on(async {
                tokio::time::timeout(Duration::from_secs(5), async {
                    let mut replay = String::new();
                    loop {
                        match events.recv().await.unwrap() {
                            PtyEvent::Replay(chunks) => {
                                assert_eq!(chunks.last().map(|c| (c.cols, c.rows)), Some((136, 39)));
                                for chunk in chunks {
                                    replay.push_str(&String::from_utf8_lossy(&chunk.data));
                                }
                            }
                            PtyEvent::Data(bytes) => replay.push_str(&String::from_utf8_lossy(&bytes)),
                            PtyEvent::Exit(reason) => panic!("detached SSH exited: {reason}"),
                        }
                        if replay.contains("welcome-kun-ssh") && replay.contains("while-detached-ssh") { break; }
                    }
                }).await.unwrap();
            });
            daemon.write_terminal(&session.id, b"test-failure").unwrap();
            assert_eq!(rt.block_on(read_exit(&events)), "exited (7)");
            daemon.close_session(&session.id).unwrap();
        });
        server.abort();
    }
}
