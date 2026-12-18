# 打包、发布与在线更新

适用于 `laynotes/KunTerminal` 的 [GitHub Actions 工作流](../.github/workflows/release.yml)。项目使用根目录 `Cargo.toml` 的 `workspace.package.version`，所有工作区 crate 继承同一个版本。分支名不决定发布版本。Windows 和 Linux 脚本从 `Packager.toml` 模板生成带版本号的临时配置。

## 更新行为

客户端从 [GitHub Releases](https://github.com/laynotes/KunTerminal/releases) 的最新稳定版读取 `latest.json` 和 `latest.json.sig`，不需要用户登录 GitHub。固定路径遵循 [GitHub 的附件链接规则](https://docs.github.com/en/repositories/releasing-projects-on-github/linking-to-releases)。当前仓库没有已发布的清单时，初次查询返回 404 视为暂无更新。

- 手动检查可以重新找到跳过的版本。自动检查默认开启，首次延迟 15 秒，成功后至少间隔 24 小时，网络错误一小时后重试。所有窗口共享同一个更新任务。
- 设置和跳过的版本保存在配置目录的 `updates.json`。不修改原有 SSH 配置、密钥、历史或布局文件格式。
- 客户端先用内置 Ed25519 公钥验证清单原始字节，再比较正式版 SemVer，拒绝降级、预发布版本、非预期仓库或平台。更新包最大 256 MiB，需通过文件长度、SHA-256 和 Ed25519 签名校验。下载可取消。暂存文件随应用退出清理，选「稍后安装」后本次运行内仍可继续。
- 安装前检查所有窗口。文件传输、冲突、未保存文件和正在执行的相关任务会阻止重启。确认后如果会话或转发已变化，需要再次确认。退出时仍会断开进程内会话、文件连接和转发。macOS 和 Linux 可尝试重新附着到协议兼容的后台会话。Windows 或协议不兼容时，请先保存工作并在基础设置中停止后台服务。
- macOS 和 AppImage 在同一磁盘暂存，旧进程正常退出后才替换。若新进程未发出就绪信号就退出，辅助程序尝试恢复旧版。若新进程仍在运行但超过 60 秒没有就绪信号，备份保留在安装目录旁的 `.kun-update-*/previous`，需人工排查。Windows 由 NSIS 安装向导处理升级与重启，不承诺自动回滚。

| 平台 | 人工安装 | 应用内更新 |
| --- | --- | --- |
| macOS Apple Silicon、Intel | DMG、PKG | 对应架构的 `.app.zip`，核验应用标识、版本、架构、代码签名及原签名团队。请先将应用移到可写目录 |
| Windows x64 | NSIS EXE、便携 ZIP | 安装版启动 NSIS 向导，便携版从发布页手动更新 |
| Linux x64 | DEB、AppImage | AppImage v2 支持原位更新，DEB 经包管理器或手动更新 |

## 发布凭据

只将公钥 [packaging/update-public-key.txt](../packaging/update-public-key.txt) 放入仓库。已有公钥的项目必须使用配对私钥。私钥采用 Base64 编码的 PKCS#8 DER，请将它单独加密备份。换钥前需先设计旧客户端可验证的迁移版本，否则已安装的客户端会拒绝新签名。

仅在**首次为全新项目建钥**时运行 `node scripts/release.mjs keygen /绝对路径/未存在的目录`，再将其中 `public-key.txt` 放到公钥位置。命令拒绝写入仓库或覆盖已有目录。

在 GitHub 仓库的 Settings → Environments 创建以下两个[受保护的环境](https://docs.github.com/en/actions/how-tos/deploy/configure-and-manage-deployments/manage-environments)，限制到受信任的发布标签或分支，设置审批人。

| 环境 | Secret 名称 | 内容 |
| --- | --- | --- |
| `release` | `KUN_UPDATE_PRIVATE_KEY` | 配对的 `private-key.txt` 内容。仅在生成签名的步骤中提供 |
| `macos-signing` | `KUN_APPLE_CERTIFICATES_P12` | 同一 Apple 团队的 Developer ID Application 和 Developer ID Installer 证书及私钥，导出为单个加密 P12，再做 Base64 编码 |
| `macos-signing` | `KUN_APPLE_P12_PASSWORD` | P12 密码 |
| `macos-signing` | `KUN_APPLE_ID`、`KUN_APPLE_TEAM_ID`、`KUN_APPLE_APP_PASSWORD` | Apple 账号、团队 ID 和公证专用的 App 密码 |

发布工作流用 GitHub 自动提供的 `GITHUB_TOKEN` 创建 Release。仅发布任务有内容写权限。Apple 证书用于签名与公证，Ed25519 用于应用内更新，两者用途不同。当前工作流未给 Windows 安装器添加 Authenticode 签名。

## 发版步骤

1. 调整根目录版本号并执行 `cargo check --workspace` 刷新 `Cargo.lock`，更新 [packaging/release-notes.md](../packaging/release-notes.md)。运行 `node scripts/release.mjs version` 确认版本。
2. 运行 `cargo test --locked --workspace` 和 `node --test scripts/release.test.mjs`，将代码、锁文件、工作流、发布说明和公钥一同提交。安装 Node.js 22 或更新版本。Windows、Linux 打包使用 `cargo-packager 0.11.8`。
3. 工作流进入默认分支 `main` 后，从 Actions → KunTerminal release → Run workflow 选择 `check`。这是[手动工作流的 GitHub 前提](https://docs.github.com/en/actions/how-tos/manage-workflow-runs/manually-run-a-workflow)。演练会构建四套产物并用一次性密钥检查完整性，不需要发布凭据，不创建 Release。先从运行页面下载各平台产物做实机验证。
4. 可选的 `draft` 模式从选定分支的具体提交创建未公开的测试草稿，需要 `release` 环境私钥且同版本标签和 Release 均不存在。macOS 只做临时签名，**不要把这份草稿直接改成公开版**。正式发布前处理同名草稿或使用新版本号。
5. 确认发布提交、公钥和两组凭据无误后，才执行下方命令。推送版本标签会触发正式签名、公证和公开发布。

```bash
version="$(node scripts/release.mjs version)"
git tag -a "v$version" -m "KunTerminal $version"
git push origin "refs/tags/v$version"
```

正式工作流先构建再签名，在独立的 macOS 任务中进行 Apple 签名和公证。四平台检查通过后，工作流生成签名清单、更新包签名和 `SHA256SUMS`，先创建草稿，附件上传完成才标为最新正式版。任一环节失败均应检查运行日志和遗留草稿，避免复用已发布的版本。

## 本地演练

以下示例在 macOS 上生成当前架构的测试包，使用仓库外已有的受限密钥文件。测试目录应为空。请勿开启 shell 命令跟踪或打印私钥。

```bash
set -e
version="$(node scripts/release.mjs version)"
case "$(uname -m)" in
  arm64) platform=macos-aarch64 ;;
  x86_64) platform=macos-x86_64 ;;
  *) exit 1 ;;
esac
mkdir -p dist
export KUN_DIST_DIR="$(mktemp -d "$PWD/dist/test.XXXXXXXX")"
./scripts/package-macos.sh
KUN_UPDATE_PRIVATE_KEY="$(cat "$HOME/.config/kunterminal-release/private-key.txt")" \
  node scripts/release.mjs manifest "$KUN_DIST_DIR" --platform "$platform"
archive="KunTerminal-$version-$(uname -m).app.zip"
cargo run --locked -p kun-core --example verify_release -- "$KUN_DIST_DIR" "$archive"
KUN_TEST_UPDATE_ARCHIVE="$KUN_DIST_DIR/$archive" \
  cargo test --locked -p kun-gpui -- prepare_real_release_archive --ignored
```

单平台清单只做本地验证。测试包使用临时 Apple 签名，不能覆盖已有正式签名的应用。发布后可运行 `cargo run --locked -p kun-core --example verify_release -- --github` 只检查公开端点，不下载安装。首次在线升级需从已带更新功能的旧版验证到一个更高版本。
