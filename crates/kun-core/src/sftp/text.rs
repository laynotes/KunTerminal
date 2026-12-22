use std::time::Duration;

use kun_proto::Connection;
use russh::ChannelMsg;
use russh_sftp::client::SftpSession;
use russh_sftp::client::error::Error as SftpError;
use russh_sftp::protocol::{FileAttributes, OpenFlags, StatusCode};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use uuid::Uuid;

use super::{RemotePath, SftpConnection, file_error};
use crate::CoreError;
use crate::ssh::{
    SshForwardHooks, connect_authenticated_with_hops, disconnect_jump_handles, ssh_runtime,
};

pub const EDITOR_FILE_LIMIT: usize = 8 * 1024 * 1024;

impl SftpConnection {
    pub fn read_text_file(&self, path: &RemotePath) -> Result<String, CoreError> {
        self.runtime.block_on(self.read_text(path))
    }

    async fn read_text(&self, path: &RemotePath) -> Result<String, CoreError> {
        let err = |err| file_error("读取远端文件", path, err);
        let meta = self.session.metadata(path).await.map_err(err)?;
        if meta.is_dir()
            || meta
                .size
                .is_some_and(|size| size > EDITOR_FILE_LIMIT as u64)
        {
            return Err(CoreError::Validation(
                "编辑器只打开 8 MiB 以内的文本文件。".into(),
            ));
        }
        let mut input = self.session.open(path).await.map_err(err)?;
        let mut content = Vec::new();
        let read = (&mut input)
            .take(EDITOR_FILE_LIMIT as u64 + 1)
            .read_to_end(&mut content)
            .await;
        let close = input.close().await;
        read.map_err(|err| file_error("读取远端文件", path, err))?;
        close.map_err(|err| file_error("关闭远端文件", path, err))?;
        if content.len() > EDITOR_FILE_LIMIT || content.contains(&0) {
            return Err(CoreError::Validation(
                "编辑器只打开 8 MiB 以内的文本文件。".into(),
            ));
        }
        String::from_utf8(content)
            .map_err(|_| CoreError::Validation("该文件不是 UTF-8 文本。".into()))
    }

    pub fn write_text_file(
        &self,
        path: &RemotePath,
        value: &str,
        expected: Option<&str>,
    ) -> Result<(), CoreError> {
        if value.len() > EDITOR_FILE_LIMIT {
            return Err(CoreError::Validation("文本超过 8 MiB。".into()));
        }
        self.runtime.block_on(async {
            let original = match self.session.symlink_metadata(path).await {
                Ok(meta) => Some(meta),
                Err(SftpError::Status(status)) if status.status_code == StatusCode::NoSuchFile => {
                    None
                }
                Err(err) => return Err(file_error("检查远端文件", path, err)),
            };
            if expected.is_some() != original.is_some() {
                return Err(CoreError::File(
                    "远端文件状态已改变，请刷新后再保存。".into(),
                ));
            }
            let path = if original.as_ref().is_some_and(|meta| meta.is_symlink()) {
                self.session
                    .canonicalize(path)
                    .await
                    .map_err(|err| file_error("定位远端文件", path, err))?
            } else {
                path.clone()
            };
            let parent_end = path
                .as_bytes()
                .iter()
                .rposition(|&byte| byte == b'/')
                .map_or(0, |i| i + 1);
            let mut staging = RemotePath::from(&path.as_bytes()[..parent_end]);
            staging.push_str(format!(".kunterminal-{}.part", Uuid::new_v4()));
            let result = async {
                let attrs = FileAttributes {
                    permissions: Some(0o600),
                    ..FileAttributes::default()
                };
                let flags = OpenFlags::WRITE | OpenFlags::CREATE | OpenFlags::EXCLUDE;
                let mut file = self
                    .session
                    .open_with_flags_and_attributes(&staging, flags, attrs)
                    .await
                    .map_err(|err| file_error("创建远端临时文件", &staging, err))?;
                let written = file.write_all(value.as_bytes()).await;
                let close = file.close().await;
                written.map_err(|err| file_error("写入远端文件", &staging, err))?;
                close.map_err(|err| file_error("关闭远端临时文件", &staging, err))?;
                if let Some(expected) = expected {
                    if self.read_text(&path).await? != expected {
                        return Err(CoreError::File(
                            "远端文件内容已改变，请刷新后再保存。".into(),
                        ));
                    }
                    let meta = self
                        .session
                        .metadata(&path)
                        .await
                        .map_err(|err| file_error("读取文件权限", &path, err))?;
                    let attrs = FileAttributes {
                        permissions: meta.permissions,
                        ..FileAttributes::default()
                    };
                    self.session
                        .set_metadata(&staging, attrs)
                        .await
                        .map_err(|err| file_error("设置文件权限", &staging, err))?;
                    if !self
                        .session
                        .posix_rename(&staging, &path)
                        .await
                        .map_err(|err| file_error("原子保存远端文件", &path, err))?
                    {
                        return Err(CoreError::File("服务器不支持原子覆盖。".into()));
                    }
                } else {
                    self.session
                        .rename(&staging, &path)
                        .await
                        .map_err(|err| file_error("保存远端文件", &path, err))?;
                }
                Ok(())
            }
            .await;
            if result.is_err() {
                let _ = self.session.remove_file(&staging).await;
            }
            result
        })
    }

    /// Starts an SFTP subsystem under a user authorized by sudo on the remote host.
    pub fn connect_as(
        profile: &Connection,
        keepalive: i32,
        known_hosts: &std::path::Path,
        user: &str,
        password: &str,
    ) -> Result<Self, CoreError> {
        Self::connect_as_with_hops(profile, &[], keepalive, known_hosts, user, password)
    }

    pub fn connect_as_with_hops(
        profile: &Connection,
        hops: &[Connection],
        keepalive: i32,
        known_hosts: &std::path::Path,
        user: &str,
        password: &str,
    ) -> Result<Self, CoreError> {
        if user.is_empty()
            || user.contains(char::is_control)
            || password.contains(['\n', '\r', '\0'])
        {
            return Err(CoreError::Validation(
                "请输入有效的远端用户名和口令。".into(),
            ));
        }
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
            let port = if profile.port > 0 { profile.port } else { 22 };
            let id = Uuid::new_v4().simple().to_string();
            let prompt = format!("KUN-PASSWORD-{id}:");
            let ready = format!("KUN-SFTP-{id}");
            let script = format!("for server in /usr/lib/openssh/sftp-server /usr/libexec/openssh/sftp-server /usr/lib/ssh/sftp-server /usr/libexec/sftp-server /usr/bin/sftp-server; do if [ -x \"$server\" ]; then printf '%s\\n' {} >&2; exec \"$server\"; fi; done; printf '%s\\n' 'sftp-server unavailable' >&2; exit 127", shell_arg(&ready));
            let command = format!("sudo -S -p {} -u {} -- sh -c {}", shell_arg(&prompt), shell_arg(user), shell_arg(&script));
            let session_res = tokio::time::timeout(Duration::from_secs(15), async {
                let mut channel = auth.handle.channel_open_session().await.map_err(sftp_user_error)?;
                channel.exec(true, command).await.map_err(sftp_user_error)?;
                let mut diagnostics = Vec::new();
                let mut sent = false;
                while let Some(message) = channel.wait().await {
                    match message {
                        ChannelMsg::ExtendedData { data, .. } => {
                            diagnostics.extend_from_slice(&data);
                            if diagnostics.len() > 8192 { return Err(CoreError::Auth("远端 sudo 输出超限。".into())); }
                            let text = String::from_utf8_lossy(&diagnostics);
                            if text.contains(&ready) {
                                return SftpSession::new(channel.into_stream()).await.map_err(sftp_user_error);
                            }
                            if text.contains(&prompt) {
                                if sent || password.is_empty() { return Err(CoreError::Auth("远端 sudo 需要有效口令。".into())); }
                                channel.data_bytes(format!("{password}\n").into_bytes()).await.map_err(sftp_user_error)?;
                                sent = true;
                                diagnostics.clear();
                            }
                        }
                        ChannelMsg::Failure | ChannelMsg::Eof | ChannelMsg::Close => break,
                        _ => {},
                    }
                }
                Err(CoreError::Auth(format!("远端 sudo 无法启动 SFTP：{}", String::from_utf8_lossy(&diagnostics).trim())))
            })
            .await
            .map_err(|_| CoreError::Ssh("切换远端文件用户超时。".into()));
            let session = match session_res {
                Ok(Ok(session)) => session,
                Ok(Err(err)) => {
                    disconnect_jump_handles(auth.jump_handles).await;
                    return Err(err);
                }
                Err(err) => {
                    disconnect_jump_handles(auth.jump_handles).await;
                    return Err(err);
                }
            };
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

fn shell_arg(text: &str) -> String {
    format!("'{}'", text.replace('\'', "'\\''"))
}

fn sftp_user_error(error: impl std::fmt::Display) -> CoreError {
    CoreError::Ssh(format!("切换远端文件用户失败：{error}"))
}
