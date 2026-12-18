//! Signed stable releases. Both entry points block and belong on a worker.
//! Authenticate the exact manifest bytes before trusting any of its fields.
#[cfg(test)]
mod tests;
mod transport;

use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use base64::{Engine, engine::general_purpose::STANDARD};
use ed25519_dalek::{Signature, VerifyingKey};
use semver::Version;
use serde::Deserialize;
use sha2::{Digest, Sha256};

const RELEASES: &str = "https://github.com/laynotes/KunTerminal/releases";
const MANIFEST_LIMIT: u64 = 128 * 1024;
// Ed25519 verifies a complete message. Keep the allocation bounded even if
// Content-Length is missing or the release pipeline publishes a wrong size.
const PACKAGE_LIMIT: u64 = 256 * 1024 * 1024;
const CANCELLED: &str = "已取消下载";
const INVALID_KEY: &str = "未配置有效的更新公钥，已禁用在线更新。";

#[derive(Debug, Clone)]
pub struct Update {
    pub version: String,
    pub notes: String,
    pub pub_date: String,
    pub daemon_protocol: u16,
    pub size: u64,
    pub sha256: String,
    url: String,
    signature: Signature,
}

#[derive(Deserialize)]
struct Manifest {
    version: String,
    notes: String,
    pub_date: String,
    #[serde(default)]
    daemon_protocol: u16,
    platforms: BTreeMap<String, Asset>,
}

#[derive(Deserialize)]
struct Asset {
    url: String,
    signature: String,
    sha256: String,
    size: u64,
    format: String,
}

fn decode<const N: usize>(value: &str) -> Option<[u8; N]> {
    let value = value.trim();
    if value.len() != N.div_ceil(3) * 4 {
        return None;
    }
    STANDARD.decode(value).ok()?.try_into().ok()
}

fn key(encoded: &str) -> Result<VerifyingKey, String> {
    decode(encoded)
        .and_then(|bytes| VerifyingKey::from_bytes(&bytes).ok())
        .filter(|key| {
            let point = key.to_edwards();
            !key.is_weak()
                && point.is_torsion_free()
                && point.compress().to_bytes() == key.to_bytes()
        })
        .ok_or_else(|| INVALID_KEY.into())
}

pub fn valid_public_key(encoded: &str) -> bool {
    key(encoded).is_ok()
}

fn parse_signature(encoded: &str) -> Result<Signature, String> {
    decode(encoded)
        .map(|bytes| Signature::from_bytes(&bytes))
        .ok_or_else(|| "更新签名格式无效。".into())
}

fn platform() -> Result<(&'static str, &'static str, &'static str), String> {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("macos", "aarch64") => Ok(("macos-aarch64", "app-zip", ".zip")),
        ("macos", "x86_64") => Ok(("macos-x86_64", "app-zip", ".zip")),
        ("windows", "x86_64") => Ok(("windows-x86_64", "nsis", ".exe")),
        ("linux", "x86_64") => Ok(("linux-x86_64", "appimage", ".AppImage")),
        _ => Err("当前平台暂不支持在线更新，请从 GitHub Releases 手动安装。".into()),
    }
}

pub fn verify_manifest(
    bytes: &[u8],
    signature: &str,
    current: &str,
    public_key: &str,
) -> Result<Option<Update>, String> {
    if bytes.len() as u64 > MANIFEST_LIMIT {
        return Err("更新清单过大。".into());
    }
    key(public_key)?
        .verify_strict(bytes, &parse_signature(signature)?)
        .map_err(|_| "更新清单签名验证失败。")?;
    let mut manifest: Manifest =
        serde_json::from_slice(bytes).map_err(|_| "更新清单格式不正确。")?;
    let installed = Version::parse(current).map_err(|_| "无法识别当前应用版本。")?;
    let version = Version::parse(&manifest.version).map_err(|_| "无法识别更新版本。")?;
    if !version.pre.is_empty() || !version.build.is_empty() {
        return Err("稳定版更新清单包含非正式版本。".into());
    }
    if !version.cmp_precedence(&installed).is_gt() {
        return Ok(None);
    }
    if manifest.pub_date.parse::<jiff::Timestamp>().is_err() {
        return Err("更新清单中的发布日期无效。".into());
    }
    let (target, format, extension) = platform()?;
    let asset = manifest
        .platforms
        .remove(target)
        .ok_or_else(|| format!("本次发布没有适用于 {target} 的更新包。"))?;
    if asset.format != format || !(1..=PACKAGE_LIMIT).contains(&asset.size) {
        return Err("更新包格式或大小不受支持。".into());
    }
    if asset.sha256.len() != 64
        || !asset
            .sha256
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9'|b'a'..=b'f'))
    {
        return Err("更新包 SHA-256 格式无效。".into());
    }
    // Exactly one filename in the signed version's public release. Do not
    // accept path escapes, query strings, fragments or alternate origins.
    let prefix = format!("{RELEASES}/download/v{version}/");
    if !asset.url.strip_prefix(&prefix).is_some_and(|name| {
        name.len() <= 255
            && name
                .as_bytes()
                .first()
                .is_some_and(u8::is_ascii_alphanumeric)
            && name.ends_with(extension)
            && name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._-+".contains(&b))
    }) {
        return Err("更新包下载地址与版本或平台不匹配。".into());
    }
    Ok(Some(Update {
        version: manifest.version,
        notes: manifest.notes,
        pub_date: manifest.pub_date,
        daemon_protocol: manifest.daemon_protocol,
        size: asset.size,
        sha256: asset.sha256,
        url: asset.url,
        signature: parse_signature(&asset.signature)?,
    }))
}

/// No stable release yet (404 on the initial feed) is a normal first-run state.
pub fn check(current: &str, public_key: &str) -> Result<Option<Update>, String> {
    key(public_key)?;
    platform()?;
    let location = format!("{RELEASES}/latest/download/latest.json");
    transport::run(Duration::from_secs(45), async {
        let client = transport::Client::new()?;
        let Some(bytes) = client.get(&location, MANIFEST_LIMIT, |_| {}).await? else {
            return Ok(None);
        };
        let sig = client
            .get(&format!("{location}.sig"), 256, |_| {})
            .await?
            .ok_or("GitHub 缺少更新清单签名。")?;
        let signature = std::str::from_utf8(&sig).map_err(|_| "更新签名格式无效。")?;
        verify_manifest(&bytes, signature, current, public_key)
    })
}

pub fn download(
    update: &Update,
    public_key: &str,
    directory: &Path,
    cancelled: &AtomicBool,
    progress: impl Fn(u64),
) -> Result<PathBuf, String> {
    key(public_key)?;
    if cancelled.load(Ordering::Relaxed) {
        return Err(CANCELLED.into());
    }
    let bytes = transport::run(Duration::from_secs(15 * 60), async {
        let client = transport::Client::new()?;
        tokio::select! {
            result = client.get(&update.url, update.size.min(PACKAGE_LIMIT), progress) =>
                result?.ok_or_else(|| "GitHub 上找不到该版本的更新包。".into()),
            _ = async {
                while !cancelled.load(Ordering::Relaxed) {
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
            } => Err(CANCELLED.into()),
        }
    })?;
    store_verified(update, public_key, &bytes, directory, cancelled)
}

/// Check the asset's signed length and SHA-256, then its detached signature.
/// This is shared with the offline release verification tool.
pub fn verify_package(update: &Update, public_key: &str, bytes: &[u8]) -> Result<(), String> {
    let key = key(public_key)?;
    if bytes.len() as u64 != update.size || format!("{:x}", Sha256::digest(bytes)) != update.sha256
    {
        return Err("更新包大小或 SHA-256 校验失败。".into());
    }
    key.verify_strict(bytes, &update.signature)
        .map_err(|_| "更新包签名验证失败。")?;
    Ok(())
}

fn store_verified(
    update: &Update,
    public_key: &str,
    bytes: &[u8],
    directory: &Path,
    cancelled: &AtomicBool,
) -> Result<PathBuf, String> {
    verify_package(update, public_key, bytes)?;
    if cancelled.load(Ordering::Relaxed) {
        return Err(CANCELLED.into());
    }
    // The GUI owns a private TempDir. Never expose unverified or partial
    // files to the installer, and do not derive the destination from the URL.
    let destination = directory.join(format!("KunTerminal-update{}", platform()?.2));
    let mut file =
        tempfile::NamedTempFile::new_in(directory).map_err(|_| "无法创建更新临时文件。")?;
    file.write_all(bytes)
        .and_then(|_| file.as_file().sync_all())
        .map_err(|_| "无法保存更新包，请检查磁盘空间。")?;
    if cancelled.load(Ordering::Relaxed) {
        return Err(CANCELLED.into());
    }
    file.persist_noclobber(&destination)
        .map_err(|_| "无法保存更新包，请检查目录权限。")?;
    Ok(destination)
}
