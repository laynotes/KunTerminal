//! Signed stable releases. Both entry points block and belong on a worker.
//! Authenticate the exact manifest bytes before trusting any of its fields.
#[cfg(test)]
mod tests;
pub mod mirrors;
mod transport;

use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use base64::{Engine, engine::general_purpose::STANDARD};
use ed25519_dalek::{Signature, VerifyingKey};
use mirrors::Mirror;
use semver::Version;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use tokio::time::timeout;

const RELEASES: &str = "https://github.com/laynotes/KunTerminal/releases";
const MANIFEST_LIMIT: u64 = 128 * 1024;
// Ed25519 verifies a complete message. Keep the allocation bounded even if
// Content-Length is missing or the release pipeline publishes a wrong size.
const PACKAGE_LIMIT: u64 = 256 * 1024 * 1024;
const CANCELLED: &str = "已取消下载";
const INVALID_KEY: &str = "未配置有效的更新公钥，已禁用在线更新。";
const CHECK_LIMIT: Duration = Duration::from_secs(45);
// One candidate (manifest + signature) must finish inside this budget so a
// black-holed GitHub connection leaves room for every configured mirror.
const CHECK_ATTEMPT: Duration = Duration::from_secs(10);
const CHECK_IDLE: Duration = Duration::from_secs(10);
const DOWNLOAD_IDLE: Duration = Duration::from_secs(15);
const DOWNLOAD_LIMIT: Duration = Duration::from_secs(15 * 60);

#[derive(Debug, Clone)]
pub struct Update {
    pub version: String,
    pub notes: String,
    pub notes_en: Option<String>,
    pub pub_date: String,
    pub daemon_protocol: u16,
    pub size: u64,
    pub sha256: String,
    url: String,
    signature: Signature,
}

impl Update {
    /// Release notes matching the interface language, falling back to the
    /// Chinese notes for older manifests that predate `notes_en`.
    pub fn localized_notes(&self, english: bool) -> &str {
        if english {
            self.notes_en
                .as_deref()
                .filter(|notes| !notes.trim().is_empty())
                .unwrap_or(&self.notes)
        } else {
            &self.notes
        }
    }
}

#[derive(Deserialize)]
struct Manifest {
    version: String,
    notes: String,
    #[serde(default)]
    notes_en: Option<String>,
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
        ("linux", "aarch64") => Ok(("linux-aarch64", "appimage", ".AppImage")),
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
        notes_en: manifest.notes_en,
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
    check_with_mirrors(current, public_key, &[])
}

/// Check GitHub first and fall back to the given mirrors in order when the
/// direct connection fails. Mirrors are transport accelerators only: their
/// manifest and signature must still pass the embedded public-key check, and a
/// mirror that returns anything unverifiable is skipped.
pub fn check_with_mirrors(
    current: &str,
    public_key: &str,
    mirrors: &[Mirror],
) -> Result<Option<Update>, String> {
    key(public_key)?;
    platform()?;
    let manifest = format!("{RELEASES}/latest/download/latest.json");
    let signature = format!("{manifest}.sig");
    transport::run(CHECK_LIMIT, async {
        let client = transport::Client::new()?;
        let primary = timeout(
            CHECK_ATTEMPT,
            fetch_manifest(
                &client,
                &manifest,
                &signature,
                transport::Access::GitHub,
                current,
                public_key,
            ),
        )
        .await;
        let primary_error = match primary {
            Ok(Ok(CheckedManifest::Verified(update))) => return Ok(update),
            Ok(Ok(CheckedManifest::Missing)) => return Ok(None),
            Ok(Err(transport::Failure::Stop(message))) => return Err(message),
            Ok(Err(transport::Failure::Retry(message))) => message,
            Err(_) => transport::TIMEOUT.to_owned(),
        };
        for mirror in mirrors {
            let attempt = timeout(
                CHECK_ATTEMPT,
                fetch_manifest(
                    &client,
                    &mirror.url_for(&manifest),
                    &mirror.url_for(&signature),
                    transport::Access::mirror(mirror),
                    current,
                    public_key,
                ),
            )
            .await;
            if let Ok(Ok(CheckedManifest::Verified(update))) = attempt {
                return Ok(update);
            }
        }
        Err(mirrors_failed(primary_error, mirrors.len()))
    })
}

enum CheckedManifest {
    Verified(Option<Update>),
    Missing,
}

async fn fetch_manifest(
    client: &transport::Client,
    manifest_url: &str,
    signature_url: &str,
    access: transport::Access,
    current: &str,
    public_key: &str,
) -> Result<CheckedManifest, transport::Failure> {
    let Some(bytes) = client
        .get(manifest_url, access, MANIFEST_LIMIT, CHECK_IDLE, |_| {})
        .await?
    else {
        return Ok(CheckedManifest::Missing);
    };
    let signature = client
        .get(signature_url, access, 256, CHECK_IDLE, |_| {})
        .await?
        .ok_or_else(|| transport::Failure::Stop("GitHub 缺少更新清单签名。".into()))?;
    let signature = std::str::from_utf8(&signature)
        .map_err(|_| transport::Failure::Stop("更新签名格式无效。".into()))?;
    verify_manifest(&bytes, signature, current, public_key)
        .map(CheckedManifest::Verified)
        .map_err(transport::Failure::Stop)
}

fn mirrors_failed(primary: String, count: usize) -> String {
    if count == 0 {
        primary
    } else {
        format!("{primary}（已尝试 {count} 个加速镜像）")
    }
}

pub fn download(
    update: &Update,
    public_key: &str,
    directory: &Path,
    cancelled: &AtomicBool,
    progress: impl Fn(u64),
) -> Result<PathBuf, String> {
    download_with_mirrors(update, public_key, directory, cancelled, &[], progress)
}

/// Download the package from GitHub first and fall back to `mirrors` in order
/// on connection failures. The SHA-256 and detached signature are checked for
/// every candidate before its bytes can reach the installer directory.
pub fn download_with_mirrors(
    update: &Update,
    public_key: &str,
    directory: &Path,
    cancelled: &AtomicBool,
    mirrors: &[Mirror],
    progress: impl Fn(u64),
) -> Result<PathBuf, String> {
    key(public_key)?;
    if cancelled.load(Ordering::Relaxed) {
        return Err(CANCELLED.into());
    }
    let bytes = transport::run(DOWNLOAD_LIMIT, async {
        let client = transport::Client::new()?;
        let primary = download_attempt(
            &client,
            &update.url,
            transport::Access::GitHub,
            update,
            cancelled,
            &progress,
        )
        .await;
        let primary_error = match primary {
            Attempt::Ready(bytes) => match verify_package(update, public_key, &bytes) {
                Ok(()) => return Ok(bytes),
                Err(message) => return Err(message),
            },
            Attempt::NotFound => return Err("GitHub 上找不到该版本的更新包。".into()),
            Attempt::Cancelled => return Err(CANCELLED.into()),
            Attempt::Fatal(message) => return Err(message),
            Attempt::Retry(message) => message,
        };
        for mirror in mirrors {
            if cancelled.load(Ordering::Relaxed) {
                return Err(CANCELLED.into());
            }
            // Progress belongs to the current candidate; restart it for a mirror.
            progress(0);
            let attempt = download_attempt(
                &client,
                &mirror.url_for(&update.url),
                transport::Access::mirror(mirror),
                update,
                cancelled,
                &progress,
            )
            .await;
            match attempt {
                Attempt::Ready(bytes) => {
                    if verify_package(update, public_key, &bytes).is_ok() {
                        return Ok(bytes);
                    }
                }
                Attempt::Cancelled => return Err(CANCELLED.into()),
                Attempt::NotFound | Attempt::Retry(_) | Attempt::Fatal(_) => {}
            }
        }
        Err(mirrors_failed(primary_error, mirrors.len()))
    })?;
    write_verified(&bytes, directory, cancelled)
}

enum Attempt {
    Ready(Vec<u8>),
    NotFound,
    Cancelled,
    /// Transient transport failure: safe to try the next candidate.
    Retry(String),
    /// Request rejected or protocol violation: do not fall back.
    Fatal(String),
}

async fn download_attempt(
    client: &transport::Client,
    url: &str,
    access: transport::Access,
    update: &Update,
    cancelled: &AtomicBool,
    progress: &impl Fn(u64),
) -> Attempt {
    if cancelled.load(Ordering::Relaxed) {
        return Attempt::Cancelled;
    }
    let fetched = tokio::select! {
        result = client.get(
            url,
            access,
            update.size.min(PACKAGE_LIMIT),
            DOWNLOAD_IDLE,
            progress,
        ) => result,
        _ = async {
            while !cancelled.load(Ordering::Relaxed) {
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        } => return Attempt::Cancelled,
    };
    match fetched {
        Ok(Some(bytes)) => Attempt::Ready(bytes),
        Ok(None) => Attempt::NotFound,
        Err(transport::Failure::Retry(message)) => Attempt::Retry(message),
        Err(transport::Failure::Stop(message)) => Attempt::Fatal(message),
    }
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

#[cfg(test)]
fn store_verified(
    update: &Update,
    public_key: &str,
    bytes: &[u8],
    directory: &Path,
    cancelled: &AtomicBool,
) -> Result<PathBuf, String> {
    verify_package(update, public_key, bytes)?;
    write_verified(bytes, directory, cancelled)
}

/// Publish bytes that already passed [`verify_package`].
fn write_verified(
    bytes: &[u8],
    directory: &Path,
    cancelled: &AtomicBool,
) -> Result<PathBuf, String> {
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
