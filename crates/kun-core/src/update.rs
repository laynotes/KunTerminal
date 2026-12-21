//! Signed stable releases. Both entry points block and belong on a worker.
//! Authenticate the exact manifest bytes before trusting any of its fields.
pub mod mirrors;
#[cfg(test)]
mod tests;
mod transport;

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use base64::{Engine, engine::general_purpose::STANDARD};
use ed25519_dalek::{Signature, VerifyingKey};
use mirrors::{Mirror, Sources};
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
// stalled source leaves room for the remaining candidates.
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
    check_with_sources(current, public_key, &Sources::github_first(mirrors))
}

/// Check each source in the order selected by the user.
pub fn check_with_sources(
    current: &str,
    public_key: &str,
    sources: &Sources,
) -> Result<Option<Update>, String> {
    key(public_key)?;
    platform()?;
    let extra = sources
        .mirror_count()
        .saturating_sub(mirrors::builtin().len())
        .min(mirrors::MAX_CUSTOM);
    transport::run(CHECK_LIMIT + CHECK_ATTEMPT * extra as u32, async {
        let client = transport::Client::new()?;
        check_candidates(sources, async |mirror| {
            fetch_manifest(&client, mirror, current, public_key).await
        })
        .await
    })
}

async fn check_candidates(
    sources: &Sources,
    mut fetch: impl AsyncFnMut(Option<&Mirror>) -> Result<CheckedManifest, transport::Failure>,
) -> Result<Option<Update>, String> {
    use transport::Failure;
    let mut github_error = transport::TIMEOUT.to_owned();
    for mirror in sources.iter() {
        match timeout(CHECK_ATTEMPT, fetch(mirror)).await {
            Ok(Ok(CheckedManifest::Verified(update))) => return Ok(update),
            // A missing file or invalid response from a mirror is never
            // authoritative, including when the mirror was ranked first.
            _ if mirror.is_some() => continue,
            Ok(Ok(CheckedManifest::Missing)) => return Ok(None),
            Ok(Err(Failure::Stop(message) | Failure::Restart(message))) => return Err(message),
            Ok(Err(Failure::Retry(message))) => github_error = message,
            Err(_) => {}
        }
    }
    Err(mirrors_failed(github_error, sources.mirror_count()))
}

/// Test exactly one source, with the same proxy, redirect, timeout and
/// signature checks used by the updater. No fallback or installer download.
pub fn test_source(public_key: &str, mirror: Option<&Mirror>) -> Result<Duration, String> {
    key(public_key)?;
    let start = Instant::now();
    transport::run(CHECK_ATTEMPT, async {
        let client = transport::Client::new()?;
        match fetch_manifest(&client, mirror, "0.0.0", public_key).await {
            Ok(CheckedManifest::Verified(_)) => Ok(start.elapsed()),
            Ok(CheckedManifest::Missing) => Err("该更新源没有提供更新清单。".into()),
            Err(
                transport::Failure::Stop(message)
                | transport::Failure::Retry(message)
                | transport::Failure::Restart(message),
            ) => Err(message),
        }
    })
}

enum CheckedManifest {
    Verified(Option<Update>),
    Missing,
}

async fn fetch_manifest(
    client: &transport::Client,
    mirror: Option<&Mirror>,
    current: &str,
    public_key: &str,
) -> Result<CheckedManifest, transport::Failure> {
    let canonical = format!("{RELEASES}/latest/download/latest.json");
    let (manifest_url, access) = match mirror {
        Some(mirror) => (
            mirror.url_for(&canonical),
            transport::Access::mirror(mirror),
        ),
        None => (canonical, transport::Access::GitHub),
    };
    let signature_url = format!("{manifest_url}.sig");
    let Some(bytes) = client
        .get(&manifest_url, access, MANIFEST_LIMIT, CHECK_IDLE, |_| {})
        .await?
    else {
        return Ok(CheckedManifest::Missing);
    };
    let signature = client
        .get(&signature_url, access, 256, CHECK_IDLE, |_| {})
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
    download_resumable(
        update,
        public_key,
        directory,
        cancelled,
        &Sources::github_first(mirrors),
        &mut DownloadResume::default(),
        |event| progress(event.bytes),
    )
}

/// Only public source labels reach the UI. Redirects can contain credentials.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DownloadProgress {
    pub source: Cow<'static, str>,
    pub bytes: u64,
    pub attempt: usize,
}

/// Unverified bytes, kept in memory for retries of one specific signed asset.
/// No partial file or redirected URL is persisted.
#[derive(Default)]
pub struct DownloadResume {
    identity: Option<(String, String, u64)>,
    bytes: Vec<u8>,
}

impl DownloadResume {
    pub fn len(&self) -> usize {
        self.bytes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.bytes.is_empty()
    }

    fn prepare(&mut self, update: &Update) {
        let identity = (update.version.clone(), update.sha256.clone(), update.size);
        if self.identity.as_ref() != Some(&identity) || self.len() as u64 >= update.size {
            self.bytes = Vec::new();
            self.identity = Some(identity);
        }
    }
}

/// Restart a failed download using the in-memory prefix, even across mirrors.
/// A complete package must always pass the original manifest's checks before
/// it reaches the installer.
pub fn download_resumable(
    update: &Update,
    public_key: &str,
    directory: &Path,
    cancelled: &AtomicBool,
    sources: &Sources,
    resume: &mut DownloadResume,
    progress: impl Fn(DownloadProgress),
) -> Result<PathBuf, String> {
    key(public_key)?;
    if !(1..=PACKAGE_LIMIT).contains(&update.size) {
        return Err("更新包格式或大小不受支持。".into());
    }
    resume.prepare(update);
    if cancelled.load(Ordering::Acquire) {
        *resume = DownloadResume::default();
        return Err(CANCELLED.into());
    }
    let result = transport::run(DOWNLOAD_LIMIT, async {
        let client = transport::Client::new()?;
        let download = download_candidates(
            update,
            public_key,
            sources,
            &mut resume.bytes,
            progress,
            async |url, access, bytes, report| {
                client
                    .get_package(url, access, update.size, DOWNLOAD_IDLE, bytes, report)
                    .await
            },
        );
        tokio::select! {
            result = download => result,
            _ = async {
                while !cancelled.load(Ordering::Acquire) {
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
            } => Err(CANCELLED.into()),
        }
    });
    if cancelled.load(Ordering::Acquire) {
        *resume = DownloadResume::default();
        return Err(CANCELLED.into());
    }
    if let Err(error) = result {
        if resume.is_empty() || resume.len() as u64 >= update.size {
            *resume = DownloadResume::default();
        }
        return Err(error);
    }
    let verified = std::mem::take(resume);
    write_verified(&verified.bytes, directory, cancelled)
}

async fn download_candidates(
    update: &Update,
    public_key: &str,
    sources: &Sources,
    bytes: &mut Vec<u8>,
    progress: impl Fn(DownloadProgress),
    mut get: impl AsyncFnMut(
        &str,
        transport::Access<'_>,
        &mut Vec<u8>,
        &dyn Fn(u64),
    ) -> Result<bool, transport::Failure>,
) -> Result<(), String> {
    use transport::{Access, Failure, INTERRUPTED};
    // A broken connection gets two more attempts only if it made progress.
    // Also bound servers that serve arbitrarily small but valid 206 slices.
    const MAX_INTERRUPTS: usize = 3;
    const MAX_REQUESTS: usize = 64;
    const MISSING: &str = "GitHub 上找不到该版本的更新包。";
    let mut github_error = None;
    let mut candidates = sources.iter();
    while let Some(mirror) = candidates.next() {
        let (source, url, access) = match mirror {
            Some(m) => (m.name.clone(), m.url_for(&update.url), Access::mirror(m)),
            None => (Cow::Borrowed("GitHub"), update.url.clone(), Access::GitHub),
        };
        let direct = mirror.is_none();
        let mut interrupts = 0;
        let mut restarted = false;
        let mut requests = 0;
        let failure = loop {
            requests += 1;
            if requests > MAX_REQUESTS {
                break INTERRUPTED.to_owned();
            }
            let before = bytes.len();
            let report = |bytes| {
                progress(DownloadProgress {
                    source: source.clone(),
                    bytes,
                    // A normal sequence of bounded 206 responses is one attempt.
                    attempt: 1 + interrupts + usize::from(restarted),
                })
            };
            report(before as u64);
            let result = get(&url, access, bytes, &report).await;
            let complete = bytes.len() as u64 == update.size;
            let failure = match result {
                Ok(false) if direct => return Err(MISSING.into()),
                Ok(false) => break MISSING.into(),
                Err(Failure::Stop(message)) if direct => return Err(message),
                Err(Failure::Stop(message)) => break message,
                // A rejected range says nothing about the prefix. Give the next
                // source a chance to continue it before starting over.
                Err(Failure::Restart(message)) if before > 0 && candidates.len() > 0 => {
                    break message;
                }
                Err(Failure::Restart(message)) => message,
                Err(Failure::Retry(message)) if !complete => {
                    interrupts += 1;
                    if bytes.len() > before && interrupts < MAX_INTERRUPTS {
                        continue;
                    }
                    break message;
                }
                Ok(true) if !complete => {
                    if bytes.len() <= before {
                        break INTERRUPTED.to_owned();
                    }
                    continue;
                }
                // Some servers close the stream just after the final byte.
                // Only the signed size, hash and signature can make this usable.
                Ok(true) | Err(Failure::Retry(_)) => {
                    match verify_package(update, public_key, bytes) {
                        Ok(()) => return Ok(()),
                        Err(message) => message,
                    }
                }
            };
            // Invalid range, or a corrupt prefix from a different connection:
            // try this source once from zero, never propagate bad bytes.
            bytes.clear();
            if before > 0 && !restarted {
                restarted = true;
                continue;
            }
            if direct {
                return Err(failure);
            }
            break failure;
        };
        if direct {
            github_error = Some(failure);
        }
    }
    Err(mirrors_failed(
        github_error.unwrap_or_else(|| INTERRUPTED.into()),
        sources.mirror_count(),
    ))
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
