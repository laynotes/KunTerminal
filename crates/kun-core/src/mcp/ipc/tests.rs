use super::*;
use serde_json::json;

fn sample() -> (tempfile::TempDir, ConfigStore) {
    let dir = tempfile::tempdir().unwrap();
    let store = ConfigStore::at(dir.path().join("config.json"));
    let config = json!({
        "settings": {"mcpEnabled":true},
        "connections":[
            {"id":"internal-id","name":"cluster","host":"private.invalid","protocol":"ssh","username":"ops",
                "password":"hidden","passphrase":"hidden","privateKeyPath":"/private","mcpAllowed":true},
            {"id":"unshared","name":"hidden","protocol":"ssh"},
            {"id":"ftp","name":"hidden","protocol":"ftp","mcpAllowed":true},
            {"id":"demo","name":"hidden","demo":true,"mcpAllowed":true}
        ],
        "commands":{"commands":[
            {"id":"cmd","title":"Release","command":"/usr/local/bin/deploy","mcpAllowed":true},
            {"id":"other","title":"hidden","command":"uptime"},
            {"id":"sensitive","title":"hidden","command":"echo token","mcpAllowed":true},
            {"id":"interactive","title":"hidden","command":"pwd","steps":[{"secret":true}],"mcpAllowed":true}
        ]}
    });
    fs::write(store.path(), config.to_string()).unwrap();
    (dir, store)
}

async fn next(events: &async_channel::Receiver<Event>) -> Event {
    tokio::time::timeout(Duration::from_secs(3), events.recv())
        .await
        .unwrap()
        .unwrap()
}

#[tokio::test]
async fn presence_is_authenticated_and_the_endpoint_is_replaced_on_restart() {
    let (_dir, store) = sample();
    let (service, events) = Service::start(store.clone()).unwrap();
    let path = endpoint(&store);
    let previous = fs::read(&path).unwrap();
    let mut wrong: Endpoint = serde_json::from_slice(&previous).unwrap();
    wrong.key[0] ^= 1;
    fs::write(&path, serde_json::to_vec(&wrong).unwrap()).unwrap();
    assert!(request(&store, Call::ListServers, &AtomicBool::new(false)).is_err());
    assert!(events.is_empty());
    fs::write(&path, &previous).unwrap();
    let client = open(&store, &[]).unwrap();
    assert!(matches!(next(&events).await, Event::Clients(1)));
    drop(client);
    assert!(matches!(next(&events).await, Event::Clients(0)));
    let result = request(&store, Call::ListServers, &AtomicBool::new(false)).unwrap();
    let item = &result["servers"][0];
    let id = item["id"].as_str().unwrap();
    assert_eq!(
        result,
        json!({"servers":[{"id":id,"name":"cluster","actions":[
            {"id": item["actions"][0]["id"], "name":"Release"}
        ]}]})
    );
    assert!(!result.to_string().contains("internal-id"));
    drop(service);
    assert!(!path.exists());
    let (_second, _events) = Service::start(store.clone()).unwrap();
    assert_ne!(previous, fs::read(&path).unwrap());
    let check = Call::CheckServer {
        server_id: id.to_owned(),
        service: None,
    };
    assert_eq!(
        request(&store, check, &AtomicBool::new(false)),
        Err("NOT_AVAILABLE".into())
    );
    fs::write(store.path(), "{}").unwrap();
    assert_eq!(
        request(&store, Call::ListServers, &AtomicBool::new(false)),
        Err("MCP_DISABLED".into())
    );
}

#[tokio::test]
async fn cancellation_invalidates_pending_approval_and_never_replays_it() {
    let (_dir, store) = sample();
    let (_service, events) = Service::start(store.clone()).unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let list = request(&store, Call::ListServers, &stop).unwrap();
    assert!(matches!(next(&events).await, Event::Record(_)));
    let action = || Call::RunAction {
        server_id: list["servers"][0]["id"].as_str().unwrap().into(),
        action_id: list["servers"][0]["actions"][0]["id"]
            .as_str()
            .unwrap()
            .into(),
    };
    let request_stop = stop.clone();
    let config = store.clone();
    let call = action();
    let task = tokio::task::spawn_blocking(move || request(&config, call, &request_stop));
    let Event::Confirm(approval) = next(&events).await else {
        panic!("no approval")
    };
    assert_eq!(request(&store, action(), &stop), Err("BUSY".into()));
    assert!(matches!(next(&events).await, Event::Record(record) if record.status == "BUSY"));
    stop.store(true, Ordering::Release);
    assert_eq!(task.await.unwrap(), Err("CANCELLED".into()));
    assert!(matches!(next(&events).await,Event::Record(record) if record.status == "CANCELLED"));
    assert!(!approval.pending());
    approval.respond(true);
    assert!(events.is_empty());
}

#[test]
fn action_titles_are_filtered_across_servers_and_never_echo_the_command() {
    let (_dir, store) = sample();
    let mut state = store.ssh_snapshot().unwrap();
    let mut other = state.connections[0].clone();
    other.id = "second".into();
    other.host = "second.invalid".into();
    other.name = "ops@second.invalid".into();
    state.connections.push(other);
    state.commands.commands[0].title = "Release private.invalid".into();
    let mut cmd = state.commands.commands[0].clone();
    cmd.id = "cmd2".into();
    cmd.command = "systemctl restart nginx".into();
    cmd.title = cmd.command.clone();
    state.commands.commands.push(cmd);
    fs::write(store.path(), serde_json::to_vec(&state).unwrap()).unwrap();
    let (_service, _events) = Service::start(store.clone()).unwrap();
    let list = request(&store, Call::ListServers, &AtomicBool::new(false)).unwrap();
    assert_eq!(list["servers"].as_array().unwrap().len(), 2);
    for server in list["servers"].as_array().unwrap() {
        assert_eq!(server["actions"][0]["name"], "Action");
        assert_eq!(server["actions"][1]["name"], "Action");
    }
    assert!(!list.to_string().contains(".invalid"));
    assert!(!list.to_string().contains("systemctl"));
}
