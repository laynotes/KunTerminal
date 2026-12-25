//! Reusable SSH connections. Removing an ID invalidates all outstanding
//! references, including requests waiting on a prompt or a terminal lock.
use super::{ApprovalKind, Broker, Call, CallContext, Grant, disconnect_ssh, ssh};
use crate::config::SavedSshRoute;
use crate::ssh::AuthenticatedSsh;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use tokio::sync::{Mutex as AsyncMutex, OwnedSemaphorePermit, Semaphore};
use uuid::Uuid;

pub(super) const MAX_LIVE: usize = 16;
pub(super) const IDLE: Duration = Duration::from_secs(15 * 60);
type Result<T> = std::result::Result<T, &'static str>;

struct Terminal {
    route: SavedSshRoute,
    channel: ssh::TerminalChannel,
    extra_secrets: Vec<String>,
}

pub(super) struct Connection {
    pub(super) ssh: Arc<AuthenticatedSsh>,
    server_id: String,
    server_name: String,
    grant: Grant,
    owner_session_id: Option<String>,
    terminal: Option<AsyncMutex<Terminal>>,
    valid: AtomicBool,
    _slot: OwnedSemaphorePermit,
}

impl Connection {
    pub(super) fn active(&self) -> bool {
        self.valid.load(Ordering::Acquire) && !self.ssh.handle.is_closed()
    }

    fn invalidate(&self) {
        self.valid.store(false, Ordering::Release);
        disconnect_ssh(self.ssh.clone(), "MCP connection closed");
    }
}

struct Entry {
    handle: Arc<Connection>,
    last_used: Instant,
}

pub(super) struct Registry {
    entries: Mutex<HashMap<String, Entry>>,
    slots: Arc<Semaphore>,
    idle: Duration,
}

impl Registry {
    pub(super) fn new(limit: usize, idle: Duration) -> Self {
        Self {
            entries: Mutex::new(HashMap::new()),
            slots: Arc::new(Semaphore::new(limit)),
            idle,
        }
    }

    pub(super) fn at_capacity(&self) -> bool {
        self.slots.available_permits() == 0
    }

    fn acquire(&self, id: &str, terminal: bool) -> Result<Arc<Connection>> {
        let missing = if terminal {
            "TERMINAL_NOT_FOUND"
        } else {
            "SESSION_NOT_FOUND"
        };
        let mut entries = self.entries.lock().map_err(|_| "INTERNAL_ERROR")?;
        let entry = entries
            .get_mut(id)
            .filter(|entry| entry.handle.terminal.is_some() == terminal)
            .ok_or(missing)?;
        if entry.last_used.elapsed() >= self.idle || !entry.handle.active() {
            entry.handle.invalidate();
            entries.remove(id);
            return Err(missing);
        }
        entry.last_used = Instant::now();
        Ok(entry.handle.clone())
    }

    pub(super) fn session(
        &self,
        id: &str,
        server_id: &str,
        grant: &Grant,
    ) -> Result<Arc<Connection>> {
        let handle = self.acquire(id, false)?;
        if handle.server_id != server_id {
            return Err("NOT_AVAILABLE");
        }
        if handle.grant.target != grant.target
            || handle.grant.hops != grant.hops
            || handle.grant.policy != grant.policy
        {
            self.close(id, false)?;
            return Err("AUTHORIZATION_CHANGED");
        }
        Ok(handle)
    }

    pub(super) fn close(&self, id: &str, terminal: bool) -> Result<Option<String>> {
        let mut entries = self.entries.lock().map_err(|_| "INTERNAL_ERROR")?;
        if entries
            .get(id)
            .is_some_and(|entry| entry.handle.terminal.is_some() == terminal)
            && let Some(entry) = entries.remove(id)
        {
            entry.handle.invalidate();
            return Ok(Some(entry.handle.server_name.clone()));
        }
        Ok(None)
    }

    pub(super) fn count(&self) -> usize {
        self.entries.lock().map(|e| e.len()).unwrap_or(0)
    }

    #[cfg(test)]
    pub(super) fn len(&self) -> usize {
        self.entries.lock().unwrap().len()
    }
}

impl Broker {
    /// Called after access changes and periodically, even when the client has
    /// disappeared. One snapshot per sweep, and no disk access when idle.
    /// Returns `true` if any live session was evicted.
    pub(super) fn sweep(&self) -> bool {
        let Ok(mut entries) = self.live.entries.lock() else {
            return false;
        };
        if entries.is_empty() {
            return false;
        }
        let before = entries.len();
        let snapshot = self.snapshot().ok();
        entries.retain(|_, entry| {
            let handle = &entry.handle;
            let keep = handle.active()
                && entry.last_used.elapsed() < self.live.idle
                && snapshot
                    .as_ref()
                    .is_some_and(|state| Self::verify(state, &handle.grant).is_ok());
            if !keep {
                handle.invalidate();
            }
            keep
        });
        entries.len() < before
    }

    pub(super) fn has_live_sessions_for_client(&self, session_id: &str) -> bool {
        let Ok(entries) = self.live.entries.lock() else {
            return false;
        };
        entries.values().any(|entry| {
            entry.handle.owner_session_id.as_deref() == Some(session_id) && entry.handle.active()
        })
    }

    pub(super) fn close_sessions_for_client(&self, session_id: &str) -> usize {
        let Ok(mut entries) = self.live.entries.lock() else {
            return 0;
        };
        let before = entries.len();
        entries.retain(|_, entry| {
            let owned = entry.handle.owner_session_id.as_deref() == Some(session_id);
            if owned {
                entry.handle.invalidate();
            }
            !owned
        });
        before.saturating_sub(entries.len())
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) async fn open_live(
        &self,
        server_id: &str,
        server_name: String,
        grant: Grant,
        route: SavedSshRoute,
        terminal: bool,
        switch_user: Option<(crate::switch_user::SwitchPlan, Option<String>)>,
        owner_session_id: Option<String>,
    ) -> Result<Value> {
        // Reserve before dialing so parallel opens cannot overrun the limit.
        let slot = self
            .live
            .slots
            .clone()
            .try_acquire_owned()
            .map_err(|_| "SESSION_LIMIT")?;
        let known_hosts = self.config.config_dir().join("known_hosts");
        let ssh = Arc::new(
            tokio::time::timeout(Duration::from_secs(30), ssh::connect(&route, &known_hosts))
                .await
                .map_err(|_| "TIMEOUT")??,
        );
        let mut current_user = None;
        let channel = if terminal {
            match tokio::time::timeout(Duration::from_secs(30), ssh::TerminalChannel::open(&ssh))
                .await
            {
                Ok(Ok(mut channel)) => {
                    let mut extra_secrets = Vec::new();
                    if let Some((plan, password)) = switch_user {
                        let authorized = || self.recheck(&grant).is_ok();
                        if let Err(code) = channel
                            .switch_user(&plan, password.as_deref(), authorized)
                            .await
                        {
                            channel.close().await;
                            disconnect_ssh(ssh, "terminal switch user failed");
                            return Err(code);
                        }
                        if let Some(password) = password {
                            extra_secrets.push(password);
                        }
                        current_user = Some(plan.target);
                    }
                    Some(AsyncMutex::new(Terminal {
                        route,
                        channel,
                        extra_secrets,
                    }))
                }
                Ok(Err(code)) => {
                    disconnect_ssh(ssh, "terminal setup failed");
                    return Err(code);
                }
                Err(_) => {
                    disconnect_ssh(ssh, "terminal setup timed out");
                    return Err("TIMEOUT");
                }
            }
        } else {
            None
        };
        let id = Uuid::new_v4().to_string();
        let mut entries = self.live.entries.lock().map_err(|_| "INTERNAL_ERROR")?;
        if self.recheck(&grant).is_err() {
            disconnect_ssh(ssh, "access revoked");
            return Err("NOT_AVAILABLE");
        }
        let handle = Arc::new(Connection {
            ssh,
            server_id: server_id.to_owned(),
            server_name,
            grant,
            owner_session_id,
            terminal: channel,
            valid: AtomicBool::new(true),
            _slot: slot,
        });
        entries.insert(
            id.clone(),
            Entry {
                handle,
                last_used: Instant::now(),
            },
        );
        Ok(if terminal {
            let mut value = json!({"success":true,"terminalId":id});
            if let Some(user) = current_user {
                value["currentUser"] = json!(user);
            }
            value
        } else {
            json!({"success":true,"sessionId":id})
        })
    }

    pub(super) async fn run_action_in_terminal(
        &self,
        terminal_id: &str,
        server_id: &str,
        grant: Grant,
        switch_info: Option<(String, String)>,
        ctx: &mut CallContext,
    ) -> Result<Value> {
        let handle = self.live.acquire(terminal_id, true)?;
        if handle.server_id != server_id {
            return Err("NOT_AVAILABLE");
        }
        if handle.grant.target != grant.target
            || handle.grant.hops != grant.hops
            || handle.grant.policy != grant.policy
        {
            self.live.close(terminal_id, true)?;
            return Err("AUTHORIZATION_CHANGED");
        }
        let authorized = || handle.active() && self.recheck(&grant).is_ok();
        if !authorized() {
            self.live.close(terminal_id, true)?;
            return Err("NOT_AVAILABLE");
        }
        let action = grant.action.as_ref().ok_or("NOT_AVAILABLE")?;
        let approval = if let Some((action_name, target_user)) = switch_info {
            ApprovalKind::SwitchUser {
                action_name,
                target_user,
            }
        } else {
            ApprovalKind::Action {
                command: action.command.clone(),
                switch_user: None,
                in_terminal: true,
            }
        };
        self.approve(&grant, approval, ctx).await?;
        let mut guard = handle
            .terminal
            .as_ref()
            .ok_or("TERMINAL_NOT_FOUND")?
            .lock()
            .await;
        if !authorized() {
            return Err("AUTHORIZATION_CHANGED");
        }
        if let Some(plan) = crate::switch_user::resolve_switch(action) {
            let resolved = self
                .config
                .decrypt_command_secrets(action)
                .map_err(|_| "SWITCH_USER_FAILED")?;
            let password = crate::switch_user::switch_password(&resolved)?;
            if let Err(code) = guard
                .channel
                .switch_user(&plan, password.as_deref(), authorized)
                .await
            {
                if !handle.active() || code == "TERMINAL_CLOSED" {
                    self.live.close(terminal_id, true)?;
                }
                return Err(code);
            }
            if let Some(password) = password
                && !guard.extra_secrets.contains(&password)
            {
                guard.extra_secrets.push(password);
            }
            return Ok(json!({"success":true,"switchedUser":plan.target}));
        }
        let line = format!("{}\n", action.command);
        tokio::time::timeout(Duration::from_secs(10), guard.channel.send(&line))
            .await
            .map_err(|_| "ACTION_RESULT_UNKNOWN")??;
        let (bytes, closed) = guard
            .channel
            .collect(
                Duration::from_millis(1500),
                Duration::from_millis(300),
                16 * 1024,
            )
            .await;
        let secrets: Vec<&str> = guard.extra_secrets.iter().map(String::as_str).collect();
        let preview = ssh::Preview::from_bytes_with_secrets(&bytes, &guard.route, &secrets);
        if !authorized() {
            self.live.close(terminal_id, true)?;
            return Err("ACTION_RESULT_UNKNOWN");
        }
        if closed {
            self.live.close(terminal_id, true)?;
        }
        Ok(
            json!({"success":true,"output":preview.text,"truncated":preview.truncated,"closed":closed}),
        )
    }

    pub(super) async fn terminal_call(
        &self,
        call: &Call,
        terminal_id: &str,
        ctx: &mut CallContext,
        server: &mut Option<String>,
        detail: &mut Option<String>,
    ) -> Result<Value> {
        let handle = self.live.acquire(terminal_id, true)?;
        *server = Some(handle.server_name.clone());
        let authorized = || handle.active() && self.recheck(&handle.grant).is_ok();
        if !authorized() {
            self.live.close(terminal_id, true)?;
            return Err("NOT_AVAILABLE");
        }
        let input = match call {
            Call::SendTerminalInput { input, .. } => {
                if input.is_empty() || input.len() > 4096 || input.contains('\0') {
                    return Err("INVALID_ARGUMENTS");
                }
                self.approve(
                    &handle.grant,
                    ApprovalKind::TerminalInput {
                        input: input.clone(),
                    },
                    ctx,
                )
                .await?;
                Some(input)
            }
            Call::ReadTerminalOutput { .. } => None,
            _ => return Err("INVALID_ARGUMENTS"),
        };
        let mut guard = handle
            .terminal
            .as_ref()
            .ok_or("TERMINAL_NOT_FOUND")?
            .lock()
            .await;
        if !authorized() {
            return Err("AUTHORIZATION_CHANGED");
        }
        if let Some(input) = input {
            *detail = Some(super::summarize(input));
            tokio::time::timeout(Duration::from_secs(10), guard.channel.send(input))
                .await
                .map_err(|_| "ACTION_RESULT_UNKNOWN")??;
        }
        let idle = Duration::from_millis(300);
        let wait = if input.is_some() {
            Duration::from_millis(1500)
        } else {
            idle
        };
        let (bytes, closed) = guard.channel.collect(wait, idle, 16 * 1024).await;
        let secrets: Vec<&str> = guard.extra_secrets.iter().map(String::as_str).collect();
        let preview = ssh::Preview::from_bytes_with_secrets(&bytes, &guard.route, &secrets);
        if !authorized() {
            self.live.close(terminal_id, true)?;
            return Err(if input.is_some() {
                "ACTION_RESULT_UNKNOWN"
            } else {
                "NOT_AVAILABLE"
            });
        }
        if closed {
            self.live.close(terminal_id, true)?;
        }
        Ok(
            json!({"success":true, "output":preview.text,"truncated":preview.truncated,"closed":closed}),
        )
    }
}
