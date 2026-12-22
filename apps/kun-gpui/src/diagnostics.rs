//! Bounded local diagnostics. There is deliberately no free-text log API:
//! SSH replies, profiles, terminal input/output and panic payloads can all
//! contain credentials. Keep only event types and source-code locations.
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use uuid::Uuid;

const MAX_BYTES: u64 = 128 * 1024;
const MAX_EVENTS: usize = 300;
static RECORDER: OnceLock<Recorder> = OnceLock::new();

#[derive(Serialize, Deserialize, Debug, Copy, Clone, PartialEq, Eq)]
pub(crate) enum Kind {
    Start,
    Quit,
    UncleanExit,
    Panic,
    ConfigError,
    ServiceError,
    ConnectionError,
    Authentication,
    Fingerprint,
    FileConnectionError,
    NetworkLost,
    HeartbeatTimeout,
    Retry,
    Recovered,
    RetryFailed,
    RetryCancelled,
}

/// Visual severity used by the diagnostics list. Crash entries stay paired
/// with [`Kind::crash`]; the filter keeps its binary definition.
#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub(crate) enum Level {
    /// Normal lifecycle noise (process start/quit, cancelled retries).
    Routine,
    /// Reconnect progress worth noticing but not a fault.
    Notice,
    /// Recoverable connection or configuration failures.
    Warning,
    /// Unexpected exits and panics.
    Critical,
}

impl Kind {
    pub(crate) fn crash(self) -> bool {
        matches!(self, Self::Panic | Self::UncleanExit)
    }
    pub(crate) fn level(self) -> Level {
        match self {
            Self::Start | Self::Quit | Self::RetryCancelled => Level::Routine,
            Self::Retry | Self::Recovered => Level::Notice,
            Self::ConfigError
            | Self::ServiceError
            | Self::ConnectionError
            | Self::Authentication
            | Self::Fingerprint
            | Self::FileConnectionError
            | Self::NetworkLost
            | Self::HeartbeatTimeout
            | Self::RetryFailed => Level::Warning,
            Self::UncleanExit | Self::Panic => Level::Critical,
        }
    }
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Start => "进程启动",
            Self::Quit => "正常退出",
            Self::UncleanExit => "检测到上次进程未正常退出",
            Self::Panic => "Rust 运行异常",
            Self::ConfigError => "配置加载失败",
            Self::ServiceError => "后台服务异常",
            Self::ConnectionError => "SSH 连接失败",
            Self::Authentication => "认证失败",
            Self::Fingerprint => "主机指纹需要确认",
            Self::FileConnectionError => "文件连接失败",
            Self::NetworkLost => "SSH 网络连接中断",
            Self::HeartbeatTimeout => "SSH 心跳超时，服务器未响应",
            Self::Retry => "开始自动重连",
            Self::Recovered => "SSH 已重新连接",
            Self::RetryFailed => "自动重连失败。",
            Self::RetryCancelled => "已取消自动重连",
        }
    }
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub(crate) struct Event {
    pub time_ms: i64,
    pub daemon: bool,
    pub kind: Kind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    source: Option<(String, u32, u32)>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    cause: Option<PanicCause>,
}

// Classify locally. Even a panic message from an unwrap can contain a
// private key path, a connection string or the offending command.
#[derive(Serialize, Deserialize, Debug, Copy, Clone)]
enum PanicCause {
    Bounds,
    Borrow,
    Assertion,
    Unwrap,
    Overflow,
}

impl PanicCause {
    fn classify(message: &str) -> Option<Self> {
        if message.contains("index out of bounds") || message.contains("char boundary") {
            Some(Self::Bounds)
        } else if message.contains("already borrowed") || message.contains("already being updated")
        {
            Some(Self::Borrow)
        } else if message.contains("assertion") {
            Some(Self::Assertion)
        } else if message.contains("unwrap()") {
            Some(Self::Unwrap)
        } else if message.contains("overflow") {
            Some(Self::Overflow)
        } else {
            None
        }
    }
}

impl Event {
    fn new(daemon: bool, kind: Kind) -> Self {
        let time_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as i64;
        Self {
            time_ms,
            daemon,
            kind,
            source: None,
            cause: None,
        }
    }
    fn panic(daemon: bool, file: &str, line: u32, column: u32) -> Self {
        let mut event = Self::new(daemon, Kind::Panic);
        let name = file.rsplit(['/', '\\']).next().unwrap_or_default();
        if valid_source(name) {
            event.source = Some((name.into(), line, column));
        }
        event
    }
    fn local(&self) -> Option<jiff::ZonedDateTime> {
        jiff::Timestamp::from_millisecond(self.time_ms)
            .ok()
            .map(|t| t.to_zoned_datetime(jiff::tz::TimeZone::system()))
    }
    /// Compact source location and panic cause without the report separator.
    /// Empty when the event has neither.
    pub(crate) fn detail(&self) -> String {
        let source = self
            .source
            .as_ref()
            .filter(|(file, _, _)| valid_source(file))
            .map(|(file, line, col)| format!("{file}:{line}:{col}"))
            .unwrap_or_default();
        match (source.is_empty(), self.cause) {
            (true, None) => String::new(),
            (false, None) => source,
            (true, Some(cause)) => format!("{cause:?}"),
            (false, Some(cause)) => format!("{source} · {cause:?}"),
        }
    }
    pub(crate) fn location(&self) -> String {
        let detail = self.detail();
        if detail.is_empty() {
            detail
        } else {
            format!(" · {detail}")
        }
    }
    pub(crate) fn time(&self) -> String {
        self.local()
            .map(|t| t.strftime("%Y-%m-%d %H:%M:%S").to_string())
            .unwrap_or_default()
    }
}

fn valid_source(name: &str) -> bool {
    name.ends_with(".rs")
        && name.len() < 120
        && name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b".-_".contains(&c))
}

struct Recorder {
    directory: PathBuf,
    daemon: bool,
    marker: PathBuf,
    lease: File,
}

fn path(dir: &Path, daemon: bool, previous: bool) -> PathBuf {
    let prefix = if daemon { "daemon" } else { "desktop" };
    dir.join(format!(
        "{prefix}{}.jsonl",
        if previous { ".1" } else { "" }
    ))
}

fn open_private(path: &Path, new: bool) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.append(true).read(true).create(true).create_new(new);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.open(path)
}

impl Recorder {
    fn begin(base: &Path, daemon: bool) -> io::Result<Self> {
        let directory = base.join("diagnostics");
        fs::create_dir_all(&directory)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&directory, fs::Permissions::from_mode(0o700))?;
        }
        let prefix = if daemon { "daemon-" } else { "desktop-" };
        // A live process holds an OS lock for its whole lifetime. A stale
        // marker therefore covers native crashes and forced quits as well.
        let marker = directory.join(format!("{prefix}{}.running", Uuid::new_v4()));
        let mut lease = open_private(&marker, true)?;
        lease.try_lock().map_err(io::Error::other)?;
        lease.write_all(b"1")?;
        let recorder = Self {
            directory,
            daemon,
            marker,
            lease,
        };
        for entry in fs::read_dir(&recorder.directory)?.flatten() {
            let name = entry.file_name();
            let Some(id) = name
                .to_str()
                .and_then(|n| n.strip_prefix(prefix))
                .and_then(|n| n.strip_suffix(".running"))
            else {
                continue;
            };
            if Uuid::parse_str(id).is_err()
                || entry.path() == recorder.marker
                || !entry.file_type().is_ok_and(|kind| kind.is_file())
            {
                continue;
            }
            let Ok(file) = OpenOptions::new().read(true).write(true).open(entry.path()) else {
                continue;
            };
            if file.try_lock().is_ok() {
                if file.metadata()?.len() > 0 {
                    recorder.push(Event::new(daemon, Kind::UncleanExit))?;
                    file.set_len(0)?;
                }
                let _ = fs::remove_file(entry.path());
            }
        }
        recorder.push(Event::new(daemon, Kind::Start))?;
        Ok(recorder)
    }

    fn push(&self, event: Event) -> io::Result<()> {
        let current = path(&self.directory, self.daemon, false);
        let mut bytes = serde_json::to_vec(&event)?;
        bytes.push(b'\n');
        if fs::metadata(&current).is_ok_and(|m| m.len() + bytes.len() as u64 > MAX_BYTES) {
            let previous = path(&self.directory, self.daemon, true);
            let _ = fs::remove_file(&previous);
            fs::rename(&current, previous)?;
        }
        open_private(&current, false)?.write_all(&bytes)
    }

    fn finish(&self) {
        let _ = self.push(Event::new(self.daemon, Kind::Quit));
        let _ = self.lease.set_len(0);
        let _ = fs::remove_file(&self.marker);
    }
}

pub(crate) fn install(base: &Path, daemon: bool) {
    let Ok(recorder) = Recorder::begin(base, daemon) else {
        return;
    };
    if RECORDER.set(recorder).is_err() {
        return;
    }
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        if let Some(log) = RECORDER.get() {
            let mut event = match info.location() {
                Some(loc) => Event::panic(daemon, loc.file(), loc.line(), loc.column()),
                None => Event::new(daemon, Kind::Panic),
            };
            event.cause = info.payload_as_str().and_then(PanicCause::classify);
            let _ = log.push(event);
        }
        previous(info);
    }));
}

pub(crate) fn record(kind: Kind) {
    if let Some(log) = RECORDER.get() {
        let _ = log.push(Event::new(log.daemon, kind));
    }
}
pub(crate) fn finish() {
    if let Some(log) = RECORDER.get() {
        log.finish();
    }
}

pub(crate) fn load(base: &Path) -> io::Result<Vec<Event>> {
    let mut events = Vec::<Event>::new();
    for daemon in [false, true] {
        for previous in [true, false] {
            let file = match File::open(path(&base.join("diagnostics"), daemon, previous)) {
                Ok(file) => file,
                Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
                Err(e) => return Err(e),
            };
            let mut bytes = Vec::new();
            file.take(MAX_BYTES).read_to_end(&mut bytes)?;
            for line in bytes.split(|b| *b == b'\n') {
                if let Ok(event) = serde_json::from_slice(line) {
                    events.push(event);
                }
            }
        }
    }
    events.sort_by_key(|e| e.time_ms);
    events.reverse();
    events.truncate(MAX_EVENTS);
    Ok(events)
}

pub(crate) fn clear(base: &Path) -> io::Result<()> {
    for daemon in [false, true] {
        for previous in [true, false] {
            if let Err(e) = fs::remove_file(path(&base.join("diagnostics"), daemon, previous))
                && e.kind() != io::ErrorKind::NotFound
            {
                return Err(e);
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn installed_hook_logs_a_crash_in_an_isolated_process_without_the_payload() {
        // A subprocess keeps the test runner's own panic hook intact.
        const BASE: &str = "KUN_TEST_PANIC_JOURNAL";
        if let Some(base) = std::env::var_os(BASE) {
            install(Path::new(&base), false);
            panic!("assertion failed with sensitive-example.invalid");
        }
        let dir = tempfile::tempdir().unwrap();
        let child = std::process::Command::new(std::env::current_exe().unwrap())
            .env(BASE, dir.path())
            .args(["--exact", "diagnostics::tests::installed_hook_logs_a_crash_in_an_isolated_process_without_the_payload"])
            .output().unwrap();
        assert!(!child.status.success());
        let events = load(dir.path()).unwrap();
        let panic = events
            .iter()
            .find(|event| matches!(event.kind, Kind::Panic))
            .unwrap();
        assert!(panic.location().contains("diagnostics.rs"));
        assert!(panic.location().contains("Assertion"));
        let log = fs::read_to_string(path(&dir.path().join("diagnostics"), false, false)).unwrap();
        assert!(!log.contains("sensitive-example"));
    }

    #[test]
    fn live_processes_are_not_reported_as_crashes_and_stale_leases_are() {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path();
        let active = Recorder::begin(base, false).unwrap();
        let second = Recorder::begin(base, false).unwrap();
        assert!(load(base).unwrap().iter().all(|e| !e.kind.crash()));
        drop(second);
        let restarted = Recorder::begin(base, false).unwrap();
        assert_eq!(
            load(base)
                .unwrap()
                .iter()
                .filter(|e| e.kind.crash())
                .count(),
            1
        );
        active.finish();
        restarted.finish();
        let clean = Recorder::begin(base, false).unwrap();
        assert_eq!(
            load(base)
                .unwrap()
                .iter()
                .filter(|e| e.kind.crash())
                .count(),
            1
        );
        clear(base).unwrap();
        assert!(load(base).unwrap().is_empty());
        assert!(clean.marker.exists());
        clean.finish();
    }

    #[test]
    fn bounded_journal_excludes_paths_and_recovers_after_partial_lines() {
        let dir = tempfile::tempdir().unwrap();
        let recorder = Recorder::begin(dir.path(), true).unwrap();
        let current = path(&recorder.directory, true, false);
        fs::write(&current, vec![b'x'; MAX_BYTES as usize]).unwrap();
        recorder
            .push(Event::panic(
                true,
                "/private/home/test/terminal.rs",
                123,
                10,
            ))
            .unwrap();
        let raw = fs::read_to_string(&current).unwrap();
        assert!(!raw.contains("/private"));
        let entries = load(dir.path()).unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].location(), " · terminal.rs:123:10");
        assert!(entries[0].daemon);
        assert!(path(&recorder.directory, true, true).exists());
        recorder.finish();
    }

    #[test]
    fn list_helpers_classify_levels_split_dates_and_strip_location_separator() {
        for (kind, level) in [
            (Kind::Start, Level::Routine),
            (Kind::Quit, Level::Routine),
            (Kind::RetryCancelled, Level::Routine),
            (Kind::Retry, Level::Notice),
            (Kind::Recovered, Level::Notice),
            (Kind::ConfigError, Level::Warning),
            (Kind::HeartbeatTimeout, Level::Warning),
            (Kind::RetryFailed, Level::Warning),
            (Kind::UncleanExit, Level::Critical),
            (Kind::Panic, Level::Critical),
        ] {
            assert_eq!(kind.level(), level, "{kind:?}");
        }
        assert_eq!(Kind::Panic.level(), Level::Critical);
        assert!(Kind::Panic.crash());
        assert!(!Kind::ConnectionError.crash());

        assert_eq!(Event::new(false, Kind::Start).detail(), "");
        assert_eq!(Event::new(false, Kind::Start).location(), "");

        let mut panic = Event::panic(true, "/private/home/test/terminal.rs", 123, 10);
        assert_eq!(panic.detail(), "terminal.rs:123:10");
        assert_eq!(panic.location(), " · terminal.rs:123:10");
        let time = panic.time();
        assert_eq!(time.len(), 19, "{time}");
        assert!(
            time.starts_with("20") && time.as_bytes()[10] == b' ',
            "{time}"
        );

        panic.cause = Some(PanicCause::Unwrap);
        assert_eq!(panic.detail(), "terminal.rs:123:10 · Unwrap");
        assert_eq!(panic.location(), " · terminal.rs:123:10 · Unwrap");
    }
}
