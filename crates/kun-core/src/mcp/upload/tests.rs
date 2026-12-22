use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};

use kun_proto::Connection;
use russh::keys::{PrivateKey, ssh_key::private::Ed25519Keypair};
use russh::server::{self, Auth, Server as _};
use russh::{Channel, ChannelId};
use russh_sftp::extensions::{POSIX_RENAME, PosixRenameExtension};
use russh_sftp::protocol::{
    Attrs, File, Handle, Name, Packet, SftpHandle, SftpString, Status, Version,
};
use tokio::net::TcpListener;

use crate::mcp::{ApprovalKind, Call, Event, Service, request};
use crate::{ConfigStore, ConnectionChange};

use super::{
    FAILED, FileAttributes, OpenFlags, REVOKED, SavedSshRoute, StatusCode, execute, json, validate,
};

fn route(port: u16) -> SavedSshRoute {
    SavedSshRoute {
        target: Connection {
            host: "127.0.0.1".into(),
            username: "test".into(),
            password: "mock".into(),
            port: port.into(),
            protocol: "ssh".into(),
            ..Default::default()
        },
        hops: vec![],
        keepalive: 0,
        port_forwards: vec![],
    }
}

#[test]
fn syntax_and_sensitive_sources_require_no_disk_access() {
    let root = if cfg!(windows) {
        "C:/Users/test"
    } else {
        "/home/test"
    };
    let valid = format!("{root}/release bundle.zip");
    assert!(validate(&valid, "/srv/release bundle.zip").is_ok());
    for path in [
        "",
        "relative",
        "/",
        "/foo/../a",
        "/./a",
        "/a//b",
        "/a/",
        "/a\nb",
        "/a\u{202e}b",
        "/a\u{200d}b",
        "/a\\b",
    ] {
        assert!(validate(&valid, path).is_err());
    }
    for path in [
        ".ssh/config",
        "id_rsa",
        "key.pem",
        ".env",
        ".secret.key",
        ".config/KunTerminal/config.json",
        "Library/Application Support/KunTerminal/run/mcp.json",
    ] {
        assert_eq!(
            validate(&format!("{root}/{path}"), "/dest"),
            Err("SENSITIVE_SOURCE")
        );
    }
    assert!(validate(&format!("{root}/../file"), "/dest").is_err());
    assert!(validate(&format!("{root}/{}", "X".repeat(1024)), "/dest").is_err());
    assert!(validate(r"\\server\share\file", "/dest").is_err());
    assert!(validate(r"C:\x:stream", "/dest").is_err());
}

#[tokio::test]
async fn local_checks_precede_any_connection() {
    let dir = tempfile::tempdir().unwrap();
    let known = dir.path().join("settings/known_hosts");
    let file = dir.path().join("artifact");
    let local = file.to_str().unwrap();
    let offline = || {
        let mut route = route(0);
        route.target.host.clear();
        route
    };
    for remote in [
        "/srv/.ssh/config",
        "/tmp/.env",
        "/proc",
        "/dev",
        "/sys",
        "/home/test/.config/KunTerminal",
    ] {
        assert_eq!(
            execute(offline(), &known, local, remote, false, || true).await,
            Err("SENSITIVE_REMOTE_PATH")
        );
    }
    let check = |allowed| execute(offline(), &known, local, "/dest", false, move || allowed);
    assert_eq!(check(false).await, Err(REVOKED));
    std::fs::write(&file, "-----BEGIN OPENSSH PRIVATE KEY-----").unwrap();
    assert_eq!(check(true).await, Err("SENSITIVE_SOURCE"));
    std::fs::File::create(&file)
        .unwrap()
        .set_len(64 * 1024 * 1024 + 1)
        .unwrap();
    assert_eq!(check(true).await, Err("FILE_TOO_LARGE"));
    std::fs::write(&file, "data").unwrap();
    let mut key = offline();
    key.target.auth_type = "key".into();
    key.target.private_key_path = local.into();
    assert_eq!(
        execute(key, &known, local, "/dest", false, || true).await,
        Err("SENSITIVE_SOURCE")
    );
    let same_directory = dir.path().join("known_hosts");
    assert_eq!(
        execute(offline(), &same_directory, local, "/dest", false, || true).await,
        Err("SENSITIVE_SOURCE")
    );
    std::fs::hard_link(&file, dir.path().join("other")).unwrap();
    assert_eq!(check(true).await, Err("LOCAL_FILE_UNAVAILABLE"));
    #[cfg(unix)]
    {
        std::fs::remove_file(&file).unwrap();
        std::os::unix::fs::symlink(dir.path().join("other"), &file).unwrap();
        assert_eq!(check(true).await, Err("LOCAL_FILE_UNAVAILABLE"));
        let sub = dir.path().join("symlink");
        std::os::unix::fs::symlink(dir.path(), &sub).unwrap();
        let path = sub.join("other");
        assert_eq!(
            execute(
                offline(),
                &known,
                path.to_str().unwrap(),
                "/dest",
                false,
                || true
            )
            .await,
            Err("LOCAL_FILE_UNAVAILABLE")
        );
    }
}

// An in-memory SFTP v3 peer behind a real loopback SSH transport.
#[derive(Default)]
struct Storage {
    files: HashMap<String, Vec<u8>>,
    posix_rename: bool,
    fail_write: bool,
    public_part: bool,
    symlink: bool,
    original_mode: Option<u32>,
    original_ids: Option<(u32, u32)>,
    staging_ids: Option<(u32, u32)>,
    restored_mode: Option<u32>,
    rechecked: bool,
    pause: Option<Arc<tokio::sync::Notify>>,
}

#[derive(Clone, Default)]
struct Disk(Arc<Mutex<Storage>>);

struct Peer {
    disk: Disk,
    channel: Option<Channel<server::Msg>>,
}

impl server::Server for Disk {
    type Handler = Peer;
    fn new_client(&mut self, _: Option<std::net::SocketAddr>) -> Peer {
        Peer {
            disk: self.clone(),
            channel: None,
        }
    }
}

impl server::Handler for Peer {
    type Error = russh::Error;

    async fn auth_password(&mut self, _: &str, _: &str) -> Result<Auth, Self::Error> {
        Ok(Auth::Accept)
    }
    async fn channel_open_session(
        &mut self,
        channel: Channel<server::Msg>,
        reply: server::ChannelOpenHandle,
        _: &mut server::Session,
    ) -> Result<(), Self::Error> {
        self.channel = Some(channel);
        reply.accept().await;
        Ok(())
    }
    async fn subsystem_request(
        &mut self,
        id: ChannelId,
        subsystem: &str,
        session: &mut server::Session,
    ) -> Result<(), Self::Error> {
        assert_eq!(subsystem, "sftp");
        session.channel_success(id)?;
        let stream = self.channel.take().unwrap().into_stream();
        russh_sftp::server::run(stream, self.disk.clone()).await;
        Ok(())
    }
}

fn ok(id: u32) -> Status {
    Status {
        id,
        status_code: StatusCode::Ok,
        error_message: String::new(),
        language_tag: String::new(),
    }
}

impl russh_sftp::server::Handler for Disk {
    type Error = StatusCode;
    fn unimplemented(&self) -> Self::Error {
        StatusCode::OpUnsupported
    }

    async fn init(&mut self, _: u32, _: HashMap<String, String>) -> Result<Version, StatusCode> {
        let mut version = Version::new();
        if self.0.lock().unwrap().posix_rename {
            version.extensions.insert(POSIX_RENAME.into(), "1".into());
        }
        Ok(version)
    }

    async fn realpath(&mut self, id: u32, _: SftpString) -> Result<Name, StatusCode> {
        Ok(Name {
            id,
            files: vec![File::dummy("/srv")],
        })
    }

    async fn lstat(&mut self, id: u32, path: SftpString) -> Result<Attrs, StatusCode> {
        let mut storage = self.0.lock().unwrap();
        let size = storage
            .files
            .get(&path.to_string())
            .ok_or(StatusCode::NoSuchFile)?
            .len();
        let staging = path.as_bytes().ends_with(b".part");
        if !staging
            && storage
                .files
                .iter()
                .any(|(name, data)| name.ends_with(".part") && !data.is_empty())
        {
            storage.rechecked = true;
        }
        let ids = if staging {
            storage.staging_ids
        } else {
            storage.original_ids
        };
        let mut attrs = FileAttributes {
            uid: ids.map(|pair| pair.0),
            gid: ids.map(|pair| pair.1),
            permissions: Some(if !staging {
                storage.original_mode.unwrap_or(0o600)
            } else if storage.public_part {
                0o644
            } else {
                storage.restored_mode.unwrap_or(0o600)
            }),
            size: Some(size as u64),
            ..Default::default()
        };
        if !staging && storage.symlink {
            attrs.set_symlink(true);
        } else {
            attrs.set_regular(true);
        }
        Ok(Attrs { id, attrs })
    }

    async fn open(
        &mut self,
        id: u32,
        path: SftpString,
        flags: OpenFlags,
        attrs: FileAttributes,
    ) -> Result<Handle, StatusCode> {
        assert!(flags.contains(OpenFlags::WRITE | OpenFlags::CREATE | OpenFlags::EXCLUDE));
        assert_eq!(attrs.permissions, Some(0o600));
        let path = path.to_string();
        assert!(path.starts_with("/srv/.kunterminal-") && path.ends_with(".part"));
        let mut storage = self.0.lock().unwrap();
        storage.rechecked = false;
        storage.restored_mode = None;
        assert!(storage.files.insert(path.clone(), vec![]).is_none());
        Ok(Handle {
            id,
            handle: path.into(),
        })
    }

    async fn write(
        &mut self,
        id: u32,
        handle: SftpHandle,
        offset: u64,
        bytes: Vec<u8>,
    ) -> Result<Status, StatusCode> {
        let pause = self.0.lock().unwrap().pause.take();
        if let Some(paused) = pause {
            paused.notify_one();
            // The peer will cancel while the write acknowledgement is pending.
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        let mut storage = self.0.lock().unwrap();
        assert!(
            storage.restored_mode.is_none(),
            "shared while still writing"
        );
        if storage.fail_write {
            return Err(StatusCode::Failure);
        }
        let path = String::from_utf8(handle.into_bytes()).unwrap();
        let file = storage.files.get_mut(&path).unwrap();
        assert_eq!(offset, file.len() as u64);
        file.extend(bytes);
        Ok(ok(id))
    }

    async fn close(&mut self, id: u32, _: SftpHandle) -> Result<Status, StatusCode> {
        Ok(ok(id))
    }
    async fn fsetstat(
        &mut self,
        id: u32,
        _: SftpHandle,
        attrs: FileAttributes,
    ) -> Result<Status, StatusCode> {
        let mut storage = self.0.lock().unwrap();
        assert!(storage.rechecked, "chmod before target recheck");
        assert_eq!(
            attrs.permissions,
            storage.original_mode.map(|mode| mode & 0o777)
        );
        storage.restored_mode = attrs.permissions;
        Ok(ok(id))
    }

    async fn rename(
        &mut self,
        id: u32,
        from: SftpString,
        to: SftpString,
    ) -> Result<Status, StatusCode> {
        let mut storage = self.0.lock().unwrap();
        if storage.files.contains_key(&to.to_string()) {
            return Err(StatusCode::Failure);
        }
        let value = storage.files.remove(&from.to_string()).unwrap();
        storage.files.insert(to.to_string(), value);
        Ok(ok(id))
    }

    async fn extended(
        &mut self,
        id: u32,
        request: String,
        data: Vec<u8>,
    ) -> Result<Packet, StatusCode> {
        assert_eq!(request, POSIX_RENAME);
        let cmd: PosixRenameExtension = russh_sftp::de::from_bytes(&mut data.into()).unwrap();
        let mut storage = self.0.lock().unwrap();
        let value = storage.files.remove(&cmd.oldpath.to_string()).unwrap();
        assert!(
            storage
                .files
                .insert(cmd.newpath.to_string(), value)
                .is_some()
        );
        Ok(ok(id).into())
    }

    async fn remove(&mut self, id: u32, path: SftpString) -> Result<Status, StatusCode> {
        assert!(path.as_bytes().ends_with(b".part"));
        self.0.lock().unwrap().files.remove(&path.to_string());
        Ok(ok(id))
    }
}

async fn first_upload_via_ipc(dir: &Path, port: u16, local: &str, remote: &str) {
    let config = ConfigStore::at(dir.join("settings/config.json"));
    let mut target = route(port).target;
    target.name = "Uploads".into();
    let saved = config.save_connection(target).unwrap();
    config
        .apply_connection_change(&ConnectionChange::Mcp(vec![saved.id], true))
        .unwrap();
    config
        .save_preferences(
            &kun_proto::Settings {
                mcp_enabled: true,
                mcp_policy: kun_proto::McpPolicy::Strict,
                ..Default::default()
            },
            &["mcpEnabled", "mcpPolicy"],
        )
        .unwrap();
    let (_service, events) = Service::start(config.clone()).unwrap();
    let call = |method| {
        let config = config.clone();
        tokio::task::spawn_blocking(move || {
            request(&config, method, &std::sync::atomic::AtomicBool::new(false))
        })
    };
    let list = call(Call::ListServers).await.unwrap().unwrap();
    let id = list["servers"][0]["id"].as_str().unwrap();
    assert!(matches!(events.recv().await, Ok(Event::Record(_))));
    for allow in [false, true] {
        let pending = call(Call::UploadFile {
            server_id: id.to_owned(),
            local_path: local.to_owned(),
            remote_path: remote.to_owned(),
            overwrite: false,
        });
        let Ok(Event::Confirm(approval)) = events.recv().await else {
            panic!("missing approval")
        };
        assert!(
            matches!(&approval.kind, ApprovalKind::Upload { local_path, remote_path, overwrite:false }
            if local_path == local && remote_path == remote)
        );
        approval.respond(allow);
        let result = pending.await.unwrap();
        let expected = if allow {
            Ok(json!({"success":true, "bytes":5}))
        } else {
            Err("DENIED".into())
        };
        assert_eq!(result, expected);
        assert!(matches!(events.recv().await, Ok(Event::Record(r)) if r.tool == "upload_file"));
    }
}

#[tokio::test]
async fn sftp_loopback_does_not_clobber_on_conflict_error_or_revocation() {
    let dir = tempfile::tempdir().unwrap();
    let known = dir.path().join("settings/known_hosts");
    let local_path = dir.path().join("artifact");
    let local = local_path.to_str().unwrap();
    let key = PrivateKey::from(Ed25519Keypair::from_seed(&rand::random()));
    let public = key.public_key().clone();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let config = Arc::new(server::Config {
        keys: vec![key],
        ..Default::default()
    });
    let mut peer = Disk::default();
    let storage = peer.0.clone();
    let server = tokio::spawn(async move {
        peer.run_on_socket(config, &listener).await.unwrap();
    });
    const DEST: &str = "/srv/release.zip";
    let put = |replace| execute(route(port), &known, local, DEST, replace, || true);
    let assert_content = |expected: &[u8]| {
        let storage = storage.lock().unwrap();
        assert_eq!(storage.files.len(), 1, "unexpected staging file");
        assert_eq!(&storage.files[DEST], expected);
    };
    std::fs::write(local, b"first").unwrap();
    assert_eq!(put(false).await, Err("HOST_KEY_REQUIRED"));
    assert!(!known.exists());
    crate::accept_known_host_at(&known, "127.0.0.1", port, &public).unwrap();
    tokio::time::timeout(
        std::time::Duration::from_secs(10),
        first_upload_via_ipc(dir.path(), port, local, DEST),
    )
    .await
    .expect("IPC upload timed out");
    assert_content(b"first");
    let next = vec![0x9f; 1024 * 1024 + 3];
    std::fs::write(local, &next).unwrap();
    assert_eq!(put(false).await, Err("DESTINATION_EXISTS"));
    assert_content(b"first");
    assert_eq!(put(true).await, Err("ATOMIC_REPLACE_UNSUPPORTED"));
    assert_content(b"first");
    storage.lock().unwrap().posix_rename = true;
    let ids = Some((1000, 100));
    for (mode, original, staged) in [
        (0o620, ids, ids),   // group-writable
        (0o602, ids, ids),   // world-writable
        (0o640, None, None), // group cannot be verified
        (0o600, ids, None),
        (0o600, ids, Some((1001, 100))),
        (0o640, ids, Some((1000, 101))),
    ] {
        {
            let mut attrs = storage.lock().unwrap();
            attrs.original_mode = Some(mode);
            attrs.original_ids = original;
            attrs.staging_ids = staged;
        }
        assert_eq!(put(true).await, Err(super::UNSAFE));
        assert_content(b"first");
    }
    {
        let mut attrs = storage.lock().unwrap();
        attrs.original_mode = Some(0o4640);
        attrs.original_ids = ids;
        attrs.staging_ids = ids;
    }
    storage.lock().unwrap().symlink = true;
    assert_eq!(put(true).await, Err("INVALID_REMOTE_PATH"));
    assert_content(b"first");
    storage.lock().unwrap().symlink = false;
    storage.lock().unwrap().public_part = true;
    assert_eq!(put(true).await, Err(FAILED));
    assert_content(b"first");
    storage.lock().unwrap().public_part = false;
    storage.lock().unwrap().fail_write = true;
    assert_eq!(put(true).await, Err(FAILED));
    assert_content(b"first");
    storage.lock().unwrap().fail_write = false;
    let revoked = execute(route(port), &known, local, DEST, true, || {
        storage.lock().unwrap().files.len() <= 1
    })
    .await;
    assert_eq!(revoked, Err(REVOKED));
    assert_content(b"first");

    let paused = Arc::new(tokio::sync::Notify::new());
    storage.lock().unwrap().pause = Some(paused.clone());
    tokio::select! {
        _ = paused.notified() => (),
        result = put(true) => panic!("expected to cancel a pending upload, got {result:?}"),
    }
    tokio::time::timeout(std::time::Duration::from_secs(3), async {
        while storage.lock().unwrap().files.len() > 1 {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("orphaned temporary file");
    assert_content(b"first");

    let changed = execute(route(port), &known, local, DEST, true, || {
        let mut storage = storage.lock().unwrap();
        if storage.files.len() > 1 {
            storage
                .files
                .insert(DEST.into(), b"another writer".to_vec());
        }
        true
    })
    .await;
    assert_eq!(changed, Err("DESTINATION_CHANGED"));
    assert_content(b"another writer");
    assert_eq!(storage.lock().unwrap().restored_mode, None);
    assert_eq!(
        put(true).await.unwrap(),
        json!({"success":true, "bytes":next.len()})
    );
    assert_content(&next);
    assert_eq!(storage.lock().unwrap().restored_mode, Some(0o640));
    server.abort();
}
