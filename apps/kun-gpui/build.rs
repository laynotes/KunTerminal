use std::path::Path;

fn main() {
    if cfg!(target_os = "windows") {
        let manifest_dir = std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR is set by Cargo");
        let icon = Path::new(&manifest_dir)
            .join("../../packaging/windows/icon.ico")
            .canonicalize()
            .expect("packaging/windows/icon.ico must exist");
        let out_dir = std::env::var("OUT_DIR").expect("OUT_DIR is set by Cargo");
        let rc = Path::new(&out_dir).join("kunterminal-icons.rc");
        let icon_path = icon.display().to_string().replace('\\', "/");
        // The resource name must be the numeric ID 1: `gpui-pre-windows`
        // loads the window class icon with `LoadImageW(module, PCWSTR(1), IMAGE_ICON, …)`
        // (`gpui-pre-windows-0.3.16/src/platform.rs:1741`), which resolves a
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
