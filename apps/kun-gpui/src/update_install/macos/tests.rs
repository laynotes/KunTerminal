use super::*;

fn fake_app(folder: &Path, version: &str, ready: bool) -> PathBuf {
    let app = folder.join("KunTerminal.app");
    fs::create_dir_all(app.join("Contents/MacOS")).unwrap();
    fs::write(
        app.join("Contents/Info.plist"),
        format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
        <plist version="1.0"><dict>
        <key>CFBundlePackageType</key><string>APPL</string>
        <key>CFBundleIdentifier</key><string>{ID}</string>
        <key>CFBundleExecutable</key><string>KunTerminal</string>
        <key>CFBundleVersion</key><string>{version}</string>
        <key>CFBundleShortVersionString</key><string>{version}</string>
        </dict></plist>"#
        ),
    )
    .unwrap();
    let source = folder.join("fixture.c");
    let main = if ready {
        "#include <stdio.h>\nint main(int n, char **args){if(n==2)puts(\"KUNTERMINAL_READY\");return 0;}"
    } else {
        "int main(void){return 1;}"
    };
    fs::write(&source, main).unwrap();
    assert!(
        Command::new("/usr/bin/cc")
            .arg(&source)
            .arg("-o")
            .arg(app.join(EXECUTABLE))
            .status()
            .unwrap()
            .success()
    );
    assert!(
        Command::new("/usr/bin/codesign")
            .args(["--sign", "-", "--force"])
            .arg(&app)
            .output()
            .unwrap()
            .status
            .success()
    );
    app
}

fn zip(app: &Path) -> PathBuf {
    let zip = app.with_extension("app.zip");
    assert!(
        Command::new("/usr/bin/ditto")
            .args(["-c", "-k", "--sequesterRsrc", "--keepParent"])
            .arg(app)
            .arg(&zip)
            .status()
            .unwrap()
            .success()
    );
    zip
}

fn simulate_update(launch_ok: bool, tamper: bool) {
    let temp = tempfile::Builder::new()
        .prefix("Kun test ' $ ")
        .tempdir()
        .unwrap();
    let root = temp.path().canonicalize().unwrap();
    let app = fake_app(&root, "1.0.0", true);
    let zip = zip(&fake_app(&root.join("build"), "1.1.0", launch_ok));
    let hash = digest(&zip).unwrap();
    let mut old = Command::new("/bin/cat")
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    let mut prepared = prepare_for(&app, &zip, "1.1.0", &hash, old.id()).unwrap();
    let work = prepared.directory.path().to_owned();
    check_plist(&app, Some("1.0.0")).unwrap();
    if tamper {
        fs::write(work.join("next.app").join(EXECUTABLE), b"tampered").unwrap();
    }
    let mut helper = prepared.helper.spawn().unwrap();
    std::thread::sleep(std::time::Duration::from_millis(150));
    assert!(helper.try_wait().unwrap().is_none());
    check_plist(&app, Some("1.0.0")).unwrap();
    old.wait().unwrap();
    let status = helper.wait().unwrap();
    let success = launch_ok && !tamper;
    assert_eq!(status.success(), success);
    check_plist(&app, Some(if success { "1.1.0" } else { "1.0.0" })).unwrap();
    assert!(!work.exists());
}

#[test]
fn signed_bundle_restarts_and_acknowledges() {
    simulate_update(true, false);
}

#[test]
fn startup_failure_restores_previous_bundle() {
    simulate_update(false, false);
}

#[test]
fn modified_staged_executable_is_rejected() {
    simulate_update(true, true);
}

#[test]
fn rejects_wrong_version_signing_team_and_links_before_exit() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let app = fake_app(&root, "1.0.0", true);
    assert!(check_new_signature(&app, Some("1234567890")).is_err());
    assert_eq!(installed_app(&app.join(EXECUTABLE)).unwrap(), app);
    assert!(installed_app(&root.join("KunTerminal")).is_err());
    let next = fake_app(&root.join("build"), "1.1.0", true);
    let archive = zip(&next);
    let err = prepare_for(
        &app,
        &archive,
        "1.2.0",
        &digest(&archive).unwrap(),
        std::process::id(),
    )
    .err()
    .unwrap();
    assert!(err.contains("版本"), "{err}");
    std::os::unix::fs::symlink("..", next.join("unsafe")).unwrap();
    fs::remove_file(&archive).unwrap();
    let archive = zip(&next);
    let err = prepare_for(
        &app,
        &archive,
        "1.1.0",
        &digest(&archive).unwrap(),
        std::process::id(),
    )
    .err()
    .unwrap();
    assert!(err.contains("不安全"), "{err}");
    check_plist(&app, Some("1.0.0")).unwrap();
}

/// Read-only packaging smoke test. The fixture hash is local, so this checks
/// ZIP layout and the embedded app seal, not release-provider authenticity.
#[test]
#[ignore = "requires a macOS release ZIP in KUN_TEST_UPDATE_ARCHIVE"]
fn prepare_real_release_archive() {
    let archive = PathBuf::from(
        std::env::var_os("KUN_TEST_UPDATE_ARCHIVE").expect("specify the release ZIP"),
    );
    let hash = digest(&archive).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let app = fake_app(&dir.path().canonicalize().unwrap(), "0.0.1", true);
    let prepared = prepare_for(
        &app,
        &archive,
        env!("CARGO_PKG_VERSION"),
        &hash,
        std::process::id(),
    )
    .unwrap();
    let stage = prepared.directory.path().to_owned();
    drop(prepared);
    assert!(!stage.exists());
    check_plist(&app, Some("0.0.1")).unwrap();
    assert_eq!(digest(&archive).unwrap(), hash);
}
