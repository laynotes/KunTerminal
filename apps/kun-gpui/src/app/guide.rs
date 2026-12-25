use std::path::{Path, PathBuf};

use gpui_kit::component::WindowExt;
use gpui_kit::{App, Context, Window};

use super::KunTerminalApp;
use crate::i18n::tr;
use crate::views::controls::error_notification;

const GUIDE_HTML: &str = include_str!("../../../../docs/prototype/guide.html");
const GUIDE_FILENAME: &str = "interactive-guide.html";

pub(crate) fn materialize_guide_html(cache_dir: &Path) -> std::io::Result<PathBuf> {
    std::fs::create_dir_all(cache_dir)?;
    let path = cache_dir.join(GUIDE_FILENAME);
    if std::fs::read(&path).ok().as_deref() == Some(GUIDE_HTML.as_bytes()) {
        return Ok(path);
    }
    std::fs::write(&path, GUIDE_HTML)?;
    Ok(path)
}

pub(crate) fn path_to_file_url(path: &Path) -> String {
    path_str_to_file_url(&path.to_string_lossy())
}

fn path_str_to_file_url(raw: &str) -> String {
    let mut normalized = raw.replace('\\', "/");
    let mut is_unc = false;
    if let Some(rest) = normalized.strip_prefix("//?/UNC/") {
        normalized = format!("//{rest}");
        is_unc = true;
    } else if let Some(rest) = normalized.strip_prefix("//?/") {
        normalized = rest.to_owned();
    } else if normalized.starts_with("//") {
        is_unc = true;
    }

    if is_unc {
        let rest = normalized.trim_start_matches('/');
        let mut out = String::from("file://");
        encode_url_path(&mut out, rest, false);
        return out;
    }

    if !normalized.starts_with('/') {
        normalized.insert(0, '/');
    }

    let bytes = normalized.as_bytes();
    let has_windows_drive = bytes.len() >= 3
        && bytes[0] == b'/'
        && bytes[1].is_ascii_alphabetic()
        && bytes[2] == b':'
        && (bytes.len() == 3 || bytes[3] == b'/');

    let mut out = String::from("file://");
    encode_url_path(&mut out, &normalized, has_windows_drive);
    out
}

fn encode_url_path(out: &mut String, path: &str, keep_drive_colon: bool) {
    for (idx, byte) in path.bytes().enumerate() {
        let unreserved = byte.is_ascii_alphanumeric()
            || matches!(byte, b'-' | b'.' | b'_' | b'~' | b'/')
            || (keep_drive_colon && idx == 2 && byte == b':');
        if unreserved {
            out.push(byte as char);
        } else {
            use std::fmt::Write;
            let _ = write!(out, "%{byte:02X}");
        }
    }
}

pub(crate) fn open_in_browser(cache_dir: &Path, window: &mut Window, cx: &mut App) {
    match materialize_guide_html(cache_dir) {
        Ok(path) => cx.open_url(&path_to_file_url(&path)),
        Err(err) => {
            let message = format!("{}: {err}", tr("无法打开交互式功能导览"));
            window.push_notification(error_notification(message, cx), cx);
        }
    }
}

impl KunTerminalApp {
    pub(crate) fn open_interactive_guide(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let cache_dir = self.config_store.config_dir().join("cache");
        open_in_browser(&cache_dir, window, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn materialize_writes_embedded_html_and_skips_identical_rewrite() {
        let dir = tempfile::tempdir().unwrap();
        let cache_dir = dir.path().join("cache");
        let path = materialize_guide_html(&cache_dir).unwrap();
        let content = std::fs::read_to_string(&path).unwrap();
        assert!(content.starts_with("<!doctype html>") || content.starts_with("<!DOCTYPE html>"));
        assert!(content.contains("KunTerminal"));
        assert_eq!(content.len(), GUIDE_HTML.len());

        let mtime_before = std::fs::metadata(&path).unwrap().modified().unwrap();
        let second = materialize_guide_html(&cache_dir).unwrap();
        assert_eq!(second, path);
        assert_eq!(std::fs::read(&second).unwrap(), GUIDE_HTML.as_bytes());
        let mtime_after = std::fs::metadata(&second).unwrap().modified().unwrap();
        assert_eq!(mtime_before, mtime_after);
    }

    #[test]
    fn path_to_file_url_encodes_unix_and_windows_paths() {
        assert_eq!(
            path_to_file_url(Path::new("/Users/demo/Kun Terminal/guide #1%2.html")),
            "file:///Users/demo/Kun%20Terminal/guide%20%231%252.html"
        );
        assert_eq!(
            path_str_to_file_url("/tmp/导览/index.html"),
            "file:///tmp/%E5%AF%BC%E8%A7%88/index.html"
        );
        assert_eq!(
            path_str_to_file_url(r"C:\Users\Foo Bar\cache\interactive-guide.html"),
            "file:///C:/Users/Foo%20Bar/cache/interactive-guide.html"
        );
        assert_eq!(
            path_str_to_file_url(r"\\?\C:\Users\Foo Bar\cache\interactive-guide.html"),
            "file:///C:/Users/Foo%20Bar/cache/interactive-guide.html"
        );
        assert_eq!(
            path_str_to_file_url(r"\\?\UNC\server\share dir\guide.html"),
            "file://server/share%20dir/guide.html"
        );
    }
}
