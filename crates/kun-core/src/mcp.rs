//! The stdio child speaks MCP. Only the running desktop can authorize requests,
//! read saved profiles, ask for approval, or start an SSH connection.
pub(crate) mod files;
mod http;
mod ipc;
mod live;
pub(crate) mod policy;
mod prepare;
mod protocol;
mod upload;

#[cfg(test)]
pub(crate) use ipc::request;
pub use ipc::{Service, serve_stdio, serve_stdio_with_client};

use crate::ssh::mcp::{self as ssh, Operation};
use crate::ssh::{AuthenticatedSsh, disconnect_jump_refs};
use crate::{ConfigStore, McpCommandKind, is_ssh_capable, mcp_command_kind, resolve_jump_chain};
use kun_proto::{Connection, CustomCommand, LegacyConfigState, McpPolicy, Settings};
use russh::Disconnect;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::time::{Duration, Instant};
use tokio::sync::{Semaphore, oneshot};
use uuid::Uuid;

pub(crate) const MAX_APPROVAL_QUEUE: usize = 16;
pub const APPROVAL_TTL: Duration = Duration::from_secs(120);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum McpTransport {
    Stdio,
    Http,
}

impl McpTransport {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Stdio => "stdio",
            Self::Http => "HTTP",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClientActivity {
    Active,
    Idle,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClientSnapshot {
    pub id: String,
    pub name: String,
    pub transport: McpTransport,
    pub session: String,
    pub status: String,
    pub activity: ClientActivity,
    pub idle_secs: u64,
    pub can_disconnect: bool,
    pub progress_pct: Option<u8>,
    pub progress_label: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HttpStatus {
    Disabled,
    Listening {
        bind: String,
        port: u16,
    },
    Error {
        bind: String,
        port: u16,
        message: String,
        addr_in_use: bool,
    },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ProgressUpdate {
    pub progress: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total: Option<u64>,
    pub message: String,
}

pub(crate) type ProgressSink = Arc<dyn Fn(ProgressUpdate) + Send + Sync>;

pub(crate) struct CallContext {
    pub client: String,
    pub transport: McpTransport,
    pub session_id: Option<String>,
    pub progress: Option<ProgressSink>,
    pub queue_wait_ms: u64,
}

impl CallContext {
    pub(crate) fn new(
        client: Option<String>,
        transport: McpTransport,
        progress: Option<ProgressSink>,
    ) -> Self {
        Self {
            client: client.unwrap_or_else(|| "MCP Client".to_owned()),
            transport,
            session_id: None,
            progress,
            queue_wait_ms: 0,
        }
    }
}

#[derive(Serialize, Deserialize)]
pub(crate) struct JournalQuery {
    pub unit: String,
    pub lines: u16,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "tool", deny_unknown_fields)]
pub(crate) enum Call {
    ListServers,
    CheckServer {
        server_id: String,
        service: Option<String>,
        services: Vec<String>,
        mounts: Vec<String>,
        top_processes: Option<u8>,
        journal: Option<JournalQuery>,
    },
    RunAction {
        server_id: String,
        action_id: String,
        #[serde(default)]
        terminal_id: Option<String>,
        #[serde(default)]
        switch_action_id: Option<String>,
    },
    ExecCommand {
        server_id: String,
        command: String,
        return_output: bool,
        session_id: Option<String>,
        #[serde(default)]
        switch_action_id: Option<String>,
    },
    UploadFile {
        server_id: String,
        local_path: String,
        remote_path: String,
        overwrite: bool,
    },
    ReadFile {
        server_id: String,
        remote_path: String,
        max_bytes: u32,
    },
    WriteFile {
        server_id: String,
        remote_path: String,
        content: String,
        overwrite: bool,
    },
    ListFiles {
        server_id: String,
        path: String,
    },
    DownloadFile {
        server_id: String,
        remote_path: String,
        local_path: String,
        overwrite: bool,
    },
    OpenSession {
        server_id: String,
    },
    CloseSession {
        session_id: String,
    },
    OpenTerminal {
        server_id: String,
        #[serde(default)]
        switch_action_id: Option<String>,
    },
    SendTerminalInput {
        terminal_id: String,
        input: String,
    },
    ReadTerminalOutput {
        terminal_id: String,
    },
    CloseTerminal {
        terminal_id: String,
    },
}

impl Call {
    fn name(&self) -> &'static str {
        match self {
            Self::ListServers => "list_servers",
            Self::CheckServer { .. } => "check_server",
            Self::RunAction { .. } => "run_action",
            Self::ExecCommand { .. } => "exec_command",
            Self::UploadFile { .. } => "upload_file",
            Self::ReadFile { .. } => "read_file",
            Self::WriteFile { .. } => "write_file",
            Self::ListFiles { .. } => "list_files",
            Self::DownloadFile { .. } => "download_file",
            Self::OpenSession { .. } => "open_session",
            Self::CloseSession { .. } => "close_session",
            Self::OpenTerminal { .. } => "open_terminal",
            Self::SendTerminalInput { .. } => "send_terminal_input",
            Self::ReadTerminalOutput { .. } => "read_terminal_output",
            Self::CloseTerminal { .. } => "close_terminal",
        }
    }
}

fn dispatch(
    call: Call,
    trace_id: Option<String>,
    client: Option<String>,
    cancelled: Arc<AtomicBool>,
    progress: Option<ProgressSink>,
) -> Result<Value, String> {
    ipc::request_with_context(
        &ConfigStore::default_store(),
        call,
        trace_id,
        client,
        &cancelled,
        progress,
    )
}

/// Only the desktop receives these events. The response channel is never
/// serialized, and a late approval cannot be used for another invocation.
pub enum Event {
    Clients(Vec<ClientSnapshot>),
    HttpStatus(HttpStatus),
    Confirm(Approval),
    Record(Record),
}

pub enum ApprovalKind {
    Action {
        command: String,
        switch_user: Option<(String, String)>,
        in_terminal: bool,
    },
    Exec {
        command: String,
        return_output: bool,
        sensitive: bool,
        switch_user: Option<(String, String)>,
    },
    Upload {
        local_path: String,
        remote_path: String,
        overwrite: bool,
    },
    ReadFile {
        remote_path: String,
        max_bytes: usize,
    },
    WriteFile {
        remote_path: String,
        bytes: usize,
        preview: String,
        overwrite: bool,
    },
    Download {
        remote_path: String,
        local_path: String,
        overwrite: bool,
    },
    Journal {
        unit: String,
        lines: u16,
    },
    TerminalOpen {
        switch_user: Option<(String, String)>,
    },
    TerminalInput {
        input: String,
    },
    SwitchUser {
        action_name: String,
        target_user: String,
    },
}

pub struct Approval {
    pub id: String,
    pub server_id: String,
    pub server: String,
    pub endpoint: String,
    pub production: bool,
    pub client: String,
    pub transport: McpTransport,
    pub created_at: Instant,
    pub ttl: Duration,
    pub kind: ApprovalKind,
    reply: oneshot::Sender<Result<(), &'static str>>,
}

impl Approval {
    pub fn pending(&self) -> bool {
        !self.reply.is_closed()
    }
    pub fn remaining(&self) -> Duration {
        self.ttl.saturating_sub(self.created_at.elapsed())
    }
    pub fn respond(self, allow: bool) {
        let _ = self.reply.send(if allow { Ok(()) } else { Err("DENIED") });
    }
    pub fn reject_with(self, code: &'static str) {
        let _ = self.reply.send(Err(code));
    }
    pub fn busy(self) {
        let _ = self.reply.send(Err("BUSY"));
    }
}

pub struct Record {
    pub trace_id: Option<String>,
    pub client: Option<String>,
    pub transport: McpTransport,
    pub tool: &'static str,
    pub server: Option<String>,
    pub status: &'static str,
    pub duration_ms: u64,
    pub queue_wait_ms: u64,
    pub detail: Option<String>,
}

struct Broker {
    config: ConfigStore,
    events: async_channel::Sender<Event>,
    salt: [u8; 32],
    active: Arc<AtomicBool>,
    // Only manual decisions occupy the desktop prompt. Automatic queries
    // can proceed while a different call waits for the user.
    action: Semaphore,
    live: live::Registry,
}

#[derive(Clone, PartialEq, Eq)]
struct Grant {
    target: Connection,
    hops: Vec<Connection>,
    action: Option<CustomCommand>,
    switch_action: Option<CustomCommand>,
    policy: McpPolicy,
}

pub(crate) fn unsafe_char(c: char) -> bool {
    c.is_control()
        || matches!(c, '\u{ad}' | '\u{061c}' | '\u{200b}'..='\u{200f}'
        | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}')
}

// All presets enforce framing and length. The desktop evaluates command
// risk separately, after resolving saved actions and connection permissions.
pub(crate) fn valid_command(line: &str) -> bool {
    !line.trim().is_empty()
        && line.len() <= 4096
        && !line.chars().any(|c| c.is_control() || unsafe_char(c))
}

fn summarize(value: &str) -> String {
    value
        .chars()
        .take(160)
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}

// Only return a hostname or IP literal. Never echo a connection URL, userinfo,
// query string or a malformed host field as a public server address.
fn address(c: &Connection) -> Option<(String, u16, Option<std::net::IpAddr>)> {
    let (host, port, _) = crate::ssh::normalized_host_port(c).ok()?;
    let ip = host.parse::<std::net::IpAddr>().ok();
    if ip.is_none()
        && (host.len() > 253
            || host
                .chars()
                .any(|ch| !ch.is_alphanumeric() && !matches!(ch, '.' | '_' | '-')))
    {
        return None;
    }
    Some((host, port, ip))
}

/// Saved SSH profiles which can participate in manual or global sharing.
pub fn eligible(conn: &Connection) -> bool {
    let protocol = conn.protocol.trim();
    !conn.demo
        && !conn.id.trim().is_empty()
        && is_ssh_capable(conn)
        && (protocol.is_empty() || protocol.eq_ignore_ascii_case("ssh"))
}

/// The global switch never rewrites individual choices. The server's
/// master switch is checked separately in Broker::snapshot.
pub fn shared(c: &Connection, settings: &Settings) -> bool {
    (settings.mcp_allow_all_ssh || c.mcp_allowed) && eligible(c) && address(c).is_some()
}

/// Only a manual grant can override the default. Sharing all SSH profiles
/// neither replaces those choices nor activates stale overrides on other rows.
pub fn effective_policy(c: &Connection, settings: &Settings) -> McpPolicy {
    match c.mcp_policy {
        Some(policy) if c.mcp_allowed => policy,
        _ => settings.mcp_policy,
    }
}

fn action_allowed(c: &CustomCommand, settings: &Settings) -> bool {
    (settings.mcp_allow_all_commands || c.mcp_allowed) && mcp_command_kind(c).is_some()
}

fn action_display_title<'a>(action: &'a CustomCommand) -> &'a str {
    if action.title.trim().is_empty() {
        &action.name
    } else {
        &action.title
    }
}

pub(crate) fn switch_summary(
    action: &CustomCommand,
    profiles: &[Connection],
) -> Option<(String, String)> {
    let target = crate::switch_user::su_target(action)?;
    let title = action_display_title(action);
    let safe_name = label(title, profiles, None, "Switch user").to_owned();
    Some((safe_name, target.to_owned()))
}

// A shared server may use its own address as its alias. Keep filtering login
// strings, other profiles' hosts and suspicious labels, including action titles.
fn label<'a>(
    name: &'a str,
    profiles: &[Connection],
    own_host: Option<&str>,
    fallback: &'a str,
) -> &'a str {
    let name = name.trim();
    let lower = name.to_ascii_lowercase();
    if name.is_empty()
        || name.len() > 256
        || name.contains(['@', '/', '\\', ':'])
        || name.chars().any(unsafe_char)
        || crate::sensitive_command(name)
        || profiles.iter().any(|c| {
            let host = c.host.trim();
            name.eq_ignore_ascii_case(c.username.trim())
                || (!host.is_empty()
                    && !own_host.is_some_and(|own| own.eq_ignore_ascii_case(host))
                    && lower.contains(&host.to_ascii_lowercase()))
        })
    {
        fallback
    } else {
        name
    }
}

fn disconnect_ssh(ssh: Arc<AuthenticatedSsh>, reason: &'static str) {
    tokio::spawn(async move {
        let _ = tokio::time::timeout(Duration::from_millis(400), async {
            let _ = ssh
                .handle
                .disconnect(Disconnect::ByApplication, reason, "en")
                .await;
            disconnect_jump_refs(&ssh.jump_handles).await;
        })
        .await;
    });
}

impl Broker {
    fn snapshot(&self) -> Result<LegacyConfigState, &'static str> {
        let state = self
            .config
            .ssh_snapshot()
            .map_err(|_| "CONFIG_UNAVAILABLE")?;
        if !self.active.load(Ordering::Acquire) || !state.settings.mcp_enabled {
            return Err("MCP_DISABLED");
        }
        Ok(state)
    }

    // Legacy profile IDs may contain usernames or addresses. Give the bridge
    // opaque references, stable only for this run of the desktop service.
    fn id(&self, kind: &str, id: &str) -> String {
        let digest = Sha256::new()
            .chain_update(self.salt)
            .chain_update(kind)
            .chain_update(id)
            .finalize();
        use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
        URL_SAFE_NO_PAD.encode(&digest[..16])
    }

    fn list(&self, state: &LegacyConfigState) -> Result<Value, &'static str> {
        let profiles = &state.connections;
        let mut targets = profiles
            .iter()
            .filter(|c| shared(c, &state.settings))
            .peekable();
        if targets.peek().is_none() {
            return Ok(json!({"servers":[]}));
        }
        // Sanitize every eligible action name against all profiles once so a
        // different server cannot expose a name masked on another profile.
        let mut catalog: Vec<(&CustomCommand, bool, Value)> = vec![];
        for action in state
            .commands
            .commands
            .iter()
            .filter(|a| action_allowed(a, &state.settings))
        {
            let Some(kind) = mcp_command_kind(action) else {
                continue;
            };
            let title = action_display_title(action);
            let (is_switch, item) = match kind {
                McpCommandKind::Command => {
                    let name = if title.trim() == action.command.trim() {
                        "Action"
                    } else {
                        label(title, profiles, None, "Action")
                    };
                    let mut entry = json!({
                        "id": self.id("action", &action.id),
                        "name": name,
                        "kind": "command",
                    });
                    if !action.shells.is_empty() {
                        entry["shells"] = json!(action.shells);
                    }
                    (false, entry)
                }
                McpCommandKind::SwitchUser { target } => {
                    let name = label(title, profiles, None, "Switch user");
                    (
                        true,
                        json!({
                            "id": self.id("action", &action.id),
                            "name": name,
                            "kind": "switch_user",
                            "targetUser": target,
                        }),
                    )
                }
            };
            catalog.push((action, is_switch, item));
        }
        let mut servers = vec![];
        let mut size = 0;
        for target in targets {
            let (host, port, ip) = address(target).ok_or("NOT_AVAILABLE")?;
            let name = label(&target.name, profiles, Some(target.host.trim()), &host);
            let mut matched: Vec<(u8, Value)> = vec![];
            let mut default_switch_allowed = false;
            for (action, is_switch, item) in &catalog {
                if !action.matches_context(Some(&target.id), Some(&target.group)) {
                    continue;
                }
                if *is_switch && action.id == target.login_command_id {
                    default_switch_allowed = true;
                }
                matched.push((action.scope.priority(), item.clone()));
            }
            matched.sort_by_key(|(priority, _)| *priority);
            let server_actions: Vec<Value> = matched.into_iter().map(|(_, item)| item).collect();
            let mut server = json!({
                "id": self.id("server", &target.id),
                "name": name,
                "host": host,
                "ip": ip,
                "port": port,
                "actions": server_actions,
            });
            if !target.login_command_id.is_empty() && default_switch_allowed {
                server["defaultSwitchActionId"] =
                    json!(self.id("action", &target.login_command_id));
            }
            size += server.to_string().len() + 16;
            if size > ipc::MAX_RESPONSE {
                return Err("TOO_MANY_RESULTS");
            }
            servers.push(server);
        }
        Ok(json!({"servers":servers}))
    }

    fn grant(&self, state: &LegacyConfigState, call: &Call) -> Result<Grant, &'static str> {
        let server_id = match call {
            Call::ListServers
            | Call::CloseSession { .. }
            | Call::CloseTerminal { .. }
            | Call::SendTerminalInput { .. }
            | Call::ReadTerminalOutput { .. } => return Err("INVALID_ARGUMENTS"),
            Call::CheckServer { server_id, .. }
            | Call::RunAction { server_id, .. }
            | Call::ExecCommand { server_id, .. }
            | Call::UploadFile { server_id, .. }
            | Call::ReadFile { server_id, .. }
            | Call::WriteFile { server_id, .. }
            | Call::ListFiles { server_id, .. }
            | Call::DownloadFile { server_id, .. }
            | Call::OpenSession { server_id }
            | Call::OpenTerminal { server_id, .. } => server_id,
        };
        let (action_id, switch_action_id) = match call {
            Call::RunAction {
                action_id,
                switch_action_id,
                ..
            } => (Some(action_id.as_str()), switch_action_id.as_deref()),
            Call::ExecCommand {
                switch_action_id, ..
            }
            | Call::OpenTerminal {
                switch_action_id, ..
            } => (None, switch_action_id.as_deref()),
            _ => (None, None),
        };
        let grant = Self::resolve_grant(
            state,
            |c| self.id("server", &c.id) == *server_id,
            action_id.map(|id| move |cmd: &CustomCommand| self.id("action", &cmd.id) == id),
            switch_action_id.map(|id| move |cmd: &CustomCommand| self.id("action", &cmd.id) == id),
        )?;
        if let Call::RunAction {
            terminal_id,
            switch_action_id,
            ..
        } = call
        {
            let is_switch = grant
                .action
                .as_ref()
                .is_some_and(|cmd| crate::switch_user::su_target(cmd).is_some());
            if is_switch {
                if terminal_id.is_none() || switch_action_id.is_some() {
                    return Err("INVALID_ARGUMENTS");
                }
            } else if terminal_id.is_some() && switch_action_id.is_some() {
                return Err("INVALID_ARGUMENTS");
            }
        }
        Ok(grant)
    }

    fn resolve_grant(
        state: &LegacyConfigState,
        target_matches: impl Fn(&Connection) -> bool,
        action_matches: Option<impl Fn(&CustomCommand) -> bool>,
        switch_matches: Option<impl Fn(&CustomCommand) -> bool>,
    ) -> Result<Grant, &'static str> {
        let mut matches = state.connections.iter().filter(|c| target_matches(c));
        let target = matches
            .next()
            .filter(|c| shared(c, &state.settings))
            .ok_or("NOT_AVAILABLE")?;
        if matches.next().is_some() {
            return Err("NOT_AVAILABLE");
        }
        let action = if let Some(action_matches) = action_matches {
            let mut matches = state.commands.commands.iter().filter(|a| action_matches(a));
            let command = matches
                .next()
                .filter(|c| {
                    action_allowed(c, &state.settings)
                        && c.matches_context(Some(&target.id), Some(&target.group))
                })
                .ok_or("NOT_AVAILABLE")?;
            if matches.next().is_some() {
                return Err("NOT_AVAILABLE");
            }
            Some(command.clone())
        } else {
            None
        };
        let switch_action = if let Some(switch_matches) = switch_matches {
            let mut matches = state.commands.commands.iter().filter(|a| switch_matches(a));
            let command = matches
                .next()
                .filter(|c| {
                    action_allowed(c, &state.settings)
                        && c.matches_context(Some(&target.id), Some(&target.group))
                        && crate::switch_user::su_target(c).is_some()
                })
                .ok_or("NOT_AVAILABLE")?;
            if matches.next().is_some() {
                return Err("NOT_AVAILABLE");
            }
            Some(command.clone())
        } else {
            None
        };
        let hops = resolve_jump_chain(target, &state.connections, &state.group_jump_hosts)
            .map_err(|_| "ROUTE_UNAVAILABLE")?
            .hops;
        // Connecting in a normal terminal can update display metadata in
        // parallel. Keep the actual route, credentials and production flag.
        let identity = |mut c: Connection| {
            c.last_connected.clear();
            c.status.clear();
            c.marks.favorite = false;
            c.marks.pinned = false;
            c
        };
        Ok(Grant {
            policy: effective_policy(target, &state.settings),
            target: identity(target.clone()),
            hops: hops.into_iter().map(identity).collect(),
            action,
            switch_action,
        })
    }

    // Once the client's opaque IDs have been resolved, the caller cannot
    // retarget the immutable request. Reuse the saved IDs for subsequent
    // lookups instead of hashing every profile for every transfer chunk.
    fn verify(state: &LegacyConfigState, grant: &Grant) -> Result<(), &'static str> {
        let current = Self::resolve_grant(
            state,
            |c| c.id == grant.target.id,
            grant
                .action
                .as_ref()
                .map(|action| move |cmd: &CustomCommand| cmd.id == action.id),
            grant
                .switch_action
                .as_ref()
                .map(|action| move |cmd: &CustomCommand| cmd.id == action.id),
        )?;
        if current != *grant {
            return Err("AUTHORIZATION_CHANGED");
        }
        Ok(())
    }

    fn recheck(&self, grant: &Grant) -> Result<LegacyConfigState, &'static str> {
        let state = self.snapshot()?;
        Self::verify(&state, grant)?;
        Ok(state)
    }

    async fn approve(
        &self,
        grant: &Grant,
        kind: ApprovalKind,
        ctx: &mut CallContext,
    ) -> Result<(), &'static str> {
        if !kind.requires_confirmation(grant.policy) {
            return Ok(());
        }
        let _prompt = self.action.try_acquire().map_err(|_| "BUSY")?;
        let target = &grant.target;
        let (host, port, ip) = address(target).ok_or("NOT_AVAILABLE")?;
        let host = if matches!(ip, Some(std::net::IpAddr::V6(_))) {
            format!("[{host}]")
        } else {
            host
        };
        let (reply, mut decision) = oneshot::channel();
        let created_at = Instant::now();
        self.events
            .try_send(Event::Confirm(Approval {
                id: Uuid::new_v4().to_string(),
                server_id: target.id.clone(),
                server: target.name.clone(),
                endpoint: format!("{}@{host}:{port}", target.username.trim()),
                production: target.marks.production,
                client: ctx.client.clone(),
                transport: ctx.transport,
                created_at,
                ttl: APPROVAL_TTL,
                kind,
                reply,
            }))
            .map_err(|_| "APPROVAL_UNAVAILABLE")?;

        let progress_enabled = self
            .config
            .ssh_snapshot()
            .map(|s| s.settings.mcp_progress_enabled)
            .unwrap_or(true);
        if progress_enabled
            && let Some(sink) = &ctx.progress
        {
            sink(ProgressUpdate {
                progress: 0,
                total: Some(APPROVAL_TTL.as_secs()),
                message: "waiting_for_approval".to_owned(),
            });
        }

        let mut heartbeat = tokio::time::interval(Duration::from_secs(3));
        heartbeat.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        // Consume immediate first tick; we already emitted the initial waiting event.
        heartbeat.tick().await;
        let deadline = tokio::time::sleep(APPROVAL_TTL);
        tokio::pin!(deadline);

        let result = loop {
            tokio::select! {
                res = &mut decision => {
                    break match res {
                        Ok(result) => result,
                        Err(_) => Err("APPROVAL_UNAVAILABLE"),
                    };
                }
                _ = &mut deadline => {
                    break Err("APPROVAL_EXPIRED");
                }
                _ = heartbeat.tick() => {
                    if progress_enabled
                        && let Some(sink) = &ctx.progress
                    {
                        let elapsed = created_at.elapsed().as_secs().min(APPROVAL_TTL.as_secs());
                        sink(ProgressUpdate {
                            progress: elapsed,
                            total: Some(APPROVAL_TTL.as_secs()),
                            message: "waiting_for_approval".to_owned(),
                        });
                    }
                }
            }
        };
        ctx.queue_wait_ms = ctx
            .queue_wait_ms
            .saturating_add(created_at.elapsed().as_millis().min(u64::MAX as u128) as u64);
        result
    }

    pub(crate) fn live_len(&self) -> usize {
        self.live.count()
    }

    async fn invoke(
        &self,
        call: &Call,
        ctx: &mut CallContext,
        server: &mut Option<String>,
        detail: &mut Option<String>,
    ) -> Result<Value, &'static str> {
        match call {
            Call::CloseSession { session_id: id } | Call::CloseTerminal { terminal_id: id } => {
                *server = self
                    .live
                    .close(id, matches!(call, Call::CloseTerminal { .. }))?;
                return Ok(json!({"success":true,"closed":server.is_some()}));
            }
            Call::SendTerminalInput { terminal_id, .. }
            | Call::ReadTerminalOutput { terminal_id } => {
                return self.terminal_call(call, terminal_id, ctx, server, detail).await;
            }
            _ => {}
        }
        let state = self.snapshot()?;
        if matches!(call, Call::ListServers) {
            return self.list(&state);
        }
        let grant = self.grant(&state, call)?;
        let target = &grant.target;
        *server = Some(
            label(
                &target.name,
                &state.connections,
                Some(target.host.trim()),
                "Server",
            )
            .to_owned(),
        );
        let switch_info = grant
            .switch_action
            .as_ref()
            .and_then(|cmd| switch_summary(cmd, &state.connections));
        let action_switch_info = grant
            .action
            .as_ref()
            .and_then(|cmd| switch_summary(cmd, &state.connections));
        *detail = call.summary(&grant);
        let progress_enabled = state.settings.mcp_progress_enabled;
        drop(state);

        if let Call::RunAction {
            server_id,
            terminal_id: Some(terminal_id),
            ..
        } = call
        {
            return self
                .run_action_in_terminal(terminal_id, server_id, grant, action_switch_info, ctx)
                .await;
        }

        // Resolve a reused session before prompting, so stale IDs fail fast.
        let shared = if let Call::ExecCommand {
            server_id,
            session_id: Some(session_id),
            ..
        } = call
        {
            Some(self.live.session(session_id, server_id, &grant)?)
        } else {
            None
        };

        let (approval, check_request) = call.prepare(&grant, switch_info, action_switch_info)?;
        if matches!(call, Call::OpenTerminal { .. }) && self.live.at_capacity() {
            return Err("SESSION_LIMIT");
        }
        if let Some(kind) = approval {
            self.approve(&grant, kind, ctx).await?;
        }

        if shared.as_ref().is_some_and(|session| !session.active()) {
            return Err("SESSION_NOT_FOUND");
        }

        // No caller-supplied credentials or endpoints. Bind every operation to
        // the approved route, and invalidate it if a user revokes access.
        let state = self.recheck(&grant)?;
        let route = self
            .config
            .saved_route_from_snapshot(target, false, state)
            .map_err(|_| "ROUTE_UNAVAILABLE")?;
        let known_hosts = self.config.config_dir().join("known_hosts");
        let authorized =
            || shared.as_ref().is_none_or(|s| s.active()) && self.recheck(&grant).is_ok();
        let decrypt_switch = |cmd: &CustomCommand|
            -> Result<(crate::switch_user::SwitchPlan, Option<String>), &'static str> {
            let plan = crate::switch_user::resolve_switch(cmd).ok_or("INVALID_ARGUMENTS")?;
            let resolved = self
                .config
                .decrypt_command_secrets(cmd)
                .map_err(|_| "SWITCH_USER_FAILED")?;
            let password = crate::switch_user::switch_password(&resolved)?;
            Ok((plan, password))
        };
        let transfer_progress = progress_enabled.then(|| ctx.progress.as_ref()).flatten();
        match call {
            Call::UploadFile {
                local_path,
                remote_path,
                overwrite,
                ..
            } => {
                let result = upload::execute_with_progress(
                    route,
                    &known_hosts,
                    local_path,
                    remote_path,
                    *overwrite,
                    authorized,
                    transfer_progress,
                )
                .await?;
                return if authorized() {
                    Ok(result)
                } else {
                    Err("UPLOAD_RESULT_UNKNOWN")
                };
            }
            Call::ReadFile {
                remote_path,
                max_bytes,
                ..
            } => {
                let result = files::read(
                    route,
                    &known_hosts,
                    remote_path,
                    *max_bytes as usize,
                    authorized,
                )
                .await?;
                return if authorized() {
                    Ok(result)
                } else {
                    Err("NOT_AVAILABLE")
                };
            }
            Call::WriteFile {
                remote_path,
                content,
                overwrite,
                ..
            } => {
                let result = files::write(
                    route,
                    &known_hosts,
                    remote_path,
                    content,
                    *overwrite,
                    authorized,
                )
                .await?;
                return if authorized() {
                    Ok(result)
                } else {
                    Err("ACTION_RESULT_UNKNOWN")
                };
            }
            Call::ListFiles { path, .. } => {
                let result = files::list(route, &known_hosts, path, authorized).await?;
                return if authorized() {
                    Ok(result)
                } else {
                    Err("NOT_AVAILABLE")
                };
            }
            Call::DownloadFile {
                remote_path,
                local_path,
                overwrite,
                ..
            } => {
                let result = files::download_with_progress(
                    route,
                    &known_hosts,
                    remote_path,
                    local_path,
                    *overwrite,
                    authorized,
                    transfer_progress,
                )
                .await?;
                return if authorized() {
                    Ok(result)
                } else {
                    Err("ACTION_RESULT_UNKNOWN")
                };
            }
            Call::OpenSession { server_id } | Call::OpenTerminal { server_id, .. } => {
                let switch_user = if matches!(call, Call::OpenTerminal { .. }) {
                    grant
                        .switch_action
                        .as_ref()
                        .map(decrypt_switch)
                        .transpose()?
                } else {
                    None
                };
                return self
                    .open_live(
                        server_id,
                        server.clone().unwrap_or_default(),
                        grant,
                        route,
                        matches!(call, Call::OpenTerminal { .. }),
                        switch_user,
                        ctx.session_id.clone(),
                    )
                    .await;
            }
            _ => {}
        }

        let mut preview = ssh::Preview::default();
        let mut result = if let Some(switch_cmd) = grant.switch_action.as_ref() {
            let (switch_plan, password) = decrypt_switch(switch_cmd)?;
            let (command, capture) = match call {
                Call::RunAction { .. } => (
                    grant
                        .action
                        .as_ref()
                        .ok_or("NOT_AVAILABLE")?
                        .command
                        .clone(),
                    None,
                ),
                Call::ExecCommand {
                    command,
                    return_output,
                    ..
                } => (command.clone(), return_output.then_some(&mut preview)),
                _ => return Err("INVALID_ARGUMENTS"),
            };
            let mut out = ssh::execute_switched(
                route,
                &known_hosts,
                &switch_plan,
                password.as_deref(),
                &command,
                capture,
                authorized,
                shared.as_ref().map(|s| s.ssh.as_ref()),
            )
            .await?;
            if matches!(call, Call::RunAction { .. }) {
                out = json!({
                    "exitCode": out["exitCode"],
                    "success": out["success"],
                    "switchedUser": switch_plan.target,
                });
            }
            out
        } else {
            let operation = match call {
                Call::CheckServer { .. } => Operation::Check {
                    request: check_request.as_ref().expect("check request"),
                },
                Call::RunAction { .. } => Operation::Action {
                    command: grant
                        .action
                        .as_ref()
                        .ok_or("NOT_AVAILABLE")?
                        .command
                        .clone(),
                },
                Call::ExecCommand {
                    command,
                    return_output,
                    ..
                } => Operation::Exec {
                    command: command.clone(),
                    preview: return_output.then_some(&mut preview),
                },
                _ => unreachable!(),
            };
            ssh::execute(
                route,
                &known_hosts,
                operation,
                authorized,
                shared.as_ref().map(|s| s.ssh.as_ref()),
            )
            .await?
        };
        if !authorized() {
            return Err(if matches!(call, Call::CheckServer { .. }) {
                "NOT_AVAILABLE"
            } else {
                "ACTION_RESULT_UNKNOWN"
            });
        }
        if let Call::ExecCommand { return_output, .. } = call {
            // Output follows the command decision. Never ask a second time.
            let status = if !return_output {
                "not_requested"
            } else if preview.text.is_empty() {
                "empty"
            } else {
                result["output"] = json!(preview.text);
                result["truncated"] = json!(preview.truncated);
                "shared"
            };
            result["outputStatus"] = json!(status);
        }
        Ok(result)
    }
}
