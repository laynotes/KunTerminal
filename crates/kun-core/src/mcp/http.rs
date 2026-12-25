//! MCP Streamable HTTP transport (`/mcp`) hosted directly on the desktop's
//! dedicated `kun-mcp` Tokio runtime. Enforces constant-time Bearer token
//! authentication, strict Host/Origin anti-rebinding checks, session lifecycle,
//! and optional Server-Sent Events (`text/event-stream`) progress streaming.
use super::{
    HttpStatus, McpTransport, ProgressSink, ProgressUpdate,
    ipc::Listener,
    protocol::{
        CAPS_KEY, COMMAND_RESOURCE, SERVER_RESOURCE, VERSION_KEY, VERSIONS, action_for_server,
        actions_of, error, extract_progress_token, parse_call, progress_notification, server_info,
        success, tool_result, tools,
    },
};
use http_body_util::{BodyExt, Full, Limited};
use hyper::{
    Method, Request, Response, StatusCode,
    body::{Bytes, Frame, Incoming},
    header,
    server::conn::http1,
    service::service_fn,
};
use hyper_util::rt::TokioIo;
use serde_json::{Value, json};
use std::{
    convert::Infallible,
    net::{IpAddr, Ipv4Addr, SocketAddr},
    pin::Pin,
    sync::Arc,
    task::{Context, Poll},
    time::Duration,
};
use tokio::{
    net::TcpListener,
    sync::{Semaphore, mpsc, oneshot},
};
use uuid::Uuid;

const MAX_HTTP_BODY: usize = 256 * 1024;
const MCP_PATH: &str = "/mcp";
const SESSION_HEADER: &str = "mcp-session-id";
const PROTOCOL_VERSION_HEADER: &str = "mcp-protocol-version";
const CLIENT_NAME_HEADER: &str = "x-kun-client-name";
const MAX_CONCURRENT_HTTP: usize = 32;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct HttpConfig {
    pub enabled: bool,
    pub bind: String,
    pub port: u16,
    pub origin_strict: bool,
    pub allowed_origins: Vec<String>,
    pub progress_enabled: bool,
    pub token: String,
}

impl HttpConfig {
    pub(super) fn load(listener: &Listener) -> Self {
        let state = listener.broker.config.ssh_snapshot().ok();
        let settings = state.map(|s| s.settings).unwrap_or_default();
        let enabled = settings.mcp_enabled && settings.mcp_http_enabled;
        let token = if enabled {
            listener
                .broker
                .config
                .load_or_create_mcp_http_token()
                .unwrap_or_default()
        } else {
            String::new()
        };
        Self {
            enabled,
            bind: settings.mcp_http_bind,
            port: settings.mcp_http_port,
            origin_strict: settings.mcp_http_origin_strict,
            allowed_origins: settings.mcp_http_allowed_origins,
            progress_enabled: settings.mcp_progress_enabled,
            token,
        }
    }
}

pub(super) enum HttpCommand {
    Reload,
    TokenRotated(String),
}

type BoxBody = http_body_util::combinators::BoxBody<Bytes, Infallible>;

struct ChannelStream(mpsc::Receiver<Bytes>);

impl hyper::body::Body for ChannelStream {
    type Data = Bytes;
    type Error = Infallible;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Self::Data>, Self::Error>>> {
        match Pin::new(&mut self.0).poll_recv(cx) {
            Poll::Ready(Some(bytes)) => Poll::Ready(Some(Ok(Frame::data(bytes)))),
            Poll::Ready(None) => Poll::Ready(None),
            Poll::Pending => Poll::Pending,
        }
    }
}

fn full_body(bytes: impl Into<Bytes>) -> BoxBody {
    Full::new(bytes.into()).boxed()
}

fn sse_body(rx: mpsc::Receiver<Bytes>) -> BoxBody {
    ChannelStream(rx).boxed()
}

pub(super) async fn supervise(
    listener: Arc<Listener>,
    mut commands: mpsc::UnboundedReceiver<HttpCommand>,
) {
    let mut stop_tx: Option<oneshot::Sender<()>> = None;
    let mut active_task: Option<tokio::task::JoinHandle<()>> = None;
    let mut bound_addr: Option<(String, u16)> = None;

    let apply = |listener: &Arc<Listener>,
                     stop_tx: &mut Option<oneshot::Sender<()>>,
                     active_task: &mut Option<tokio::task::JoinHandle<()>>,
                     bound_addr: &mut Option<(String, u16)>,
                     token_override: Option<String>| {
        let mut cfg = HttpConfig::load(listener);
        if let Some(tok) = token_override {
            cfg.token = tok;
        }
        listener.set_http_config(Arc::new(cfg.clone()));

        if !cfg.enabled {
            if let Some(tx) = stop_tx.take() {
                let _ = tx.send(());
            }
            if let Some(handle) = active_task.take() {
                handle.abort();
            }
            *bound_addr = None;
            for sid in listener.clients.disconnect_all_http() {
                listener.broker.close_sessions_for_client(&sid);
            }
            listener.set_http_status(HttpStatus::Disabled);
            return;
        }
        if cfg.token.is_empty() {
            if let Some(tx) = stop_tx.take() {
                let _ = tx.send(());
            }
            if let Some(handle) = active_task.take() {
                handle.abort();
            }
            *bound_addr = None;
            listener.set_http_status(HttpStatus::Error {
                bind: cfg.bind.clone(),
                port: cfg.port,
                message: "Failed to load Bearer token".to_owned(),
                addr_in_use: false,
            });
            return;
        }
        // If already bound on the same bind+port and running, hot-updating the shared
        // HttpConfig above takes effect immediately for all existing and new connections.
        if bound_addr.as_ref() == Some(&(cfg.bind.clone(), cfg.port))
            && active_task.as_ref().is_some_and(|h| !h.is_finished())
        {
            return;
        }
        if let Some(tx) = stop_tx.take() {
            let _ = tx.send(());
        }
        if let Some(handle) = active_task.take() {
            handle.abort();
        }
        *bound_addr = None;

        let ip: IpAddr = match cfg.bind.as_str() {
            "0.0.0.0" => IpAddr::V4(Ipv4Addr::UNSPECIFIED),
            _ => IpAddr::V4(Ipv4Addr::LOCALHOST),
        };
        let addr = SocketAddr::new(ip, cfg.port);
        match std::net::TcpListener::bind(addr) {
            Ok(std_socket) => {
                if let Err(err) = std_socket.set_nonblocking(true) {
                    listener.set_http_status(HttpStatus::Error {
                        bind: cfg.bind,
                        port: cfg.port,
                        message: err.to_string(),
                        addr_in_use: false,
                    });
                    return;
                }
                match TcpListener::from_std(std_socket) {
                    Ok(tcp) => {
                        let actual_port = tcp.local_addr().map(|a| a.port()).unwrap_or(cfg.port);
                        let mut live_cfg = cfg.clone();
                        live_cfg.port = actual_port;
                        listener.set_http_config(Arc::new(live_cfg.clone()));
                        *bound_addr = Some((live_cfg.bind.clone(), actual_port));
                        listener.set_http_status(HttpStatus::Listening {
                            bind: live_cfg.bind.clone(),
                            port: actual_port,
                        });
                        let (tx, rx) = oneshot::channel();
                        *stop_tx = Some(tx);
                        let state = listener.clone();
                        *active_task = Some(tokio::spawn(async move {
                            serve_loop(state, tcp, rx).await;
                        }));
                    }
                    Err(err) => {
                        listener.set_http_status(HttpStatus::Error {
                            bind: cfg.bind,
                            port: cfg.port,
                            message: err.to_string(),
                            addr_in_use: false,
                        });
                    }
                }
            }
            Err(err) => {
                let addr_in_use = err.kind() == std::io::ErrorKind::AddrInUse;
                listener.set_http_status(HttpStatus::Error {
                    bind: cfg.bind,
                    port: cfg.port,
                    message: err.to_string(),
                    addr_in_use,
                });
            }
        }
    };

    apply(&listener, &mut stop_tx, &mut active_task, &mut bound_addr, None);

    while let Some(cmd) = commands.recv().await {
        match cmd {
            HttpCommand::Reload => {
                apply(&listener, &mut stop_tx, &mut active_task, &mut bound_addr, None);
            }
            HttpCommand::TokenRotated(token) => {
                for sid in listener.clients.disconnect_all_http() {
                    listener.broker.close_sessions_for_client(&sid);
                }
                apply(
                    &listener,
                    &mut stop_tx,
                    &mut active_task,
                    &mut bound_addr,
                    Some(token),
                );
            }
        }
    }

    if let Some(tx) = stop_tx.take() {
        let _ = tx.send(());
    }
    if let Some(handle) = active_task.take() {
        handle.abort();
    }
}

async fn serve_loop(
    listener: Arc<Listener>,
    tcp: TcpListener,
    mut stop: oneshot::Receiver<()>,
) {
    let slots = Arc::new(Semaphore::new(MAX_CONCURRENT_HTTP));
    loop {
        tokio::select! {
            _ = &mut stop => break,
            accepted = tcp.accept() => {
                let Ok((stream, peer)) = accepted else {
                    tokio::time::sleep(Duration::from_millis(50)).await;
                    continue;
                };
                let cfg = listener.http_config();
                if cfg.bind == "127.0.0.1" && !peer.ip().is_loopback() {
                    continue;
                }
                let Ok(permit) = slots.clone().try_acquire_owned() else {
                    continue;
                };
                let state = listener.clone();
                tokio::spawn(async move {
                    let _permit = permit;
                    let io = TokioIo::new(stream);
                    let service = service_fn(move |req: Request<Incoming>| {
                        let state = state.clone();
                        async move {
                            let live_cfg = state.http_config();
                            Ok::<_, Infallible>(handle_request(state, live_cfg, req, peer).await)
                        }
                    });
                    let _ = http1::Builder::new()
                        .keep_alive(true)
                        .serve_connection(io, service)
                        .await;
                });
            }
        }
    }
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

fn valid_host(host: &str, cfg: &HttpConfig) -> bool {
    let host = host.trim();
    if host.is_empty() || host.len() > 255 || host.chars().any(char::is_whitespace) {
        return false;
    }
    if cfg.bind != "127.0.0.1" {
        return true;
    }
    let lower = host.to_ascii_lowercase();
    let without_port = if let Some(rest) = lower.strip_prefix('[') {
        rest.split_once(']').map(|(ip, _)| ip).unwrap_or("")
    } else {
        lower.rsplit_once(':').map(|(h, _)| h).unwrap_or(&lower)
    };
    matches!(without_port, "127.0.0.1" | "localhost" | "::1")
}

fn origin_allowed(origin: &str, cfg: &HttpConfig) -> bool {
    let trimmed = origin.trim().trim_end_matches('/');
    if !cfg.origin_strict {
        return true;
    }
    cfg.allowed_origins
        .iter()
        .any(|allowed| allowed.eq_ignore_ascii_case(trimmed))
}

fn percent_decode(raw: &str, plus_as_space: bool) -> Option<String> {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' if plus_as_space => {
                out.push(b' ');
                i += 1;
            }
            b'%' if i + 2 < bytes.len() => {
                let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).ok()?;
                if let Ok(val) = u8::from_str_radix(hex, 16) {
                    out.push(val);
                    i += 3;
                } else {
                    out.push(b'%');
                    i += 1;
                }
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8(out).ok()
}

fn extract_custom_client_name(req: &Request<Incoming>) -> Option<String> {
    if let Some(raw) = req
        .headers()
        .get(CLIENT_NAME_HEADER)
        .and_then(|v| v.to_str().ok())
    {
        let decoded = if raw.contains('%') {
            percent_decode(raw, false).unwrap_or_else(|| raw.to_owned())
        } else {
            raw.to_owned()
        };
        if let Some(clean) = crate::call_logs::sanitize_label(&decoded, 64) {
            return Some(clean);
        }
    }
    let query = req.uri().query()?;
    for pair in query.split('&') {
        let Some((key, value)) = pair.split_once('=') else {
            continue;
        };
        if matches!(key, "client" | "name") {
            let decoded = percent_decode(value, true)?;
            if let Some(clean) = crate::call_logs::sanitize_label(&decoded, 64) {
                return Some(clean);
            }
        }
    }
    None
}

fn cors_headers(origin: Option<&str>, builder: hyper::http::response::Builder) -> hyper::http::response::Builder {
    if let Some(origin) = origin {
        builder
            .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, origin)
            .header(header::ACCESS_CONTROL_ALLOW_METHODS, "GET, POST, DELETE, OPTIONS")
            .header(
                header::ACCESS_CONTROL_ALLOW_HEADERS,
                "Authorization, Content-Type, Accept, MCP-Session-Id, MCP-Protocol-Version, X-Kun-Client-Name",
            )
            .header(
                header::ACCESS_CONTROL_EXPOSE_HEADERS,
                "MCP-Session-Id, MCP-Protocol-Version",
            )
            .header(header::VARY, "Origin")
    } else {
        builder
    }
}

fn json_response(
    status: StatusCode,
    value: &Value,
    origin: Option<&str>,
    session_id: Option<&str>,
    protocol_version: Option<&str>,
) -> Response<BoxBody> {
    let mut builder = Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, "application/json; charset=utf-8")
        .header(header::CACHE_CONTROL, "no-store");
    if let Some(sid) = session_id {
        builder = builder.header(SESSION_HEADER, sid);
    }
    if let Some(ver) = protocol_version {
        builder = builder.header(PROTOCOL_VERSION_HEADER, ver);
    }
    builder = cors_headers(origin, builder);
    let body = serde_json::to_vec(value).unwrap_or_else(|_| b"{}".to_vec());
    builder.body(full_body(body)).unwrap()
}

fn empty_response(status: StatusCode, origin: Option<&str>) -> Response<BoxBody> {
    let mut builder = Response::builder()
        .status(status)
        .header(header::CACHE_CONTROL, "no-store");
    if status == StatusCode::UNAUTHORIZED {
        builder = builder.header(header::WWW_AUTHENTICATE, "Bearer realm=\"kunterminal-mcp\"");
    }
    builder = cors_headers(origin, builder);
    builder.body(full_body(Bytes::new())).unwrap()
}

async fn handle_request(
    listener: Arc<Listener>,
    cfg: Arc<HttpConfig>,
    req: Request<Incoming>,
    peer: SocketAddr,
) -> Response<BoxBody> {
    if req.uri().path() != MCP_PATH {
        return json_response(
            StatusCode::NOT_FOUND,
            &json!({"error": "NOT_FOUND"}),
            None,
            None,
            None,
        );
    }

    if !cfg.enabled {
        return json_response(
            StatusCode::SERVICE_UNAVAILABLE,
            &json!({"error": "MCP_DISABLED"}),
            None,
            None,
            None,
        );
    }

    // 1. Strict Host validation against DNS rebinding.
    let host_header = req
        .headers()
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    if !valid_host(host_header, &cfg) {
        listener.record_security_event(
            "http_host_guard",
            "HTTP_403_ORIGIN",
            format!("Rejected Host: {host_header}"),
            format!("HTTP ({})", peer.ip()),
        );
        return json_response(
            StatusCode::FORBIDDEN,
            &json!({"error": "HTTP_403_ORIGIN", "message": "Invalid Host header"}),
            None,
            None,
            None,
        );
    }

    // 2. Strict Origin validation against browser CSRF / cross-origin attacks.
    let origin_header = req
        .headers()
        .get(header::ORIGIN)
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);
    if let Some(origin) = origin_header.as_deref()
        && !origin_allowed(origin, &cfg)
    {
        listener.record_security_event(
            "http_origin_guard",
            "HTTP_403_ORIGIN",
            format!("Rejected Origin: {origin}"),
            format!("Origin: {origin}"),
        );
        return json_response(
            StatusCode::FORBIDDEN,
            &json!({"error": "HTTP_403_ORIGIN", "message": "Origin not allowed"}),
            None,
            None,
            None,
        );
    }
    let allowed_origin = origin_header.as_deref();

    if req.method() == Method::OPTIONS {
        return empty_response(StatusCode::NO_CONTENT, allowed_origin);
    }

    // 3. Constant-time Bearer token check.
    let auth_header = req
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    let provided = auth_header
        .strip_prefix("Bearer ")
        .or_else(|| auth_header.strip_prefix("bearer "))
        .unwrap_or("");
    if provided.is_empty() || !constant_time_eq(provided.as_bytes(), cfg.token.as_bytes()) {
        listener.record_security_event(
            "http_auth_guard",
            "HTTP_401_TOKEN",
            format!("Unauthorized request from {}", peer.ip()),
            format!("HTTP ({})", peer.ip()),
        );
        return empty_response(StatusCode::UNAUTHORIZED, allowed_origin);
    }

    let session_header = req
        .headers()
        .get(SESSION_HEADER)
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty() && s.len() <= 128)
        .map(str::to_owned);
    let accept_sse = req
        .headers()
        .get(header::ACCEPT)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.contains("text/event-stream"));
    let custom_client_name = extract_custom_client_name(&req);

    match *req.method() {
        Method::DELETE => {
            if let Some(sid) = session_header {
                listener.broker.close_sessions_for_client(&sid);
                listener.clients.disconnect(&sid);
                empty_response(StatusCode::NO_CONTENT, allowed_origin)
            } else {
                json_response(
                    StatusCode::BAD_REQUEST,
                    &json!({"error": "MISSING_SESSION_ID"}),
                    allowed_origin,
                    None,
                    None,
                )
            }
        }
        Method::GET => {
            if !accept_sse {
                return empty_response(StatusCode::METHOD_NOT_ALLOWED, allowed_origin);
            }
            let Some(sid) = session_header else {
                return json_response(
                    StatusCode::BAD_REQUEST,
                    &json!({"error": "MISSING_SESSION_ID"}),
                    allowed_origin,
                    None,
                    None,
                );
            };
            let Some(mut disconnect_rx) = listener.clients.attach_http_stream(&sid) else {
                return json_response(
                    StatusCode::NOT_FOUND,
                    &json!({"error": "SESSION_NOT_FOUND"}),
                    allowed_origin,
                    None,
                    None,
                );
            };
            let (tx, rx) = mpsc::channel::<Bytes>(32);
            let state = listener.clone();
            let sid_task = sid.clone();
            tokio::spawn(async move {
                let _ = tx.send(Bytes::from_static(b": connected\n\n")).await;
                let mut keepalive = tokio::time::interval(Duration::from_secs(15));
                keepalive.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
                keepalive.tick().await;
                loop {
                    tokio::select! {
                        _ = &mut disconnect_rx => break,
                        _ = keepalive.tick() => {
                            if !state.clients.has_http_session(&sid_task) {
                                break;
                            }
                            if tx.send(Bytes::from_static(b": keepalive\n\n")).await.is_err() {
                                break;
                            }
                        }
                    }
                }
                state.clients.detach_http_stream(&sid_task);
            });
            let mut builder = Response::builder()
                .status(StatusCode::OK)
                .header(header::CONTENT_TYPE, "text/event-stream; charset=utf-8")
                .header(header::CACHE_CONTROL, "no-cache")
                .header(SESSION_HEADER, sid);
            builder = cors_headers(allowed_origin, builder);
            builder.body(sse_body(rx)).unwrap()
        }
        Method::POST => {
            let collected = match Limited::new(req.into_body(), MAX_HTTP_BODY).collect().await {
                Ok(c) => c.to_bytes(),
                Err(_) => {
                    return json_response(
                        StatusCode::PAYLOAD_TOO_LARGE,
                        &error(&Value::Null, -32600, "Payload too large"),
                        allowed_origin,
                        None,
                        None,
                    );
                }
            };
            handle_post(
                listener,
                cfg,
                collected,
                session_header,
                accept_sse,
                allowed_origin,
                custom_client_name,
            )
            .await
        }
        _ => empty_response(StatusCode::METHOD_NOT_ALLOWED, allowed_origin),
    }
}

async fn handle_post(
    listener: Arc<Listener>,
    cfg: Arc<HttpConfig>,
    body: Bytes,
    session_header: Option<String>,
    accept_sse: bool,
    origin: Option<&str>,
    custom_client_name: Option<String>,
) -> Response<BoxBody> {
    let Ok(req) = serde_json::from_slice::<Value>(&body) else {
        return json_response(
            StatusCode::BAD_REQUEST,
            &error(&Value::Null, -32700, "Parse error"),
            origin,
            None,
            None,
        );
    };
    if req["jsonrpc"] != "2.0" || !req["method"].is_string() {
        return json_response(
            StatusCode::BAD_REQUEST,
            &error(&Value::Null, -32600, "Invalid request"),
            origin,
            None,
            None,
        );
    }
    let method = req["method"].as_str().unwrap_or("");
    let params = &req["params"];

    // JSON-RPC Notification (no id)
    let Some(id) = req.get("id").cloned() else {
        if let Some(sid) = session_header.as_deref() {
            if !listener.clients.has_http_session(sid) {
                return json_response(
                    StatusCode::NOT_FOUND,
                    &json!({"error": "SESSION_NOT_FOUND"}),
                    origin,
                    None,
                    None,
                );
            }
            listener.clients.touch(sid, None, None);
        }
        return empty_response(StatusCode::ACCEPTED, origin);
    };

    if !(id.is_i64() || id.is_u64() || id.as_str().is_some_and(|s| s.len() <= 256)) {
        return json_response(
            StatusCode::BAD_REQUEST,
            &error(&Value::Null, -32600, "Invalid request ID"),
            origin,
            None,
            None,
        );
    }
    if !req
        .as_object()
        .is_some_and(|o| o.keys().all(|k| matches!(k.as_str(), "jsonrpc" | "id" | "method" | "params")))
        || req.get("params").is_some() && !params.is_object()
        || params.get("_meta").is_some_and(|m| !m.is_object())
    {
        return json_response(
            StatusCode::OK,
            &error(&id, -32602, "Invalid parameters"),
            origin,
            session_header.as_deref(),
            None,
        );
    }

    if method == "initialize" {
        let Some(requested) = params["protocolVersion"].as_str() else {
            return json_response(
                StatusCode::OK,
                &error(&id, -32602, "Invalid parameters"),
                origin,
                None,
                None,
            );
        };
        let version = if VERSIONS[1..].contains(&requested) {
            requested
        } else {
            VERSIONS[1]
        };
        let client_name = custom_client_name
            .or_else(|| {
                params
                    .get("clientInfo")
                    .and_then(|info| info.get("name"))
                    .and_then(Value::as_str)
                    .and_then(|name| crate::call_logs::sanitize_label(name, 64))
            })
            .unwrap_or_else(|| "HTTP Client".to_owned());
        let sid = format!("http_{}", &Uuid::new_v4().simple().to_string()[..12]);
        let trace_id = crate::call_logs::new_mcp_trace_id();
        listener
            .clients
            .register_http(sid.clone(), client_name, trace_id, |id| {
                listener.broker.has_live_sessions_for_client(id)
            });
        let payload = success(
            &id,
            json!({
                "protocolVersion": version,
                "capabilities": {"tools": {}, "resources": {}, "prompts": {}},
                "serverInfo": server_info()
            }),
            false,
        );
        return json_response(StatusCode::OK, &payload, origin, Some(&sid), Some(version));
    }

    let meta = &params["_meta"];
    let modern = meta.get(VERSION_KEY).is_some() || meta.get(CAPS_KEY).is_some();
    if modern {
        let Some(version) = meta[VERSION_KEY].as_str() else {
            return json_response(
                StatusCode::OK,
                &error(&id, -32602, "Invalid parameters"),
                origin,
                session_header.as_deref(),
                None,
            );
        };
        if !meta[CAPS_KEY].is_object() || version.len() > 32 {
            return json_response(
                StatusCode::OK,
                &error(&id, -32602, "Invalid parameters"),
                origin,
                session_header.as_deref(),
                None,
            );
        }
        if version != VERSIONS[0] {
            let mut reply = error(&id, -32022, "Unsupported protocol version");
            reply["error"]["data"] = json!({"supported": VERSIONS, "requested": version});
            return json_response(StatusCode::OK, &reply, origin, session_header.as_deref(), None);
        }
    }

    // Validate existing session if provided, or require session for stateful calls.
    let mut client_name = custom_client_name.or_else(|| Some("HTTP Client".to_owned()));
    let mut trace_id = None;
    let active_sid = if let Some(sid) = session_header.as_deref() {
        if let Some((name, tid)) = listener.clients.http_session_info(sid) {
            listener.clients.touch(sid, None, None);
            client_name = Some(name);
            trace_id = Some(tid);
            Some(sid.to_owned())
        } else {
            return json_response(
                StatusCode::NOT_FOUND,
                &json!({"error": "SESSION_NOT_FOUND"}),
                origin,
                None,
                None,
            );
        }
    } else if matches!(method, "ping" | "server/discover") || modern {
        None
    } else {
        return json_response(
            StatusCode::BAD_REQUEST,
            &error(&id, -32600, "Missing MCP-Session-Id"),
            origin,
            None,
            None,
        );
    };

    let result = match method {
        "ping" => json!({}),
        "server/discover" => {
            json!({"supportedVersions": VERSIONS, "capabilities": {"tools": {}, "resources": {}, "prompts": {}}})
        }
        "tools/list" if params.get("cursor").is_none() => tools(),
        "tools/list" => {
            return json_response(
                StatusCode::OK,
                &error(&id, -32602, "Invalid parameters"),
                origin,
                active_sid.as_deref(),
                None,
            );
        }
        "resources/list" if params.get("cursor").is_none() => json!({"resources":[
            {"uri":SERVER_RESOURCE,"name":"Shared SSH servers","description":"Shared servers with opaque IDs, aliases, host addresses, ports and allowed actions.","mimeType":"application/json"},
            {"uri":COMMAND_RESOURCE,"name":"Allowed quick commands","description":"Quick commands that MCP clients may request on shared servers.","mimeType":"application/json"}
        ]}),
        "resources/list" => {
            return json_response(
                StatusCode::OK,
                &error(&id, -32602, "Invalid parameters"),
                origin,
                active_sid.as_deref(),
                None,
            );
        }
        "resources/read" => {
            let Some(uri) = params.get("uri").and_then(Value::as_str) else {
                return json_response(
                    StatusCode::OK,
                    &error(&id, -32602, "Invalid parameters"),
                    origin,
                    active_sid.as_deref(),
                    None,
                );
            };
            let data = match listener.list_snapshot_direct() {
                Ok(data) => data,
                Err(code) => {
                    return json_response(
                        StatusCode::OK,
                        &error(&id, -32002, code),
                        origin,
                        active_sid.as_deref(),
                        None,
                    );
                }
            };
            match uri {
                SERVER_RESOURCE => json!({"contents":[{
                    "uri":SERVER_RESOURCE, "mimeType":"application/json", "text":data.to_string()
                }]}),
                COMMAND_RESOURCE => json!({"contents":[{
                    "uri":COMMAND_RESOURCE, "mimeType":"application/json",
                    "text":json!({"commands": actions_of(&data)}).to_string()
                }]}),
                _ => {
                    return json_response(
                        StatusCode::OK,
                        &error(&id, -32002, "Resource not found"),
                        origin,
                        active_sid.as_deref(),
                        None,
                    );
                }
            }
        }
        "prompts/list" if params.get("cursor").is_none() => {
            let data = match listener.list_snapshot_direct() {
                Ok(data) => data,
                Err(code) => {
                    return json_response(
                        StatusCode::OK,
                        &error(&id, -32002, code),
                        origin,
                        active_sid.as_deref(),
                        None,
                    );
                }
            };
            let prompts: Vec<Value> = actions_of(&data)
                .iter()
                .map(|action| {
                    json!({
                        "name": action["id"],
                        "description": action["name"],
                        "arguments": [{
                            "name": "serverId",
                            "description": "Server ID returned by list_servers",
                            "required": true
                        }]
                    })
                })
                .collect();
            json!({"prompts": prompts})
        }
        "prompts/list" => {
            return json_response(
                StatusCode::OK,
                &error(&id, -32602, "Invalid parameters"),
                origin,
                active_sid.as_deref(),
                None,
            );
        }
        "prompts/get" => {
            let valid = |s: &str| {
                !s.trim().is_empty() && s.len() <= 256 && !s.chars().any(char::is_control)
            };
            let Some(name) = params
                .get("name")
                .and_then(Value::as_str)
                .filter(|s| valid(s))
            else {
                return json_response(
                    StatusCode::OK,
                    &error(&id, -32602, "Invalid parameters"),
                    origin,
                    active_sid.as_deref(),
                    None,
                );
            };
            let Some(server) = params
                .get("arguments")
                .and_then(|args| args.get("serverId"))
                .and_then(Value::as_str)
                .filter(|s| valid(s))
            else {
                return json_response(
                    StatusCode::OK,
                    &error(&id, -32602, "Invalid parameters"),
                    origin,
                    active_sid.as_deref(),
                    None,
                );
            };
            let data = match listener.list_snapshot_direct() {
                Ok(data) => data,
                Err(code) => {
                    return json_response(
                        StatusCode::OK,
                        &error(&id, -32002, code),
                        origin,
                        active_sid.as_deref(),
                        None,
                    );
                }
            };
            let Some(action) = action_for_server(&data, server, name) else {
                return json_response(
                    StatusCode::OK,
                    &error(&id, -32602, "Unknown prompt"),
                    origin,
                    active_sid.as_deref(),
                    None,
                );
            };
            let description = action["name"].as_str().unwrap_or("Action");
            let text = if action["kind"] == "switch_user" {
                format!(
                    "Use the kunterminal open_terminal tool with serverId \"{server}\" and switchActionId \"{name}\"."
                )
            } else {
                format!(
                    "Use the kunterminal run_action tool with serverId \"{server}\" and actionId \"{name}\"."
                )
            };
            json!({
                "description": description,
                "messages": [{
                    "role": "user",
                    "content": { "type": "text", "text": text }
                }]
            })
        }
        "tools/call" => {
            let Some(call) = parse_call(params) else {
                return json_response(
                    StatusCode::OK,
                    &error(&id, -32602, "Invalid parameters"),
                    origin,
                    active_sid.as_deref(),
                    None,
                );
            };
            let progress_token = extract_progress_token(params);
            let use_sse = accept_sse && cfg.progress_enabled && progress_token.is_some();
            if use_sse {
                let (tx, rx) = mpsc::channel::<Bytes>(32);
                let state = listener.clone();
                let sid_opt = active_sid.clone();
                let tool_name = call.name();
                tokio::spawn(async move {
                    let progress_sink: Option<ProgressSink> = progress_token.map(|token| {
                        let tx_p = tx.clone();
                        let state_p = state.clone();
                        let sid_p = sid_opt.clone();
                        Arc::new(move |update: ProgressUpdate| {
                            if let Some(sid) = sid_p.as_deref() {
                                let pct = update.total.and_then(|t| {
                                    (t > 0).then(|| ((update.progress.saturating_mul(100)) / t).min(100) as u8)
                                });
                                state_p.clients.set_progress(
                                    sid,
                                    pct,
                                    Some(format!("{tool_name} · {}", update.message)),
                                    Some(format!("{tool_name} · {}", update.message)),
                                );
                            }
                            let note = progress_notification(&token, &update);
                            if let Ok(line) = serde_json::to_string(&note) {
                                let frame = format!("event: message\ndata: {line}\n\n");
                                let _ = tx_p.try_send(Bytes::from(frame));
                            }
                        }) as ProgressSink
                    });
                    let call_result = tokio::select! {
                        biased;
                        _ = tx.closed() => {
                            if let Some(sid) = sid_opt.as_deref() {
                                state.clients.clear_progress(sid);
                            }
                            return;
                        }
                        res = state.execute_call(
                            &call,
                            McpTransport::Http,
                            trace_id,
                            client_name,
                            sid_opt.as_deref(),
                            progress_sink,
                        ) => res,
                    };
                    if let Some(sid) = sid_opt.as_deref() {
                        state.clients.clear_progress(sid);
                    }
                    let payload = success(
                        &id,
                        tool_result(call_result.map_err(str::to_owned)),
                        modern,
                    );
                    if let Ok(line) = serde_json::to_string(&payload) {
                        let frame = format!("event: message\ndata: {line}\n\n");
                        let _ = tx.send(Bytes::from(frame)).await;
                    }
                });
                let mut builder = Response::builder()
                    .status(StatusCode::OK)
                    .header(header::CONTENT_TYPE, "text/event-stream; charset=utf-8")
                    .header(header::CACHE_CONTROL, "no-cache");
                if let Some(sid) = active_sid.as_deref() {
                    builder = builder.header(SESSION_HEADER, sid);
                }
                builder = cors_headers(origin, builder);
                return builder.body(sse_body(rx)).unwrap();
            }

            let sid_opt = active_sid.clone();
            let tool_name = call.name();
            let state_p = listener.clone();
            let sid_p = sid_opt.clone();
            let progress_sink: Option<ProgressSink> = sid_p.map(|sid| {
                Arc::new(move |update: ProgressUpdate| {
                    let pct = update.total.and_then(|t| {
                        (t > 0).then(|| ((update.progress.saturating_mul(100)) / t).min(100) as u8)
                    });
                    state_p.clients.set_progress(
                        &sid,
                        pct,
                        Some(format!("{tool_name} · {}", update.message)),
                        Some(format!("{tool_name} · {}", update.message)),
                    );
                }) as ProgressSink
            });
            let call_result = listener
                .execute_call(
                    &call,
                    McpTransport::Http,
                    trace_id,
                    client_name,
                    sid_opt.as_deref(),
                    progress_sink,
                )
                .await;
            if let Some(sid) = sid_opt.as_deref() {
                listener.clients.clear_progress(sid);
            }
            let payload = success(
                &id,
                tool_result(call_result.map_err(str::to_owned)),
                modern,
            );
            return json_response(StatusCode::OK, &payload, origin, active_sid.as_deref(), None);
        }
        _ => {
            return json_response(
                StatusCode::OK,
                &error(&id, -32601, "Method not found"),
                origin,
                active_sid.as_deref(),
                None,
            );
        }
    };

    json_response(
        StatusCode::OK,
        &success(&id, result, modern),
        origin,
        active_sid.as_deref(),
        None,
    )
}
