//! Connection list gestures are one transaction, including multi-group undo.
//! Patch only the requested JSON fields. The UI has redacted credentials and
//! must never serialize its own snapshots back over the saved profiles.

use super::*;
use kun_proto::{ConnectionMarks, McpPolicy};
use serde::Deserialize;
use std::collections::BTreeSet;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConnectionChange {
    /// Each entry is (profile ID, expected group, destination group).
    Move(Vec<(String, String, String)>),
    Reorder {
        ids: Vec<String>,
        anchor: String,
        after: bool,
    },
    ReorderGroup {
        group: String,
        anchor: String,
        after: bool,
    },
    Marks(Vec<(String, ConnectionMarks)>),
    Jump(Vec<String>, JumpHostMode, String),
    Login(Vec<String>, String),
    Reconnect(Vec<String>, Option<bool>),
    /// Grant using the global policy, or revoke and forget any override.
    Mcp(Vec<String>, bool),
    /// Grant access with an explicit policy, including for an existing grant.
    McpPolicy(Vec<String>, McpPolicy),
}

fn stale() -> CoreError {
    CoreError::Validation("连接或分组配置已变化，请刷新后重试。".into())
}

fn patch_mcp(fields: &mut Map<String, Value>, allowed: bool, policy: Option<McpPolicy>) {
    fields.insert("mcpAllowed".into(), Value::Bool(allowed));
    if let Some(policy) = policy {
        fields.insert("mcpPolicy".into(), serde_json::json!(policy));
    } else {
        fields.remove("mcpPolicy");
    }
}

impl ConfigStore {
    /// Settings applies to every saved SSH connection, independently of the
    /// invoking window's last refresh. Resolve the targets under the write lock.
    pub fn set_all_mcp_connections(&self, allowed: bool) -> Result<(), CoreError> {
        let _lock = lock_config()?;
        let mut state = self.read_raw_state_or_default()?;
        if state
            .get("settings")
            .is_some_and(|s| s["mcpAllowAllSsh"] == true)
        {
            return Err(stale());
        }
        let connections = parse_raw_connections(&state)?;
        let rows = raw_connections(&mut state)?;
        let mut changed = false;
        let mut ids = HashSet::new();
        for (row, conn) in rows.iter_mut().zip(&connections) {
            if allowed {
                if !crate::mcp::eligible(conn) {
                    continue;
                }
                if !ids.insert(&conn.id) {
                    return Err(stale());
                }
            }
            // Granting all leaves existing overrides intact. Revocation also
            // clears obsolete grants and policies on invalid legacy rows.
            if conn.mcp_allowed != allowed || (!allowed && conn.mcp_policy.is_some()) {
                patch_mcp(row.as_object_mut().ok_or_else(stale)?, allowed, None);
                changed = true;
            }
        }
        if changed {
            self.write_raw_state(&state)?;
        }
        Ok(())
    }

    pub fn apply_connection_change(&self, change: &ConnectionChange) -> Result<(), CoreError> {
        self.change_connections(change, None)
    }

    /// `expected` is the redacted snapshot used to present a confirmation.
    /// Recheck the affected settings under the same lock as the write.
    pub fn apply_connection_change_checked(
        &self,
        change: &ConnectionChange,
        expected: &LegacyConfigState,
    ) -> Result<(), CoreError> {
        self.change_connections(change, Some(expected))
    }

    fn change_connections(
        &self,
        change: &ConnectionChange,
        expected: Option<&LegacyConfigState>,
    ) -> Result<(), CoreError> {
        let _lock = lock_config()?;
        let mut json = Value::Object(self.read_raw_state_or_default()?);
        let mut disk = LegacyConfigState::deserialize(&json)
            .map_err(|err| CoreError::Internal(format!("读取连接配置失败: {err}")))?;
        if let Some(expected) = expected {
            change.check_snapshot(&mut disk, expected)?;
        }
        let raw = json.as_object_mut().ok_or_else(stale)?;
        change.apply(raw, &disk)?;
        if matches!(
            change,
            ConnectionChange::Jump(..) | ConnectionChange::Move(..)
        ) {
            self.write_route_change(raw).map(|_| ())
        } else {
            self.write_raw_state(raw)
        }
    }

    /// A saved jump host may itself be edited, removed or changed via group
    /// inheritance. Revoke affected grants in the same transaction as the edit.
    /// Called under the config write lock, never for an explicit grant.
    pub(super) fn write_route_change(
        &self,
        raw: &mut Map<String, Value>,
    ) -> Result<HashSet<String>, CoreError> {
        let mut revoked = HashSet::new();
        if raw
            .get("connections")
            .and_then(Value::as_array)
            .is_some_and(|rows| {
                rows.iter()
                    .any(|row| row["mcpAllowed"] == true || row.get("aiToolPolicy").is_some())
            })
        {
            let old = self.ssh_snapshot()?;
            let updated = parse_raw_connections(raw)?;
            let groups = read_group_jump_hosts(raw);
            let rows = raw_connections(raw)?;
            for (profile, row) in updated.iter().zip(rows) {
                if !profile.mcp_allowed && row.get("aiToolPolicy").is_none() {
                    continue;
                }
                let unchanged = old
                    .connections
                    .iter()
                    .find(|c| c.id == profile.id)
                    .is_some_and(|prior| {
                        if (profile.mcp_allowed && !prior.mcp_allowed)
                            || !same_login(prior, profile)
                        {
                            return false;
                        }
                        let before =
                            resolve_jump_chain(prior, &old.connections, &old.group_jump_hosts);
                        let after = resolve_jump_chain(profile, &updated, &groups);
                        matches!((before, after), (Ok(a), Ok(b)) if a.hops.len() == b.hops.len()
                            && a.hops.iter().zip(&b.hops).all(|(a, b)| same_login(a, b)))
                    });
                if !unchanged {
                    let fields = row.as_object_mut().ok_or_else(stale)?;
                    fields.remove("aiToolPolicy");
                    if profile.mcp_allowed {
                        patch_mcp(fields, false, None);
                        revoked.insert(profile.id.clone());
                    }
                }
            }
        }
        self.write_raw_state(raw)?;
        Ok(revoked)
    }
}

fn same_login(a: &Connection, b: &Connection) -> bool {
    a.id == b.id
        && a.host == b.host
        && a.port == b.port
        && a.username == b.username
        && a.protocol == b.protocol
        && a.auth_type == b.auth_type
        && a.private_key_path == b.private_key_path
        && a.private_key_name == b.private_key_name
}

impl ConnectionChange {
    fn check_snapshot(
        &self,
        disk: &mut LegacyConfigState,
        expected: &LegacyConfigState,
    ) -> Result<(), CoreError> {
        // A "follow global" confirmation describes the policy at preview time.
        if matches!(self, Self::Mcp(_, true))
            && disk.settings.mcp_policy != expected.settings.mcp_policy
        {
            return Err(stale());
        }
        // A live session can update its last-connected time while a prompt is open.
        for (saved, old) in disk.connections.iter_mut().zip(&expected.connections) {
            saved.password.clear();
            saved.passphrase.clear();
            saved.last_connected.clone_from(&old.last_connected);
            saved.status.clone_from(&old.status);
        }
        if disk.connections != expected.connections
            || disk.connection_groups != expected.connection_groups
            || disk.group_jump_hosts != expected.group_jump_hosts
            || (matches!(self, Self::Move(_)) && disk.port_forwards != expected.port_forwards)
        {
            return Err(stale());
        }
        if let Self::Login(_, id) = self {
            let id = id.trim();
            super::migrate_state_commands(disk);
            redact_command_secrets(&mut disk.commands);
            if disk.commands.commands.iter().find(|c| c.id == id)
                != expected.commands.commands.iter().find(|c| c.id == id)
            {
                return Err(stale());
            }
        }
        Ok(())
    }

    fn apply(
        &self,
        raw: &mut Map<String, Value>,
        disk: &LegacyConfigState,
    ) -> Result<(), CoreError> {
        if let Self::ReorderGroup {
            group,
            anchor,
            after,
        } = self
        {
            let mut groups = named_groups(disk);
            let from = groups.iter().position(|g| g == group).ok_or_else(stale)?;
            let moved = groups.remove(from);
            let to = groups.iter().position(|g| g == anchor).ok_or_else(stale)?;
            groups.insert(to + usize::from(*after), moved);
            write_connection_groups(raw, &groups);
            return Ok(());
        }

        let mut index = HashMap::new();
        for (i, conn) in disk.connections.iter().enumerate() {
            if !conn.id.trim().is_empty() && index.insert(conn.id.as_str(), i).is_some() {
                return Err(stale());
            }
        }
        let mut touched = HashSet::new();
        let mut locate = |id: &str| {
            let i = *index.get(id).ok_or_else(stale)?;
            if !touched.insert(i) {
                return Err(stale());
            }
            if matches!(
                self,
                Self::Jump(..)
                    | Self::Login(..)
                    | Self::Reconnect(..)
                    | Self::Mcp(..)
                    | Self::McpPolicy(..)
            ) && !is_ssh_capable(&disk.connections[i])
            {
                return Err(CoreError::Validation("此设置仅适用于 SSH 连接。".into()));
            }
            Ok(i)
        };
        let rows = raw_connections(raw)?;
        match self {
            Self::ReorderGroup { .. } => unreachable!(),
            Self::Reorder { ids, anchor, after } => {
                let to = locate(anchor)?;
                let selected = ids
                    .iter()
                    .map(|id| locate(id))
                    .collect::<Result<HashSet<_>, _>>()?;
                reorder(rows, &disk.connections, &selected, to, *after)?;
            }
            Self::Move(moves) => {
                let groups = named_groups(disk);
                for (id, from, to) in moves {
                    let i = locate(id)?;
                    let to = to.trim();
                    if disk.connections[i].group.trim() != from.trim()
                        || (!to.is_empty() && !groups.iter().any(|g| g == to))
                    {
                        return Err(stale());
                    }
                    rows[i]["group"] = Value::String(to.into());
                }
                // Keep legacy implicit groups when their last member moves
                // away, so returning a connection (including Undo) is possible.
                let retained: HashSet<_> = disk
                    .connection_groups
                    .iter()
                    .map(|g| g.trim())
                    .chain(
                        rows.iter()
                            .filter_map(|r| r["group"].as_str().map(str::trim)),
                    )
                    .collect();
                if moves
                    .iter()
                    .map(|(_, from, _)| from.trim())
                    .any(|group| !group.is_empty() && !retained.contains(group))
                {
                    write_connection_groups(raw, &groups);
                }
            }
            Self::Marks(changes) => {
                for (id, marks) in changes {
                    rows[locate(id)?]
                        .as_object_mut()
                        .ok_or_else(stale)?
                        .extend(encode_object(marks)?);
                }
            }
            Self::Jump(ids, mode, host) => {
                if *mode == JumpHostMode::Custom && host.trim().is_empty() {
                    return Err(CoreError::Validation(
                        "指定跳板机模式下请选择跳板主机".into(),
                    ));
                }
                for id in ids {
                    let fields = rows[locate(id)?].as_object_mut().ok_or_else(stale)?;
                    fields.remove("jumpHostId");
                    fields.remove("jumpMode");
                    if !mode.is_inherit() {
                        fields.insert("jumpMode".into(), serde_json::json!(mode));
                    }
                    if *mode == JumpHostMode::Custom {
                        fields.insert("jumpHostId".into(), Value::String(host.trim().into()));
                    }
                }
            }
            Self::Login(ids, id) => {
                let id = id.trim();
                if !id.is_empty() && !disk.commands.commands.iter().any(|c| c.id == id) {
                    return Err(CoreError::Validation("找不到指定的快捷命令".into()));
                }
                for row in ids {
                    let fields = rows[locate(row)?].as_object_mut().ok_or_else(stale)?;
                    if id.is_empty() {
                        fields.remove("loginCommandId");
                    } else {
                        fields.insert("loginCommandId".into(), Value::String(id.into()));
                    }
                }
            }
            Self::Mcp(ids, _) | Self::McpPolicy(ids, _) => {
                // The all-SSH overlay preserves each manual choice, even if it
                // was enabled after the user opened the access menu.
                if disk.settings.mcp_allow_all_ssh {
                    return Err(stale());
                }
                let allowed = !matches!(self, Self::Mcp(_, false));
                let policy = match self {
                    Self::McpPolicy(_, policy) => Some(*policy),
                    _ => None,
                };
                for id in ids {
                    let i = locate(id)?;
                    if allowed && !crate::mcp::eligible(&disk.connections[i]) {
                        return Err(CoreError::Validation("此设置仅适用于 SSH 连接。".into()));
                    }
                    patch_mcp(rows[i].as_object_mut().ok_or_else(stale)?, allowed, policy);
                }
            }
            Self::Reconnect(ids, value) => {
                for id in ids {
                    let fields = rows[locate(id)?].as_object_mut().ok_or_else(stale)?;
                    if let Some(enabled) = value {
                        fields.insert("autoReconnect".into(), Value::Bool(*enabled));
                    } else {
                        fields.remove("autoReconnect");
                    }
                }
            }
        }
        if touched.is_empty() {
            return Err(stale());
        }
        if matches!(self, Self::Move(..) | Self::Jump(..)) {
            let edited = parse_raw_connections(raw)?;
            if let Some(err) = route_error(disk, &edited, &touched) {
                return Err(CoreError::Validation(err.to_user_message()));
            }
        }
        Ok(())
    }
}

// Check the final graph, including other hosts depending on moved bastions.
// Do not let an unrelated legacy misconfiguration block a valid move.
fn route_error(
    disk: &LegacyConfigState,
    edited: &[Connection],
    touched: &HashSet<usize>,
) -> Option<JumpChainError> {
    let old = &disk.connections;
    let jumps = &disk.group_jump_hosts;
    for (i, profile) in edited.iter().enumerate() {
        let Err(err) = resolve_jump_chain(profile, edited, jumps) else {
            continue;
        };
        if touched.contains(&i)
            || resolve_jump_chain(&old[i], old, jumps).err().as_ref() != Some(&err)
        {
            return Some(err);
        }
    }
    None
}

/// Match the sidebar: explicit groups first, then legacy implicit groups.
fn named_groups(disk: &LegacyConfigState) -> Vec<String> {
    let implicit = disk
        .connections
        .iter()
        .map(|c| &c.group)
        .chain(disk.group_jump_hosts.keys())
        .chain(
            disk.port_forwards
                .iter()
                .filter(|r| r.is_shared())
                .map(|r| &r.group),
        )
        .map(|s| s.trim())
        .collect::<BTreeSet<_>>();
    let mut seen = HashSet::new();
    disk.connection_groups
        .iter()
        .map(|g| g.trim())
        .chain(implicit)
        .filter(|g| !g.is_empty() && seen.insert(*g))
        .map(str::to_owned)
        .collect()
}

/// Only permute the slots for this group and pin section. Other groups may
/// be interleaved in legacy files. Never move them as a side effect.
fn reorder(
    rows: &mut [Value],
    profiles: &[Connection],
    selected: &HashSet<usize>,
    anchor: usize,
    after: bool,
) -> Result<(), CoreError> {
    let target = &profiles[anchor];
    let same_section = |i: usize| {
        profiles[i].group.trim() == target.group.trim()
            && profiles[i].marks.pinned == target.marks.pinned
    };
    if selected.is_empty() || selected.iter().any(|&i| !same_section(i)) {
        return Err(CoreError::Validation(
            "请在同一分组和置顶区域内排序。".into(),
        ));
    }
    let slots: Vec<_> = (0..profiles.len()).filter(|&i| same_section(i)).collect();
    let mut moved = Vec::new();
    let mut other = Vec::new();
    let mut insert = 0;
    for &i in &slots {
        if i == anchor {
            insert = other.len() + usize::from(after);
        }
        if selected.contains(&i) {
            moved.push(rows[i].take());
        } else {
            other.push(rows[i].take());
        }
    }
    other.splice(insert..insert, moved);
    for (slot, row) in slots.into_iter().zip(other) {
        rows[slot] = row;
    }
    Ok(())
}

#[cfg(test)]
mod tests;
