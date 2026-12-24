# 07 - 打包、发布与自动更新

简体中文 · [English](en/07-release.md)

适用于 [GitHub Actions 工作流](../.github/workflows/release.yml)。推送新标签时由标签决定发布版本；手动运行与本地构建使用根目录 `Cargo.toml` 中 `[workspace.package]` 的版本号。

## 1. 推送标签自动发布

确认要发布的提交包含当前工作流，并先提交 [中文发布说明](../packaging/release-notes.md) 与 [英文发布说明](../packaging/release-notes.en.md)。在该提交上创建并推送一个高于当前稳定版的标签，例如发布 `1.0.6`：

```bash
git tag -a v1.0.6 -m "KunTerminal v1.0.6"
git push origin refs/tags/v1.0.6
```

仅接受 `v主版本.次版本.修订号` 格式的正式版。可在 [Actions](https://github.com/laynotes/KunTerminal/actions/workflows/release.yml) 查看进度。

1. 工作流核对标签指向的提交、同名发布或草稿以及已发布的稳定版。每个任务在临时检出目录中同步 `Cargo.toml` 与 `Cargo.lock` 的工作区版本，保留锁定依赖，不回写仓库。
2. macOS Apple Silicon、macOS Intel、Windows x64、Linux x64 与 Linux ARM64 并行打包。未启用公证时，macOS 使用临时签名，并在发布页与更新清单中注明未公证。
3. 五个平台全部就绪后，工作流使用更新密钥签署更新包与 `latest.json`，上传并核验 20 个附件，然后将草稿公开为 [Latest](https://github.com/laynotes/KunTerminal/releases/latest)。配置了环境审批时需先批准。
4. 发布过程中若标签被移动、校验失败或已存在同名发布，工作流会停止。请核对失败原因，不要移动已发布的标签。

## 2. 更新行为

客户端从 GitHub Releases 的最新稳定版读取 `latest.json` 与 `latest.json.sig`，无需登录 GitHub。首次查询遇到 404 视为暂无更新。清单的 `notes` 保存中文说明，`notes_en` 保存英文说明；客户端按界面语言显示对应版本，旧清单缺少 `notes_en` 时回退到 `notes`。

- 所有窗口共享同一个检查任务。默认启动 1 分钟后首次检查，之后每 2 小时检查一次。关闭「每 2 小时检查更新」后，有窗口时每 24 小时检查一次。重启后沿用上次记录，到期后再次打开应用只补查一次。每日检查失败后会等 24 小时再尝试，界面继续显示上次检查成功的时间。
- 手动检查随时可用，可重新找到已跳过的版本。手动检查成功会更新每日检查的起点。自动下载仍由单独的开关控制。
- 在「系统设置 → 关于与更新 → 更新设置」中管理更新来源。GitHub 默认排在第一位，可以移动，不能删除。中文环境默认启用镜像，英文环境默认关闭。开启后，内置和自定义镜像均可移到首位或删除。关闭后仅直连 GitHub，再次开启时保留原顺序。「恢复默认顺序」会把 GitHub 排回首位，已删除的镜像不会重新出现。「恢复内置镜像」会加回已删除的内置镜像并保留自定义镜像。
- 点击「添加镜像」可保存最多 8 个自定义 HTTPS 前缀。例如输入 `https://proxy.example.com/gh` 后，请求地址为 `https://proxy.example.com/gh/https://github.com/laynotes/KunTerminal/releases/…`。地址不能包含用户名、密码、查询参数或片段。镜像开关、顺序、自定义地址及已移除的内置镜像 ID 保存在 `updates.json`。
- 添加或编辑镜像时，输入地址即可点击「测试连接」。测试仅通过当前地址获取更新清单并验证签名，不会自动保存。更改地址后会清除测试结果。「测试全部」分别测试列表中的来源。结果显示耗时或失败原因。测试不会下载更新包、自动调整顺序或更改更新状态。
- 检查更新、下载和续传都优先使用列表中的第一个来源。连接失败、超时、断流或收到 HTTP 5xx、429 时，客户端会按列表顺序尝试后续来源。每个来源的检查限时 10 秒，下载空闲超时为 15 秒。重定向仅允许当前镜像和受信任的 GitHub 地址。所有来源均使用相同的校验规则。
- 下载中断前如果收到了新数据，客户端会在同一来源最多重试两次。切换镜像或点击「继续下载」时，客户端会尝试从已有进度续传。服务器不支持续传时可能会从头下载。未完成的更新包仅保存在内存中，取消下载、跳过版本、更换更新包或退出应用都会清除进度。
- 设置与跳过的版本保存在配置目录的 `updates.json`。
- 客户端先用内置 Ed25519 公钥验证清单原始字节，再比较正式版 SemVer，拒绝降级、预发布版本、非预期仓库或平台。
- 更新包上限 256 MiB，校验文件长度、SHA-256 与 Ed25519 签名；下载可取消，暂存文件随应用退出清理，选择「稍后安装」后本次运行内仍可继续。
- 安装前检查所有窗口。文件传输、冲突、未保存文件与正在执行的相关任务会阻止重启；确认后若会话或转发状态变化需再次确认。退出时会断开进程内会话、文件连接与端口转发。
- macOS 与 AppImage 在同一磁盘暂存，旧进程正常退出后才替换；若新进程未发出就绪信号就退出，辅助程序尝试恢复上一版本；若超过 60 秒未就绪，备份保留在安装目录旁的 `.kun-update-*/previous`。Windows 应用内更新通过 NSIS 进度条模式（`/P /R`）直接覆盖并自动重启，手动运行 NSIS 安装包在升级和同版本重装时也会直接覆盖安装，不提示先卸载，不承诺自动回滚。

| 平台 | 人工安装 | 应用内更新 |
| --- | --- | --- |
| macOS Apple Silicon / Intel | DMG、PKG | 对应架构的 `.app.zip`，校验应用标识、版本、架构、代码签名与原签名团队；请先将应用移到可写目录 |
| Windows x64 | NSIS EXE、便携 ZIP | 安装版通过 NSIS 自动覆盖并重启；便携版从发布页手动更新 |
| Linux x64 / ARM64 | DEB、AppImage | AppImage v2 支持原位更新；DEB 通过包管理器或手动更新 |

## 3. 发布凭据

仓库仅保存公钥 [packaging/update-public-key.txt](../packaging/update-public-key.txt)。私钥采用 Base64 编码的 PKCS#8 DER，请单独加密备份。更换密钥前需要设计可被已安装客户端验证的过渡版本，否则客户端会拒绝新签名。

首次为全新项目建钥时运行：

```bash
node scripts/release.mjs keygen /绝对路径/未存在的目录
```

随后将生成的 `public-key.txt` 放入 `packaging/update-public-key.txt`。该命令拒绝写入仓库或覆盖已有目录。

在 GitHub 仓库的 Settings → Environments 配置受保护环境。默认仅需 `release` 环境，允许 `main` 分支与 `v*` 标签；建议通过仓库规则限制 `v*` 标签的创建与修改权限。启用 Apple 签名与公证时还需要 `macos-signing` 环境，并限制为受信任的发布标签。

| 环境 | Secret 名称 | 内容 |
| --- | --- | --- |
| `release` | `KUN_UPDATE_PRIVATE_KEY` | 配对的 `private-key.txt` 内容，仅在生成签名的步骤中提供 |
| `macos-signing` | `KUN_APPLE_CERTIFICATES_P12` | 同一 Apple 团队的 Developer ID Application 与 Developer ID Installer 证书及私钥，导出为单个加密 P12 并做 Base64 编码 |
| `macos-signing` | `KUN_APPLE_P12_PASSWORD` | P12 密码 |
| `macos-signing` | `KUN_APPLE_ID`、`KUN_APPLE_TEAM_ID`、`KUN_APPLE_APP_PASSWORD` | Apple 账号、团队 ID 与公证专用 App 密码 |

发布工作流使用 GitHub 自动提供的 `GITHUB_TOKEN` 创建 Release。Apple 证书用于签名与公证，Ed25519 用于应用内更新，两者用途不同。当前工作流未给 Windows 安装器添加 Authenticode 签名。

### 可选的 Apple 签名与公证

配齐 `macos-signing` 环境凭据后，在 Settings → Secrets and variables → Actions → Variables 添加仓库变量 `KUN_MACOS_NOTARIZE=true`。之后推送新标签会执行独立的 Apple 签名与公证任务；凭据缺失或公证失败都会阻止发布。变量未设置或为 `false` 时使用临时签名。已安装 Developer ID 签名版的客户端要求后续更新使用同一团队签名。

## 4. 在 GitHub 页面手动发布

1. 在根目录 `Cargo.toml` 的 `[workspace.package]` 中提高版本号（例如 `1.0.5` → `1.0.6`），运行 `cargo check --workspace` 刷新 `Cargo.lock`，更新 [中文发布说明](../packaging/release-notes.md) 与 [英文发布说明](../packaging/release-notes.en.md) 并合入 `main`。手动发布会自动创建标签，请勿提前打同名标签。
2. 打开 [Actions → KunTerminal release](https://github.com/laynotes/KunTerminal/actions/workflows/release.yml)，点击 **Run workflow**，分支选择 **main**，`mode` 选择 **release**。
3. 等待五平台构建、校验与签名完成。工作流会使用本次运行的提交创建草稿，上传并核对全部 20 个附件的 SHA-256，随后公开为 [Latest](https://github.com/laynotes/KunTerminal/releases/latest)。如已设置环境审批，需批准发布任务。

| 手动模式 | 结果 | 凭据 |
| --- | --- | --- |
| `check`（默认） | 只构建并检查产物，不创建 Release | 无需发布密钥 |
| `draft` | 创建带测试标记的未公开草稿，不改变 Latest | `release` 环境的更新签名密钥 |
| `release` | 仅允许从 `main` 发布为 Latest | `release` 环境的更新签名密钥 |

手动模式下 macOS 使用临时签名，并在签名清单与发布页中注明未经 Apple Developer ID 签名和公证。

## 5. 本地演练

以下示例在 macOS 上生成当前架构的测试包，使用仓库外已有的受限密钥文件，测试目录应为空。请勿开启 Shell 命令跟踪或打印私钥。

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
./scripts/package/macos.sh
KUN_UPDATE_PRIVATE_KEY="$(cat "$HOME/.config/kunterminal-release/private-key.txt")" \
  node scripts/release.mjs manifest "$KUN_DIST_DIR" --platform "$platform"
archive="KunTerminal-$version-$(uname -m).app.zip"
cargo run --locked -p kun-core --example verify_release -- "$KUN_DIST_DIR" "$archive"
KUN_TEST_UPDATE_ARCHIVE="$KUN_DIST_DIR/$archive" \
  cargo test --locked -p kun-gpui -- prepare_real_release_archive --ignored
```

单平台清单只做本地验证。测试包使用临时 Apple 签名，不能覆盖已有正式签名的应用。发布后可运行 `cargo run --locked -p kun-core --example verify_release -- --github` 只检查公开端点，不下载安装。
