use std::io::{Read, Write};
use std::sync::{Arc, Mutex};
use std::thread;

use async_channel::{Receiver, TrySendError};
use portable_pty::{Child, CommandBuilder, MasterPty, PtySize, native_pty_system};
use thiserror::Error;

use crate::env::shell_command;

/// Consecutive bytes from a detached session at a single terminal size.
/// The final chunk may be empty when the last resize produced no output.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReplayChunk {
    pub cols: u16,
    pub rows: u16,
    pub data: Vec<u8>,
}

#[derive(Debug, Clone)]
pub enum PtyEvent {
    Replay(Vec<ReplayChunk>),
    Data(Vec<u8>),
    Exit(String),
}

#[derive(Debug, Error)]
pub enum PtyError {
    #[error("failed to open pty: {0}")]
    Open(String),
    #[error("failed to spawn shell: {0}")]
    Spawn(String),
    #[error("failed to write to pty: {0}")]
    Write(String),
    #[error("failed to resize pty: {0}")]
    Resize(String),
}

pub trait TerminalTransport: Send + Sync {
    /// Blocking SSH protocol round trip. Only call on a background worker.
    fn round_trip_ms(&self) -> Option<u32> {
        None
    }
    fn write(&self, data: &[u8]) -> Result<(), PtyError>;
    /// Internal shell setup. A session service must keep its echo out of replay.
    fn write_alias(&self, data: &[u8]) -> Result<(), PtyError> {
        self.write(data)
    }
    fn resize(&self, cols: u16, rows: u16) -> Result<(), PtyError>;
    fn close(&self);
}

pub struct LocalPty {
    master: Mutex<Box<dyn MasterPty + Send>>,
    writer: Mutex<Box<dyn Write + Send>>,
    child: Arc<Mutex<Box<dyn Child + Send + Sync>>>,
}

impl LocalPty {
    pub fn spawn_default(cols: u16, rows: u16) -> Result<(Self, Receiver<PtyEvent>), PtyError> {
        Self::spawn_with(cols, rows, None, None)
    }

    pub fn spawn_with(
        cols: u16,
        rows: u16,
        shell: Option<&str>,
        cwd: Option<&str>,
    ) -> Result<(Self, Receiver<PtyEvent>), PtyError> {
        let cmd = shell_command(shell, cwd);
        Self::spawn_command(cmd, cols, rows)
    }

    pub fn spawn_command(
        cmd: CommandBuilder,
        cols: u16,
        rows: u16,
    ) -> Result<(Self, Receiver<PtyEvent>), PtyError> {
        let pty_system = native_pty_system();
        let pair = pty_system
            .openpty(PtySize {
                rows: rows.max(1),
                cols: cols.max(2),
                pixel_width: 0,
                pixel_height: 0,
            })
            .map_err(|err| PtyError::Open(err.to_string()))?;

        let child = pair
            .slave
            .spawn_command(cmd)
            .map_err(|err| PtyError::Spawn(err.to_string()))?;
        drop(pair.slave);

        let mut reader = pair
            .master
            .try_clone_reader()
            .map_err(|err| PtyError::Open(err.to_string()))?;
        let writer = pair
            .master
            .take_writer()
            .map_err(|err| PtyError::Open(err.to_string()))?;

        let child = Arc::new(Mutex::new(child));
        let child_for_wait = Arc::clone(&child);
        let (tx, rx) = async_channel::bounded::<PtyEvent>(512);

        thread::Builder::new()
            .name("kun-pty-reader".to_string())
            .spawn(move || {
                let mut buf = [0u8; 8192];
                loop {
                    match reader.read(&mut buf) {
                        Ok(0) => break,
                        Ok(n) => {
                            let payload = PtyEvent::Data(buf[..n].to_vec());
                            // Always drain PTY without blocking indefinitely on slow UI:
                            // if channel is full, send blocking so raw bytes stay ordered without drops.
                            match tx.try_send(payload) {
                                Ok(()) => {}
                                Err(TrySendError::Full(msg)) => {
                                    if tx.send_blocking(msg).is_err() {
                                        break;
                                    }
                                }
                                Err(TrySendError::Closed(_)) => break,
                            }
                        }
                        Err(_) => break,
                    }
                }

                let exit_msg = child_for_wait
                    .lock()
                    .ok()
                    .and_then(|mut c| c.wait().ok())
                    .map(|status| format!("exited ({})", status.exit_code()))
                    .unwrap_or_else(|| "closed".to_string());
                let _ = tx.send_blocking(PtyEvent::Exit(exit_msg));
            })
            .map_err(|err| PtyError::Spawn(err.to_string()))?;

        Ok((
            Self {
                master: Mutex::new(pair.master),
                writer: Mutex::new(writer),
                child,
            },
            rx,
        ))
    }

    pub fn write(&self, data: &[u8]) -> Result<(), PtyError> {
        if data.is_empty() {
            return Ok(());
        }
        let mut writer = self
            .writer
            .lock()
            .map_err(|_| PtyError::Write("writer lock poisoned".to_string()))?;
        writer
            .write_all(data)
            .map_err(|err| PtyError::Write(err.to_string()))?;
        writer
            .flush()
            .map_err(|err| PtyError::Write(err.to_string()))?;
        Ok(())
    }

    pub fn resize(&self, cols: u16, rows: u16) -> Result<(), PtyError> {
        let master = self
            .master
            .lock()
            .map_err(|_| PtyError::Resize("master lock poisoned".to_string()))?;
        master
            .resize(PtySize {
                rows: rows.max(1),
                cols: cols.max(2),
                pixel_width: 0,
                pixel_height: 0,
            })
            .map_err(|err| PtyError::Resize(err.to_string()))
    }

    pub fn kill(&self) {
        if let Ok(mut child) = self.child.lock() {
            let _ = child.kill();
        }
    }
}

impl TerminalTransport for LocalPty {
    fn write(&self, data: &[u8]) -> Result<(), PtyError> {
        LocalPty::write(self, data)
    }

    fn resize(&self, cols: u16, rows: u16) -> Result<(), PtyError> {
        LocalPty::resize(self, cols, rows)
    }

    fn close(&self) {
        self.kill();
    }
}

impl Drop for LocalPty {
    fn drop(&mut self) {
        self.kill();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn spawns_default_shell() {
        let (pty, _rx) = LocalPty::spawn_default(100, 30).unwrap();
        pty.kill();
    }

    #[test]
    fn spawns_command_and_reads_output() {
        #[cfg(not(windows))]
        let mut cmd = {
            let mut c = CommandBuilder::new("/bin/sh");
            c.args(["-c", "printf 'kun-pty-ok\\n'"]);
            c
        };
        #[cfg(windows)]
        let mut cmd = {
            let mut c = CommandBuilder::new("cmd.exe");
            c.args(["/C", "echo kun-pty-ok"]);
            c
        };
        cmd.env("TERM", "xterm-256color");

        let (_pty, rx) = LocalPty::spawn_command(cmd, 80, 24).unwrap();
        let mut collected = Vec::new();
        let mut exited = false;
        while let Ok(ev) = rx.recv_blocking() {
            match ev {
                PtyEvent::Replay(_) => panic!("a local PTY cannot replay daemon history"),
                PtyEvent::Data(bytes) => collected.extend_from_slice(&bytes),
                PtyEvent::Exit(_) => {
                    exited = true;
                    break;
                }
            }
        }
        let text = String::from_utf8_lossy(&collected);
        assert!(exited);
        assert!(text.contains("kun-pty-ok"), "unexpected output: {text:?}");
    }
}
