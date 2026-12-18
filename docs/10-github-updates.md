# 打包、发布与在线更新

适用于 `laynotes/KunTerminal` 的 [GitHub Actions 工作流](../.github/workflows/release.yml)。推送新标签时由标签决定发布版本。手动运行和本地构建仍使用根目录 `Cargo.toml` 的 `workspace.package.version`。

## 推送标签自动发布

确认要发布的提交包含新版工作流。如需调整客户端和 GitHub 上的更新说明，先提交 [Markdown 发布说明](../packaging/release-notes.md)。在该提交上创建并推送一个比当前稳定版更高的新标签，例如发布 `1.0.6` 时执行

```bash
git tag -a v1.0.6 -m "KunTerminal v1.0.6"
git push origin refs/tags/v1.0.6
```

只接受 `v主版本.次版本.修订号` 格式的正式版，例如 `v1.0.6`。无需修改版本文件或点击 **Run workflow**。可在 [Actions](https://github.com/laynotes/KunTerminal/actions/workflows/release.yml) 查看进度。

1. 工作流核对标签指向的提交、同名发布或草稿以及已发布的稳定版。每个任务只在临时检出目录里同步 `Cargo.toml` 和 `Cargo.lock` 的工作区版本，保留锁定的依赖，不回写仓库。
2. macOS Apple Silicon、macOS Intel、Windows x64 和 Linux x64 并行打包。默认使用 macOS 临时签名，跳过公证任务，自动在发布页和更新清单中注明未公证。
3. 四个平台全部就绪后，工作流使用原有更新密钥签署更新包和 `latest.json`，上传并核验 17 个附件，然后将草稿公开为 [Latest](https://github.com/laynotes/KunTerminal/releases/latest)。配置了环境审批时需先批准。旧客户端可立即手动检查，也可等待下一次自动检查。

发布过程中如果标签被移动、校验失败或发现已有同名发布，工作流会停止。请核对失败原因和可能留下的草稿，不要移动已发布的标签。旧标签仍使用其所指提交上的工作流。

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

在 GitHub 仓库的 Settings → Environments 管理[受保护的环境](https://docs.github.com/en/actions/how-tos/deploy/configure-and-manage-deployments/manage-environments)。默认仅需 `release` 环境，允许 `main` 分支和 `v*` 标签。建议用仓库规则限制 `v*` 标签的创建和修改权限，只给受信任的提交打标签。启用 Apple 签名与公证时才需要 `macos-signing` 环境，后者应限制为受信任的发布标签。

| 环境 | Secret 名称 | 内容 |
| --- | --- | --- |
| `release` | `KUN_UPDATE_PRIVATE_KEY` | 配对的 `private-key.txt` 内容。仅在生成签名的步骤中提供 |
| `macos-signing` | `KUN_APPLE_CERTIFICATES_P12` | 同一 Apple 团队的 Developer ID Application 和 Developer ID Installer 证书及私钥，导出为单个加密 P12，再做 Base64 编码 |
| `macos-signing` | `KUN_APPLE_P12_PASSWORD` | P12 密码 |
| `macos-signing` | `KUN_APPLE_ID`、`KUN_APPLE_TEAM_ID`、`KUN_APPLE_APP_PASSWORD` | Apple 账号、团队 ID 和公证专用的 App 密码 |

发布工作流用 GitHub 自动提供的 `GITHUB_TOKEN` 创建 Release。仅发布任务有内容写权限。Apple 证书用于签名与公证，Ed25519 用于应用内更新，两者用途不同。当前工作流未给 Windows 安装器添加 Authenticode 签名。

### 可选的 Apple 签名与公证

配齐 `macos-signing` 环境中的 Apple 凭据后，在 Settings → Secrets and variables → Actions → Variables 添加仓库变量 `KUN_MACOS_NOTARIZE`，值为 `true`。之后推送新标签会调用独立的 Apple 签名和公证任务，凭据缺失或公证失败都会阻止发布。变量未设置或为 `false` 时使用临时签名，其他值会在打包前报错。请让工作流自动添加临时签名提示，无需写进 Markdown。

已安装 Developer ID 签名版的客户端要求后续更新使用同一团队签名。启用后请持续通过标签发布公证版。

## 在 GitHub 页面手动发布

1. 在根目录 `Cargo.toml` 的 `[workspace.package]` 中填入更高的版本号，例如从 `1.0.5` 改为 `1.0.6`。运行 `cargo check --workspace` 刷新 `Cargo.lock`，更新 [Markdown 发布说明](../packaging/release-notes.md)，将这些改动合入 `main`。手动发布会自动创建标签，请勿提前打同名标签。
2. 打开 [Actions → KunTerminal release](https://github.com/laynotes/KunTerminal/actions/workflows/release.yml)，点 **Run workflow**，分支选 **main**，`mode` 选 **release**，再点 **Run workflow**。
3. 等待四个平台的构建、校验和签名完成。工作流会使用本次运行的提交创建草稿，上传并核对全部 17 个附件的 SHA-256，随后公开为 [Latest](https://github.com/laynotes/KunTerminal/releases/latest)。如已设置环境审批，需在 GitHub 批准发布任务。

| 手动模式 | 结果 | 凭据 |
| --- | --- | --- |
| `check`（默认） | 只构建并检查产物，不创建 Release | 无需发布密钥 |
| `draft` | 创建带有测试标记的未公开草稿，不改变 Latest | `release` 环境的更新签名密钥 |
| `release` | 仅允许从 `main` 发布为 Latest | `release` 环境的更新签名密钥 |

手动模式下 macOS 使用临时签名。`release` 会在签名清单和发布页中注明未经 Apple Developer ID 签名和公证。若版本已发布、同名标签或草稿已存在，或发布过程中 `main` 已变化，工作流会停止。若上传失败留下草稿，请先核对草稿再决定如何处理。工作流不会覆盖已有发布。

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
