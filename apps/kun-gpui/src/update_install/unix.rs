use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::os::unix::process::CommandExt;

use super::*;

// Staging next to the installation allows simple same-volume renames, even
// when the normal system temporary directory is on another device.
pub(super) fn directory(target: &Path) -> Result<TempDir, String> {
    let parent = target.parent().ok_or("无法识别安装目录。")?;
    if !target.is_absolute()
        || target.canonicalize().as_deref().ok() != Some(target)
        || !parent
            .metadata()
            .is_ok_and(|m| m.permissions().mode() & 0o002 == 0)
    {
        return Err("安装位置不安全，请将应用移至专用目录或手动更新。".into());
    }
    tempfile::Builder::new()
        .prefix(".kun-update-")
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir_in(parent)
        .map_err(|e| format!("无法写入安装目录，请手动更新。{e}"))
}

pub(super) fn helper(
    directory: TempDir,
    target: &Path,
    binary_hash: &str,
    parent: u32,
) -> Result<Prepared, String> {
    let meta = target.symlink_metadata().map_err(|e| e.to_string())?;
    let mut helper = Command::new("/bin/sh");
    helper
        .arg("-c")
        .arg(include_str!("replace.sh"))
        .arg("kun-update")
        .arg(parent.to_string())
        .arg(target)
        .arg(format!("{}:{}", meta.dev(), meta.ino()))
        .arg(binary_hash)
        .arg(std::env::consts::OS)
        .current_dir(directory.path())
        .process_group(0);
    // Do not let an interactive shell profile, injected libraries or the old
    // AppImage mount affect verification or the new application.
    for name in [
        "BASH_ENV",
        "ENV",
        "CDPATH",
        "LD_PRELOAD",
        "LD_LIBRARY_PATH",
        "PERL5LIB",
        "PERL5OPT",
        "APPIMAGE",
        "APPDIR",
        "ARGV0",
        "OWD",
        "DYLD_INSERT_LIBRARIES",
        "DYLD_LIBRARY_PATH",
    ] {
        helper.env_remove(name);
    }
    Ok(Prepared { directory, helper })
}

#[cfg(target_os = "linux")]
pub(super) fn prepare_appimage(package: &Path, sha256: &str) -> Result<Prepared, String> {
    use std::path::PathBuf;
    let unsupported = "系统包请使用原包管理器升级，或下载新版安装包。";
    let target = std::env::var_os("APPIMAGE")
        .map(PathBuf::from)
        .ok_or(unsupported)?;
    let mount = std::env::var_os("APPDIR")
        .map(PathBuf::from)
        .ok_or(unsupported)?;
    let exe = std::env::current_exe().map_err(|_| unsupported)?;
    if !mount.is_absolute() || mount.parent().is_none() || !exe.starts_with(mount) {
        return Err(unsupported.into());
    }
    fn check_image(path: &Path) -> Result<(), String> {
        let mut magic = [0; 11];
        File::open(path)
            .and_then(|mut f| f.read_exact(&mut magic))
            .map_err(|e| e.to_string())?;
        if &magic[..4] != b"\x7fELF" || &magic[8..] != b"AI\x02" {
            return Err("仅支持 AppImage v2 安装包，请手动更新。".into());
        }
        Ok(())
    }
    check_image(&target)?;
    let directory = directory(&target)?;
    let new = directory.path().join("next");
    stage(package, &new, sha256)?;
    check_image(&new)?;
    fs::set_permissions(&new, fs::Permissions::from_mode(0o755)).map_err(|e| e.to_string())?;
    if !Path::new("/usr/bin/sha256sum").is_file() {
        return Err("缺少 sha256sum，请手动更新。".into());
    }
    helper(directory, &target, sha256, std::process::id())
}
