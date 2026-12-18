// History is opt-in. Never persist terminal output, active sessions or PTY
// input, and keep this data separate from config backups and diagnostics.
use std::{fs, io::Write, path::PathBuf};

use gpui_kit::{App, Global};
use kun_core::{ENCRYPTED_SECRET_PREFIX, decrypt_secret, encrypt_secret};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::persistence::DesktopRuntime;

const MAX_ENTRIES: usize = 500;
const MAX_DISK_BYTES: u64 = 8 * 1024 * 1024;

#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct Block {
    pub id: Uuid,
    pub command: String,
    pub host: String,
    pub connection: Option<String>,
    pub started: i64,
    pub elapsed_ms: u64,
    pub exit: Option<i32>,
    pub starred: bool,
    #[serde(skip)]
    pub session: String,
    #[serde(skip)]
    pub output: Option<String>,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct History {
    pub enabled: bool,
    pub exclude: String,
    pub entries: Vec<Block>,
    #[serde(skip)]
    pub failed: bool,
    #[serde(skip)]
    pub read_only: bool,
    #[serde(skip)]
    pub generation: usize,
    #[serde(skip)]
    directory: Option<PathBuf>,
}

impl Global for History {}

impl History {
    pub fn init(cx: &mut App) {
        if cx.has_global::<Self>() {
            return;
        }
        let directory = cx
            .try_global::<DesktopRuntime>()
            .map(|runtime| runtime.config.config_dir().to_owned());
        cx.set_global(Self::load(directory));
    }

    fn load(directory: Option<PathBuf>) -> Self {
        let Some(dir) = directory else {
            return Self::default();
        };
        let path = dir.join("command-history.enc");
        let mut data = if path.try_exists().unwrap_or(true) {
            (|| {
                if fs::metadata(&path).ok()?.len() > MAX_DISK_BYTES {
                    return None;
                }
                let raw = fs::read_to_string(&path).ok()?;
                if !raw.starts_with(ENCRYPTED_SECRET_PREFIX) {
                    return None;
                }
                let json = decrypt_secret(&dir, &raw).ok()?;
                serde_json::from_str::<Self>(&json).ok()
            })()
            .unwrap_or_else(|| Self {
                failed: true,
                read_only: true,
                ..Self::default()
            })
        } else {
            Self::default()
        };
        data.entries.truncate(MAX_ENTRIES);
        data.directory = Some(dir);
        data
    }

    fn save(&mut self) {
        if self.read_only {
            return;
        }
        let Some(dir) = &self.directory else { return };
        self.failed = (|| {
            // Never replace an existing log by silently generating another
            // master key when the original is temporarily unavailable.
            if dir.join("command-history.enc").try_exists().ok()?
                && !dir.join(".secret.key").is_file()
            {
                return None;
            }
            let json = serde_json::to_string(self).ok()?;
            let raw = encrypt_secret(dir, &json).ok()?;
            if raw.len() as u64 > MAX_DISK_BYTES {
                return None;
            }
            let mut file = tempfile::NamedTempFile::new_in(dir).ok()?;
            file.write_all(raw.as_bytes()).ok()?;
            file.flush().ok()?;
            file.persist(dir.join("command-history.enc")).ok()?;
            Some(())
        })()
        .is_none();
    }

    pub fn configure(&mut self, enabled: bool, exclude: String) {
        if self.read_only {
            return;
        }
        self.enabled = enabled;
        self.exclude = exclude;
        self.generation += 1;
        self.save();
    }

    pub fn clear(&mut self) {
        self.generation += 1;
        self.entries.clear();
        self.save();
    }

    pub fn remove(&mut self, id: Uuid) {
        self.entries.retain(|entry| entry.id != id);
        self.save();
    }

    pub fn star(&mut self, id: Uuid) {
        if let Some(block) = self.entries.iter_mut().find(|entry| entry.id == id) {
            block.starred = !block.starred;
            self.save();
        }
    }

    pub(super) fn push(&mut self, block: Block) {
        if !self.enabled || !allowed(&block.command, &self.exclude) {
            return;
        }
        self.entries.insert(0, block);
        self.entries.truncate(MAX_ENTRIES);
        self.save();
    }
}

// Prefer dropping a command over retaining a partially redacted credential
// which might later be pasted back into a different shell.
pub(super) fn sensitive(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    [
        "password",
        "passwd",
        "passphrase",
        "--pass",
        "--auth",
        "--proxy-user",
        "--from-literal",
        "--header",
        "access_key",
        "access-key",
        "secret",
        "token",
        "api_key",
        "apikey",
        "api-key",
        "authorization",
        "bearer ",
        "cookie",
        "private key",
        "id_rsa",
        "id_ed25519",
        ".env",
        "-----begin",
        "ghp_",
        "github_pat_",
        "sk-",
        "xoxb-",
        "密码",
        "口令",
        "验证码",
        "密钥",
        "kun:",
        "kunsu",
        "__kun_",
        "enc:v1:",
    ]
    .iter()
    .any(|hint| lower.contains(hint))
        || lower.split_whitespace().any(|w| {
            (w.contains("://") && w.contains('@'))
                || (w.len() >= 32
                    && w.bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"+/=_-".contains(&b)))
        })
}

pub(super) fn allowed(command: &str, exclude: &str) -> bool {
    if command.is_empty()
        || command.len() > 2048
        || command.starts_with(char::is_whitespace)
        || command.chars().any(|c| c.is_control() && c != '\n')
        || sensitive(command)
    {
        return false;
    }
    let lower = command.to_ascii_lowercase();
    if exclude
        .split([',', '，'])
        .map(str::trim)
        .any(|word| !word.is_empty() && lower.contains(&word.to_ascii_lowercase()))
    {
        return false;
    }
    let first = lower.split_whitespace().next().unwrap_or("");
    if first.is_empty()
        || first.contains('=')
        || !first
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"./_-~:".contains(&b))
    {
        return false;
    }
    let network = lower.contains("curl ") || lower.contains("wget ");
    let container = lower.contains("docker ") || lower.contains("podman ");
    !lower.split([' ', '\n', ';', '|', '&']).any(|w| {
        matches!(
            w.rsplit('/').next(),
            Some(
                "su" | "sudo"
                    | "doas"
                    | "ssh"
                    | "sshpass"
                    | "login"
                    | "passwd"
                    | "export"
                    | "env"
                    | "printenv"
                    | "set"
                    | "read"
                    | "mysql"
                    | "psql"
                    | "redis-cli"
                    | "history"
                    | "security"
                    | "openssl"
                    | "gpg"
                    | "aws"
                    | "vault"
            )
        ) || w == "--user"
            || (container && w.starts_with("-p"))
            || (network && (w.starts_with("-u") || w.starts_with("-h")))
            || w.starts_with("--user=")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(command: &str) -> Block {
        Block {
            id: Uuid::new_v4(),
            command: command.into(),
            host: "Demo".into(),
            connection: Some("demo".into()),
            started: 10,
            elapsed_ms: 420,
            exit: Some(0),
            starred: false,
            session: "session".into(),
            output: Some("in-memory-only".into()),
        }
    }

    #[test]
    fn starts_disabled_and_persists_only_encrypted_metadata() {
        let dir = tempfile::tempdir().unwrap();
        let load = || History::load(Some(dir.path().to_owned()));
        let mut log = load();
        assert!(!log.enabled);
        log.push(entry("pwd"));
        assert!(dir.path().read_dir().unwrap().next().is_none());
        log.configure(true, "private".into());
        for command in ["echo good", "echo private", "ls .env"] {
            log.push(entry(command));
        }
        assert_eq!(log.entries.len(), 1);
        let id = log.entries[0].id;
        log.star(id);
        let stored = fs::read_to_string(dir.path().join("command-history.enc")).unwrap();
        assert!(stored.starts_with(ENCRYPTED_SECRET_PREFIX));
        assert!(!stored.contains("echo good"));
        let decrypted = decrypt_secret(dir.path(), &stored).unwrap();
        assert!(!decrypted.contains("in-memory-only"));
        let mut reopened = load();
        let block = &reopened.entries[0];
        assert!(block.starred && block.output.is_none() && block.session.is_empty());
        assert_eq!(block.command, "echo good");
        reopened.remove(id);
        assert!(load().entries.is_empty());
        reopened.push(entry("pwd"));
        reopened.clear();
        assert!(load().entries.is_empty());
    }

    #[test]
    fn unreadable_logs_cannot_be_replaced_with_a_fresh_key() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("command-history.enc");
        fs::write(&path, "enc:v1:invalid-data").unwrap();
        let mut history = History::load(Some(dir.path().to_owned()));
        history.configure(true, String::new());
        history.clear();
        assert!(history.failed && history.read_only && !history.enabled);
        assert_eq!(fs::read_to_string(path).unwrap(), "enc:v1:invalid-data");
        assert!(!dir.path().join(".secret.key").exists());
    }

    #[test]
    fn history_retains_only_the_latest_commands() {
        let mut log = History::default();
        log.configure(true, String::new());
        for i in 0..MAX_ENTRIES + 2 {
            log.push(entry(&format!("echo {i}")));
        }
        assert_eq!(log.entries.len(), MAX_ENTRIES);
        assert_eq!(log.entries.last().unwrap().command, "echo 2");
    }
}
