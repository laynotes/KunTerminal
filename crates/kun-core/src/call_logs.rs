//! Separate JSONL call-log storage for AI operations (`logs/ai/`) and MCP calls
//! (`logs/mcp/`). Both share [`CallLogRetentionSettings`] while locking, rotating,
//! loading, and pruning independently of each other and of `config.json`.
use std::collections::HashSet;
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

use jiff::civil::Date;
use jiff::tz::TimeZone;
use jiff::{Timestamp, ToSpan};
use kun_proto::CallLogRetentionSettings;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

const MAX_LOADED: usize = 2000;
const AI_SUMMARY_MAX_CHARS: usize = 1200;

static AI_LOG_LOCK: Mutex<()> = Mutex::new(());
static MCP_LOG_LOCK: Mutex<()> = Mutex::new(());

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CallLogKind {
    Ai,
    Mcp,
}

impl CallLogKind {
    pub fn dir_name(self) -> &'static str {
        match self {
            Self::Ai => "ai",
            Self::Mcp => "mcp",
        }
    }

    pub fn relative_dir(self) -> &'static str {
        match self {
            Self::Ai => "logs/ai/",
            Self::Mcp => "logs/mcp/",
        }
    }

    fn lock(self) -> io::Result<MutexGuard<'static, ()>> {
        let mutex = match self {
            Self::Ai => &AI_LOG_LOCK,
            Self::Mcp => &MCP_LOG_LOCK,
        };
        mutex
            .lock()
            .map_err(|_| io::Error::other("call log lock poisoned"))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CallLogStatus {
    Success,
    Failure,
    Denied,
    Timeout,
    Cancelled,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CallLogEntry {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trace_id: Option<String>,
    pub created_at_ms: i64,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub host: String,
    pub action: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub summary: String,
    pub status: CallLogStatus,
    pub duration_ms: u64,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub client: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub switched_user: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raw_status: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transport: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub queue_wait_ms: Option<u64>,
}

pub fn format_ai_trace_id(turn_id: Uuid) -> String {
    let hex = turn_id.simple().to_string();
    format!("T-{}", hex[..8].to_ascii_uppercase())
}

pub fn new_mcp_trace_id() -> String {
    let hex = Uuid::new_v4().simple().to_string();
    format!("S-{}", hex[..8].to_ascii_uppercase())
}

pub fn sanitize_id(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.len() > 64
        || !trimmed
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
    {
        return None;
    }
    Some(trimmed.to_owned())
}

pub fn sanitize_label(raw: &str, max_chars: usize) -> Option<String> {
    let cleaned: String = raw
        .chars()
        .filter(|&c| !crate::mcp::unsafe_char(c))
        .take(max_chars)
        .collect();
    let trimmed = cleaned.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

pub fn status_from_mcp_code(code: &str) -> CallLogStatus {
    match code {
        "OK" => CallLogStatus::Success,
        "DENIED"
        | "NOT_ALLOWED"
        | "NOT_AVAILABLE"
        | "AUTHORIZATION_CHANGED"
        | "SESSION_REVOKED"
        | "HTTP_401_TOKEN"
        | "HTTP_403_ORIGIN" => CallLogStatus::Denied,
        "TIMEOUT" | "APPROVAL_EXPIRED" => CallLogStatus::Timeout,
        "CANCELLED" => CallLogStatus::Cancelled,
        _ => CallLogStatus::Failure,
    }
}

pub fn from_legacy_ai_value(value: &Value) -> Option<CallLogEntry> {
    let created_raw = value.get("createdAt")?.as_str()?.trim();
    let timestamp = created_raw.parse::<Timestamp>().ok()?;
    let created_at_ms = timestamp.as_millisecond();
    let action = value
        .get("command")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let action = crate::ai::redact(action);
    let summary = value
        .get("output")
        .and_then(Value::as_str)
        .map(|s| {
            crate::ai::redact(s)
                .chars()
                .take(AI_SUMMARY_MAX_CHARS)
                .collect::<String>()
        })
        .unwrap_or_default();
    let host = value
        .get("host")
        .and_then(Value::as_str)
        .map(|s| s.trim().to_owned())
        .unwrap_or_default();
    let id = value
        .get("id")
        .and_then(Value::as_str)
        .and_then(sanitize_id)
        .unwrap_or_else(|| format!("legacy-{created_at_ms}-{}", action.len()));
    let trace_id = value
        .get("traceId")
        .and_then(Value::as_str)
        .and_then(sanitize_id);
    let status = match value.get("success").and_then(Value::as_bool) {
        Some(false) => CallLogStatus::Failure,
        Some(true) | None => CallLogStatus::Success,
    };
    let duration_ms = value
        .get("durationMs")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let client = value
        .get("client")
        .or_else(|| value.get("source"))
        .and_then(Value::as_str)
        .and_then(|s| sanitize_label(s, 64))
        .unwrap_or_else(|| "AI Copilot".to_owned());
    let model = value
        .get("model")
        .and_then(Value::as_str)
        .and_then(|s| sanitize_label(s, 96));
    let switched_user = value
        .get("switchedUser")
        .and_then(Value::as_str)
        .and_then(|s| sanitize_label(s, 64));

    Some(CallLogEntry {
        id,
        trace_id,
        created_at_ms,
        host,
        action,
        summary,
        status,
        duration_ms,
        client,
        model,
        switched_user,
        raw_status: None,
        transport: None,
        queue_wait_ms: None,
    })
}

pub fn log_dir(base_dir: &Path, kind: CallLogKind) -> PathBuf {
    base_dir.join("logs").join(kind.dir_name())
}

fn ensure_private_dir(dir: &Path) -> io::Result<()> {
    fs::create_dir_all(dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

fn open_private_append(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.create(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.open(path)
}

fn local_date(ms: i64, zone: &TimeZone) -> Option<Date> {
    Timestamp::from_millisecond(ms)
        .ok()
        .map(|ts| ts.to_zoned_datetime(zone.clone()).date())
}

fn today_local(zone: &TimeZone) -> Date {
    Timestamp::now().to_zoned_datetime(zone.clone()).date()
}

/// `retention_days = 1` keeps today; `7` keeps today and the previous 6 calendar days.
fn cutoff_date(today: Date, retention_days: u32) -> Date {
    let offset = i64::from(retention_days.saturating_sub(1));
    today.checked_sub(offset.days()).unwrap_or(today)
}

fn parse_log_filename(name: &str) -> Option<(Date, u32)> {
    let stem = name.strip_suffix(".jsonl")?;
    if stem.len() != 14 {
        return None;
    }
    let bytes = stem.as_bytes();
    if bytes[4] != b'-' || bytes[7] != b'-' || bytes[10] != b'-' {
        return None;
    }
    let date = stem[..10].parse::<Date>().ok()?;
    let seq = stem[11..].parse::<u32>().ok().filter(|&n| n >= 1)?;
    Some((date, seq))
}

fn format_log_filename(date: Date, seq: u32) -> String {
    format!("{date}-{seq:03}.jsonl")
}

fn prune_dir(dir: &Path, cutoff: Date) -> io::Result<usize> {
    let Ok(read_dir) = fs::read_dir(dir) else {
        return Ok(0);
    };
    let mut removed = 0;
    for entry in read_dir.flatten() {
        let name = entry.file_name();
        let Some(name_str) = name.to_str() else {
            continue;
        };
        let Some((date, _)) = parse_log_filename(name_str) else {
            continue;
        };
        if date < cutoff && entry.file_type().is_ok_and(|ft| ft.is_file()) {
            if fs::remove_file(entry.path()).is_ok() {
                removed += 1;
            }
        }
    }
    Ok(removed)
}

pub fn append(
    base_dir: &Path,
    kind: CallLogKind,
    entry: CallLogEntry,
    policy: CallLogRetentionSettings,
) -> io::Result<()> {
    let policy = policy.normalized();
    let max_bytes = u64::from(policy.max_file_mb) * 1024 * 1024;
    append_with_max_bytes(base_dir, kind, entry, policy.retention_days, max_bytes)
}

fn append_with_max_bytes(
    base_dir: &Path,
    kind: CallLogKind,
    entry: CallLogEntry,
    retention_days: u32,
    max_bytes: u64,
) -> io::Result<()> {
    let _guard = kind.lock()?;
    let dir = log_dir(base_dir, kind);
    ensure_private_dir(&dir)?;

    let zone = TimeZone::system();
    let today = today_local(&zone);
    let cutoff = cutoff_date(today, retention_days.max(1));
    let _ = prune_dir(&dir, cutoff);

    let entry_date = local_date(entry.created_at_ms, &zone).unwrap_or(today);
    let mut bytes = serde_json::to_vec(&entry).map_err(io::Error::other)?;
    bytes.push(b'\n');

    let mut latest_seq = 0u32;
    if let Ok(read_dir) = fs::read_dir(&dir) {
        for item in read_dir.flatten() {
            if let Some(name) = item.file_name().to_str()
                && let Some((date, seq)) = parse_log_filename(name)
                && date == entry_date
                && seq > latest_seq
            {
                latest_seq = seq;
            }
        }
    }

    let seq = if latest_seq == 0 {
        1
    } else {
        let current = dir.join(format_log_filename(entry_date, latest_seq));
        let len = fs::metadata(&current).map(|m| m.len()).unwrap_or(0);
        if len > 0 && len.saturating_add(bytes.len() as u64) > max_bytes.max(1) {
            latest_seq.saturating_add(1)
        } else {
            latest_seq
        }
    };

    let target = dir.join(format_log_filename(entry_date, seq));
    let mut file = open_private_append(&target)?;
    file.write_all(&bytes)
}

pub fn prune(
    base_dir: &Path,
    kind: CallLogKind,
    policy: CallLogRetentionSettings,
) -> io::Result<usize> {
    let _guard = kind.lock()?;
    let dir = log_dir(base_dir, kind);
    let zone = TimeZone::system();
    let cutoff = cutoff_date(today_local(&zone), policy.normalized().retention_days);
    prune_dir(&dir, cutoff)
}

pub fn load(
    base_dir: &Path,
    kind: CallLogKind,
    policy: CallLogRetentionSettings,
) -> io::Result<Vec<CallLogEntry>> {
    let _guard = kind.lock()?;
    let zone = TimeZone::system();
    let cutoff = cutoff_date(today_local(&zone), policy.normalized().retention_days);
    load_locked(base_dir, kind, cutoff, &zone)
}

fn load_locked(
    base_dir: &Path,
    kind: CallLogKind,
    cutoff: Date,
    zone: &TimeZone,
) -> io::Result<Vec<CallLogEntry>> {
    let dir = log_dir(base_dir, kind);
    let Ok(read_dir) = fs::read_dir(&dir) else {
        return Ok(Vec::new());
    };

    let mut files: Vec<(Date, u32, PathBuf)> = read_dir
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name();
            let (date, seq) = parse_log_filename(name.to_str()?)?;
            (date >= cutoff && entry.file_type().is_ok_and(|ft| ft.is_file()))
                .then_some((date, seq, entry.path()))
        })
        .collect();
    files.sort_by(|a, b| (b.0, b.1).cmp(&(a.0, a.1)));

    let mut entries = Vec::new();
    for (_, _, path) in files {
        if entries.len() >= MAX_LOADED {
            break;
        }
        let Ok(file) = File::open(path) else {
            continue;
        };
        let mut file_entries = Vec::new();
        for line in BufReader::new(file).lines().map_while(Result::ok) {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            let Ok(entry) = serde_json::from_str::<CallLogEntry>(trimmed) else {
                continue;
            };
            if local_date(entry.created_at_ms, zone).is_some_and(|d| d >= cutoff) {
                file_entries.push(entry);
            }
        }
        file_entries.reverse();
        let remaining = MAX_LOADED.saturating_sub(entries.len());
        entries.extend(file_entries.into_iter().take(remaining));
    }

    entries.sort_by(|a, b| b.created_at_ms.cmp(&a.created_at_ms));
    entries.truncate(MAX_LOADED);
    Ok(entries)
}

pub fn load_ai_with_legacy(
    base_dir: &Path,
    policy: CallLogRetentionSettings,
    legacy: &[Value],
) -> io::Result<Vec<CallLogEntry>> {
    let _guard = AI_LOG_LOCK
        .lock()
        .map_err(|_| io::Error::other("call log lock poisoned"))?;
    let zone = TimeZone::system();
    let cutoff = cutoff_date(today_local(&zone), policy.normalized().retention_days);
    let mut entries = load_locked(base_dir, CallLogKind::Ai, cutoff, &zone)?;
    let mut seen: HashSet<String> = entries.iter().map(|e| e.id.clone()).collect();

    for value in legacy {
        let Some(entry) = from_legacy_ai_value(value) else {
            continue;
        };
        if !seen.contains(&entry.id)
            && local_date(entry.created_at_ms, &zone).is_some_and(|d| d >= cutoff)
        {
            seen.insert(entry.id.clone());
            entries.push(entry);
        }
    }

    entries.sort_by(|a, b| b.created_at_ms.cmp(&a.created_at_ms));
    entries.truncate(MAX_LOADED);
    Ok(entries)
}

pub fn clear(base_dir: &Path, kind: CallLogKind) -> io::Result<()> {
    let _guard = kind.lock()?;
    let dir = log_dir(base_dir, kind);
    let Ok(read_dir) = fs::read_dir(&dir) else {
        return Ok(());
    };
    for entry in read_dir.flatten() {
        let name = entry.file_name();
        if let Some(name_str) = name.to_str()
            && parse_log_filename(name_str).is_some()
            && entry.file_type().is_ok_and(|ft| ft.is_file())
        {
            let _ = fs::remove_file(entry.path());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn sample_entry(id: &str, trace_id: Option<&str>, created_at_ms: i64) -> CallLogEntry {
        CallLogEntry {
            id: id.into(),
            trace_id: trace_id.map(str::to_owned),
            created_at_ms,
            host: "prod-web-01".into(),
            action: "uptime".into(),
            summary: "up 10 days".into(),
            status: CallLogStatus::Success,
            duration_ms: 42,
            client: "AI Copilot".into(),
            model: Some("test-model".into()),
            switched_user: None,
            raw_status: None,
            transport: None,
            queue_wait_ms: None,
        }
    }

    #[test]
    fn isolates_ai_and_mcp_directories_and_clears_independently() {
        let dir = tempfile::tempdir().unwrap();
        let now = Timestamp::now().as_millisecond();
        let policy = CallLogRetentionSettings::default();

        append(
            dir.path(),
            CallLogKind::Ai,
            sample_entry("a1", Some("T-12345678"), now),
            policy,
        )
        .unwrap();
        append(
            dir.path(),
            CallLogKind::Mcp,
            sample_entry("m1", Some("S-87654321"), now),
            policy,
        )
        .unwrap();

        assert!(log_dir(dir.path(), CallLogKind::Ai).ends_with("logs/ai"));
        assert!(log_dir(dir.path(), CallLogKind::Mcp).ends_with("logs/mcp"));
        assert_eq!(load(dir.path(), CallLogKind::Ai, policy).unwrap().len(), 1);
        assert_eq!(load(dir.path(), CallLogKind::Mcp, policy).unwrap().len(), 1);

        clear(dir.path(), CallLogKind::Ai).unwrap();
        assert!(load(dir.path(), CallLogKind::Ai, policy).unwrap().is_empty());
        assert_eq!(load(dir.path(), CallLogKind::Mcp, policy).unwrap().len(), 1);
    }

    #[test]
    fn rotates_files_when_exceeding_max_bytes_and_loads_combined() {
        let dir = tempfile::tempdir().unwrap();
        let now = Timestamp::now().as_millisecond();
        let e1 = sample_entry("e1", Some("T-AAAAAAAA"), now);
        let e2 = sample_entry("e2", Some("T-AAAAAAAA"), now + 100);
        let single_len = serde_json::to_vec(&e1).unwrap().len() as u64 + 1;

        append_with_max_bytes(dir.path(), CallLogKind::Ai, e1, 7, single_len + 10).unwrap();
        append_with_max_bytes(dir.path(), CallLogKind::Ai, e2, 7, single_len + 10).unwrap();

        let files: Vec<String> = fs::read_dir(log_dir(dir.path(), CallLogKind::Ai))
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(files.len(), 2);
        assert!(files.iter().any(|f| f.ends_with("-001.jsonl")));
        assert!(files.iter().any(|f| f.ends_with("-002.jsonl")));

        let loaded = load(
            dir.path(),
            CallLogKind::Ai,
            CallLogRetentionSettings::default(),
        )
        .unwrap();
        assert_eq!(loaded.len(), 2);
        assert_eq!(loaded[0].id, "e2");
        assert_eq!(loaded[1].id, "e1");
    }

    #[test]
    fn prunes_expired_files_and_filters_old_entries() {
        let dir = tempfile::tempdir().unwrap();
        let zone = TimeZone::system();
        let today = today_local(&zone);
        let old_date = today.checked_sub(10.days()).unwrap();
        let ai_dir = log_dir(dir.path(), CallLogKind::Ai);
        ensure_private_dir(&ai_dir).unwrap();

        let old_ts = old_date
            .at(12, 0, 0, 0)
            .to_zoned_datetime(zone.clone())
            .unwrap()
            .timestamp()
            .as_millisecond();
        let now_ts = Timestamp::now().as_millisecond();

        let old_line = serde_json::to_string(&sample_entry("old", None, old_ts)).unwrap();
        let fresh_line =
            serde_json::to_string(&sample_entry("fresh", Some("T-11111111"), now_ts)).unwrap();
        fs::write(
            ai_dir.join(format_log_filename(old_date, 1)),
            format!("{old_line}\n"),
        )
        .unwrap();
        fs::write(
            ai_dir.join(format_log_filename(today, 1)),
            format!("not-json\n{fresh_line}\n{old_line}\n"),
        )
        .unwrap();

        let policy = CallLogRetentionSettings {
            retention_days: 7,
            max_file_mb: 20,
        };
        let loaded = load(dir.path(), CallLogKind::Ai, policy).unwrap();
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].id, "fresh");

        assert_eq!(prune(dir.path(), CallLogKind::Ai, policy).unwrap(), 1);
        assert!(!ai_dir.join(format_log_filename(old_date, 1)).exists());
        assert!(ai_dir.join(format_log_filename(today, 1)).exists());
    }

    #[test]
    fn merges_legacy_ai_records_deduplicating_by_id_and_preserving_missing_trace_id() {
        let dir = tempfile::tempdir().unwrap();
        let now = Timestamp::now();
        let policy = CallLogRetentionSettings::default();
        append(
            dir.path(),
            CallLogKind::Ai,
            sample_entry("dup", Some("T-NEWTRACE"), now.as_millisecond()),
            policy,
        )
        .unwrap();
        let legacy = vec![
            json!({
                "id": "dup",
                "command": "old cmd",
                "host": "prod-1",
                "createdAt": now.to_string(),
            }),
            json!({
                "id": "legacy-only",
                "command": "df -h",
                "output": "ok",
                "host": "prod-2",
                "success": false,
                "durationMs": 120,
                "createdAt": now.to_string(),
            }),
        ];
        let loaded = load_ai_with_legacy(dir.path(), policy, &legacy).unwrap();
        assert_eq!(loaded.len(), 2);
        let dup = loaded.iter().find(|e| e.id == "dup").unwrap();
        assert_eq!(dup.trace_id.as_deref(), Some("T-NEWTRACE"));
        let old = loaded.iter().find(|e| e.id == "legacy-only").unwrap();
        assert_eq!(old.trace_id, None);
        assert_eq!(old.status, CallLogStatus::Failure);
        assert_eq!(old.duration_ms, 120);
    }

    #[cfg(unix)]
    #[test]
    fn creates_private_permissions() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let now = Timestamp::now().as_millisecond();
        append(
            dir.path(),
            CallLogKind::Mcp,
            sample_entry("perm", Some("S-00001111"), now),
            CallLogRetentionSettings::default(),
        )
        .unwrap();
        let mcp_dir = log_dir(dir.path(), CallLogKind::Mcp);
        assert_eq!(
            fs::metadata(&mcp_dir).unwrap().permissions().mode() & 0o777,
            0o700
        );
        let file = fs::read_dir(&mcp_dir)
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        assert_eq!(
            fs::metadata(&file).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
}
