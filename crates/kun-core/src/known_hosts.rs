use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

use russh::keys::known_hosts::{known_host_keys_path, learn_known_hosts_path};
use russh::keys::{HashAlg, PublicKey};

use crate::session::CoreError;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HostKeyCheckResult {
    Matched,
    Unknown {
        host: String,
        port: u16,
        key_type: String,
        fingerprint: String,
    },
    Mismatch {
        host: String,
        port: u16,
        key_type: String,
        fingerprint: String,
    },
}

pub fn default_known_hosts_path() -> PathBuf {
    let base = dirs::config_dir().unwrap_or_else(|| PathBuf::from("."));
    base.join("KunTerminal").join("known_hosts")
}

pub fn format_fingerprint(pubkey: &PublicKey) -> String {
    pubkey.fingerprint(HashAlg::Sha256).to_string()
}

pub fn normalize_fingerprint(fp: &str) -> String {
    fp.trim().trim_start_matches("SHA256:").trim().to_string()
}

pub fn check_known_host_at(
    path: &Path,
    host: &str,
    port: u16,
    pubkey: &PublicKey,
) -> Result<HostKeyCheckResult, CoreError> {
    let key_type = pubkey.algorithm().as_str().to_string();
    let fingerprint = format_fingerprint(pubkey);

    if !path.exists() {
        return Ok(HostKeyCheckResult::Unknown {
            host: host.to_string(),
            port,
            key_type,
            fingerprint,
        });
    }

    let recorded = known_host_keys_path(host, port, path)
        .map_err(|err| CoreError::Ssh(format!("failed to read known_hosts: {err}")))?;

    if recorded.is_empty() {
        return Ok(HostKeyCheckResult::Unknown {
            host: host.to_string(),
            port,
            key_type,
            fingerprint,
        });
    }

    if recorded.iter().any(|(_, k)| k == pubkey) {
        return Ok(HostKeyCheckResult::Matched);
    }

    Ok(HostKeyCheckResult::Mismatch {
        host: host.to_string(),
        port,
        key_type,
        fingerprint,
    })
}

pub fn accept_known_host_at(
    path: &Path,
    host: &str,
    port: u16,
    pubkey: &PublicKey,
) -> Result<(), CoreError> {
    remove_known_host_at(path, host, port)?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|err| CoreError::Ssh(format!("create known_hosts dir: {err}")))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(parent, fs::Permissions::from_mode(0o700));
        }
    }
    learn_known_hosts_path(host, port, pubkey, path)
        .map_err(|err| CoreError::Ssh(format!("write known_hosts: {err}")))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
    }
    Ok(())
}

pub fn remove_known_host_at(path: &Path, host: &str, port: u16) -> Result<(), CoreError> {
    if !path.exists() {
        return Ok(());
    }
    let content = fs::read_to_string(path)
        .map_err(|err| CoreError::Ssh(format!("read known_hosts: {err}")))?;

    let target = normalize_target(host, port);
    let mut kept: Vec<&str> = Vec::new();
    let mut removed = false;

    for line in content.lines() {
        if known_hosts_line_matches(line, &target) {
            removed = true;
            continue;
        }
        kept.push(line);
    }

    if !removed {
        return Ok(());
    }

    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|err| CoreError::Ssh(format!("create known_hosts dir: {err}")))?;
    }

    let tmp_path = path.with_extension("tmp");
    {
        let mut file = OpenOptions::new()
            .create(true)
            .truncate(true)
            .write(true)
            .open(&tmp_path)
            .map_err(|err| CoreError::Ssh(format!("open temp known_hosts: {err}")))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = file.set_permissions(fs::Permissions::from_mode(0o600));
        }
        for line in kept {
            writeln!(file, "{line}")
                .map_err(|err| CoreError::Ssh(format!("write temp known_hosts: {err}")))?;
        }
        file.flush()
            .map_err(|err| CoreError::Ssh(format!("flush temp known_hosts: {err}")))?;
    }

    fs::rename(&tmp_path, path)
        .map_err(|err| CoreError::Ssh(format!("replace known_hosts: {err}")))?;
    Ok(())
}

fn normalize_target(host: &str, port: u16) -> String {
    let h = host.trim();
    if port == 0 || port == 22 {
        h.to_string()
    } else {
        format!("{h}:{port}")
    }
}

fn known_hosts_line_matches(line: &str, target: &str) -> bool {
    let trimmed = line.trim();
    if trimmed.is_empty() || trimmed.starts_with('#') {
        return false;
    }
    let Some(hosts_field) = trimmed.split_whitespace().next() else {
        return false;
    };
    hosts_field
        .split(',')
        .any(|token| normalize_known_host_token(token) == target)
}

fn normalize_known_host_token(token: &str) -> String {
    let value = token.trim();
    if let Some(rest) = value.strip_prefix('[')
        && let Some((host, port_part)) = rest.split_once("]:")
    {
        if port_part == "22" {
            return host.to_string();
        }
        return format!("{host}:{port_part}");
    }
    if let Some((host, port_part)) = value.rsplit_once(':')
        && !host.contains(':')
        && port_part == "22"
    {
        return host.to_string();
    }
    value.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use russh::keys::parse_public_key_base64;

    const KEY_A: &str = "AAAAC3NzaC1lZDI1NTE5AAAAIGfH6hTw4iDTq6kvxDW9xzzrmx6f2yJH9nMh1Mmd9gJZ";
    const KEY_B: &str = "AAAAC3NzaC1lZDI1NTE5AAAAILIG2T/B0l0gaqj3puu510tu9N1OkQ4znY3LYuEm5zCF";

    #[test]
    fn rejects_unknown_without_creating_file_then_accepts_and_detects_mismatch() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("known_hosts");
        let key_a = parse_public_key_base64(KEY_A).unwrap();
        let key_b = parse_public_key_base64(KEY_B).unwrap();

        let res = check_known_host_at(&path, "example.com", 2222, &key_a).unwrap();
        assert!(matches!(
            res,
            HostKeyCheckResult::Unknown { port: 2222, .. }
        ));
        assert!(!path.exists(), "known_hosts must not be created on reject");

        accept_known_host_at(&path, "example.com", 2222, &key_a).unwrap();
        assert!(path.exists());

        let matched = check_known_host_at(&path, "example.com", 2222, &key_a).unwrap();
        assert_eq!(matched, HostKeyCheckResult::Matched);

        let mismatch = check_known_host_at(&path, "example.com", 2222, &key_b).unwrap();
        assert!(matches!(
            mismatch,
            HostKeyCheckResult::Mismatch { port: 2222, .. }
        ));

        // Accepting new key replaces stale entry cleanly.
        accept_known_host_at(&path, "example.com", 2222, &key_b).unwrap();
        assert_eq!(
            check_known_host_at(&path, "example.com", 2222, &key_b).unwrap(),
            HostKeyCheckResult::Matched
        );

        // Removing clears entry cleanly.
        remove_known_host_at(&path, "example.com", 2222).unwrap();
        assert!(matches!(
            check_known_host_at(&path, "example.com", 2222, &key_b).unwrap(),
            HostKeyCheckResult::Unknown { .. }
        ));
    }
}
