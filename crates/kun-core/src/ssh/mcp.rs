//! Short-lived exec channels for MCP. No PTY, terminal buffers or session daemon.
use std::path::Path;
use std::time::Duration;

use russh::{Channel, ChannelMsg, Disconnect, client};
use serde_json::{Value, json};
use tokio::time::{Instant, timeout, timeout_at};

use super::{SshForwardHooks, connect_authenticated_with_hops, disconnect_jump_handles};
use crate::config::SavedSshRoute;
use crate::session::CoreError;

pub(crate) enum Operation {
    Check {
        service: Option<String>,
    },
    /// Only constructed from a saved command approved in the desktop app.
    Action {
        command: String,
    },
}

const MAX_OUTPUT: usize = 16 * 1024;
const BAD_METRICS: &str = "INVALID_CHECK_RESULT";
const UNKNOWN: &str = "ACTION_RESULT_UNKNOWN";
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

// The first eight counters exclude guest time, already included in user and nice.
// Take two samples so the CPU reading describes recent activity, not time since boot.
const HEALTH: &str = r#"set -e
export LC_ALL=C
snapshot() {
  awk '$1 == "cpu" {printf "%.0f %.0f\n", $2+$3+$4+$5+$6+$7+$8+$9, $5+$6; exit}' /proc/stat
}
snapshot
sleep 1
snapshot
awk '$1 == "MemTotal:" {t=$2} $1 == "MemAvailable:" {a=$2} END {print t,a}' /proc/meminfo
df -Pk / | awk 'NR==2 {print $(NF-1)}'
awk '{print $1,$2,$3}' /proc/loadavg
"#;

fn health_command(service: Option<&str>) -> Result<String, &'static str> {
    let mut script = HEALTH.to_owned();
    if let Some(name) = service {
        if !valid_service(name) {
            return Err("INVALID_SERVICE");
        }
        // A single literal unit. Block globs, option prefixes, spaces and shell syntax.
        let suffix = if name.ends_with(".service") {
            ""
        } else {
            ".service"
        };
        script.push_str(&format!(
            "systemctl --no-pager show -p LoadState -p ActiveState -- '{name}{suffix}'"
        ));
    }
    Ok(format!("/bin/sh -c {}", shell_words::quote(&script)))
}

fn parse_metrics(data: &[u8], service: bool) -> Response {
    let mut fields = std::str::from_utf8(data)
        .map_err(|_| BAD_METRICS)?
        .split_ascii_whitespace();
    let mut number = || fields.next()?.parse::<u64>().ok();
    let total0 = number().ok_or(BAD_METRICS)?;
    let idle0 = number().ok_or(BAD_METRICS)?;
    let elapsed = number()
        .and_then(|n| n.checked_sub(total0))
        .ok_or(BAD_METRICS)?;
    let idle = number()
        .and_then(|n| n.checked_sub(idle0))
        .ok_or(BAD_METRICS)?;
    let memory = number().ok_or(BAD_METRICS)?;
    let available = number().ok_or(BAD_METRICS)?;
    let disk = fields
        .next()
        .and_then(|v| v.strip_suffix('%'))
        .and_then(|v| v.parse::<u8>().ok())
        .ok_or(BAD_METRICS)?;
    if elapsed == 0
        || idle0 > total0
        || idle > elapsed
        || memory == 0
        || available > memory
        || disk > 100
    {
        return Err(BAD_METRICS);
    }
    let mut load = [0.0; 3];
    for n in &mut load {
        *n = fields
            .next()
            .and_then(|s| s.parse::<f64>().ok())
            .filter(|n| (0.0..=10_000_000.0).contains(n))
            .ok_or(BAD_METRICS)?;
    }
    let used_pct =
        |total: u64, free| ((total - free) as f64 * 1000.0 / total as f64).round() / 10.0;
    let mut value = json!({
        "cpuUsedPct": used_pct(elapsed, idle),
        "memoryTotalKiB": memory,
        "memoryAvailableKiB": available,
        "memoryUsedPct": used_pct(memory, available),
        "rootDiskUsedPct": disk,
        "load1m": load[0], "load5m": load[1], "load15m": load[2],
    });
    if service {
        let first = fields.next().ok_or(BAD_METRICS)?;
        let second = fields.next().ok_or(BAD_METRICS)?;
        let props = [first, second];
        let load_state = props.iter().find_map(|v| v.strip_prefix("LoadState="));
        let active = props.iter().find_map(|v| v.strip_prefix("ActiveState="));
        value["serviceState"] = match (load_state, active) {
            (Some("not-found"), Some(_)) => json!("not_found"),
            (
                Some(_),
                Some(
                    s @ ("active" | "inactive" | "failed" | "reloading" | "activating"
                    | "deactivating" | "maintenance" | "refreshing"),
                ),
            ) => json!(s),
            _ => return Err(BAD_METRICS),
        };
    }
    if fields.next().is_some() {
        return Err(BAD_METRICS);
    }
    Ok(value)
}

pub(crate) async fn execute(
    route: SavedSshRoute,
    known_hosts: &Path,
    op: Operation,
    before_exec: impl FnOnce() -> bool,
) -> Response {
    let (command, action, service) = match op {
        Operation::Check { service } => (
            health_command(service.as_deref())?,
            false,
            service.is_some(),
        ),
        Operation::Action { command } => (command, true, false),
    };
    let deadline = Instant::now() + Duration::from_secs(if action { 30 } else { 15 });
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
    drop(route);

    let mut dispatched = false;
    let result = timeout_at(deadline, async {
        let mut channel = ssh
            .handle
            .channel_open_session()
            .await
            .map_err(|_| "SSH_FAILED")?;
        if !before_exec() {
            return Err("NOT_AVAILABLE");
        }
        if Instant::now() >= deadline {
            return Err("TIMEOUT");
        }
        channel
            .exec(true, command)
            .await
            .map_err(|_| "SSH_FAILED")?;
        dispatched = true;
        // Even a saved action which unexpectedly reads stdin should receive EOF.
        let _ = channel.eof().await;
        receive(&mut channel, action, service).await
    })
    .await
    .unwrap_or(Err(if action && dispatched {
        UNKNOWN
    } else {
        "TIMEOUT"
    }));

    // Preserve a known execution result even if the peer stalls during disconnect.
    let _ = timeout(Duration::from_millis(400), async {
        let _ = ssh
            .handle
            .disconnect(Disconnect::ByApplication, "done", "en")
            .await;
        disconnect_jump_handles(ssh.jump_handles).await;
    })
    .await;
    result
}

async fn receive(channel: &mut Channel<client::Msg>, action: bool, service: bool) -> Response {
    let uncertain = if action { UNKNOWN } else { "CHECK_FAILED" };
    let mut accepted = false;
    let mut status = None;
    let mut stdout = Vec::new();
    let mut remaining = MAX_OUTPUT;
    loop {
        match channel.wait().await {
            Some(ChannelMsg::Success) => accepted = true,
            Some(ChannelMsg::Failure) => return Err("EXEC_REFUSED"),
            Some(ChannelMsg::ExitSignal { .. }) | None => return Err(uncertain),
            Some(ChannelMsg::Data { data }) => {
                remaining = remaining.checked_sub(data.len()).ok_or(uncertain)?;
                if !action {
                    stdout.extend_from_slice(&data);
                }
            }
            Some(ChannelMsg::ExtendedData { data, .. }) => {
                remaining = remaining.checked_sub(data.len()).ok_or(uncertain)?;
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
        Ok(json!({ "exitCode": exit, "success": exit == 0 }))
    } else if exit != 0 {
        Err("CHECK_FAILED")
    } else {
        parse_metrics(&stdout, service)
    }
}

#[cfg(test)]
mod tests;
