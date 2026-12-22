//! Desktop-side validation and presentation of the requested operation.
use super::{ApprovalKind, Call, Grant, ssh, summarize, upload, valid_command};
use crate::ssh::mcp::{CheckRequest, Journal};

const MAX_SERVICES: usize = 8;
const MAX_MOUNTS: usize = 8;
const MAX_FILE_TEXT: usize = 64 * 1024;

impl Call {
    pub(super) fn summary(&self, grant: &Grant) -> Option<String> {
        match self {
            Call::ListServers => None,
            Call::CheckServer {
                service,
                services,
                journal,
                ..
            } => journal
                .as_ref()
                .map(|j| summarize(&j.unit))
                .or_else(|| service.as_deref().map(summarize))
                .or_else(|| (!services.is_empty()).then(|| summarize(&services.join(", ")))),
            Call::RunAction { .. } => grant.action.as_ref().map(|a| {
                let title = if a.title.trim().is_empty() {
                    &a.name
                } else {
                    &a.title
                };
                if let Some(switch_cmd) = grant.switch_action.as_ref()
                    && let Some(target) = crate::switch_user::su_target(switch_cmd)
                {
                    summarize(&format!("{title} (→ {target})"))
                } else if let Some(target) = crate::switch_user::su_target(a) {
                    summarize(&format!("{title} (→ {target})"))
                } else {
                    summarize(title)
                }
            }),
            Call::ExecCommand { command, .. } => {
                if let Some(switch_cmd) = grant.switch_action.as_ref()
                    && let Some(target) = crate::switch_user::su_target(switch_cmd)
                {
                    Some(summarize(&format!("{command} (→ {target})")))
                } else {
                    Some(summarize(command))
                }
            }
            Call::UploadFile {
                local_path,
                remote_path,
                ..
            } => Some(summarize(&format!("{local_path} → {remote_path}"))),
            Call::ReadFile { remote_path, .. } | Call::WriteFile { remote_path, .. } => {
                Some(summarize(remote_path))
            }
            Call::ListFiles { path, .. } => Some(summarize(path)),
            Call::DownloadFile {
                remote_path,
                local_path,
                ..
            } => Some(summarize(&format!("{remote_path} → {local_path}"))),
            Call::OpenSession { .. } => None,
            Call::OpenTerminal { .. } => grant
                .switch_action
                .as_ref()
                .and_then(|cmd| crate::switch_user::su_target(cmd))
                .map(|target| summarize(&format!("→ {target}"))),
            _ => None,
        }
    }

    /// Prepare a single normalized health request for both validation and
    /// execution, regardless of which combination of service fields was sent.
    pub(super) fn prepare(
        &self,
        grant: &Grant,
        switch_user: Option<(String, String)>,
        action_switch: Option<(String, String)>,
    ) -> Result<(Option<ApprovalKind>, Option<CheckRequest>), &'static str> {
        // Validate again in the desktop, even if a client skipped the stdio adapter.
        let mut check = None;
        let approval = match self {
            Call::ListServers => unreachable!(),
            Call::CheckServer {
                service,
                services,
                mounts,
                top_processes,
                journal,
                ..
            } => {
                if service.as_deref().is_some_and(|s| !ssh::valid_service(s)) {
                    return Err("INVALID_SERVICE");
                }
                let mut all = Vec::new();
                if let Some(single) = service {
                    all.push(single.clone());
                }
                for name in services {
                    if !ssh::valid_service(name) {
                        return Err("INVALID_SERVICE");
                    }
                    if !all.contains(name) {
                        all.push(name.clone());
                    }
                }
                if all.len() > MAX_SERVICES {
                    return Err("INVALID_ARGUMENTS");
                }
                for mount in mounts {
                    if !ssh::valid_mount(mount) {
                        return Err("INVALID_MOUNT");
                    }
                }
                if mounts.len() > MAX_MOUNTS {
                    return Err("INVALID_ARGUMENTS");
                }
                if top_processes.is_some_and(|n| !(1..=20).contains(&n)) {
                    return Err("INVALID_ARGUMENTS");
                }
                check = Some(CheckRequest {
                    primary: service.clone(),
                    services: all,
                    mounts: mounts.clone(),
                    top_processes: *top_processes,
                    journal: journal.as_ref().map(|j| Journal {
                        unit: j.unit.clone(),
                        lines: j.lines,
                    }),
                });
                if let Some(journal) = journal {
                    if !ssh::valid_service(&journal.unit) || !(1..=200).contains(&journal.lines) {
                        return Err("INVALID_ARGUMENTS");
                    }
                    Some(ApprovalKind::Journal {
                        unit: journal.unit.clone(),
                        lines: journal.lines,
                    })
                } else {
                    None
                }
            }
            Call::RunAction { terminal_id, .. } => {
                if let Some((action_name, target_user)) = action_switch {
                    Some(ApprovalKind::SwitchUser {
                        action_name,
                        target_user,
                    })
                } else {
                    Some(ApprovalKind::Action {
                        command: grant
                            .action
                            .as_ref()
                            .ok_or("NOT_AVAILABLE")?
                            .command
                            .clone(),
                        switch_user,
                        in_terminal: terminal_id.is_some(),
                    })
                }
            }
            Call::ExecCommand {
                command,
                return_output,
                ..
            } => {
                if !valid_command(command) {
                    return Err("INVALID_COMMAND");
                }
                Some(ApprovalKind::Exec {
                    command: command.clone(),
                    return_output: *return_output,
                    sensitive: crate::sensitive_command(command),
                    switch_user,
                })
            }
            Call::UploadFile {
                local_path,
                remote_path,
                overwrite,
                ..
            } => {
                upload::validate(local_path, remote_path)?;
                upload::validate_remote_access(remote_path)?;
                Some(ApprovalKind::Upload {
                    local_path: local_path.clone(),
                    remote_path: remote_path.clone(),
                    overwrite: *overwrite,
                })
            }
            Call::ReadFile {
                remote_path,
                max_bytes,
                ..
            } => {
                upload::validate_remote_access(remote_path)?;
                if !(1..=MAX_FILE_TEXT as u32).contains(max_bytes) {
                    return Err("INVALID_ARGUMENTS");
                }
                Some(ApprovalKind::ReadFile {
                    remote_path: remote_path.clone(),
                    max_bytes: *max_bytes as usize,
                })
            }
            Call::WriteFile {
                remote_path,
                content,
                overwrite,
                ..
            } => {
                upload::validate_remote_access(remote_path)?;
                if content.len() > MAX_FILE_TEXT {
                    return Err("INVALID_ARGUMENTS");
                }
                Some(ApprovalKind::WriteFile {
                    remote_path: remote_path.clone(),
                    bytes: content.len(),
                    preview: content.clone(),
                    overwrite: *overwrite,
                })
            }
            Call::ListFiles { path, .. } => {
                if path != "/" {
                    upload::validate_remote_access(path)?;
                }
                None
            }
            Call::DownloadFile {
                remote_path,
                local_path,
                overwrite,
                ..
            } => {
                upload::validate(local_path, remote_path)?;
                upload::validate_remote_access(remote_path)?;
                Some(ApprovalKind::Download {
                    remote_path: remote_path.clone(),
                    local_path: local_path.clone(),
                    overwrite: *overwrite,
                })
            }
            Call::OpenSession { .. } => None,
            Call::OpenTerminal { .. } => Some(ApprovalKind::TerminalOpen { switch_user }),
            _ => return Err("INVALID_ARGUMENTS"),
        };
        Ok((approval, check))
    }
}
