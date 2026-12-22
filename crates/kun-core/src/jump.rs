use std::collections::{BTreeMap, HashSet};

use kun_proto::{Connection, JumpHostMode};

pub const MAX_JUMP_DEPTH: usize = 8;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JumpChainError {
    Cycle(Vec<String>),
    MissingHost(String),
    InvalidProtocol(String),
    TooDeep(usize),
}

impl JumpChainError {
    pub fn to_user_message(&self) -> String {
        match self {
            Self::Cycle(nodes) => {
                if nodes.is_empty() {
                    "跳板机配置存在循环引用，请检查分组或连接跳板设置。".to_string()
                } else {
                    format!("跳板机配置存在循环引用：{}", nodes.join(" → "))
                }
            }
            Self::MissingHost(id) => {
                if id.is_empty() {
                    "指定的跳板机连接不存在，请重新选择。".to_string()
                } else {
                    format!("找不到指定的跳板机连接（{id}），可能已被删除。")
                }
            }
            Self::InvalidProtocol(name) => {
                if name.is_empty() {
                    "跳板机必须是 SSH 协议连接，不支持 FTP。".to_string()
                } else {
                    format!("跳板机「{name}」不是 SSH 连接，不支持作为跳板转发。")
                }
            }
            Self::TooDeep(limit) => {
                format!("跳板机级数超过上限（最多支持 {limit} 级跳板）。")
            }
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ResolvedJumpChain {
    /// Ordered outermost-first: index `0` is dialed directly over TCP,
    /// and the last element dials the final target host.
    pub hops: Vec<Connection>,
    pub inherited_from_group: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BastionDependents {
    pub groups: Vec<String>,
    pub direct_custom_names: Vec<String>,
    pub affected_connection_names: Vec<String>,
}

impl BastionDependents {
    pub fn is_empty(&self) -> bool {
        self.groups.is_empty()
            && self.direct_custom_names.is_empty()
            && self.affected_connection_names.is_empty()
    }

    pub fn target_count(&self) -> usize {
        if !self.affected_connection_names.is_empty() {
            self.affected_connection_names.len()
        } else {
            self.groups.len()
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JumpConnectStage {
    pub step: usize,
    pub total: usize,
    pub node_name: String,
    pub endpoint: String,
    pub is_target: bool,
}

pub fn is_ssh_capable(conn: &Connection) -> bool {
    let proto = conn.protocol.trim();
    !(proto.eq_ignore_ascii_case("ftp") || (proto.is_empty() && conn.port == 21))
}

fn display_name(conn: &Connection) -> String {
    let name = conn.name.trim();
    if !name.is_empty() {
        name.to_owned()
    } else if !conn.host.trim().is_empty() {
        conn.host.trim().to_owned()
    } else {
        conn.id.clone()
    }
}

pub fn direct_jump_host_id<'a>(
    conn: &'a Connection,
    group_jump_hosts: &'a BTreeMap<String, String>,
) -> Option<&'a str> {
    if !is_ssh_capable(conn) {
        return None;
    }
    match conn.jump_mode {
        JumpHostMode::Direct => None,
        JumpHostMode::Custom => {
            let trimmed = conn.jump_host_id.trim();
            (!trimmed.is_empty()).then_some(trimmed)
        }
        JumpHostMode::Inherit => {
            let group = conn.group.trim();
            if group.is_empty() {
                return None;
            }
            let id = group_jump_hosts
                .get(group)
                .map(String::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())?;
            let conn_id = conn.id.trim();
            if !conn_id.is_empty() && id == conn_id {
                // Self-skip: a bastion stored inside its own group dials directly when opened itself.
                return None;
            }
            Some(id)
        }
    }
}

pub fn resolve_jump_chain(
    target: &Connection,
    all_connections: &[Connection],
    group_jump_hosts: &BTreeMap<String, String>,
) -> Result<ResolvedJumpChain, JumpChainError> {
    if !is_ssh_capable(target) {
        return Ok(ResolvedJumpChain::default());
    }
    let inherited_from_group = target.jump_mode == JumpHostMode::Inherit
        && direct_jump_host_id(target, group_jump_hosts).is_some();

    let mut visited = HashSet::new();
    let target_id = target.id.trim();
    if !target_id.is_empty() {
        visited.insert(target_id.to_owned());
    }

    let mut trail_labels = vec![display_name(target)];
    let mut hops = Vec::new();
    let mut current: &Connection = target;

    while let Some(next_id) = direct_jump_host_id(current, group_jump_hosts) {
        if hops.len() >= MAX_JUMP_DEPTH {
            return Err(JumpChainError::TooDeep(MAX_JUMP_DEPTH));
        }
        if visited.contains(next_id) {
            let dup_label = all_connections
                .iter()
                .find(|c| c.id.trim() == next_id)
                .map(display_name)
                .unwrap_or_else(|| next_id.to_owned());
            trail_labels.push(dup_label);
            trail_labels.reverse();
            return Err(JumpChainError::Cycle(trail_labels));
        }
        let Some(jump_conn) = all_connections.iter().find(|c| c.id.trim() == next_id) else {
            return Err(JumpChainError::MissingHost(next_id.to_owned()));
        };
        if !is_ssh_capable(jump_conn) {
            return Err(JumpChainError::InvalidProtocol(display_name(jump_conn)));
        }
        visited.insert(next_id.to_owned());
        trail_labels.push(display_name(jump_conn));
        hops.push(jump_conn.clone());
        current = jump_conn;
    }

    hops.reverse();
    Ok(ResolvedJumpChain {
        hops,
        inherited_from_group,
    })
}

pub fn would_create_cycle_for_connection(
    target: &Connection,
    candidate_jump_id: &str,
    all_connections: &[Connection],
    group_jump_hosts: &BTreeMap<String, String>,
) -> bool {
    let candidate = candidate_jump_id.trim();
    if candidate.is_empty() {
        return false;
    }
    let target_id = target.id.trim();
    if !target_id.is_empty() && candidate == target_id {
        return true;
    }

    let mut sim_target = target.clone();
    sim_target.jump_mode = JumpHostMode::Custom;
    sim_target.jump_host_id = candidate.to_owned();

    let mut sim_all = all_connections.to_vec();
    if !target_id.is_empty() {
        if let Some(slot) = sim_all.iter_mut().find(|c| c.id.trim() == target_id) {
            *slot = sim_target.clone();
        } else {
            sim_all.push(sim_target.clone());
        }
    }

    if matches!(
        resolve_jump_chain(&sim_target, &sim_all, group_jump_hosts),
        Err(JumpChainError::Cycle(_) | JumpChainError::TooDeep(_))
    ) {
        return true;
    }

    sim_all.iter().any(|conn| {
        matches!(
            resolve_jump_chain(conn, &sim_all, group_jump_hosts),
            Err(JumpChainError::Cycle(_) | JumpChainError::TooDeep(_))
        )
    })
}

pub fn would_create_cycle_for_group(
    group: &str,
    candidate_jump_id: &str,
    all_connections: &[Connection],
    group_jump_hosts: &BTreeMap<String, String>,
) -> bool {
    let group = group.trim();
    let candidate = candidate_jump_id.trim();
    if group.is_empty() || candidate.is_empty() {
        return false;
    }

    let mut sim_groups = group_jump_hosts.clone();
    sim_groups.insert(group.to_owned(), candidate.to_owned());

    if let Some(jump_conn) = all_connections.iter().find(|c| c.id.trim() == candidate)
        && matches!(
            resolve_jump_chain(jump_conn, all_connections, &sim_groups),
            Err(JumpChainError::Cycle(_) | JumpChainError::TooDeep(_))
        )
    {
        return true;
    }

    all_connections.iter().any(|conn| {
        matches!(
            resolve_jump_chain(conn, all_connections, &sim_groups),
            Err(JumpChainError::Cycle(_) | JumpChainError::TooDeep(_))
        )
    })
}

pub fn bastion_dependents(
    conn_id: &str,
    all_connections: &[Connection],
    group_jump_hosts: &BTreeMap<String, String>,
) -> BastionDependents {
    let id = conn_id.trim();
    if id.is_empty() {
        return BastionDependents::default();
    }

    let groups: Vec<String> = group_jump_hosts
        .iter()
        .filter(|(_, jump_id)| jump_id.trim() == id)
        .map(|(group, _)| group.clone())
        .collect();

    let mut direct_custom_names = Vec::new();
    let mut affected_connection_names = Vec::new();
    for conn in all_connections {
        if conn.id.trim() == id {
            continue;
        }
        let label = display_name(conn);
        if conn.jump_mode == JumpHostMode::Custom && conn.jump_host_id.trim() == id {
            direct_custom_names.push(label.clone());
        }
        if let Ok(chain) = resolve_jump_chain(conn, all_connections, group_jump_hosts)
            && chain.hops.iter().any(|hop| hop.id.trim() == id)
        {
            affected_connection_names.push(label);
        }
    }

    BastionDependents {
        groups,
        direct_custom_names,
        affected_connection_names,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ssh_conn(id: &str, name: &str, group: &str) -> Connection {
        Connection {
            id: id.into(),
            name: name.into(),
            host: format!("10.0.0.{id}"),
            port: 22,
            username: "root".into(),
            protocol: "ssh".into(),
            group: group.into(),
            ..Connection::default()
        }
    }

    #[test]
    fn resolves_direct_inherit_custom_self_skip_and_multihop_chain() {
        let mut b1 = ssh_conn("b1", "Bastion-Outer", "Prod");
        b1.jump_mode = JumpHostMode::Direct;

        // Inherit inside Prod would normally pick b1, unless b1 itself is being resolved (self-skip)
        let mut b1_in_same_group = b1.clone();
        b1_in_same_group.jump_mode = JumpHostMode::Inherit;

        let mut b2 = ssh_conn("b2", "Bastion-Inner", "Relays");
        b2.jump_mode = JumpHostMode::Custom;
        b2.jump_host_id = "b1".into();

        let web_inherit = ssh_conn("web", "Prod-Web", "Prod");
        let mut db_custom = ssh_conn("db", "Core-DB", "Prod");
        db_custom.jump_mode = JumpHostMode::Custom;
        db_custom.jump_host_id = "b2".into();

        let mut edge_direct = ssh_conn("edge", "Edge", "Prod");
        edge_direct.jump_mode = JumpHostMode::Direct;

        let mut groups = BTreeMap::new();
        groups.insert("Prod".into(), "b1".into());

        let all = vec![
            b1_in_same_group.clone(),
            b2.clone(),
            web_inherit.clone(),
            db_custom.clone(),
            edge_direct.clone(),
        ];

        // Self-skip: bastion in its own group skips itself and resolves direct.
        let self_chain = resolve_jump_chain(&b1_in_same_group, &all, &groups).unwrap();
        assert!(self_chain.hops.is_empty());
        assert!(!self_chain.inherited_from_group);

        // Inherit resolves group jump host.
        let web_chain = resolve_jump_chain(&web_inherit, &all, &groups).unwrap();
        assert!(web_chain.inherited_from_group);
        assert_eq!(
            web_chain
                .hops
                .iter()
                .map(|c| c.id.as_str())
                .collect::<Vec<_>>(),
            vec!["b1"]
        );

        // Multi-hop: outermost-first [b1, b2] -> db_custom.
        let db_chain = resolve_jump_chain(&db_custom, &all, &groups).unwrap();
        assert!(!db_chain.inherited_from_group);
        assert_eq!(
            db_chain
                .hops
                .iter()
                .map(|c| c.id.as_str())
                .collect::<Vec<_>>(),
            vec!["b1", "b2"]
        );

        // Direct mode ignores group jump host.
        let direct_chain = resolve_jump_chain(&edge_direct, &all, &groups).unwrap();
        assert!(direct_chain.hops.is_empty());
        assert!(!direct_chain.inherited_from_group);
    }

    #[test]
    fn detects_cycles_for_connections_and_groups() {
        let mut a = ssh_conn("a", "Node-A", "G1");
        a.jump_mode = JumpHostMode::Custom;
        a.jump_host_id = "b".into();

        let b = ssh_conn("b", "Node-B", "G1");
        let c = ssh_conn("c", "Node-C", "G2");
        let all = vec![a.clone(), b.clone(), c.clone()];
        let groups = BTreeMap::new();

        // Direct self cycle and 2-node cycle A -> B -> A
        assert!(would_create_cycle_for_connection(&b, "b", &all, &groups));
        assert!(would_create_cycle_for_connection(&b, "a", &all, &groups));
        assert!(!would_create_cycle_for_connection(&b, "c", &all, &groups));

        // Setting group G1 default jump host to `a` creates `b(G1) -> a -> b`.
        assert!(would_create_cycle_for_group("G1", "a", &all, &groups));
        assert!(!would_create_cycle_for_group("G2", "b", &all, &groups));
    }

    #[test]
    fn reports_missing_ftp_depth_errors_and_dependents() {
        let b1 = ssh_conn("b1", "Pub-Bastion", "Bastions");
        let ftp = Connection {
            id: "ftp1".into(),
            name: "FTP-Store".into(),
            protocol: "ftp".into(),
            port: 21,
            jump_mode: JumpHostMode::Custom,
            jump_host_id: "b1".into(),
            ..Connection::default()
        };
        let mut app = ssh_conn("app", "App", "Prod");
        app.jump_mode = JumpHostMode::Inherit;

        let mut custom_ftp = ssh_conn("bad", "BadTarget", "Prod");
        custom_ftp.jump_mode = JumpHostMode::Custom;
        custom_ftp.jump_host_id = "ftp1".into();

        let mut missing_target = ssh_conn("miss", "MissingTarget", "");
        missing_target.jump_mode = JumpHostMode::Custom;
        missing_target.jump_host_id = "gone".into();

        let mut groups = BTreeMap::new();
        groups.insert("Prod".into(), "b1".into());
        let all = vec![
            b1.clone(),
            ftp.clone(),
            app.clone(),
            custom_ftp.clone(),
            missing_target.clone(),
        ];

        // FTP target itself does not use jump host.
        assert!(
            resolve_jump_chain(&ftp, &all, &groups)
                .unwrap()
                .hops
                .is_empty()
        );
        assert!(matches!(
            resolve_jump_chain(&custom_ftp, &all, &groups),
            Err(JumpChainError::InvalidProtocol(_))
        ));
        assert!(matches!(
            resolve_jump_chain(&missing_target, &all, &groups),
            Err(JumpChainError::MissingHost(_))
        ));

        // Depth limit check (chain of length 9 > MAX_JUMP_DEPTH 8).
        let mut chain_conns = Vec::new();
        for i in 0..=MAX_JUMP_DEPTH + 1 {
            let mut node = ssh_conn(&format!("n{i}"), &format!("N{i}"), "");
            if i > 0 {
                node.jump_mode = JumpHostMode::Custom;
                node.jump_host_id = format!("n{}", i - 1);
            }
            chain_conns.push(node);
        }
        assert!(matches!(
            resolve_jump_chain(chain_conns.last().unwrap(), &chain_conns, &BTreeMap::new()),
            Err(JumpChainError::TooDeep(MAX_JUMP_DEPTH))
        ));

        // Bastion dependents check
        let deps = bastion_dependents("b1", &all, &groups);
        assert_eq!(deps.groups, vec!["Prod".to_string()]);
        assert_eq!(deps.affected_connection_names, vec!["App".to_string()]);
        assert!(!deps.is_empty());
    }
}
