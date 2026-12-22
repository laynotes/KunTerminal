//! Local path checks are split in two: the bridge can validate syntax without
//! touching the filesystem. Only the approved desktop operation opens a file.
use std::fs::File;
use std::path::{Path, PathBuf};

use super::Result;
use crate::config::SavedSshRoute;

const LIMIT: u64 = 64 * 1024 * 1024;
const INVALID: &str = "INVALID_LOCAL_PATH";
const SENSITIVE: &str = "SENSITIVE_SOURCE";
const UNAVAILABLE: &str = "LOCAL_FILE_UNAVAILABLE";

fn safe_path(path: &str) -> bool {
    path.len() <= 1024
        && !path.contains('\\')
        && !path.chars().any(crate::mcp::unsafe_char)
        && path.strip_prefix('/').is_some_and(|s| {
            s.split('/')
                .all(|part| !matches!(part, "" | "." | "..") && part.trim() == part)
        })
}

pub(in crate::mcp) fn validate_remote(path: &str) -> Result<()> {
    safe_path(path).then_some(()).ok_or("INVALID_REMOTE_PATH")
}

/// Common credential and application-state locations. Used for upload
/// sources, download destinations and remote reads.
fn sensitive(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    let name = lower.rsplit('/').next().unwrap_or_default();
    lower
        .split('/')
        .any(|s| matches!(s, ".ssh" | ".gnupg" | ".aws" | ".kube" | ".docker"))
        || ["/proc", "/dev", "/sys"].iter().any(|p| {
            lower == *p
                || lower
                    .strip_prefix(p)
                    .is_some_and(|rest| rest.starts_with('/'))
        })
        || [
            "/.config/kunterminal/",
            "/application support/kunterminal/",
            "/appdata/roaming/kunterminal/",
            "/kunterminal/run/",
        ]
        .iter()
        .any(|p| lower.contains(p) || lower.ends_with(p.trim_end_matches('/')))
        || lower.ends_with("/kunterminal/config.json")
        || matches!(
            name,
            ".secret.key"
                | ".env"
                | ".netrc"
                | ".npmrc"
                | ".git-credentials"
                | "credentials"
                | "shadow"
                | "known_hosts"
        )
        || [
            ".env.",
            "id_rsa",
            "id_ed25519",
            "id_dsa",
            "id_ecdsa",
            "ssh_host_",
        ]
        .iter()
        .any(|p| name.starts_with(p))
        || [".pem", ".ppk", ".key", ".pfx", ".p12"]
            .iter()
            .any(|p| name.ends_with(p))
}

/// Preserve the distinction between invalid MCP arguments and denied access.
/// This check runs on the desktop before approval and in each SFTP entry point.
pub(in crate::mcp) fn validate_remote_access(path: &str) -> Result<()> {
    validate_remote(path)?;
    if sensitive(path) {
        return Err("SENSITIVE_REMOTE_PATH");
    }
    Ok(())
}

#[cfg(windows)]
fn windows_device(part: &str) -> bool {
    let name = part
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end()
        .to_ascii_uppercase();
    matches!(
        name.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) || name
        .strip_prefix("COM")
        .or_else(|| name.strip_prefix("LPT"))
        .is_some_and(|n| n.chars().count() == 1 && "0123456789¹²³".contains(n))
}

pub(in crate::mcp) fn validate(local: &str, remote: &str) -> Result<()> {
    if !safe_path(remote) {
        return Err("INVALID_REMOTE_PATH");
    }
    if local.len() > 1024 || !Path::new(local).is_absolute() {
        return Err(INVALID);
    }
    #[cfg(windows)]
    let normalized = local.replace('\\', "/");
    #[cfg(windows)]
    let local = {
        // Restrict to regular drive paths. No UNC, NT devices or alternate streams.
        if !matches!(
            normalized.as_bytes(),
            [b'a'..=b'z' | b'A'..=b'Z', b':', b'/', ..]
        ) || normalized[2..].contains(':')
            || normalized
                .split('/')
                .any(|part| part.ends_with('.') || windows_device(part))
        {
            return Err(INVALID);
        }
        &normalized[2..]
    };
    if !safe_path(local) {
        return Err(INVALID);
    }

    if sensitive(local) {
        return Err(SENSITIVE);
    }
    Ok(())
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(super) fn open_parent(path: &Path) -> Result<File> {
    use rustix::fs::{Mode, OFlags, open, openat};

    // Apple's immutable aliases are common in temporary paths. Walk the real
    // directories explicitly so even here we never follow a supplied symlink.
    #[cfg(target_os = "macos")]
    let normalized = if path.starts_with("/var") || path.starts_with("/tmp") {
        Path::new("/private").join(path.strip_prefix("/").map_err(|_| INVALID)?)
    } else {
        path.to_owned()
    };
    #[cfg(target_os = "macos")]
    let path = normalized.as_path();

    let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK;
    let directory = flags | OFlags::DIRECTORY;
    let mut parent = open("/", directory, Mode::empty()).map_err(|_| UNAVAILABLE)?;
    for part in path.parent().ok_or(INVALID)?.iter().skip(1) {
        parent = openat(&parent, part, directory, Mode::empty()).map_err(|_| UNAVAILABLE)?;
    }
    Ok(parent.into())
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn open_regular(path: &Path) -> Result<File> {
    use rustix::fs::{AtFlags, FileType, Mode, OFlags, fstat, openat, statat};

    let parent = open_parent(path)?;
    let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK;
    let name = path.file_name().ok_or(INVALID)?;
    let before = statat(&parent, name, AtFlags::SYMLINK_NOFOLLOW).map_err(|_| UNAVAILABLE)?;
    if FileType::from_raw_mode(before.st_mode) != FileType::RegularFile || before.st_nlink != 1 {
        return Err(UNAVAILABLE);
    }
    let fd = openat(&parent, name, flags, Mode::empty()).map_err(|_| UNAVAILABLE)?;
    let after = fstat(&fd).map_err(|_| UNAVAILABLE)?;
    if (before.st_dev, before.st_ino, before.st_nlink)
        != (after.st_dev, after.st_ino, after.st_nlink)
    {
        return Err(UNAVAILABLE);
    }
    Ok(fd.into())
}

#[cfg(windows)]
fn open_regular(path: &Path) -> Result<File> {
    use std::os::windows::{
        fs::{MetadataExt, OpenOptionsExt},
        io::AsRawHandle,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_OPEN_REPARSE_POINT,
        FILE_NAME_NORMALIZED, FILE_SHARE_READ, GetDriveTypeW, GetFileInformationByHandle,
        GetFinalPathNameByHandleW,
    };

    let expected = path.to_str().ok_or(INVALID)?.replace('/', "\\");
    let root = [expected.as_bytes()[0] as u16, b':' as u16, b'\\' as u16, 0];
    // SAFETY: root is a NUL-terminated drive root. Accept only local disk drives.
    if !matches!(unsafe { GetDriveTypeW(root.as_ptr()) }, 2 | 3) {
        return Err(UNAVAILABLE);
    }
    for entry in path.ancestors() {
        let meta = entry.symlink_metadata().map_err(|_| UNAVAILABLE)?;
        if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err(UNAVAILABLE);
        }
    }
    let file = File::options()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
        .map_err(|_| UNAVAILABLE)?;
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    let mut buf = [0u16; 1100];
    // SAFETY: both calls use the live file handle and valid writable buffers.
    let length = unsafe {
        if GetFileInformationByHandle(file.as_raw_handle(), &mut info) == 0
            || info.nNumberOfLinks != 1
            || info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0
        {
            return Err(UNAVAILABLE);
        }
        GetFinalPathNameByHandleW(
            file.as_raw_handle(),
            buf.as_mut_ptr(),
            buf.len() as u32,
            FILE_NAME_NORMALIZED,
        )
    };
    let resolved = String::from_utf16(buf.get(..length as usize).ok_or(UNAVAILABLE)?)
        .map_err(|_| UNAVAILABLE)?;
    if !resolved
        .strip_prefix(r"\\?\")
        .is_some_and(|p| p.eq_ignore_ascii_case(&expected))
    {
        return Err(UNAVAILABLE);
    }
    Ok(file)
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
fn open_regular(_: &Path) -> Result<File> {
    Err(UNAVAILABLE)
}

pub(super) async fn snapshot(
    local: &str,
    known_hosts: &Path,
    route: SavedSshRoute,
) -> Result<(Vec<u8>, SavedSshRoute)> {
    let path = PathBuf::from(local);
    let config_dir = known_hosts.parent().map(Path::to_owned);
    // Read one bounded, pinned snapshot before sending any bytes. A path change
    // during the SSH handshake can no longer redirect the transfer.
    tokio::task::spawn_blocking(move || {
        use std::io::Read;
        let mut file = open_regular(&path)?;
        let meta = file.metadata().map_err(|_| UNAVAILABLE)?;
        if !meta.is_file() {
            return Err(UNAVAILABLE);
        }
        if meta.len() > LIMIT {
            return Err("FILE_TOO_LARGE");
        }
        let resolved = path.canonicalize().map_err(|_| UNAVAILABLE)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            let current = resolved.symlink_metadata().map_err(|_| UNAVAILABLE)?;
            if (meta.dev(), meta.ino()) != (current.dev(), current.ino()) {
                return Err("SOURCE_CHANGED");
            }
        }
        if config_dir
            .and_then(|dir| dir.canonicalize().ok())
            .is_some_and(|dir| resolved.starts_with(dir))
            || route
                .hops
                .iter()
                .chain([&route.target])
                .filter(|profile| profile.auth_type.trim().eq_ignore_ascii_case("key"))
                .filter_map(|profile| crate::ssh::resolve_private_key_path(profile).ok())
                .any(|key| key.canonicalize().is_ok_and(|p| p == resolved))
        {
            return Err(SENSITIVE);
        }
        let mut bytes = vec![0; meta.len() as usize];
        file.read_exact(&mut bytes).map_err(|_| UNAVAILABLE)?;
        let end = file.metadata().map_err(|_| UNAVAILABLE)?;
        if meta.len() != end.len() || meta.modified().ok() != end.modified().ok() {
            return Err("SOURCE_CHANGED");
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            if end.nlink() != 1
                || (meta.ctime(), meta.ctime_nsec()) != (end.ctime(), end.ctime_nsec())
            {
                return Err("SOURCE_CHANGED");
            }
        }
        let header = &bytes[..bytes.len().min(8192)];
        if header
            .windows(b"PRIVATE KEY-----".len())
            .any(|w| w == b"PRIVATE KEY-----")
            || header.starts_with(b"PuTTY-User-Key-File-")
            || header.starts_with(b"SSH PRIVATE KEY FILE FORMAT")
        {
            return Err(SENSITIVE);
        }
        Ok((bytes, route))
    })
    .await
    .map_err(|_| UNAVAILABLE)?
}
