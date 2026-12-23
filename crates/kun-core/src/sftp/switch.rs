use std::{path::Path, time::Duration};

use kun_proto::{Connection, SwitchStrategy};
use russh::ChannelMsg;
use russh_sftp::client::SftpSession;
use uuid::Uuid;

use super::SftpConnection;
use crate::CoreError;
use crate::ssh::{
    AuthenticatedSsh, SshForwardHooks, connect_authenticated_with_hops, disconnect_jump_handles,
    ssh_runtime,
};
use crate::switch_user::{
    SuError, SuSwitchObserver, SwitchPlan, SwitchSignal, quote_shell, su_stream_script,
    valid_su_user,
};

impl SftpConnection {
    /// Shared by synchronous IDE connections and async, policy-checked file tools.
    pub(crate) async fn switched_session(
        auth: &AuthenticatedSsh,
        plan: &SwitchPlan,
        password: Option<&str>,
    ) -> Result<SftpSession, CoreError> {
        validate(plan, password)?;
        tokio::time::timeout(Duration::from_secs(15), open_session(auth, plan, password))
            .await
            .unwrap_or_else(|_| Err(CoreError::Ssh("切换远端文件用户超时。".into())))
    }

    /// Starts an SFTP subsystem under a user authorized by sudo on the remote host.
    pub fn connect_as(
        profile: &Connection,
        keepalive: i32,
        known_hosts: &Path,
        user: &str,
        password: &str,
    ) -> Result<Self, CoreError> {
        Self::connect_as_with_hops(profile, &[], keepalive, known_hosts, user, password)
    }

    pub fn connect_as_with_hops(
        profile: &Connection,
        hops: &[Connection],
        keepalive: i32,
        known_hosts: &Path,
        user: &str,
        password: &str,
    ) -> Result<Self, CoreError> {
        Self::connect_with_switch_plan(
            profile,
            hops,
            keepalive,
            known_hosts,
            &SwitchPlan::new(SwitchStrategy::Sudo, user),
            (!password.is_empty()).then_some(password),
        )
    }

    /// Use a dedicated authenticated SSH channel for the selected file identity.
    /// Never fall back to the login user's SFTP session on switch failure.
    pub fn connect_with_switch_plan(
        profile: &Connection,
        hops: &[Connection],
        keepalive: i32,
        known_hosts: &Path,
        plan: &SwitchPlan,
        password: Option<&str>,
    ) -> Result<Self, CoreError> {
        validate(plan, password)?;
        let runtime = ssh_runtime()?;
        runtime.block_on(async {
            let auth = connect_authenticated_with_hops(
                profile,
                hops,
                keepalive,
                known_hosts,
                SshForwardHooks::default(),
                None,
            )
            .await?;
            let session = match Self::switched_session(&auth, plan, password).await {
                Ok(session) => session,
                Err(err) => {
                    disconnect_jump_handles(auth.jump_handles).await;
                    return Err(err);
                }
            };
            let port = if profile.port > 0 { profile.port } else { 22 };
            Ok(Self {
                session,
                ssh: auth.handle,
                jump_handles: auth.jump_handles,
                runtime,
                host: (auth.host, port),
            })
        })
    }
}

fn validate(plan: &SwitchPlan, password: Option<&str>) -> Result<(), CoreError> {
    // Temporary sudo also accepts directory-service names. They are quoted
    // separately and must still be one unambiguous OSC field.
    let valid_user = match plan.strategy {
        SwitchStrategy::Sudo => {
            !plan.target.is_empty()
                && !plan.target.contains(char::is_control)
                && !plan.target.contains(';')
        }
        SwitchStrategy::DirectSu => valid_su_user(&plan.target),
        SwitchStrategy::ViaRootSu => plan.target != "root" && valid_su_user(&plan.target),
    };
    if !valid_user || password.is_some_and(|text| text.contains(['\n', '\r', '\0'])) {
        return Err(CoreError::Validation(
            "请输入有效的远端用户名和口令。".into(),
        ));
    }
    Ok(())
}

fn server_command(plan: &SwitchPlan, nonce: &str) -> String {
    // No protocol bytes are sent until the target account is verified, the
    // server executable is found and (for su) the PTY is in raw mode.
    let server = format!(
        concat!(
            r#"k="\033]777;KunSu;{0}"; u=$(/usr/bin/id -un) || exit 1; "#,
            r#"[ "$u" = {1} ] || {{ printf "$k;I\007"; exit 1; }}; "#,
            r#"cd "$HOME" 2>/dev/null || cd / || exit 1; "#,
            r#"for server in /usr/lib/openssh/sftp-server /usr/libexec/openssh/sftp-server "#,
            r#"/usr/lib/ssh/sftp-server /usr/libexec/sftp-server /usr/bin/sftp-server; do "#,
            r#"[ -x "$server" ] || continue; printf "$k;V;%s\007" "$u"; "#,
            r#"exec "$server" 2>/dev/null; done; exit 127"#,
        ),
        nonce,
        quote_shell(&plan.target)
    );
    match plan.strategy {
        SwitchStrategy::Sudo => {
            let enter = format!(r#"printf "\033]777;KunSu;{nonce};A\007"; {server}"#);
            format!(
                r#"sudo -S -p "$(printf '\033]777;KunSu;{nonce};R\007')" -H -u {} -- sh -c {}"#,
                quote_shell(&plan.target),
                quote_shell(&enter)
            )
        }
        _ => su_stream_script(plan, nonce, &server),
    }
}

async fn open_session(
    auth: &AuthenticatedSsh,
    plan: &SwitchPlan,
    password: Option<&str>,
) -> Result<SftpSession, CoreError> {
    let nonce = Uuid::new_v4().simple().to_string();
    let mut channel = auth
        .handle
        .channel_open_session()
        .await
        .map_err(ssh_error)?;
    let pty = plan.strategy != SwitchStrategy::Sudo;
    if pty {
        channel
            .request_pty(true, "dumb", 80, 24, 0, 0, &[])
            .await
            .map_err(ssh_error)?;
        loop {
            match channel.wait().await {
                Some(ChannelMsg::Success) => break,
                Some(ChannelMsg::WindowAdjusted { .. }) => continue,
                _ => return Err(switch_error(SuError::Unsupported)),
            }
        }
    }
    channel
        .exec(true, server_command(plan, &nonce))
        .await
        .map_err(ssh_error)?;
    let mut observer = SuSwitchObserver::new(&plan.target, &nonce);
    let mut parser = vte::Parser::new();
    let mut remaining = 64 * 1024_usize;
    let mut password = password.filter(|value| !value.is_empty());
    while let Some(message) = channel.wait().await {
        let (data, stderr) = match message {
            ChannelMsg::Data { data } => (data, false),
            ChannelMsg::ExtendedData { data, .. } => (data, true),
            ChannelMsg::Failure | ChannelMsg::Eof | ChannelMsg::Close => break,
            _ => continue,
        };
        remaining = remaining
            .checked_sub(data.len())
            .ok_or_else(|| switch_error(SuError::Interrupted))?;
        match observer.observe_stream(&mut parser, &data) {
            SwitchSignal::Waiting => {}
            SwitchSignal::Ready => {
                // sudo -S prompts on stderr. The isolated su reader signals
                // from the PTY only after disabling echo. Never retry secrets.
                let secret = password
                    .take()
                    .filter(|_| pty != stderr)
                    .ok_or_else(|| switch_error(SuError::PasswordRequired))?;
                channel
                    .data_bytes(format!("{secret}\n").into_bytes())
                    .await
                    .map_err(ssh_error)?;
            }
            SwitchSignal::Verified => {
                return SftpSession::new(channel.into_stream())
                    .await
                    .map_err(ssh_error);
            }
            SwitchSignal::Failed(err) => return Err(switch_error(err)),
        }
    }
    // Never forward arbitrary PTY or sudo output: it may contain login secrets.
    Err(switch_error(SuError::TargetFailed))
}

fn switch_error(error: SuError) -> CoreError {
    match error {
        SuError::Unsupported => CoreError::Ssh("远端不支持所选切换方式。".into()),
        SuError::TargetFailed => CoreError::Ssh("远端无法以目标用户启动 sftp-server。".into()),
        _ => CoreError::Auth("远端用户身份验证失败。".into()),
    }
}

fn ssh_error(error: impl std::fmt::Display) -> CoreError {
    CoreError::Ssh(format!("切换远端文件用户失败：{error}"))
}

#[cfg(test)]
mod tests;
