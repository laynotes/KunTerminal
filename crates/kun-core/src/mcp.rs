//! The stdio child speaks MCP. Only the running desktop can authorize requests,
//! read saved profiles, ask for approval, or start an SSH connection.
mod ipc;
mod protocol;

#[cfg(test)]
pub(crate) use ipc::request;
pub use ipc::{Service, serve_stdio};

use crate::ssh::mcp::{self as ssh, Operation};
use crate::{ConfigStore, is_ssh_capable, mcp_command_eligible, resolve_jump_chain};
use kun_proto::{Connection, CustomCommand, LegacyConfigState};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::time::Duration;
use tokio::sync::{Semaphore, oneshot};

#[derive(Serialize, Deserialize)]
#[serde(tag = "tool", deny_unknown_fields)]
pub(crate) enum Call {
    ListServers,
    CheckServer {
        server_id: String,
        service: Option<String>,
    },
    RunAction {
        server_id: String,
        action_id: String,
    },
}

impl Call {
    fn name(&self) -> &'static str {
        match self {
            Self::ListServers => "list_servers",
            Self::CheckServer { .. } => "check_server",
            Self::RunAction { .. } => "run_action",
        }
    }
}

fn dispatch(call: Call, cancelled: Arc<AtomicBool>) -> Result<Value, String> {
    ipc::request(&ConfigStore::default_store(), call, &cancelled)
}

/// Only the desktop receives these events. The response channel is never
/// serialized, and a late approval cannot be used for another invocation.
pub enum Event {
    Clients(usize),
    Confirm(Approval),
    Record(Record),
}

pub struct Approval {
    pub server: String,
    pub endpoint: String,
    pub production: bool,
    pub command: String,
    reply: oneshot::Sender<Result<(), &'static str>>,
}

impl Approval {
    pub fn pending(&self) -> bool {
        !self.reply.is_closed()
    }
    pub fn respond(self, allow: bool) {
        let _ = self.reply.send(if allow { Ok(()) } else { Err("DENIED") });
    }
    pub fn busy(self) {
        let _ = self.reply.send(Err("BUSY"));
    }
}

pub struct Record {
    pub tool: &'static str,
    pub server: Option<String>,
    pub status: &'static str,
}

struct Broker {
    config: ConfigStore,
    events: async_channel::Sender<Event>,
    salt: [u8; 32],
    active: Arc<AtomicBool>,
    // Prevent concurrent approval dialogs and duplicate action dispatches.
    action: Semaphore,
}

#[derive(PartialEq, Eq)]
struct Grant {
    target: Connection,
    hops: Vec<Connection>,
    action: Option<CustomCommand>,
}

fn allowed(c: &Connection) -> bool {
    c.mcp_allowed
        && !c.demo
        && !c.id.trim().is_empty()
        && is_ssh_capable(c)
        && matches!(c.protocol.trim().to_ascii_lowercase().as_str(), "" | "ssh")
}

fn action_allowed(c: &CustomCommand) -> bool {
    c.mcp_allowed && mcp_command_eligible(c)
}

// Public labels come from explicitly shared names, never the endpoint, command
// body or ID. Suppress labels which look like login strings or secrets.
fn label<'a>(name: &'a str, profiles: &[Connection], fallback: &'a str) -> &'a str {
    let name = name.trim();
    let lower = name.to_ascii_lowercase();
    if name.is_empty()
        || name.len() > 256
        || name.contains(['@', '/', '\\', ':'])
        || name.chars().any(|c| {
            c.is_control() || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
        || crate::sensitive_command(name)
        || profiles.iter().any(|c| {
            let host = c.host.trim();
            name.eq_ignore_ascii_case(c.username.trim())
                || (!host.is_empty() && lower.contains(&host.to_ascii_lowercase()))
        })
    {
        fallback
    } else {
        name
    }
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
        let mut targets = profiles.iter().filter(|c| allowed(c)).peekable();
        if targets.peek().is_none() {
            return Ok(json!({"servers":[]}));
        }
        // Actions are global. Sanitize their names against all profiles once,
        // so a different server cannot expose a name masked on the first one.
        let mut actions = vec![];
        let mut action_size = 0;
        for action in state.commands.commands.iter().filter(|a| action_allowed(a)) {
            let title = if action.title.trim().is_empty() {
                &action.name
            } else {
                &action.title
            };
            let name = if title.trim() == action.command.trim() {
                "Action"
            } else {
                label(title, profiles, "Action")
            };
            action_size += name.len() + 64;
            if action_size > ipc::MAX_RESPONSE {
                return Err("TOO_MANY_RESULTS");
            }
            actions.push(json!({"id":self.id("action", &action.id), "name": name}));
        }
        let mut servers = vec![];
        let mut size = 0;
        for target in targets {
            let name = label(&target.name, profiles, "Server");
            size += action_size + name.len() + 80;
            if size > ipc::MAX_RESPONSE {
                return Err("TOO_MANY_RESULTS");
            }
            servers.push(
                json!({"id": self.id("server", &target.id), "name": name, "actions": actions}),
            );
        }
        Ok(json!({"servers":servers}))
    }

    fn grant(&self, state: &LegacyConfigState, call: &Call) -> Result<Grant, &'static str> {
        let server_id = match call {
            Call::ListServers => return Err("INVALID_ARGUMENTS"),
            Call::CheckServer { server_id, .. } | Call::RunAction { server_id, .. } => server_id,
        };
        let mut matches = state
            .connections
            .iter()
            .filter(|c| self.id("server", &c.id) == *server_id);
        let target = matches
            .next()
            .filter(|c| allowed(c))
            .ok_or("NOT_AVAILABLE")?;
        if matches.next().is_some() {
            return Err("NOT_AVAILABLE");
        }
        let action = if let Call::RunAction { action_id, .. } = call {
            let mut matches = state
                .commands
                .commands
                .iter()
                .filter(|a| self.id("action", &a.id) == *action_id);
            let command = matches
                .next()
                .filter(|c| action_allowed(c))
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
            target: identity(target.clone()),
            hops: hops.into_iter().map(identity).collect(),
            action,
        })
    }

    fn recheck(&self, call: &Call, grant: &Grant) -> Result<LegacyConfigState, &'static str> {
        let state = self.snapshot()?;
        if self.grant(&state, call)? != *grant {
            return Err("AUTHORIZATION_CHANGED");
        }
        Ok(state)
    }

    async fn invoke(
        &self,
        call: &Call,
        server: &mut Option<String>,
    ) -> Result<Value, &'static str> {
        let state = self.snapshot()?;
        if matches!(call, Call::ListServers) {
            return self.list(&state);
        }
        let grant = self.grant(&state, call)?;
        let target = &grant.target;
        *server = Some(label(&target.name, &state.connections, "Server").to_owned());
        drop(state);
        let _permit;
        let operation = if let Some(command) = &grant.action {
            _permit = self.action.try_acquire().map_err(|_| "BUSY")?;
            let (reply, decision) = oneshot::channel();
            self.events
                .try_send(Event::Confirm(Approval {
                    server: target.name.clone(),
                    endpoint: format!("{}@{}:{}", target.username, target.host, target.port),
                    production: target.marks.production,
                    command: command.command.clone(),
                    reply,
                }))
                .map_err(|_| "APPROVAL_UNAVAILABLE")?;
            match tokio::time::timeout(Duration::from_secs(45), decision).await {
                Ok(Ok(result)) => result?,
                Ok(Err(_)) => return Err("APPROVAL_UNAVAILABLE"),
                Err(_) => return Err("APPROVAL_EXPIRED"),
            }
            Operation::Action {
                command: command.command.clone(),
            }
        } else if let Call::CheckServer { service, .. } = call {
            if service.as_deref().is_some_and(|s| !ssh::valid_service(s)) {
                return Err("INVALID_SERVICE");
            }
            Operation::Check {
                service: service.clone(),
            }
        } else {
            return Err("INVALID_ARGUMENTS");
        };

        // Never trust a profile supplied by the bridge. Bind credentials to the
        // exact snapshot checked after approval, then recheck before SSH exec.
        let state = self.recheck(call, &grant)?;
        let route = self
            .config
            .saved_route_from_snapshot(target, false, state)
            .map_err(|_| "ROUTE_UNAVAILABLE")?;
        let known_hosts = self.config.config_dir().join("known_hosts");
        let result = ssh::execute(route, &known_hosts, operation, || {
            self.recheck(call, &grant).is_ok()
        })
        .await?;
        if let Err(error) = self.recheck(call, &grant) {
            // Once dispatch has happened, do not imply that execution was prevented.
            return Err(if grant.action.is_some() {
                "ACTION_RESULT_UNKNOWN"
            } else {
                error
            });
        }
        Ok(result)
    }
}
