//! Built-in AI preferences are private to a saved SSH connection. Keep this
//! field outside the portable Connection model, so making a copy never grants
//! another host the source's permissions.
use super::{
    ConfigStore, CoreError, lock_config, parse_raw_connections, raw_connections,
    read_group_jump_hosts,
};
use crate::ai::{AiExecutionChannel, AiPolicyMode};
use crate::jump::{is_ssh_capable, resolve_jump_chain};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AiToolPolicy {
    pub mode: AiPolicyMode,
    pub channel: AiExecutionChannel,
    pub allow_privilege: bool,
    pub guard_production: bool,
}

impl Default for AiToolPolicy {
    fn default() -> Self {
        Self {
            mode: AiPolicyMode::Standard,
            channel: AiExecutionChannel::BackgroundSsh,
            allow_privilege: true,
            guard_production: true,
        }
    }
}

/// Only used in memory to reject a stale popup if a profile or its hops changed.
#[derive(Clone, PartialEq, Eq)]
pub struct HostToolPolicy {
    id: String,
    route: Vec<(String, String, i32, String)>,
    pub settings: AiToolPolicy,
}

fn lookup(
    state: &Map<String, Value>,
    id: &str,
) -> Result<Option<(usize, HostToolPolicy)>, CoreError> {
    let connections = parse_raw_connections(state)?;
    let mut found = connections.iter().enumerate().filter(|(_, c)| c.id == id);
    let Some((index, target)) = found.next() else {
        return Ok(None);
    };
    if id.trim().is_empty() || found.next().is_some() || target.demo || !is_ssh_capable(target) {
        return Ok(None);
    }
    let Ok(chain) = resolve_jump_chain(target, &connections, &read_group_jump_hosts(state)) else {
        return Ok(None);
    };
    let route = chain
        .hops
        .iter()
        .chain([target])
        .map(|c| (c.id.clone(), c.host.clone(), c.port, c.username.clone()))
        .collect();
    let settings = state["connections"][index]
        .get("aiToolPolicy")
        .and_then(|p| AiToolPolicy::deserialize(p).ok())
        .unwrap_or_default();
    Ok(Some((
        index,
        HostToolPolicy {
            id: id.to_owned(),
            route,
            settings,
        },
    )))
}

impl ConfigStore {
    pub fn load_ai_tool_policy(&self, id: &str) -> Result<Option<HostToolPolicy>, CoreError> {
        Ok(lookup(&self.read_raw_state_or_default()?, id)?.map(|(_, host)| host))
    }

    /// Read-modify-write just the field the user touched. Importantly, a
    /// window with a stale mode cannot undo another window's policy edit.
    pub fn edit_ai_tool_policy(
        &self,
        expected: &HostToolPolicy,
        edit: impl FnOnce(&mut AiToolPolicy),
    ) -> Result<HostToolPolicy, CoreError> {
        let _lock = lock_config()?;
        let mut raw = self.read_raw_state_or_default()?;
        let stale = || CoreError::Validation("连接或分组配置已变化，请刷新后重试。".into());
        let (index, mut current) = lookup(&raw, &expected.id)?
            .filter(|(_, record)| record.route == expected.route)
            .ok_or_else(stale)?;
        edit(&mut current.settings);
        let row = raw_connections(&mut raw)?[index]
            .as_object_mut()
            .ok_or_else(stale)?;
        if current.settings == AiToolPolicy::default() {
            row.remove("aiToolPolicy");
        } else {
            row.insert("aiToolPolicy".into(), serde_json::json!(current.settings));
        }
        self.write_raw_state(&raw)?;
        Ok(current)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::fs;

    fn fixture() -> (tempfile::TempDir, ConfigStore) {
        let dir = tempfile::tempdir().unwrap();
        let store = ConfigStore::at(dir.path().join("config.json"));
        let data = json!({
            "connections": [
                {"id":"a","host":"a.test","username":"a","mcpAllowed":false,"mcpPolicy":"open",
                    "password":"enc:v1:preserve","unrelated":17},
                {"id":"b","host":"b.test","username":"b","mcpAllowed":true,"mcpPolicy":"open"},
                {"id":"c","host":"c.test","aiToolPolicy":{"mode":"open"}}
            ],
            "settings":{"future":12}
        });
        fs::write(store.path(), data.to_string()).unwrap();
        (dir, store)
    }

    #[test]
    fn independent_windows_patch_only_their_changed_fields_and_reset_just_one_host() {
        let (_dir, store) = fixture();
        let initial = store.read_raw_state_or_default().unwrap();
        let get = |id| store.load_ai_tool_policy(id).unwrap().unwrap();
        let a = get("a");
        for id in ["a", "b", "c"] {
            assert_eq!(get(id).settings, AiToolPolicy::default());
        }
        let other = ConfigStore::at(store.path());
        store
            .edit_ai_tool_policy(&a, |s| s.mode = AiPolicyMode::Open)
            .unwrap();
        other
            .edit_ai_tool_policy(&a, |s| s.channel = AiExecutionChannel::ForegroundPty)
            .unwrap();
        store
            .edit_ai_tool_policy(&a, |s| s.allow_privilege = false)
            .unwrap();
        other
            .edit_ai_tool_policy(&a, |s| s.guard_production = false)
            .unwrap();
        let updated = get("a").settings;
        assert_eq!(updated.mode, AiPolicyMode::Open);
        assert_eq!(updated.channel, AiExecutionChannel::ForegroundPty);
        assert!(!updated.allow_privilege && !updated.guard_production);
        let disk = store.read_raw_state_or_default().unwrap();
        assert_eq!(
            disk["connections"][0]["aiToolPolicy"]
                .as_object()
                .unwrap()
                .len(),
            4
        );
        assert!(
            !serde_json::to_string(&store.load_readonly().state.connections[0])
                .unwrap()
                .contains("aiToolPolicy")
        );
        assert_eq!(get("b").settings, AiToolPolicy::default());
        store
            .edit_ai_tool_policy(&a, |s| *s = AiToolPolicy::default())
            .unwrap();
        assert_eq!(store.read_raw_state_or_default().unwrap(), initial);
    }

    #[test]
    fn route_change_revokes_the_policy_and_an_old_menu_cannot_write_it_back() {
        let (_dir, store) = fixture();
        let host = store.load_ai_tool_policy("a").unwrap().unwrap();
        store
            .edit_ai_tool_policy(&host, |s| s.mode = AiPolicyMode::Open)
            .unwrap();
        let mut raw = store.read_raw_state_or_default().unwrap();
        raw.get_mut("connections").unwrap()[0]["host"] = json!("new.test");
        store.write_route_change(&mut raw).unwrap();
        assert_eq!(
            store.load_ai_tool_policy("a").unwrap().unwrap().settings,
            AiToolPolicy::default()
        );
        assert!(
            store
                .edit_ai_tool_policy(&host, |s| s.mode = AiPolicyMode::Open)
                .is_err()
        );
        assert!(store.load_ai_tool_policy("missing").unwrap().is_none());
    }

    #[test]
    fn renaming_preserves_the_policy_but_copying_and_changing_a_jump_host_do_not() {
        use kun_proto::{Connection, JumpHostMode};

        let dir = tempfile::tempdir().unwrap();
        let store = ConfigStore::at(dir.path().join("config.json"));
        let mut bastion = store
            .save_connection(Connection {
                name: "bastion".into(),
                host: "jump.test".into(),
                username: "user".into(),
                ..Default::default()
            })
            .unwrap();
        let mut target = store
            .save_connection(Connection {
                name: "primary".into(),
                host: "app.test".into(),
                username: "operator".into(),
                jump_mode: JumpHostMode::Custom,
                jump_host_id: bastion.id.clone(),
                ..Default::default()
            })
            .unwrap();
        let get = |c: &Connection| store.load_ai_tool_policy(&c.id).unwrap().unwrap();
        store
            .edit_ai_tool_policy(&get(&target), |s| s.mode = AiPolicyMode::Open)
            .unwrap();
        target.name = "renamed".into();
        let mut duplicate = store.save_connection(target.clone()).unwrap();
        assert_eq!(get(&target).settings.mode, AiPolicyMode::Open);
        duplicate.id.clear();
        duplicate.name = "copy".into();
        let copy = store.save_connection(duplicate).unwrap();
        assert_eq!(get(&copy).settings, AiToolPolicy::default());
        let previous = get(&target);
        bastion.host = "jump-new.test".into();
        store.save_connection(bastion).unwrap();
        assert_eq!(get(&target).settings, AiToolPolicy::default());
        assert!(
            store
                .edit_ai_tool_policy(&previous, |s| s.mode = AiPolicyMode::Open)
                .is_err()
        );
    }
}
