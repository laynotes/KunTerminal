use std::path::PathBuf;

use super::*;

const ID: &str = "com.kunterminal.app";
const EXECUTABLE: &str = "Contents/MacOS/KunTerminal";

fn tool(name: &str) -> Command {
    let mut cmd = Command::new(name);
    cmd.env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("LC_ALL", "C");
    cmd
}

fn run(cmd: &mut Command, reason: &str) -> Result<std::process::Output, String> {
    let output = cmd
        .stdin(Stdio::null())
        .output()
        .map_err(|err| format!("{reason} {err}"))?;
    if !output.status.success() {
        return Err(reason.into());
    }
    Ok(output)
}

fn check_plist(app: &Path, version: Option<&str>) -> Result<(), String> {
    let plist = app.join("Contents/Info.plist");
    let field = |key: &str| -> Result<String, String> {
        let result = run(
            tool("/usr/bin/plutil")
                .args(["-extract", key, "raw", "-o", "-"])
                .arg(&plist),
            "无法读取应用信息。",
        )?;
        Ok(String::from_utf8_lossy(&result.stdout).trim().to_owned())
    };
    if field("CFBundleIdentifier")? != ID
        || field("CFBundleExecutable")? != "KunTerminal"
        || field("CFBundlePackageType")? != "APPL"
    {
        return Err("应用标识与 KunTerminal 不匹配。".into());
    }
    if let Some(version) = version
        && (field("CFBundleShortVersionString")? != version || field("CFBundleVersion")? != version)
    {
        return Err("应用版本与签名清单不匹配。".into());
    }
    Ok(())
}

fn signer(installed: &Path) -> Result<Option<String>, String> {
    run(
        tool("/usr/bin/codesign")
            .args(["--verify", "--deep", "--strict"])
            .arg(installed),
        "当前应用的签名无效，请手动更新。",
    )?;
    let output = run(
        tool("/usr/bin/codesign")
            .args(["-d", "--verbose=4"])
            .arg(installed),
        "无法核对当前应用的签名。",
    )?;
    let details = String::from_utf8_lossy(&output.stderr);
    if details.lines().any(|line| line == "Signature=adhoc") {
        // Local builds have no Developer ID. They still require the release
        // key, an exact package hash, bundle metadata and a valid code seal.
        return Ok(None);
    }
    let team = details
        .lines()
        .find_map(|line| line.strip_prefix("TeamIdentifier="))
        .filter(|id| id.len() == 10 && id.bytes().all(|c| c.is_ascii_alphanumeric()))
        .ok_or("无法验证签名团队，请手动更新。")?;
    Ok(Some(team.into()))
}

fn check_new_signature(app: &Path, team: Option<&str>) -> Result<(), String> {
    let mut rule = format!(r#"=identifier "{ID}""#);
    if let Some(team) = team {
        // Developer ID Application, same Apple team, never ad-hoc.
        rule.push_str(&format!(r#" and anchor apple generic and certificate leaf[subject.OU] = "{team}" and certificate leaf[field.1.2.840.113635.100.6.1.13] exists"#));
    }
    run(
        tool("/usr/bin/codesign")
            .args(["--verify", "--deep", "--strict", "-R", &rule])
            .arg(app),
        "更新包签名无效或签名团队与当前应用不一致。",
    )?;
    // Packages are per-architecture, thin Mach-O files. Do not require
    // developer tools on the end user's Mac just to identify the binary.
    let mut header = [0; 8];
    File::open(app.join(EXECUTABLE))
        .and_then(|mut file| file.read_exact(&mut header))
        .map_err(|e| format!("无法读取应用程序。{e}"))?;
    let cpu = if cfg!(target_arch = "aarch64") {
        0x0c
    } else {
        0x07
    };
    if header != [0xcf, 0xfa, 0xed, 0xfe, cpu, 0, 0, 1] {
        return Err("更新包不支持当前处理器。".into());
    }
    Ok(())
}

fn validate_listing(list: &str) -> Result<(), String> {
    // ditto produces a single, uncomplicated bundle and optional AppleDouble
    // metadata. Reject links and unexpected entries before extraction.
    let invalid = "更新压缩包包含不安全的文件或路径。";
    let mut expanded = 0_u64;
    let mut lines = list.lines().skip(2).peekable();
    let mut files = 0;
    while let Some(line) = lines.next() {
        if lines.peek().is_none() {
            break;
        } // zipinfo summary
        let mut fields = line.split_ascii_whitespace();
        let mode = fields.next().ok_or(invalid)?;
        if !matches!(mode.as_bytes().first(), Some(b'-' | b'd')) {
            return Err(invalid.into());
        }
        let bytes = fields
            .nth(2)
            .and_then(|s| s.parse::<u64>().ok())
            .ok_or(invalid)?;
        let name = fields.nth(5).ok_or(invalid)?;
        if fields.next().is_some()
            || !(name.starts_with("KunTerminal.app/") || name.starts_with("__MACOSX/"))
            || !name
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"/._-".contains(&c))
            || name.split('/').any(|part| matches!(part, "." | ".."))
        {
            return Err(invalid.into());
        }
        expanded = expanded.checked_add(bytes).ok_or(invalid)?;
        files += 1;
        if expanded > 1024 * 1024 * 1024 || files > 8192 {
            return Err("解压后的更新包过大。".into());
        }
    }
    if files == 0 {
        return Err(invalid.into());
    }
    Ok(())
}

fn reject_links(directory: &Path) -> Result<(), String> {
    for entry in fs::read_dir(directory).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        let ty = entry.file_type().map_err(|e| e.to_string())?;
        if ty.is_dir() {
            reject_links(&entry.path())?;
        } else if !ty.is_file() {
            return Err("更新包包含非常规文件。".into());
        }
    }
    Ok(())
}

fn installed_app(exe: &Path) -> Result<PathBuf, String> {
    let error = "请将 KunTerminal.app 移至可写的应用程序目录后再更新。";
    let app = exe.ancestors().nth(3).ok_or(error)?;
    if !exe.ends_with(EXECUTABLE)
        || app.extension().is_none_or(|ext| ext != "app")
        || app.starts_with("/Volumes")
        || app
            .components()
            .any(|c| c.as_os_str() == "AppTranslocation")
    {
        return Err(error.into());
    }
    Ok(app.to_owned())
}

pub(super) fn prepare(package: &Path, version: &str, sha256: &str) -> Result<Prepared, String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    prepare_for(
        &installed_app(&exe)?,
        package,
        version,
        sha256,
        std::process::id(),
    )
}

fn prepare_for(
    installed: &Path,
    package: &Path,
    version: &str,
    sha256: &str,
    parent: u32,
) -> Result<Prepared, String> {
    check_plist(installed, None)?;
    let team = signer(installed)?;
    let directory = unix::directory(installed)?;
    let work = directory.path();
    let zip = work.join("payload.zip");
    stage(package, &zip, sha256)?;
    let listing = run(
        tool("/usr/bin/zipinfo")
            .current_dir(work)
            .args(["-l", "payload.zip"]),
        "无法读取更新压缩包。",
    )?;
    validate_listing(std::str::from_utf8(&listing.stdout).map_err(|_| "无效的更新包目录。")?)?;
    run(
        tool("/usr/bin/ditto").current_dir(work).args([
            "-x",
            "-k",
            "--noacl",
            "payload.zip",
            "expanded",
        ]),
        "无法解压更新包，请检查磁盘空间。",
    )?;
    let expanded = work.join("expanded");
    reject_links(&expanded)?;
    let app = expanded.join("KunTerminal.app");
    check_plist(&app, Some(version))?;
    check_new_signature(&app, team.as_deref())?;
    let hash = digest(&app.join(EXECUTABLE))?;
    fs::rename(&app, work.join("next.app")).map_err(|e| e.to_string())?;
    fs::remove_file(zip).map_err(|e| e.to_string())?;
    fs::remove_dir_all(expanded).map_err(|e| e.to_string())?;
    unix::helper(directory, installed, &hash, parent)
}

#[cfg(test)]
mod tests;
