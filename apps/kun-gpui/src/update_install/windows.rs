use std::os::windows::process::CommandExt;
use std::path::PathBuf;

use super::*;

pub(super) fn prepare(package: &Path, sha256: &str) -> Result<Prepared, String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    if !exe
        .parent()
        .is_some_and(|path| path.join("uninstall.exe").is_file())
    {
        return Err("便携版请从 GitHub Releases 下载 ZIP 并手动更新。".into());
    }
    let powershell = std::env::var_os("SystemRoot")
        .map(PathBuf::from)
        .map(|path| path.join(r"System32\WindowsPowerShell\v1.0\powershell.exe"))
        .filter(|path| path.is_absolute() && path.is_file())
        .ok_or("未找到 Windows PowerShell，请手动安装更新。")?;
    // Inherit the current user's LocalAppData ACL, never use a shared
    // workstation-wide temporary directory for an executable.
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute() && p.is_dir())
        .ok_or("无法确定应用临时目录。")?;
    let directory = tempfile::Builder::new()
        .prefix("kun-update-")
        .tempdir_in(&base)
        .map_err(|e| e.to_string())?;
    let installer = directory.path().join("setup.exe");
    stage(package, &installer, sha256)?;
    let exe_raw = exe.to_string_lossy();
    let exe_clean = exe_raw.strip_prefix(r"\\?\").unwrap_or(&exe_raw).to_owned();
    let mut helper = Command::new(powershell);
    helper
        .creation_flags(0x0800_0000) // CREATE_NO_WINDOW; NSIS has its own GUI.
        .current_dir(&base)
        .env("KUN_UPDATE_PID", std::process::id().to_string())
        .env("KUN_UPDATE_EXE", exe_clean)
        .env(
            "KUN_UPDATE_LANG",
            if crate::i18n::english() { "en" } else { "zh" },
        )
        .env("KUN_UPDATE_INSTALLER", installer)
        .env("KUN_UPDATE_SHA256", sha256)
        .args([
            "-NoLogo",
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            include_str!("install.ps1"),
        ]);
    Ok(Prepared { directory, helper })
}
