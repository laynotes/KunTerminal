//! Short-lived exec channels for MCP. No PTY, terminal buffers or session daemon.
use std::collections::VecDeque;
use std::path::Path;
use std::time::Duration;

use russh::{Channel, ChannelMsg, Disconnect, client};
use serde_json::{Value, json};
use tokio::time::{Instant, timeout, timeout_at};

use super::{
    AuthenticatedSsh, SshForwardHooks, connect_authenticated_with_hops, disconnect_jump_handles,
};
use crate::config::SavedSshRoute;
use crate::session::CoreError;

// Only tools that return text capture a bounded 16 KiB preview.
#[derive(Default)]
pub(crate) struct Preview {
    pub progress: Option<crate::ai::AiCommandProgress>,
    pub text: String,
    pub truncated: bool,
    /// Desktop AI exec_command truncates output > 64 KiB instead of failing
    /// with ACTION_RESULT_UNKNOWN and reports COMMAND_TIMEOUT / OUTPUT_TOO_LARGE.
    pub ai_exec: bool,
}

impl Preview {
    pub(crate) fn from_bytes(data: &[u8], route: &SavedSshRoute) -> Self {
        Self::from_bytes_with_secrets(data, route, &[])
    }

    pub(crate) fn from_bytes_with_secrets(
        data: &[u8],
        route: &SavedSshRoute,
        extra_secrets: &[&str],
    ) -> Self {
        Self::scrub(data, route, extra_secrets, 16 * 1024)
    }

    fn scrub(data: &[u8], route: &SavedSshRoute, extra_secrets: &[&str], limit: usize) -> Self {
        let Ok(text) = std::str::from_utf8(data) else {
            return Self::default();
        };
        if text.contains('\0') || text.contains("PRIVATE KEY") {
            return Self::default();
        }
        // Redact the entire stream before cutting a preview, even for tokens
        // split across SSH packets. Suppress any line echoing login secrets.
        let credentials = route
            .hops
            .iter()
            .chain([&route.target])
            .flat_map(|c| [&c.password, &c.passphrase, &c.private_key_path])
            .map(String::as_str)
            .chain(extra_secrets.iter().copied())
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>();
        let mut safe = String::new();
        for line in text.lines() {
            if crate::sensitive_command(line)
                || credentials.iter().any(|s| line.contains(s))
                || line
                    .chars()
                    .any(|c| c != '\t' && crate::mcp::unsafe_char(c))
            {
                safe.push_str("[REDACTED]");
            } else {
                safe.push_str(&line.replace('\t', "    "));
            }
            safe.push('\n');
        }
        let mut text = crate::ai::redact(safe.trim_end());
        let truncated = text.len() > limit;
        if truncated {
            text.truncate(text.floor_char_boundary(limit - 4));
            text.push_str("\n…");
        }
        Self {
            text,
            truncated,
            progress: None,
            ai_exec: false,
        }
    }
}

fn trim_incomplete_utf8(bytes: &[u8]) -> &[u8] {
    match std::str::from_utf8(bytes) {
        Ok(_) => bytes,
        Err(err) if err.error_len().is_none() => &bytes[..err.valid_up_to()],
        Err(_) => bytes,
    }
}

fn finalize_ai_preview(
    slot: &mut Preview,
    data: &[u8],
    route: &SavedSshRoute,
    extra_secrets: &[&str],
    overflowed: bool,
) {
    let mut updated =
        Preview::from_bytes_with_secrets(trim_incomplete_utf8(data), route, extra_secrets);
    updated.ai_exec = true;
    if overflowed {
        updated.truncated = true;
    }
    if updated.truncated && !updated.text.is_empty() && !updated.text.contains("[输出较长，已截断]")
    {
        if let Some(base) = updated.text.strip_suffix("\n…") {
            updated.text = format!("{base}\n… [输出较长，已截断]");
        } else {
            updated.text.push_str("\n… [输出较长，已截断]");
        }
    }
    *slot = updated;
}

#[derive(Default, Clone)]
pub(crate) struct CheckRequest {
    /// Legacy single `service` argument, also reported as `serviceState`.
    pub primary: Option<String>,
    pub services: Vec<String>,
    pub mounts: Vec<String>,
    pub top_processes: Option<u8>,
    pub journal: Option<Journal>,
}

#[derive(Clone)]
pub(crate) struct Journal {
    pub unit: String,
    pub lines: u16,
}

pub(crate) enum Operation<'a> {
    Check {
        request: &'a CheckRequest,
    },
    /// Only constructed from a shared, saved command after checking the policy.
    Action {
        command: String,
    },
    Exec {
        command: String,
        preview: Option<&'a mut Preview>,
    },
}

const MAX_OUTPUT: usize = 64 * 1024;
const AI_DRAIN_LIMIT: usize = 16 * 1024 * 1024;
const BAD_METRICS: &str = "INVALID_CHECK_RESULT";
const UNKNOWN: &str = "ACTION_RESULT_UNKNOWN";
pub(crate) const COMMAND_TIMEOUT: &str = "COMMAND_TIMEOUT";
pub(crate) const OUTPUT_TOO_LARGE: &str = "OUTPUT_TOO_LARGE";
type Response = Result<Value, &'static str>;

pub(crate) fn valid_service(name: &str) -> bool {
    name.len() <= 120
        && name
            .as_bytes()
            .first()
            .is_some_and(u8::is_ascii_alphanumeric)
        && !name.contains("..")
        && name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"_@.-".contains(&c))
}

pub(crate) fn valid_mount(path: &str) -> bool {
    !path.is_empty()
        && path.len() <= 256
        && path.starts_with('/')
        && !path.contains("//")
        && !path.contains("..")
        && path
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"/._-".contains(&b))
}

fn unit_name(name: &str) -> Result<String, &'static str> {
    if !valid_service(name) {
        return Err("INVALID_SERVICE");
    }
    Ok(if name.ends_with(".service") {
        name.to_owned()
    } else {
        format!("{name}.service")
    })
}

fn health_command(request: &CheckRequest) -> Result<String, &'static str> {
    // /bin/sh has no portable pipefail. Run each probe separately so a
    // successful formatter cannot conceal a missing utility or failed check.
    let mut script = String::from(
        r#"set -e
export LC_ALL=C
snapshot() {
  awk '$1 == "cpu" {if (NF < 9) exit 1; printf "cpu %.0f %.0f\n", $2+$3+$4+$5+$6+$7+$8+$9, $5+$6; exit}' /proc/stat
}
snapshot
sleep 1
snapshot
awk '$1 == "MemTotal:" {t=$2} $1 == "MemAvailable:" {a=$2} END {if (t !~ /^[0-9]+$/ || a !~ /^[0-9]+$/) exit 1; print "mem", t, a}' /proc/meminfo
disk=$(df -Pk /)
printf '%s\n' "$disk" | awk 'NR==2 {print "disk", "/", $(NF-1)}'
awk '{print "load", $1, $2, $3}' /proc/loadavg
"#,
    );
    for mount in &request.mounts {
        if mount == "/" {
            continue;
        }
        if !valid_mount(mount) {
            return Err("INVALID_MOUNT");
        }
        script.push_str(&format!(
            "disk=$(df -Pk {})\nprintf '%s\\n' \"$disk\" | awk -v m={} 'NR==2 {{print \"disk\", m, $(NF-1)}}'\n",
            shell_words::quote(mount),
            shell_words::quote(mount),
        ));
    }
    // Some versions return a nonzero status even with an explicit not-found
    // state. Only accept that specific failure as a useful service result.
    let show = r#"/^LoadState=/ {l=$0} /^ActiveState=/ {a=$0}
END {if (rc && l != "LoadState=not-found") exit 1; print "svc", u, l, a}"#;
    for service in &request.services {
        let unit = unit_name(service)?;
        script.push_str(&format!(
            "rc=0\nunit=$(systemctl --no-pager show -p LoadState -p ActiveState -- {}) || rc=$?\nprintf '%s\\n' \"$unit\" | awk -v rc=\"$rc\" -v u={} {}\n",
            shell_words::quote(&unit),
            shell_words::quote(service),
            shell_words::quote(show),
        ));
    }
    if let Some(limit) = request.top_processes {
        if !(1..=20).contains(&limit) {
            return Err("INVALID_CHECK");
        }
        script.push_str(&format!(
            "procs=$(ps -eo pid=,pcpu=,pmem=,comm= --sort=-pcpu)\nprintf '%s\\n' \"$procs\" | awk 'NR<={limit} {{print \"top\", $1, $2, $3, $4}}'\n"
        ));
    }
    if let Some(journal) = &request.journal {
        if !(1..=200).contains(&journal.lines) {
            return Err("INVALID_CHECK");
        }
        let unit = unit_name(&journal.unit)?;
        // Leave journalctl last, with no pipeline. Even an empty journal has
        // an explicit boundary, and log lines cannot become probe fields.
        script.push_str(&format!(
            "printf 'journal\\n'\njournalctl --no-pager -n {} -o cat -u {} --quiet\n",
            journal.lines,
            shell_words::quote(&unit),
        ));
    }
    Ok(format!("/bin/sh -c {}", shell_words::quote(&script)))
}

fn parse_metrics(data: &[u8], request: &CheckRequest) -> Response {
    let text = std::str::from_utf8(data).map_err(|_| BAD_METRICS)?;
    let mut cpu: Vec<(u64, u64)> = Vec::new();
    let mut memory: Option<(u64, u64)> = None;
    let mut root: Option<u8> = None;
    let mut disks: Vec<Value> = Vec::new();
    let mut load: Option<[f64; 3]> = None;
    let mut services: Vec<Value> = Vec::new();
    let mut primary_state: Option<&str> = None;
    let mut top: Vec<Value> = Vec::new();
    let (text, logs) = if let Some(journal) = &request.journal {
        let (metrics, logs) = text.split_once("\njournal\n").ok_or(BAD_METRICS)?;
        if logs.lines().count() > usize::from(journal.lines) {
            return Err(BAD_METRICS);
        }
        (metrics, Some(logs))
    } else {
        (text, None)
    };
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("cpu ") {
            let mut fields = rest.split_ascii_whitespace();
            let (Some(total), Some(idle)) = (
                fields.next().and_then(|v| v.parse::<u64>().ok()),
                fields.next().and_then(|v| v.parse::<u64>().ok()),
            ) else {
                return Err(BAD_METRICS);
            };
            if fields.next().is_some() || cpu.len() >= 2 {
                return Err(BAD_METRICS);
            }
            cpu.push((total, idle));
        } else if let Some(rest) = line.strip_prefix("mem ") {
            let mut fields = rest.split_ascii_whitespace();
            let (Some(total), Some(available)) = (
                fields.next().and_then(|v| v.parse::<u64>().ok()),
                fields.next().and_then(|v| v.parse::<u64>().ok()),
            ) else {
                return Err(BAD_METRICS);
            };
            if fields.next().is_some() || total == 0 || available > total || memory.is_some() {
                return Err(BAD_METRICS);
            }
            memory = Some((total, available));
        } else if let Some(rest) = line.strip_prefix("disk ") {
            let (mount, pct) = rest.rsplit_once(' ').ok_or(BAD_METRICS)?;
            let pct = pct
                .strip_suffix('%')
                .and_then(|v| v.parse::<u8>().ok())
                .filter(|v| *v <= 100)
                .ok_or(BAD_METRICS)?;
            if (mount != "/" && !request.mounts.iter().any(|m| m == mount))
                || disks.iter().any(|entry| entry["mount"] == mount)
            {
                return Err(BAD_METRICS);
            }
            if mount == "/" {
                root = Some(pct);
            }
            disks.push(json!({"mount": mount, "usedPct": pct}));
        } else if let Some(rest) = line.strip_prefix("load ") {
            let mut values = [0.0; 3];
            let mut fields = rest.split_ascii_whitespace();
            for value in &mut values {
                *value = fields
                    .next()
                    .and_then(|s| s.parse::<f64>().ok())
                    .filter(|n| (0.0..=10_000_000.0).contains(n))
                    .ok_or(BAD_METRICS)?;
            }
            if fields.next().is_some() || load.replace(values).is_some() {
                return Err(BAD_METRICS);
            }
        } else if let Some(rest) = line.strip_prefix("svc ") {
            let mut fields = rest.split_ascii_whitespace();
            let name = fields.next().ok_or(BAD_METRICS)?;
            let (mut load_state, mut active) = (None, None);
            for token in fields {
                if let Some(value) = token.strip_prefix("LoadState=") {
                    if value.is_empty() || load_state.replace(value).is_some() {
                        return Err(BAD_METRICS);
                    }
                } else if let Some(value) = token.strip_prefix("ActiveState=") {
                    if value.is_empty() || active.replace(value).is_some() {
                        return Err(BAD_METRICS);
                    }
                } else {
                    return Err(BAD_METRICS);
                }
            }
            let state = match (load_state, active) {
                (Some("not-found"), Some(_)) => "not_found",
                (
                    Some(_),
                    Some(
                        s @ ("active" | "inactive" | "failed" | "reloading" | "activating"
                        | "deactivating" | "maintenance" | "refreshing"),
                    ),
                ) => s,
                _ => return Err(BAD_METRICS),
            };
            if !request.services.iter().any(|s| s == name)
                || services.iter().any(|entry| entry["name"] == name)
            {
                return Err(BAD_METRICS);
            }
            if request.primary.as_deref() == Some(name) {
                primary_state = Some(state);
            }
            services.push(json!({"name": name, "state": state}));
        } else if let Some(rest) = line.strip_prefix("top ") {
            let mut fields = rest.split_ascii_whitespace();
            let pid = fields
                .next()
                .and_then(|v| v.parse::<u64>().ok())
                .filter(|v| *v <= u32::MAX as u64)
                .ok_or(BAD_METRICS)?;
            let cpu = fields
                .next()
                .and_then(|v| v.parse::<f64>().ok())
                .filter(|v| (0.0..=1_000_000.0).contains(v))
                .ok_or(BAD_METRICS)?;
            let memory = fields
                .next()
                .and_then(|v| v.parse::<f64>().ok())
                .filter(|v| (0.0..=100.0).contains(v))
                .ok_or(BAD_METRICS)?;
            let name = fields.next().ok_or(BAD_METRICS)?;
            if fields.next().is_some()
                || top.len() >= request.top_processes.unwrap_or(0) as usize
                || name.chars().any(crate::mcp::unsafe_char)
            {
                return Err(BAD_METRICS);
            }
            top.push(json!({
                "pid": pid, "cpuPct": cpu, "memoryPct": memory, "name": name,
            }));
        } else {
            return Err(BAD_METRICS);
        }
    }
    if cpu.len() != 2
        || memory.is_none()
        || load.is_none()
        || root.is_none()
        || request.top_processes.is_some() && top.is_empty()
        || request
            .mounts
            .iter()
            .any(|mount| !disks.iter().any(|entry| entry["mount"] == mount.as_str()))
        || request.primary.is_some() && primary_state.is_none()
        || request
            .services
            .iter()
            .any(|name| !services.iter().any(|entry| entry["name"] == name.as_str()))
    {
        return Err(BAD_METRICS);
    }
    let (total0, idle0) = cpu[0];
    let (total1, idle1) = cpu[1];
    let elapsed = total1
        .checked_sub(total0)
        .filter(|v| *v > 0)
        .ok_or(BAD_METRICS)?;
    let idle = idle1.checked_sub(idle0).ok_or(BAD_METRICS)?;
    if idle0 > total0 || idle > elapsed {
        return Err(BAD_METRICS);
    }
    let (mem_total, mem_available) = memory.unwrap();
    let used_pct =
        |total: u64, free: u64| ((total - free) as f64 * 1000.0 / total as f64).round() / 10.0;
    let load = load.unwrap();
    let mut value = json!({
        "cpuUsedPct": used_pct(elapsed, idle),
        "memoryTotalKiB": mem_total,
        "memoryAvailableKiB": mem_available,
        "memoryUsedPct": used_pct(mem_total, mem_available),
        "rootDiskUsedPct": root.unwrap(),
        "disks": disks,
        "load1m": load[0], "load5m": load[1], "load15m": load[2],
    });
    if !services.is_empty() {
        value["services"] = json!(services);
    }
    if let Some(state) = primary_state {
        value["serviceState"] = json!(state);
    }
    if request.top_processes.is_some() {
        value["topProcesses"] = json!(top);
    }
    if let Some(logs) = logs {
        value["logs"] = json!(logs);
    }
    Ok(value)
}

pub(crate) async fn connect(
    route: &SavedSshRoute,
    known_hosts: &Path,
) -> Result<AuthenticatedSsh, &'static str> {
    connect_authenticated_with_hops(
        &route.target,
        &route.hops,
        route.keepalive,
        known_hosts,
        SshForwardHooks::default(),
        None,
    )
    .await
    .map_err(|err| match err {
        CoreError::HostKeyConflict(_) => "HOST_KEY_REQUIRED",
        CoreError::Auth(_) => "AUTH_FAILED",
        _ => "SSH_FAILED",
    })
}

pub(crate) async fn execute(
    route: SavedSshRoute,
    known_hosts: &Path,
    op: Operation<'_>,
    before_exec: impl FnOnce() -> bool,
    shared: Option<&AuthenticatedSsh>,
) -> Response {
    let result = execute_tracked(&route, known_hosts, op, before_exec, shared, None).await;
    drop(route);
    result
}

pub(crate) async fn execute_tracked(
    route: &SavedSshRoute,
    known_hosts: &Path,
    op: Operation<'_>,
    before_exec: impl FnOnce() -> bool,
    shared: Option<&AuthenticatedSsh>,
    dispatched_flag: Option<&std::sync::atomic::AtomicBool>,
) -> Response {
    let is_action = !matches!(op, Operation::Check { .. });
    execute_tracked_with_timeout(
        route,
        known_hosts,
        op,
        before_exec,
        shared,
        dispatched_flag,
        Duration::from_secs(if is_action { 120 } else { 15 }),
    )
    .await
}

pub(crate) async fn execute_tracked_with_timeout(
    route: &SavedSshRoute,
    known_hosts: &Path,
    op: Operation<'_>,
    before_exec: impl FnOnce() -> bool,
    shared: Option<&AuthenticatedSsh>,
    dispatched_flag: Option<&std::sync::atomic::AtomicBool>,
    limit: Duration,
) -> Response {
    let (command, action, check, mut preview) = match op {
        Operation::Check { request } => (health_command(request)?, false, Some(request), None),
        Operation::Action { command } => (command, true, None, None),
        Operation::Exec { command, preview } => (command, true, None, preview),
    };
    let ai_exec = preview.as_ref().is_some_and(|p| p.ai_exec);
    let mut live_route = None;
    let deadline = Instant::now() + limit;
    // `client::Handle` is not `Clone`: a reused session is borrowed for the
    // duration of the call, so the broker must keep it alive (and unchanged).
    let handle = match shared {
        Some(shared) => &shared.handle,
        None => {
            if let Some(progress) = preview.as_ref().and_then(|p| p.progress.as_ref()) {
                progress.set_stage(crate::ai::AiCommandStage::ConnectingSsh);
            }
            let ssh = timeout_at(
                deadline,
                connect_authenticated_with_hops(
                    &route.target,
                    &route.hops,
                    route.keepalive,
                    known_hosts,
                    SshForwardHooks::default(),
                    None,
                ),
            )
            .await
            .map_err(|_| "TIMEOUT")?
            .map_err(|err| match err {
                CoreError::HostKeyConflict(_) => "HOST_KEY_REQUIRED",
                CoreError::Auth(_) => "AUTH_FAILED",
                _ => "SSH_FAILED",
            })?;
            live_route = Some(ssh);
            &live_route.as_ref().expect("route present").handle
        }
    };
    let mut captured = Vec::new();
    let result = async {
        let mut channel = timeout_at(deadline, handle.channel_open_session())
            .await
            .map_err(|_| "TIMEOUT")?
            .map_err(|_| "SSH_FAILED")?;
        if !before_exec() {
            return Err("NOT_AVAILABLE");
        }
        if Instant::now() >= deadline {
            return Err("TIMEOUT");
        }
        timeout_at(deadline, channel.exec(true, command))
            .await
            .map_err(|_| "TIMEOUT")?
            .map_err(|_| "SSH_FAILED")?;
        if let Some(flag) = dispatched_flag {
            flag.store(true, std::sync::atomic::Ordering::Release);
        }
        if let Some(progress) = preview.as_ref().and_then(|p| p.progress.as_ref()) {
            progress.set_stage(crate::ai::AiCommandStage::WaitingOutput);
        }
        let recv_result = timeout_at(deadline, async {
            // Even a saved action which unexpectedly reads stdin should receive EOF.
            let _ = channel.eof().await;
            receive(
                &mut channel,
                action,
                check,
                ai_exec,
                preview.is_some().then_some(&mut captured),
                preview
                    .as_ref()
                    .and_then(|p| p.progress.as_ref())
                    .map(|p| (p, route)),
            )
            .await
        })
        .await;
        match recv_result {
            Ok(Ok((val, overflowed))) => {
                if let Some(slot) = preview.as_deref_mut() {
                    if ai_exec {
                        finalize_ai_preview(slot, &captured, route, &[], overflowed);
                    } else {
                        *slot = Preview::from_bytes(&captured, route);
                    }
                }
                Ok(val)
            }
            Ok(Err(OUTPUT_TOO_LARGE)) if ai_exec => {
                let _ = timeout(Duration::from_millis(300), channel.close()).await;
                if let Some(slot) = preview.as_deref_mut() {
                    finalize_ai_preview(slot, &captured, route, &[], true);
                }
                Err(OUTPUT_TOO_LARGE)
            }
            Ok(Err(err)) => Err(err),
            Err(_) => {
                let _ = timeout(Duration::from_millis(300), channel.close()).await;
                if action && ai_exec {
                    if let Some(slot) = preview.as_deref_mut() {
                        finalize_ai_preview(slot, &captured, route, &[], captured.len() >= MAX_OUTPUT);
                    }
                    Err(COMMAND_TIMEOUT)
                } else if action {
                    Err(UNKNOWN)
                } else {
                    Err("TIMEOUT")
                }
            }
        }
    }
    .await;

    let mut result = result;
    if let Ok(value) = &mut result
        && let Some(journal) = check.and_then(|request| request.journal.as_ref())
    {
        let _ = journal;
        let raw = value["logs"].as_str().unwrap_or_default().to_owned();
        let preview = Preview::from_bytes(raw.as_bytes(), route);
        value["logs"] = json!(preview.text);
        value["logsTruncated"] = json!(preview.truncated);
    }
    // Preserve a known execution result even if the peer stalls during disconnect.
    if let Some(ssh) = live_route {
        let _ = timeout(Duration::from_millis(400), async {
            let _ = ssh
                .handle
                .disconnect(Disconnect::ByApplication, "done", "en")
                .await;
            disconnect_jump_handles(ssh.jump_handles).await;
        })
        .await;
    }
    result
}

async fn receive(
    channel: &mut Channel<client::Msg>,
    action: bool,
    check: Option<&CheckRequest>,
    ai_exec: bool,
    mut capture: Option<&mut Vec<u8>>,
    live: Option<(&crate::ai::AiCommandProgress, &SavedSshRoute)>,
) -> Result<(Value, bool), &'static str> {
    let uncertain = if action { UNKNOWN } else { "CHECK_FAILED" };
    let mut accepted = false;
    let mut status = None;
    let mut stdout = Vec::new();
    let mut remaining = MAX_OUTPUT;
    let mut total_bytes = 0usize;
    let mut overflowed = false;
    loop {
        match channel.wait().await {
            Some(ChannelMsg::Success) => accepted = true,
            Some(ChannelMsg::Failure) => return Err("EXEC_REFUSED"),
            Some(ChannelMsg::ExitSignal { .. }) | None => return Err(uncertain),
            Some(ChannelMsg::Data { data }) => {
                if !ai_exec {
                    remaining = remaining.checked_sub(data.len()).ok_or(uncertain)?;
                    if !action {
                        stdout.extend_from_slice(&data);
                    } else if let Some(bytes) = &mut capture {
                        bytes.extend_from_slice(&data);
                        if let Some((progress, route)) = live {
                            progress.update(bytes, |data| {
                                Preview::scrub(data, route, &[], MAX_OUTPUT).text
                            });
                        }
                    }
                } else {
                    total_bytes = total_bytes.saturating_add(data.len());
                    if total_bytes > AI_DRAIN_LIMIT {
                        return Err(OUTPUT_TOO_LARGE);
                    }
                    if let Some(bytes) = &mut capture {
                        let room = MAX_OUTPUT.saturating_sub(bytes.len());
                        if data.len() > room {
                            overflowed = true;
                        }
                        let take = room.min(data.len());
                        if take > 0 {
                            bytes.extend_from_slice(&data[..take]);
                            if let Some((progress, route)) = live {
                                progress.update(bytes, |data| {
                                    Preview::scrub(trim_incomplete_utf8(data), route, &[], MAX_OUTPUT)
                                        .text
                                });
                            }
                        }
                    }
                }
            }
            Some(ChannelMsg::ExtendedData { data, .. }) => {
                if !ai_exec {
                    remaining = remaining.checked_sub(data.len()).ok_or(uncertain)?;
                    if let Some(bytes) = &mut capture {
                        bytes.extend_from_slice(&data);
                        if let Some((progress, route)) = live {
                            progress.update(bytes, |data| {
                                Preview::scrub(data, route, &[], MAX_OUTPUT).text
                            });
                        }
                    }
                } else {
                    total_bytes = total_bytes.saturating_add(data.len());
                    if total_bytes > AI_DRAIN_LIMIT {
                        return Err(OUTPUT_TOO_LARGE);
                    }
                    if let Some(bytes) = &mut capture {
                        let room = MAX_OUTPUT.saturating_sub(bytes.len());
                        if data.len() > room {
                            overflowed = true;
                        }
                        let take = room.min(data.len());
                        if take > 0 {
                            bytes.extend_from_slice(&data[..take]);
                            if let Some((progress, route)) = live {
                                progress.update(bytes, |data| {
                                    Preview::scrub(trim_incomplete_utf8(data), route, &[], MAX_OUTPUT)
                                        .text
                                });
                            }
                        }
                    }
                }
            }
            Some(ChannelMsg::ExitStatus { exit_status }) => {
                if status.replace(exit_status).is_some() {
                    return Err(uncertain);
                }
            }
            Some(ChannelMsg::Close) => break,
            // A status may arrive after EOF.
            _ => {}
        }
    }
    let exit = status.filter(|_| accepted).ok_or(uncertain)?;
    if action {
        Ok((json!({ "exitCode": exit, "success": exit == 0 }), overflowed))
    } else if exit != 0 {
        Err("CHECK_FAILED")
    } else {
        Ok((parse_metrics(&stdout, check.ok_or(BAD_METRICS)?)?, overflowed))
    }
}

/// A single PTY shell channel owned by the desktop broker for interactive tools.
pub(crate) struct TerminalChannel {
    channel: Channel<client::Msg>,
    buffer: VecDeque<u8>,
    closed: bool,
}

async fn wait_reply(channel: &mut Channel<client::Msg>) -> Result<(), &'static str> {
    loop {
        match timeout(Duration::from_secs(10), channel.wait()).await {
            Ok(Some(ChannelMsg::Success)) => return Ok(()),
            Ok(Some(ChannelMsg::Failure)) => return Err("EXEC_REFUSED"),
            Ok(Some(ChannelMsg::Close)) | Ok(None) => return Err("SSH_FAILED"),
            Ok(Some(_)) => continue,
            Err(_) => return Err("TIMEOUT"),
        }
    }
}

impl TerminalChannel {
    pub(crate) async fn open(ssh: &AuthenticatedSsh) -> Result<Self, &'static str> {
        let mut channel = timeout(Duration::from_secs(10), ssh.handle.channel_open_session())
            .await
            .map_err(|_| "TIMEOUT")?
            .map_err(|_| "SSH_FAILED")?;
        channel
            .request_pty(true, "xterm-256color", 120, 32, 0, 0, &[])
            .await
            .map_err(|_| "SSH_FAILED")?;
        wait_reply(&mut channel).await?;
        channel
            .request_shell(true)
            .await
            .map_err(|_| "SSH_FAILED")?;
        wait_reply(&mut channel).await?;
        Ok(Self {
            channel,
            buffer: VecDeque::new(),
            closed: false,
        })
    }

    pub(crate) async fn send(&mut self, input: &str) -> Result<(), &'static str> {
        if self.closed {
            return Err("TERMINAL_CLOSED");
        }
        self.channel
            .data(input.as_bytes())
            .await
            .map_err(|_| "SSH_FAILED")
    }

    pub(crate) async fn switch_user(
        &mut self,
        plan: &crate::switch_user::SwitchPlan,
        password: Option<&str>,
        authorized: impl Fn() -> bool,
    ) -> Result<(), &'static str> {
        if self.closed {
            return Err("TERMINAL_CLOSED");
        }
        if !crate::switch_user::valid_su_user(&plan.target) {
            return Err("INVALID_ARGUMENTS");
        }
        // Let any initial login banner settle before sending the handshake script.
        let _ = self
            .collect(
                Duration::from_millis(300),
                Duration::from_millis(120),
                MAX_OUTPUT,
            )
            .await;
        self.buffer.clear();
        if self.closed {
            return Err("TERMINAL_CLOSED");
        }
        if !authorized() {
            return Err("NOT_AVAILABLE");
        }
        let nonce = uuid::Uuid::new_v4().simple().to_string();
        let line = format!(
            "{}\n",
            crate::switch_user::switch_interactive_script(plan, &nonce, "", password.is_some())
        );
        self.send(&line).await?;
        let mut observer = crate::switch_user::SuSwitchObserver::new(&plan.target, &nonce);
        let mut parser = vte::Parser::new();
        let mut sent_password = false;
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            if !authorized() {
                return Err("AUTHORIZATION_CHANGED");
            }
            let msg = timeout_at(deadline, self.channel.wait())
                .await
                .map_err(|_| "TIMEOUT")?;
            let bytes = match msg {
                Some(ChannelMsg::Data { data }) | Some(ChannelMsg::ExtendedData { data, .. }) => {
                    data
                }
                Some(ChannelMsg::Close) | Some(ChannelMsg::Eof) | None => {
                    self.closed = true;
                    return Err("SWITCH_USER_FAILED");
                }
                Some(_) => continue,
            };
            match observer.observe(&mut parser, &bytes) {
                crate::switch_user::SwitchSignal::Waiting => {}
                crate::switch_user::SwitchSignal::Ready => {
                    let Some(password) = password else {
                        return Err("AUTH_FAILED");
                    };
                    if sent_password {
                        return Err("SWITCH_USER_FAILED");
                    }
                    if !authorized() {
                        return Err("AUTHORIZATION_CHANGED");
                    }
                    sent_password = true;
                    self.send(&format!("{password}\n")).await?;
                }
                crate::switch_user::SwitchSignal::Verified => {
                    let _ = self
                        .collect(
                            Duration::from_millis(150),
                            Duration::from_millis(80),
                            MAX_OUTPUT,
                        )
                        .await;
                    self.buffer.clear();
                    return Ok(());
                }
                crate::switch_user::SwitchSignal::Failed(err) => return Err(err.code()),
            }
        }
    }

    pub(crate) async fn close(&mut self) {
        self.closed = true;
        let _ = timeout(Duration::from_millis(300), self.channel.close()).await;
    }

    /// Drain buffered and newly arrived output. Waits up to `wait` for the
    /// first byte and stops after `idle` quiet time once output starts.
    pub(crate) async fn collect(
        &mut self,
        wait: Duration,
        idle: Duration,
        limit: usize,
    ) -> (Vec<u8>, bool) {
        let start = Instant::now();
        let mut out = Vec::new();
        while out.len() < limit && !self.buffer.is_empty() {
            out.push(self.buffer.pop_front().unwrap());
        }
        let mut last = Instant::now();
        while out.len() < limit && !self.closed {
            let total_left = wait.saturating_sub(start.elapsed());
            if total_left.is_zero() {
                break;
            }
            let step = if out.is_empty() {
                total_left
            } else {
                total_left.min(idle.saturating_sub(last.elapsed()))
            };
            if step.is_zero() {
                break;
            }
            match timeout(step, self.channel.wait()).await {
                Ok(Some(ChannelMsg::Data { data })) => {
                    last = Instant::now();
                    append_capped(&mut out, &mut self.buffer, &data, limit);
                }
                Ok(Some(ChannelMsg::ExtendedData { data, .. })) => {
                    last = Instant::now();
                    append_capped(&mut out, &mut self.buffer, &data, limit);
                }
                Ok(Some(ChannelMsg::Close)) | Ok(Some(ChannelMsg::Eof)) | Ok(None) => {
                    self.closed = true;
                    break;
                }
                Ok(Some(_)) => {}
                Err(_) => {
                    if !out.is_empty() || start.elapsed() >= wait {
                        break;
                    }
                }
            }
        }
        (out, self.closed)
    }
}

fn append_capped(out: &mut Vec<u8>, buffer: &mut VecDeque<u8>, data: &[u8], limit: usize) {
    let room = limit.saturating_sub(out.len());
    let take = room.min(data.len());
    out.extend_from_slice(&data[..take]);
    let rest = &data[take..];
    for byte in rest.iter().rev() {
        buffer.push_front(*byte);
    }
    while buffer.len() > MAX_OUTPUT {
        buffer.pop_back();
    }
}

pub(crate) async fn execute_switched(
    route: SavedSshRoute,
    known_hosts: &Path,
    plan: &crate::switch_user::SwitchPlan,
    password: Option<&str>,
    command: &str,
    preview: Option<&mut Preview>,
    authorized: impl Fn() -> bool,
    shared: Option<&AuthenticatedSsh>,
) -> Response {
    let result = execute_switched_tracked(
        &route,
        known_hosts,
        plan,
        password,
        command,
        preview,
        authorized,
        shared,
        None,
    )
    .await;
    drop(route);
    result
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn execute_switched_tracked(
    route: &SavedSshRoute,
    known_hosts: &Path,
    plan: &crate::switch_user::SwitchPlan,
    password: Option<&str>,
    command: &str,
    preview: Option<&mut Preview>,
    authorized: impl Fn() -> bool,
    shared: Option<&AuthenticatedSsh>,
    dispatched_flag: Option<&std::sync::atomic::AtomicBool>,
) -> Response {
    if !crate::switch_user::valid_su_user(&plan.target) {
        return Err("INVALID_ARGUMENTS");
    }
    let ai_exec = preview.as_ref().is_some_and(|p| p.ai_exec);
    let extra_secrets: Vec<&str> = password.into_iter().collect();
    let mut live_route = None;
    let deadline = Instant::now() + Duration::from_secs(120);
    let ssh = match shared {
        Some(ssh) => ssh,
        None => {
            if let Some(progress) = preview.as_ref().and_then(|p| p.progress.as_ref()) {
                progress.set_stage(crate::ai::AiCommandStage::ConnectingSsh);
            }
            let connected = timeout_at(deadline, connect(route, known_hosts))
                .await
                .map_err(|_| "TIMEOUT")??;
            live_route = Some(connected);
            live_route.as_ref().expect("route present")
        }
    };
    let mut channel = TerminalChannel::open(ssh).await?;
    let result = async {
        let _ = channel
            .collect(
                Duration::from_millis(300),
                Duration::from_millis(120),
                MAX_OUTPUT,
            )
            .await;
        channel.buffer.clear();
        if channel.closed {
            return Err("TERMINAL_CLOSED");
        }
        if !authorized() {
            return Err("NOT_AVAILABLE");
        }
        let nonce = uuid::Uuid::new_v4().simple().to_string();
        let line = format!(
            "{}\n",
            crate::switch_user::switch_exec_script(plan, &nonce, command, password.is_some())
        );
        let mut observer = crate::switch_user::SuExecObserver::new(&nonce, MAX_OUTPUT);
        let mut sent_password = false;
        if let Some(progress) = preview.as_ref().and_then(|p| p.progress.as_ref()) {
            progress.set_stage(crate::ai::AiCommandStage::SwitchingUser);
        }
        channel.send(&line).await?;
        if let Some(flag) = dispatched_flag {
            flag.store(true, std::sync::atomic::Ordering::Release);
        }
        let auth_deadline = Instant::now() + Duration::from_secs(15);
        let mut total_bytes = 0usize;
        loop {
            // Root/NOPASSWD skips the password prompt. Once the command starts,
            // use the execution deadline even when no password was needed.
            let dispatched = sent_password || observer.is_running();
            if !authorized() {
                return Err(if dispatched {
                    UNKNOWN
                } else {
                    "AUTHORIZATION_CHANGED"
                });
            }
            let step_deadline = if dispatched {
                deadline
            } else {
                deadline.min(auth_deadline)
            };
            let msg = match timeout_at(step_deadline, channel.channel.wait()).await {
                Ok(msg) => msg,
                Err(_) => {
                    if dispatched && ai_exec {
                        let was_overflowed = observer.overflowed();
                        let raw = observer.take_output();
                        if let Some(slot) = preview {
                            finalize_ai_preview(slot, &raw, route, &extra_secrets, was_overflowed);
                        }
                        return Err(COMMAND_TIMEOUT);
                    }
                    return Err(if dispatched { UNKNOWN } else { "TIMEOUT" });
                }
            };
            let bytes = match msg {
                Some(ChannelMsg::Data { data }) | Some(ChannelMsg::ExtendedData { data, .. }) => {
                    data
                }
                Some(ChannelMsg::Close) | Some(ChannelMsg::Eof) | None => {
                    channel.closed = true;
                    return Err(if dispatched {
                        UNKNOWN
                    } else {
                        "SWITCH_USER_FAILED"
                    });
                }
                Some(_) => continue,
            };
            if ai_exec {
                total_bytes = total_bytes.saturating_add(bytes.len());
                if total_bytes > AI_DRAIN_LIMIT {
                    let raw = observer.take_output();
                    if let Some(slot) = preview {
                        finalize_ai_preview(slot, &raw, route, &extra_secrets, true);
                    }
                    return Err(OUTPUT_TOO_LARGE);
                }
            }
            match observer.feed(&bytes) {
                crate::switch_user::ExecSignal::Waiting => {
                    if let Some(progress) = preview.as_ref().and_then(|p| p.progress.as_ref()) {
                        if observer.is_running() {
                            progress.set_stage(crate::ai::AiCommandStage::WaitingOutput);
                        }
                        progress.update(observer.running_output(), |data| {
                            Preview::scrub(trim_incomplete_utf8(data), route, &extra_secrets, MAX_OUTPUT)
                                .text
                        });
                    }
                }
                crate::switch_user::ExecSignal::Ready => {
                    let Some(password) = password else {
                        return Err("AUTH_FAILED");
                    };
                    if sent_password {
                        return Err("SWITCH_USER_FAILED");
                    }
                    if !authorized() {
                        return Err("AUTHORIZATION_CHANGED");
                    }
                    sent_password = true;
                    channel.send(&format!("{password}\n")).await?;
                }
                crate::switch_user::ExecSignal::Finished(exit) => {
                    let was_overflowed = observer.overflowed();
                    if was_overflowed && !ai_exec {
                        return Err(UNKNOWN);
                    }
                    let raw = observer.take_output();
                    if let Some(slot) = preview {
                        if ai_exec {
                            finalize_ai_preview(slot, &raw, route, &extra_secrets, was_overflowed);
                        } else {
                            *slot = Preview::from_bytes_with_secrets(&raw, route, &extra_secrets);
                        }
                    }
                    return Ok(json!({
                        "exitCode": exit,
                        "success": exit == 0,
                        "switchedUser": plan.target,
                    }));
                }
                crate::switch_user::ExecSignal::Failed(err) => {
                    return Err(err.code());
                }
            }
            if observer.overflowed() && !ai_exec {
                return Err(UNKNOWN);
            }
        }
    }
    .await;
    channel.close().await;
    if let Some(ssh) = live_route {
        let _ = timeout(Duration::from_millis(400), async {
            let _ = ssh
                .handle
                .disconnect(Disconnect::ByApplication, "done", "en")
                .await;
            disconnect_jump_handles(ssh.jump_handles).await;
        })
        .await;
    }
    result
}

#[cfg(test)]
mod tests;
