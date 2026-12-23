use std::fs;
use std::path::Path;

use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes256Gcm, Nonce};
use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use kun_proto::{AIProviderSettings, CommandState, Connection, Settings};
use rand::RngCore;
use thiserror::Error;

pub const ENCRYPTED_SECRET_PREFIX: &str = "enc:v1:";
const KEY_FILE_NAME: &str = ".secret.key";
const KEY_LEN: usize = 32;
const NONCE_LEN: usize = 12;

#[derive(Debug, Error)]
pub enum SecretError {
    #[error("secret key io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("invalid secret key length (expected {KEY_LEN}, got {0})")]
    InvalidKeyLength(usize),
    #[error("decode encrypted secret: {0}")]
    Decode(#[from] base64::DecodeError),
    #[error("encrypted secret is too short")]
    TooShort,
    #[error("encrypt secret failed")]
    EncryptFailed,
    #[error("decrypt secret failed")]
    DecryptFailed,
    #[error("decrypted secret is not valid utf-8")]
    InvalidUtf8(#[from] std::string::FromUtf8Error),
}

fn load_secret_key_readonly(config_dir: &Path) -> Result<Option<[u8; KEY_LEN]>, SecretError> {
    let key_path = config_dir.join(KEY_FILE_NAME);
    if !key_path.exists() {
        return Ok(None);
    }
    let raw = fs::read(&key_path)?;
    if raw.len() != KEY_LEN {
        return Err(SecretError::InvalidKeyLength(raw.len()));
    }
    let mut key = [0u8; KEY_LEN];
    key.copy_from_slice(&raw);
    Ok(Some(key))
}

fn load_or_create_secret_key(config_dir: &Path) -> Result<[u8; KEY_LEN], SecretError> {
    if let Some(existing) = load_secret_key_readonly(config_dir)? {
        return Ok(existing);
    }

    fs::create_dir_all(config_dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(config_dir, fs::Permissions::from_mode(0o700));
    }

    let mut key = [0u8; KEY_LEN];
    rand::thread_rng().fill_bytes(&mut key);

    let key_path = config_dir.join(KEY_FILE_NAME);
    fs::write(&key_path, key)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&key_path, fs::Permissions::from_mode(0o600));
    }
    Ok(key)
}

/// Encrypts plaintext using legacy `enc:v1:` AES-256-GCM compatible with Go `secrets.go`.
pub fn encrypt_secret(config_dir: &Path, value: &str) -> Result<String, SecretError> {
    if value.is_empty() || value.starts_with(ENCRYPTED_SECRET_PREFIX) {
        return Ok(value.to_string());
    }
    encrypt_plaintext(config_dir, value)
}

/// Always seal new input, including a literal password that starts with `enc:v1:`.
pub(crate) fn encrypt_plaintext(config_dir: &Path, value: &str) -> Result<String, SecretError> {
    let key = load_or_create_secret_key(config_dir)?;
    let cipher = Aes256Gcm::new_from_slice(&key).map_err(|_| SecretError::EncryptFailed)?;

    let mut nonce_bytes = [0u8; NONCE_LEN];
    rand::thread_rng().fill_bytes(&mut nonce_bytes);
    let nonce = Nonce::from_slice(&nonce_bytes);

    let ciphertext = cipher
        .encrypt(nonce, value.as_bytes())
        .map_err(|_| SecretError::EncryptFailed)?;

    let mut combined = Vec::with_capacity(NONCE_LEN + ciphertext.len());
    combined.extend_from_slice(&nonce_bytes);
    combined.extend_from_slice(&ciphertext);

    Ok(format!(
        "{ENCRYPTED_SECRET_PREFIX}{}",
        BASE64.encode(combined)
    ))
}

/// Decrypts legacy `enc:v1:` AES-256-GCM secret without creating `.secret.key` if missing.
pub fn decrypt_secret(config_dir: &Path, value: &str) -> Result<String, SecretError> {
    if value.is_empty() || !value.starts_with(ENCRYPTED_SECRET_PREFIX) {
        return Ok(value.to_string());
    }
    let key = load_secret_key_readonly(config_dir)?.ok_or(SecretError::DecryptFailed)?;
    let cipher = Aes256Gcm::new_from_slice(&key).map_err(|_| SecretError::DecryptFailed)?;

    let encoded = value.trim_start_matches(ENCRYPTED_SECRET_PREFIX);
    let raw = BASE64.decode(encoded)?;
    if raw.len() < NONCE_LEN {
        return Err(SecretError::TooShort);
    }

    let (nonce_bytes, ciphertext) = raw.split_at(NONCE_LEN);
    let nonce = Nonce::from_slice(nonce_bytes);
    let plain = cipher
        .decrypt(nonce, ciphertext)
        .map_err(|_| SecretError::DecryptFailed)?;

    Ok(String::from_utf8(plain)?)
}

pub fn redact_connection(mut conn: Connection) -> Connection {
    conn.password.clear();
    conn.passphrase.clear();
    conn
}

pub(crate) fn redact_command_secrets(state: &mut CommandState) {
    for command in &mut state.commands {
        for step in &mut command.steps {
            if step.secret {
                step.send.clear();
            }
        }
        if let Some(switch) = &mut command.switch_user {
            switch.has_password |= !switch.password.is_empty();
            switch.password.clear();
        }
    }
}

pub fn redact_settings(mut settings: Settings) -> Settings {
    redact_ai_settings(&mut settings.ai);
    settings
}

pub(crate) fn redact_ai_settings(ai: &mut AIProviderSettings) {
    ai.has_openai_api_key |= !ai.openai_api_key.trim().is_empty();
    ai.openai_api_key.clear();
    for entry in &mut ai.providers {
        entry.has_api_key |= !entry.api_key.trim().is_empty();
        entry.api_key.clear();
        for value in entry.custom_headers.values_mut() {
            value.clear();
        }
    }
}

pub fn resolve_connection_secrets(mut conn: Connection, stored: Option<&Connection>) -> Connection {
    if let Some(saved) = stored {
        if conn.password.is_empty() {
            conn.password = saved.password.clone();
        }
        if conn.passphrase.is_empty() {
            conn.passphrase = saved.passphrase.clone();
        }
    }
    conn
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encrypt_decrypt_roundtrip_matches_legacy_format() {
        let dir = tempfile::tempdir().unwrap();
        let plain = "super-secret-passphrase-123!";
        let sealed = encrypt_secret(dir.path(), plain).unwrap();
        assert!(sealed.starts_with(ENCRYPTED_SECRET_PREFIX));
        assert_ne!(sealed, plain);

        // Idempotent when already encrypted.
        assert_eq!(encrypt_secret(dir.path(), &sealed).unwrap(), sealed);

        let unsealed = decrypt_secret(dir.path(), &sealed).unwrap();
        assert_eq!(unsealed, plain);
    }

    #[test]
    fn rejects_short_or_corrupted_ciphertext() {
        let dir = tempfile::tempdir().unwrap();
        let _ = encrypt_secret(dir.path(), "seed").unwrap();

        assert!(matches!(
            decrypt_secret(dir.path(), "enc:v1:AAAA"),
            Err(SecretError::TooShort)
        ));
        assert!(matches!(
            decrypt_secret(dir.path(), "enc:v1:AAAAAAAAAAAAAAAAAAAAAA=="),
            Err(SecretError::DecryptFailed)
        ));
    }

    #[test]
    fn redact_and_resolve_connection_secrets_work() {
        let mut conn = Connection {
            id: "c1".to_string(),
            name: "Web".to_string(),
            host: "10.0.0.2".to_string(),
            username: "root".to_string(),
            password: "pw".to_string(),
            passphrase: "pp".to_string(),
            ..Default::default()
        };
        let redacted = redact_connection(conn.clone());
        assert!(redacted.password.is_empty());
        assert!(redacted.passphrase.is_empty());

        let restored = resolve_connection_secrets(redacted, Some(&conn));
        assert_eq!(restored.password, "pw");
        assert_eq!(restored.passphrase, "pp");

        conn.password = "new-pw".to_string();
        let overridden = resolve_connection_secrets(conn, Some(&restored));
        assert_eq!(overridden.password, "new-pw");
    }
}
