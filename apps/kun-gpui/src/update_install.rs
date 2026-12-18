//! Installation starts only after signature verification and explicit approval.
//! Keep a separate private copy: the downloader can remove its cache at any
//! time without changing what the installer will consume.
use std::fs::{self, File, OpenOptions};
use std::io::Read;
#[cfg(unix)]
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

use sha2::{Digest, Sha256};
use tempfile::TempDir;

#[cfg(target_os = "macos")]
mod macos;
#[cfg(unix)]
mod unix;
#[cfg(windows)]
mod windows;

pub(crate) struct Prepared {
    directory: TempDir,
    helper: Command,
}

/// Called from the background worker with the hash in the signed release
/// manifest, never a digest computed from an untrusted local file.
pub(crate) fn prepare(package: &Path, _version: &str, sha256: &str) -> Result<Prepared, String> {
    #[cfg(target_os = "macos")]
    return macos::prepare(package, _version, sha256);
    #[cfg(target_os = "linux")]
    return unix::prepare_appimage(package, sha256);
    #[cfg(windows)]
    return windows::prepare(package, sha256);
    #[allow(unreachable_code)]
    Err("此平台请从 GitHub Releases 手动安装更新。".into())
}

/// Spawn first so a launch failure leaves the existing application running.
/// The helper waits for normal application exit before touching the target.
pub(crate) fn launch(mut prepared: Prepared) -> Result<(), String> {
    prepared
        .helper
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("无法启动更新安装器，请手动安装。{e}"))?;
    let _ = prepared.directory.keep();
    Ok(())
}

/// Acknowledge the new process only after the application initializes its UI.
/// A plain startup, including the daemon, never writes to the helper.
pub(crate) fn ready() {
    #[cfg(unix)]
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--kun-update-started")) {
        let _ = writeln!(std::io::stdout().lock(), "KUNTERMINAL_READY");
    }
}

fn stage(package: &Path, copy: &Path, expected: &str) -> Result<(), String> {
    if expected.len() != 64
        || !expected.bytes().all(|b| b.is_ascii_hexdigit())
        || !fs::symlink_metadata(package).is_ok_and(|m| m.is_file())
    {
        return Err("无效的更新包或校验值。".into());
    }
    let source = File::open(package).map_err(|e| format!("无法读取更新包。{e}"))?;
    // Bound the copy even if the cached file is concurrently replaced or
    // extended between the download check and the installation prompt.
    let mut source = source.take(256 * 1024 * 1024 + 1);
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(copy)
        .map_err(|e| format!("无法创建临时更新文件。{e}"))?;
    std::io::copy(&mut source, &mut file)
        .and_then(|_| file.sync_all())
        .map_err(|e| format!("无法写入更新包，请检查磁盘空间。{e}"))?;
    drop(file);
    if !digest(copy)?.eq_ignore_ascii_case(expected) {
        return Err("更新包校验失败，请重新下载。".into());
    }
    Ok(())
}

fn digest(path: &Path) -> Result<String, String> {
    let mut file = File::open(path).map_err(|e| format!("无法读取更新文件。{e}"))?;
    let mut hash = Sha256::new();
    let mut block = [0; 64 * 1024];
    loop {
        let n = file
            .read(&mut block)
            .map_err(|e| format!("更新文件校验失败。{e}"))?;
        if n == 0 {
            return Ok(format!("{:x}", hash.finalize()));
        }
        hash.update(&block[..n]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_copy_must_match_the_authenticated_digest() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("source");
        let file = dir.path().join("copy");
        fs::write(&source, "payload").unwrap();
        let expected = digest(&source).unwrap();
        stage(&source, &file, &expected).unwrap();
        fs::write(&source, "tampered").unwrap();
        assert_eq!(fs::read(&file).unwrap(), b"payload");
        assert!(stage(&source, &file, &expected).is_err());
        assert!(stage(&source, &dir.path().join("other"), &expected).is_err());
        assert_eq!(fs::read(&file).unwrap(), b"payload");
    }
}
