//! Encrypted, per-conversation records. All operations are synchronous and belong
//! on the history worker. Listings only open the bounded header of each file.
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufRead, BufReader, ErrorKind, Read, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::secrets::{ENCRYPTED_SECRET_PREFIX, decrypt_secret, encrypt_plaintext};
use crate::{ConfigStore, CoreError};

const MAX_HEADER: usize = 64 * 1024;
const MAX_JSON: usize = 16 * 1024 * 1024;
const MAX_CIPHERTEXT: u64 = 24 * 1024 * 1024;
const MAX_CHATS: usize = *kun_proto::AiContextSettings::HISTORY.end();

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatSummary {
    pub id: Uuid,
    pub title: String,
    pub preview: String,
    pub updated_ms: i64,
}

// Two encrypted lines, atomically replaced together. The authenticated header
// binds the ciphertext to its scope and id, including across a title change.
#[derive(Serialize, Deserialize)]
struct Header {
    scope: String,
    summary: ChatSummary,
    body_bytes: u64,
    body_hash: [u8; 32],
}

struct Chats<'a> {
    base: &'a Path,
    scope: &'a str,
    root: PathBuf,
    dir: PathBuf,
}

fn storage_error(error: io::Error) -> CoreError {
    CoreError::File(format!("AI 会话历史读写失败：{error}"))
}

fn conflict() -> CoreError {
    CoreError::Validation("AI 会话已更新或删除，请刷新历史记录后重试。".into())
}

fn invalid() -> io::Error {
    io::Error::new(ErrorKind::InvalidData, "AI 会话记录不可用")
}

fn too_large() -> io::Error {
    io::Error::new(ErrorKind::InvalidInput, "AI 会话记录超过存储上限")
}

impl ConfigStore {
    /// Most recently updated first. An empty history creates no files or keys.
    pub fn list_ai_chats(&self, scope: &str) -> Result<Vec<ChatSummary>, CoreError> {
        let chats = Chats::new(self, scope);
        let mut list = chats
            .summaries(chats.ids().map_err(storage_error)?)
            .map_err(storage_error)?;
        list.truncate(MAX_CHATS);
        Ok(list)
    }

    pub fn load_ai_chat(&self, scope: &str, id: Uuid) -> Result<Option<Value>, CoreError> {
        Ok(self.load_ai_chat_snapshot(scope, id)?.map(|(_, body)| body))
    }

    /// Pair the body with its own version even if another window replaced the
    /// file since the caller last listed this host.
    pub fn load_ai_chat_snapshot(
        &self,
        scope: &str,
        id: Uuid,
    ) -> Result<Option<(ChatSummary, Value)>, CoreError> {
        let chats = Chats::new(self, scope);
        let (header, reader) = match chats.header(id) {
            Ok(record) => record,
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(storage_error(e)),
        };
        let body = header.read_body(reader).map_err(storage_error)?;
        let json = chats.decrypt(&body).map_err(storage_error)?;
        let payload = serde_json::from_str(&json).map_err(|_| storage_error(invalid()))?;
        Ok(Some((header.summary, payload)))
    }

    /// Save a sanitized snapshot. None creates a new id only. An update requires
    /// the exact previous timestamp and a strictly newer timestamp, including
    /// for checkpoints taken in the same millisecond.
    pub fn save_ai_chat(
        &self,
        scope: &str,
        summary: &ChatSummary,
        payload: &Value,
        limit: usize,
        expected_ms: Option<i64>,
    ) -> Result<(), CoreError> {
        let chats = Chats::new(self, scope);
        let json = serde_json::to_string(payload).map_err(|_| storage_error(invalid()))?;
        if json.len() > MAX_JSON {
            return Err(storage_error(too_large()));
        }
        let _lock = chats.lock().map_err(storage_error)?;
        if let Some(expected) = expected_ms {
            chats.replacing(summary, expected)?;
        } else {
            if chats.path(summary.id).try_exists().map_err(storage_error)? {
                return Err(conflict());
            }
            chats.check_key().map_err(storage_error)?;
        }
        let body = encrypt_plaintext(chats.base, &json)
            .map_err(io::Error::other)
            .map_err(storage_error)?;
        chats.write(summary, &body).map_err(storage_error)?;
        chats.trim(limit).map_err(storage_error)
    }

    pub fn rename_ai_chat(
        &self,
        scope: &str,
        summary: &ChatSummary,
        expected_ms: i64,
    ) -> Result<(), CoreError> {
        let chats = Chats::new(self, scope);
        let _lock = chats.lock().map_err(storage_error)?;
        let (header, reader) = chats.replacing(summary, expected_ms)?;
        let body = header.read_body(reader).map_err(storage_error)?;
        chats.write(summary, &body).map_err(storage_error)
    }

    pub fn delete_ai_chat(&self, scope: &str, id: Uuid, expected_ms: i64) -> Result<(), CoreError> {
        let chats = Chats::new(self, scope);
        let _lock = chats.lock().map_err(storage_error)?;
        chats.current(id, expected_ms)?;
        chats.remove(id).map_err(storage_error)?;
        // remove_dir only succeeds for the last record, leaving other chats intact.
        let _ = fs::remove_dir(&chats.dir);
        Ok(())
    }

    pub fn trim_ai_chats(&self, scope: &str, limit: usize) -> Result<(), CoreError> {
        let chats = Chats::new(self, scope);
        if !chats.dir.try_exists().map_err(storage_error)? {
            return Ok(());
        }
        let _lock = chats.lock().map_err(storage_error)?;
        chats.trim(limit).map_err(storage_error)
    }
}

impl<'a> Chats<'a> {
    fn new(store: &'a ConfigStore, scope: &'a str) -> Self {
        let base = store.config_dir();
        let root = base.join("ai-chats");
        let dir = root.join(format!("{:x}", Sha256::digest(scope.as_bytes())));
        Self {
            base,
            scope,
            root,
            dir,
        }
    }

    fn path(&self, id: Uuid) -> PathBuf {
        self.dir.join(format!("{id}.enc"))
    }

    // Independent windows/processes must serialize key initialization, retention
    // and read-modify-write operations. Reads see either complete file version.
    fn lock(&self) -> io::Result<File> {
        let mut builder = fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder.recursive(true).create(&self.root)?;
        let file = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(self.root.join(".lock"))?;
        file.lock()?;
        Ok(file)
    }

    fn current(&self, id: Uuid, expected_ms: i64) -> Result<(Header, BufReader<File>), CoreError> {
        match self.header(id) {
            Ok(record) if record.0.summary.updated_ms == expected_ms => Ok(record),
            Err(e) if e.kind() != ErrorKind::NotFound => Err(storage_error(e)),
            _ => Err(conflict()),
        }
    }

    fn replacing(
        &self,
        summary: &ChatSummary,
        expected_ms: i64,
    ) -> Result<(Header, BufReader<File>), CoreError> {
        if summary.updated_ms <= expected_ms {
            return Err(conflict());
        }
        self.current(summary.id, expected_ms)
    }

    fn check_key(&self) -> io::Result<()> {
        // Never regenerate a missing key over a previously saved history.
        if !self.base.join(".secret.key").try_exists()? {
            if self.base.join("command-history.enc").try_exists()? {
                return Err(invalid());
            }
            for entry in fs::read_dir(&self.root)? {
                if entry?.file_type()?.is_dir() {
                    return Err(invalid());
                }
            }
        }
        Ok(())
    }

    fn decrypt(&self, encoded: &str) -> io::Result<String> {
        // The general-purpose secret reader also accepts legacy plaintext.
        if !encoded.starts_with(ENCRYPTED_SECRET_PREFIX) {
            return Err(invalid());
        }
        decrypt_secret(self.base, encoded).map_err(|_| invalid())
    }

    fn header(&self, id: Uuid) -> io::Result<(Header, BufReader<File>)> {
        let file = File::open(self.path(id))?;
        let size = file.metadata()?.len();
        let mut reader = BufReader::with_capacity(1024, file);
        let mut line = String::new();
        let n = (&mut reader)
            .take(MAX_HEADER as u64 + 1)
            .read_line(&mut line)?;
        if n > MAX_HEADER || line.pop() != Some('\n') {
            return Err(invalid());
        }
        let header: Header = serde_json::from_str(&self.decrypt(&line)?).map_err(|_| invalid())?;
        if header.scope != self.scope
            || header.summary.id != id
            || header.body_bytes == 0
            || header.body_bytes > MAX_CIPHERTEXT
            || n as u64 + header.body_bytes != size
        {
            return Err(invalid());
        }
        Ok((header, reader))
    }

    fn write(&self, summary: &ChatSummary, body: &str) -> io::Result<()> {
        let header = Header {
            scope: self.scope.to_owned(),
            summary: summary.clone(),
            body_bytes: body.len() as u64,
            body_hash: Sha256::digest(body.as_bytes()).into(),
        };
        let json = serde_json::to_string(&header).map_err(|_| invalid())?;
        let encoded = encrypt_plaintext(self.base, &json).map_err(io::Error::other)?;
        if encoded.len() + 1 > MAX_HEADER {
            return Err(too_large());
        }
        fs::create_dir_all(&self.dir)?;
        let mut tmp = tempfile::NamedTempFile::new_in(&self.dir)?;
        writeln!(tmp, "{encoded}")?;
        tmp.write_all(body.as_bytes())?;
        tmp.as_file().sync_all()?;
        tmp.persist(self.path(summary.id)).map_err(|e| e.error)?;
        Ok(())
    }

    fn ids(&self) -> io::Result<Vec<Uuid>> {
        let entries = match fs::read_dir(&self.dir) {
            Ok(entries) => entries,
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(e),
        };
        let mut ids = Vec::new();
        for entry in entries {
            let entry = entry?;
            let name = entry.file_name();
            if let Some(stem) = name.to_str().and_then(|s| s.strip_suffix(".enc"))
                && let Ok(id) = Uuid::parse_str(stem)
                && stem == id.to_string()
                && entry.file_type()?.is_file()
            {
                ids.push(id);
            }
        }
        Ok(ids)
    }

    fn summaries(&self, ids: Vec<Uuid>) -> io::Result<Vec<ChatSummary>> {
        let mut summaries = Vec::new();
        for id in ids {
            match self.header(id) {
                Ok((header, _)) => summaries.push(header.summary),
                Err(e) if matches!(e.kind(), ErrorKind::InvalidData | ErrorKind::NotFound) => {
                    continue;
                }
                Err(e) => return Err(e),
            }
        }
        summaries.sort_unstable_by_key(|s| (std::cmp::Reverse(s.updated_ms), s.id));
        Ok(summaries)
    }

    fn remove(&self, id: Uuid) -> io::Result<()> {
        match fs::remove_file(self.path(id)) {
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(()),
            result => result,
        }
    }

    fn trim(&self, limit: usize) -> io::Result<()> {
        let limit = limit.clamp(1, MAX_CHATS);
        // Updating an existing chat normally requires no other file to be opened.
        let ids = self.ids()?;
        if ids.len() > limit {
            for old in self.summaries(ids)?.into_iter().skip(limit) {
                self.remove(old.id)?;
            }
        }
        Ok(())
    }
}

impl Header {
    fn read_body(&self, reader: BufReader<File>) -> io::Result<String> {
        let mut body = String::new();
        reader.take(self.body_bytes + 1).read_to_string(&mut body)?;
        if body.len() as u64 != self.body_bytes
            || Sha256::digest(body.as_bytes())[..] != self.body_hash
        {
            return Err(invalid());
        }
        Ok(body)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn summary(updated_ms: i64) -> ChatSummary {
        ChatSummary {
            id: Uuid::new_v4(),
            title: format!("私有会话 {updated_ms}"),
            preview: "私有预览".into(),
            updated_ms,
        }
    }

    #[test]
    fn encrypted_snapshots_are_isolated_by_host_and_id() {
        let dir = tempfile::tempdir().unwrap();
        let store = ConfigStore::at(dir.path().join("config.json"));
        let scope = "conn:../../私有主机";
        let mut first = summary(1);
        let second = summary(2);
        assert!(store.list_ai_chats(scope).unwrap().is_empty());
        assert_eq!(store.load_ai_chat(scope, first.id).unwrap(), None);
        store.trim_ai_chats(scope, 5).unwrap();
        assert!(dir.path().read_dir().unwrap().next().is_none());

        store
            .save_ai_chat(scope, &first, &json!("私有正文"), 2, None)
            .unwrap();
        let chats = Chats::new(&store, scope);
        let file = chats.path(first.id);
        assert!(file.starts_with(dir.path().join("ai-chats")));
        assert!(!file.to_string_lossy().contains("私有"));
        let raw = fs::read_to_string(&file).unwrap();
        assert!(!raw.contains("私有"));
        assert_eq!(raw.lines().count(), 2);
        assert!(
            raw.lines()
                .all(|line| line.starts_with(ENCRYPTED_SECRET_PREFIX))
        );
        assert!(!store.path().exists());

        store
            .save_ai_chat("local", &first, &json!("local"), 1, None)
            .unwrap();
        store
            .save_ai_chat(scope, &second, &json!("second"), 2, None)
            .unwrap();
        assert_eq!(
            store.list_ai_chats(scope).unwrap(),
            [second.clone(), first.clone()]
        );
        let other = ConfigStore::at(store.path());
        first.updated_ms = 3;
        let updated = json!({"turns": ["updated", "回复"]});
        other
            .save_ai_chat(scope, &first, &updated, 2, Some(1))
            .unwrap();
        let renamed = ChatSummary {
            title: "新标题".into(),
            updated_ms: 4,
            ..second.clone()
        };
        other
            .rename_ai_chat(scope, &renamed, second.updated_ms)
            .unwrap();
        assert_eq!(
            store.list_ai_chats(scope).unwrap(),
            [renamed, first.clone()]
        );
        assert_eq!(
            store.load_ai_chat_snapshot(scope, first.id).unwrap(),
            Some((first.clone(), updated))
        );
        assert_eq!(
            store.load_ai_chat(scope, second.id).unwrap(),
            Some(json!("second"))
        );
        other
            .delete_ai_chat(scope, first.id, first.updated_ms)
            .unwrap();
        assert_eq!(store.load_ai_chat(scope, first.id).unwrap(), None);
        assert_eq!(
            store.load_ai_chat("local", first.id).unwrap(),
            Some(json!("local"))
        );
    }

    #[test]
    fn stale_writes_cannot_replace_or_resurrect_a_conversation() {
        let dir = tempfile::tempdir().unwrap();
        let store = ConfigStore::at(dir.path().join("config.json"));
        let previous = summary(1);
        store
            .save_ai_chat("host", &previous, &json!("original"), 10, None)
            .unwrap();
        let other = ConfigStore::at(store.path());
        let renamed = ChatSummary {
            updated_ms: 2,
            title: "new title".into(),
            ..previous.clone()
        };
        store.rename_ai_chat("host", &renamed, 1).unwrap();
        let pending = ChatSummary {
            updated_ms: 3,
            ..previous.clone()
        };
        for result in [
            other.save_ai_chat("host", &pending, &Value::Null, 10, None),
            other.save_ai_chat("host", &pending, &Value::Null, 10, Some(1)),
            other.rename_ai_chat("host", &pending, 1),
            other.delete_ai_chat("host", previous.id, 1),
            other.save_ai_chat("host", &renamed, &Value::Null, 10, Some(2)),
        ] {
            assert!(matches!(result, Err(CoreError::Validation(_))));
        }
        assert_eq!(other.list_ai_chats("host").unwrap(), [renamed]);
        assert_eq!(
            other.load_ai_chat("host", previous.id).unwrap(),
            Some(json!("original"))
        );
        store.delete_ai_chat("host", previous.id, 2).unwrap();
        assert!(!Chats::new(&store, "host").dir.exists());
        assert!(matches!(
            other.save_ai_chat("host", &pending, &json!("queued"), 10, Some(2)),
            Err(CoreError::Validation(_))
        ));
        assert!(other.list_ai_chats("host").unwrap().is_empty());
    }

    #[test]
    fn simultaneous_updates_from_the_same_version_have_one_winner() {
        let dir = tempfile::tempdir().unwrap();
        let store = ConfigStore::at(dir.path().join("config.json"));
        let original = summary(1);
        store
            .save_ai_chat("host", &original, &Value::Null, 10, None)
            .unwrap();
        let winners = std::thread::scope(|threads| {
            let writers = [2, 3].map(|ts| {
                let store = ConfigStore::at(store.path());
                let next = ChatSummary {
                    updated_ms: ts,
                    ..original.clone()
                };
                threads.spawn(move || {
                    match store.save_ai_chat("host", &next, &json!(ts), 10, Some(1)) {
                        Ok(()) => Some(ts),
                        Err(CoreError::Validation(_)) => None,
                        Err(e) => panic!("{e}"),
                    }
                })
            });
            writers
                .into_iter()
                .filter_map(|writer| writer.join().unwrap())
                .collect::<Vec<_>>()
        });
        assert_eq!(winners.len(), 1);
        assert_eq!(
            store.list_ai_chats("host").unwrap()[0].updated_ms,
            winners[0]
        );
        assert_eq!(
            store.load_ai_chat("host", original.id).unwrap(),
            Some(json!(winners[0]))
        );
    }

    #[test]
    fn retention_and_concurrent_writers_preserve_other_conversations() {
        let dir = tempfile::tempdir().unwrap();
        let store = ConfigStore::at(dir.path().join("config.json"));
        let entries: Vec<_> = (1..=8).map(summary).collect();
        std::thread::scope(|threads| {
            for entry in &entries {
                let other = ConfigStore::at(store.path());
                threads.spawn(move || {
                    other
                        .save_ai_chat("host", entry, &json!(entry.updated_ms), 8, None)
                        .unwrap();
                });
            }
        });
        assert_eq!(store.list_ai_chats("host").unwrap().len(), entries.len());
        store
            .save_ai_chat("other", &entries[0], &json!(1), 1, None)
            .unwrap();
        let latest = summary(9);
        store
            .save_ai_chat("host", &latest, &json!(9), 2, None)
            .unwrap();
        assert_eq!(
            store.list_ai_chats("host").unwrap(),
            [latest.clone(), entries[7].clone()]
        );
        store.trim_ai_chats("host", 1).unwrap();
        assert_eq!(store.list_ai_chats("host").unwrap(), [latest]);
        assert_eq!(store.load_ai_chat("host", entries[7].id).unwrap(), None);
        assert_eq!(store.list_ai_chats("other").unwrap(), [entries[0].clone()]);
    }

    #[test]
    fn invalid_or_swapped_records_cannot_replace_a_different_chat() {
        let dir = tempfile::tempdir().unwrap();
        let store = ConfigStore::at(dir.path().join("config.json"));
        let chats = Chats::new(&store, "host");
        let a = summary(1);
        let b = summary(2);
        store
            .save_ai_chat("host", &a, &json!("one"), 10, None)
            .unwrap();
        store
            .save_ai_chat("host", &b, &json!("two"), 10, None)
            .unwrap();
        let original = fs::read_to_string(chats.path(a.id)).unwrap();
        let other = fs::read_to_string(chats.path(b.id)).unwrap();
        let (header, _) = original.split_once('\n').unwrap();
        let (_, body) = other.split_once('\n').unwrap();
        fs::write(chats.path(a.id), format!("{header}\n{body}")).unwrap();
        assert!(store.load_ai_chat("host", a.id).is_err());
        for damaged in [
            other,
            original[..original.len() - 1].to_owned(),
            "{}\n{}".into(),
            "a".repeat(MAX_HEADER + 1),
        ] {
            fs::write(chats.path(a.id), damaged).unwrap();
            assert_eq!(store.list_ai_chats("host").unwrap(), [b.clone()]);
            assert!(store.load_ai_chat("host", a.id).is_err());
        }
        assert_eq!(
            store.load_ai_chat("host", b.id).unwrap(),
            Some(json!("two"))
        );
    }

    #[test]
    fn failed_writes_preserve_the_previous_snapshot_and_missing_key() {
        let dir = tempfile::tempdir().unwrap();
        let store = ConfigStore::at(dir.path().join("config.json"));
        let entry = summary(1);
        store
            .save_ai_chat("host", &entry, &json!("saved"), 10, None)
            .unwrap();
        let path = Chats::new(&store, "host").path(entry.id);
        let original = fs::read(&path).unwrap();
        let entry = ChatSummary {
            updated_ms: 2,
            title: "a".repeat(MAX_HEADER),
            ..entry
        };
        let too_big = Value::String("x".repeat(MAX_JSON));
        assert!(
            store
                .save_ai_chat("host", &entry, &too_big, 1, Some(1))
                .is_err()
        );
        assert!(store.rename_ai_chat("host", &entry, 1).is_err());
        let entry = ChatSummary {
            updated_ms: 2,
            title: "ok".into(),
            ..entry
        };
        let key = dir.path().join(".secret.key");
        fs::remove_file(&key).unwrap();
        assert!(
            store
                .save_ai_chat("host", &entry, &Value::Null, 10, Some(1))
                .is_err()
        );
        assert!(
            store
                .save_ai_chat("other", &summary(2), &Value::Null, 10, None)
                .is_err()
        );
        assert!(!key.exists());
        assert_eq!(fs::read(&path).unwrap(), original);
    }
}
