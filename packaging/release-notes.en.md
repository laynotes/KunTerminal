### Reverse SOCKS5 tunnel

- Port forwarding adds a **Reverse SOCKS5** rule: it listens on the server loopback address (default `127.0.0.1:1080`) and resolves and dials targets from this device through the SSH tunnel, letting server programs use this device's network to reach the internet or intranet resources.
- Supports unauthenticated SOCKS5 TCP `CONNECT` with IPv4 / domain / IPv6 only; rejects `BIND`, `UDP ASSOCIATE`, and non-loopback binds. Invalid or timed-out requests receive the matching SOCKS5 error code without stopping the tunnel.
- Rules can be private per connection or shared per group, support auto-start with the connection, start/stop, status view and traffic counters, and clean up automatically on disconnect or stop; `AllowTcpForwarding` restrictions and port conflicts produce clear messages.
- Rule cards show a `SOCKS5` badge with `listen address → this device's network`, and the menu copies `export ALL_PROXY=socks5h://127.0.0.1:1080`. Programs on the server must explicitly use `ALL_PROXY` or `--socks5-hostname`; `wget` does not support SOCKS.

### Linux ARM64

- Added **Linux ARM64** packages (`.deb` and AppImage) and in-app update support.
- The release workflow now covers five platforms: macOS Apple Silicon / Intel, Windows x64, and Linux x64 / ARM64.

### Installation

- Installers are provided for macOS (Apple Silicon, Intel), Windows x64, and Linux x64 / ARM64.
- Save files and finish transfers before upgrading. Restarting may interrupt terminal sessions and port forwarding.
