### 反向 SOCKS5 隧道

- 端口转发新增 **反向 SOCKS5** 规则：在服务器回环地址（默认 `127.0.0.1:1080`）监听，经 SSH 隧道由本机解析并连接目标，让服务器上的程序使用本机网络访问外网或内网资源。
- 仅支持无认证的 SOCKS5 TCP `CONNECT`（IPv4 / 域名 / IPv6）；拒绝 `BIND`、`UDP ASSOCIATE` 和非回环监听，非法或超时请求返回对应 SOCKS5 错误码且不影响隧道继续运行。
- 规则可按连接私有或按分组共享，支持随连接自动启动、启停、状态查看与流量统计，连接断开或停止规则时自动清理；`AllowTcpForwarding` 限制或端口占用会给出明确提示。
- 规则卡片显示 `SOCKS5` 标记与 `监听地址 → 本机网络`，菜单可复制 `export ALL_PROXY=socks5h://127.0.0.1:1080`。服务器上的程序需显式使用 `ALL_PROXY` 或 `--socks5-hostname` 等代理设置；`wget` 不支持 SOCKS。

### Linux ARM64

- 新增 **Linux ARM64** 安装包（`.deb` 与 AppImage）及应用内更新支持。
- 发布工作流扩展为五个平台：macOS Apple Silicon / Intel、Windows x64、Linux x64 / ARM64。

### 安装说明

- 提供 macOS（Apple 芯片、Intel）、Windows x64 和 Linux x64 / ARM64 安装包。
- 升级前请先保存文件并完成传输。重启可能中断终端会话和端口转发。
