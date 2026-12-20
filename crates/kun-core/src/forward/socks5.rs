//! Minimal SOCKS5 CONNECT server used by reverse dynamic forwarding.
//!
//! The SSH server accepts connections on its loopback listener and forwards
//! them over `forwarded-tcpip` channels. Those channel bytes are handed to
//! this module, which negotiates SOCKS5 locally and dials the requested target
//! from the user's machine.

use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpStream;

const VERSION: u8 = 0x05;
const AUTH_NONE: u8 = 0x00;
const AUTH_NO_ACCEPTABLE: u8 = 0xff;
const CMD_CONNECT: u8 = 0x01;
const ATYP_IPV4: u8 = 0x01;
const ATYP_DOMAIN: u8 = 0x03;
const ATYP_IPV6: u8 = 0x04;

const REP_SUCCESS: u8 = 0x00;
const REP_GENERAL_FAILURE: u8 = 0x01;
const REP_NOT_ALLOWED: u8 = 0x02;
const REP_NETWORK_UNREACHABLE: u8 = 0x03;
const REP_HOST_UNREACHABLE: u8 = 0x04;
const REP_CONNECTION_REFUSED: u8 = 0x05;
const REP_TTL_EXPIRED: u8 = 0x06;
const REP_COMMAND_NOT_SUPPORTED: u8 = 0x07;
const REP_ADDRESS_TYPE_NOT_SUPPORTED: u8 = 0x08;

const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);

#[allow(dead_code)]
#[derive(Debug)]
pub(super) enum Error {
    Io(io::Error),
    Timeout,
    UnsupportedVersion,
    NoAcceptableMethods,
    InvalidRequest,
    UnsupportedCommand,
    UnsupportedAddressType,
    Connect,
    ConnectTimeout,
}

impl From<io::Error> for Error {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

enum Target {
    Ip(SocketAddr),
    Domain(String, u16),
}

impl Target {
    async fn connect(&self) -> io::Result<TcpStream> {
        match self {
            Self::Ip(address) => TcpStream::connect(*address).await,
            Self::Domain(host, port) => TcpStream::connect((host.as_str(), *port)).await,
        }
    }
}

/// Negotiates a SOCKS5 CONNECT request and returns the local target stream.
///
/// The returned stream starts at the application payload: the client's method
/// selection and request have been consumed and the success reply has been
/// written back over `stream`.
pub(super) async fn negotiate<S>(stream: &mut S) -> Result<TcpStream, Error>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let target = tokio::time::timeout(HANDSHAKE_TIMEOUT, async {
        let mut greeting = [0u8; 2];
        read_exact(stream, &mut greeting).await?;
        if greeting[0] != VERSION {
            return Err(Error::UnsupportedVersion);
        }
        let method_count = usize::from(greeting[1]);
        if method_count == 0 {
            let _ = stream.write_all(&[VERSION, AUTH_NO_ACCEPTABLE]).await;
            return Err(Error::NoAcceptableMethods);
        }
        let mut methods = vec![0u8; method_count];
        read_exact(stream, &mut methods).await?;
        if !methods.contains(&AUTH_NONE) {
            let _ = stream.write_all(&[VERSION, AUTH_NO_ACCEPTABLE]).await;
            return Err(Error::NoAcceptableMethods);
        }
        stream.write_all(&[VERSION, AUTH_NONE]).await?;

        let mut request = [0u8; 4];
        read_exact(stream, &mut request).await?;
        if request[0] != VERSION {
            return Err(Error::UnsupportedVersion);
        }
        if request[1] != CMD_CONNECT {
            let _ = write_reply(stream, REP_COMMAND_NOT_SUPPORTED).await;
            return Err(Error::UnsupportedCommand);
        }
        if request[2] != 0 {
            let _ = write_reply(stream, REP_GENERAL_FAILURE).await;
            return Err(Error::InvalidRequest);
        }

        match request[3] {
            ATYP_IPV4 => {
                let mut bytes = [0u8; 4];
                read_exact(stream, &mut bytes).await?;
                let port = read_port(stream).await?;
                Ok(Target::Ip(SocketAddr::new(
                    IpAddr::V4(Ipv4Addr::from(bytes)),
                    port,
                )))
            }
            ATYP_DOMAIN => {
                let mut length = [0u8; 1];
                read_exact(stream, &mut length).await?;
                let length = usize::from(length[0]);
                if length == 0 {
                    let _ = write_reply(stream, REP_GENERAL_FAILURE).await;
                    return Err(Error::InvalidRequest);
                }
                let mut host = vec![0u8; length];
                read_exact(stream, &mut host).await?;
                let host = match String::from_utf8(host) {
                    Ok(host) if !host.contains('\0') => host,
                    _ => {
                        let _ = write_reply(stream, REP_GENERAL_FAILURE).await;
                        return Err(Error::InvalidRequest);
                    }
                };
                let port = read_port(stream).await?;
                Ok(Target::Domain(host, port))
            }
            ATYP_IPV6 => {
                let mut bytes = [0u8; 16];
                read_exact(stream, &mut bytes).await?;
                let port = read_port(stream).await?;
                Ok(Target::Ip(SocketAddr::new(
                    IpAddr::V6(Ipv6Addr::from(bytes)),
                    port,
                )))
            }
            _ => {
                let _ = write_reply(stream, REP_ADDRESS_TYPE_NOT_SUPPORTED).await;
                Err(Error::UnsupportedAddressType)
            }
        }
    })
    .await
    .map_err(|_| Error::Timeout)??;

    let local = match tokio::time::timeout(CONNECT_TIMEOUT, target.connect()).await {
        Ok(Ok(stream)) => stream,
        Ok(Err(error)) => {
            let _ = write_reply(stream, reply_for_connect_error(&error)).await;
            return Err(Error::Connect);
        }
        Err(_) => {
            let _ = write_reply(stream, REP_TTL_EXPIRED).await;
            return Err(Error::ConnectTimeout);
        }
    };
    let _ = local.set_nodelay(true);
    write_reply(stream, REP_SUCCESS).await?;
    Ok(local)
}

async fn read_exact<S>(stream: &mut S, bytes: &mut [u8]) -> Result<(), Error>
where
    S: AsyncRead + Unpin,
{
    stream.read_exact(bytes).await?;
    Ok(())
}

async fn read_port<S>(stream: &mut S) -> Result<u16, Error>
where
    S: AsyncRead + Unpin,
{
    let mut port = [0u8; 2];
    read_exact(stream, &mut port).await?;
    Ok(u16::from_be_bytes(port))
}

async fn write_reply<S>(stream: &mut S, reply: u8) -> io::Result<()>
where
    S: AsyncWrite + Unpin,
{
    // BND.ADDR / BND.PORT are unused by CONNECT clients; zero is the
    // conventional wildcard response and avoids disclosing local addresses.
    stream
        .write_all(&[VERSION, reply, 0x00, ATYP_IPV4, 0, 0, 0, 0, 0, 0])
        .await
}

fn reply_for_connect_error(error: &io::Error) -> u8 {
    match error.kind() {
        io::ErrorKind::PermissionDenied => REP_NOT_ALLOWED,
        io::ErrorKind::NetworkUnreachable => REP_NETWORK_UNREACHABLE,
        io::ErrorKind::HostUnreachable => REP_HOST_UNREACHABLE,
        io::ErrorKind::ConnectionRefused => REP_CONNECTION_REFUSED,
        io::ErrorKind::TimedOut => REP_TTL_EXPIRED,
        _ => REP_GENERAL_FAILURE,
    }
}
