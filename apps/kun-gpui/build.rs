use std::path::Path;

fn main() {
    // The verification key travels with the binary. A release job cannot
    // silently replace the trusted key in a checkout that already pins one.
    let key_file =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packaging/update-public-key.txt");
    println!("cargo:rerun-if-env-changed=KUN_UPDATE_PUBLIC_KEY");
    println!("cargo:rerun-if-changed={}", key_file.display());
    let pinned = match std::fs::read_to_string(key_file) {
        Ok(key) => key,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(err) => panic!("Cannot read update verification key: {err}"),
    };
    let provided = std::env::var("KUN_UPDATE_PUBLIC_KEY").unwrap_or_default();
    let key = if pinned.trim().is_empty() {
        provided.trim()
    } else {
        pinned.trim()
    };
    assert!(
        provided.trim().is_empty() || provided.trim() == key,
        "KUN_UPDATE_PUBLIC_KEY does not match the pinned public key"
    );
    assert!(
        key.is_empty()
            || (key.len() == 44
                && key
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"+/=".contains(&b))),
        "Invalid Ed25519 update public key"
    );
    println!("cargo:rustc-env=KUN_UPDATE_PUBLIC_KEY={key}");

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos")
        && std::env::var("PROFILE").as_deref() == Ok("debug")
    {
        // Debug builds' __eh_frame exceeds Apple ld's 16 MB compact-unwind limit.
        println!("cargo:rustc-link-arg=-Wl,-no_compact_unwind");
    }

    if cfg!(target_os = "windows") {
        let manifest_dir =
            std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR is set by Cargo");
        // canonicalize() produces Windows verbatim paths, which no longer
        // work when converted to forward slashes for the resource script.
        let icon = Path::new(&manifest_dir)
            .parent()
            .and_then(Path::parent)
            .expect("kun-gpui must be under apps/")
            .join("packaging/windows/icon.ico");
        assert!(icon.is_file(), "packaging/windows/icon.ico must exist");
        let out_dir = std::env::var("OUT_DIR").expect("OUT_DIR is set by Cargo");
        let rc = Path::new(&out_dir).join("kunterminal-icons.rc");
        let icon_path = icon.display().to_string().replace('\\', "/");
        // The resource name must be the numeric ID 1: `gpui_platform_windows`
        // loads the window class icon with `LoadImageW(module, PCWSTR(1), IMAGE_ICON, …)`
        // (`gpui_platform_windows-0.3.0/src/platform.rs:1741`, formerly
        // `gpui-pre-windows-0.3.16`), which resolves a
        // RT_GROUP_ICON by numeric ID. A named resource such as `APP_ICON` is
        // never found, the load fails, and the window class ends up with a NULL
        // `hIcon`, so the title bar falls back to the default system icon.
        std::fs::write(&rc, format!("1 ICON \"{icon_path}\"\n"))
            .expect("failed to write generated resource script");

        println!("cargo:rerun-if-changed={}", icon.display());
        embed_resource::compile(&rc, embed_resource::NONE)
            .manifest_optional()
            .expect("failed to embed Windows icon");
    }
}
