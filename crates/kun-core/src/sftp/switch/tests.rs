use std::sync::Arc;

use russh::keys::{PrivateKey, ssh_key::private::Ed25519Keypair};
use russh::server::{self, Auth, Msg, Session};
use russh::{Channel, ChannelId};
use tokio::net::TcpListener;

use super::*;
use crate::known_hosts::accept_known_host_at;

#[test]
fn validate_before_opening_ssh() {
    use SwitchStrategy::*;
    for (strategy, user) in [
        (ViaRootSu, "root"),
        (DirectSu, "deploy;id"),
        (ViaRootSu, "-u"),
        (Sudo, ""),
        (Sudo, "a;R"),
        (Sudo, "a\nb"),
    ] {
        assert!(validate(&SwitchPlan::new(strategy, user), None).is_err());
    }
    let plan = SwitchPlan::new(Sudo, "account@example.org");
    assert!(validate(&plan, None).is_ok());
    for password in ["a\nb", "a\rb", "a\0b"] {
        assert!(validate(&plan, Some(password)).is_err());
    }
}

// Simulate only the switch handshake and SFTP version exchange. Never run
// shell commands or use real accounts.
struct Peer {
    strategy: SwitchStrategy,
    prompt: bool,
    pty: bool,
    nonce: String,
}

impl Peer {
    fn verified(&self, id: ChannelId, session: &mut Session) -> Result<(), russh::Error> {
        let marker = format!("\x1b]777;KunSu;{}", self.nonce);
        session.data(id, format!("{marker};A\x07{marker};V;dep"))?;
        session.data(id, "loy\x07")
    }
}

impl server::Handler for Peer {
    type Error = russh::Error;

    async fn auth_password(&mut self, _: &str, _: &str) -> Result<Auth, Self::Error> {
        Ok(Auth::Accept)
    }

    async fn channel_open_session(
        &mut self,
        _: Channel<Msg>,
        reply: server::ChannelOpenHandle,
        _: &mut Session,
    ) -> Result<(), Self::Error> {
        reply.accept().await;
        Ok(())
    }

    async fn pty_request(
        &mut self,
        id: ChannelId,
        _: &str,
        _: u32,
        _: u32,
        _: u32,
        _: u32,
        _: &[(russh::Pty, u32)],
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        self.pty = true;
        session.channel_success(id)
    }

    async fn exec_request(
        &mut self,
        id: ChannelId,
        command: &[u8],
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        let command = std::str::from_utf8(command).unwrap();
        assert!(!command.contains("switch-secret"));
        assert!(command.contains("id -un") && command.contains("sftp-server"));
        assert_eq!(self.pty, self.strategy != SwitchStrategy::Sudo);
        if self.pty {
            assert!(command.contains("stty -echo") && command.contains("stty raw -echo"));
            assert_eq!(
                command.contains("--session-command"),
                self.strategy == SwitchStrategy::ViaRootSu
            );
        }
        self.nonce = command.split_once("KunSu;").unwrap().1[..32].to_string();
        session.channel_success(id)?;
        session.data(id, "Password:\x1b]777;KunSu;stale;R\x07")?;
        if !self.prompt {
            return self.verified(id, session);
        }
        let prompt = format!("\x1b]777;KunSu;{};R\x07", self.nonce);
        if self.pty {
            session.data(id, prompt)
        } else {
            session.extended_data(id, 1, prompt)
        }
    }

    async fn data(
        &mut self,
        id: ChannelId,
        data: &[u8],
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        if self.prompt {
            self.prompt = false;
            assert_eq!(data, b"switch-secret\n");
            return self.verified(id, session);
        }
        // SSH_FXP_INIT must arrive as binary only after the identity check.
        assert_eq!(data, b"\0\0\0\x05\x01\0\0\0\x03");
        session.data(id, b"\0\0\0\x05\x02\0\0\0\x03".to_vec())
    }
}

async fn connect(
    strategy: SwitchStrategy,
    user: &'static str,
    prompt: bool,
) -> Result<(), CoreError> {
    let directory = tempfile::tempdir().unwrap();
    let known = directory.path().join("known_hosts");
    let key = PrivateKey::from(Ed25519Keypair::from_seed(&rand::random()));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    accept_known_host_at(&known, "127.0.0.1", port, key.public_key()).unwrap();
    let config = Arc::new(server::Config {
        keys: vec![key],
        ..Default::default()
    });
    let peer = Peer {
        strategy,
        prompt,
        pty: false,
        nonce: String::new(),
    };
    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        server::run_stream(config, stream, peer)
            .await
            .unwrap()
            .await
    });
    let result = tokio::task::spawn_blocking(move || {
        let target = Connection {
            host: "127.0.0.1".into(),
            port: port.into(),
            username: "mock".into(),
            password: "login".into(),
            protocol: "ssh".into(),
            auth_type: "password".into(),
            ..Default::default()
        };
        SftpConnection::connect_with_switch_plan(
            &target,
            &[],
            0,
            &known,
            &SwitchPlan::new(strategy, user),
            prompt.then_some("switch-secret"),
        )
        .map(drop)
    })
    .await
    .unwrap();
    server.abort();
    result
}

#[tokio::test]
async fn each_strategy_accepts_verified_sftp_without_a_shell_prompt() {
    use SwitchStrategy::*;
    for (strategy, prompt) in [
        (DirectSu, true),
        (ViaRootSu, true),
        (Sudo, true),
        (Sudo, false),
    ] {
        connect(strategy, "deploy", prompt).await.unwrap();
    }
}

#[tokio::test]
async fn wrong_identity_fails_closed() {
    let error = connect(SwitchStrategy::DirectSu, "other", true)
        .await
        .unwrap_err();
    assert!(matches!(error, CoreError::Auth(_)));
    assert!(!error.to_string().contains("switch-secret"));
}
