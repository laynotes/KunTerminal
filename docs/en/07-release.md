# 07 - Packaging, Release, and Auto Update

English · [简体中文](../07-release.md)

Applies to the [GitHub Actions workflow](../../.github/workflows/release.yml). Pushing a new tag determines the release version from the tag; manual runs and local builds use the version in the root `Cargo.toml` `[workspace.package]`.

## 1. Automatic Release by Pushing a Tag

Make sure the commit to release contains the current workflow and first commit both the [Chinese release notes](../../packaging/release-notes.md) and the [English release notes](../../packaging/release-notes.en.md). Create and push a tag higher than the current stable version on that commit, for example releasing `1.0.6`:

```bash
git tag -a v1.0.6 -m "KunTerminal v1.0.6"
git push origin refs/tags/v1.0.6
```

Only final releases in `vMAJOR.MINOR.PATCH` format are accepted. Track progress in [Actions](https://github.com/laynotes/KunTerminal/actions/workflows/release.yml).

1. The workflow verifies the commit the tag points to, an existing release or draft with the same name, and published stable releases. Each job syncs the workspace version in `Cargo.toml` and `Cargo.lock` inside a temporary checkout, keeping locked dependencies without writing back to the repository.
2. macOS Apple Silicon, macOS Intel, Windows x64, Linux x64, and Linux ARM64 package in parallel. When notarization is not enabled, macOS uses ad-hoc signing and notes this on the release page and update manifest.
3. Once all five platforms are ready, the workflow signs the update packages and `latest.json` with the update key, uploads and verifies 20 assets, then publishes the draft as [Latest](https://github.com/laynotes/KunTerminal/releases/latest). If an environment approval is configured, it must be approved first.
4. If the tag is moved during release, verification fails, or a release with the same name exists, the workflow stops. Check the failure reason; do not move a published tag.

## 2. Update Behavior

The client reads `latest.json` and `latest.json.sig` from the latest stable GitHub Release; no GitHub login is needed. A 404 on the first check is treated as no updates available. The manifest stores Chinese notes in `notes` and English notes in `notes_en`; the client shows the version matching the interface language and falls back to `notes` when older manifests lack `notes_en`.

- All windows share one update task. By default, the app checks one minute after launch and every two hours thereafter. With **Check for updates every 2 hours** off, the app checks every 24 hours while a window is open. Restarting preserves the deadline. If a check is overdue when the app reopens, it runs once. After a failed daily check, the app waits 24 hours to retry and continues to show the last successful check time.
- A manual check can find a skipped release and, on success, resets the daily timer. A separate switch controls automatic downloads.
- Manage update sources under **Settings → About & updates → Update settings**. GitHub comes first by default and can be moved but cannot be deleted. Mirrors default to on in Chinese and off in English. You can move any built-in or custom mirror to the top or remove it. Turning mirrors off uses only GitHub and preserves your order for later. **Reset order** puts GitHub first without restoring deleted entries. **Restore built-ins** brings back removed built-in mirrors and keeps custom mirrors.
- **Add mirror** accepts up to eight custom HTTPS prefixes. For example, `https://proxy.example.com/gh` forwards requests to `https://proxy.example.com/gh/https://github.com/laynotes/KunTerminal/releases/…`. Omit credentials, query parameters and fragments. The mirror preference, order, custom addresses and removed built-in IDs are stored in `updates.json`.
- When adding or editing a mirror, choose **Test connection** to fetch and verify the signed update manifest through the entered address before saving. Testing does not save the address. Editing it clears the result. **Test all** checks each listed source independently. Results show elapsed time or the cause of failure. Testing leaves the update status and source order unchanged and skips the package download.
- Update checks, downloads and resumed transfers start with the first listed source. Connection failures, timeouts, interrupted transfers and HTTP 5xx or 429 responses can trigger fallback to the next source in the list. Each source has a 10-second check timeout and a 15-second download idle timeout. Redirects are limited to the active mirror and trusted GitHub URLs. The same verification rules apply to all sources.
- When a transfer makes progress before breaking, the client retries up to twice on that source. Switching mirrors or choosing **Resume download** requests the remaining bytes. Servers without range support may restart the download. Partial downloads stay in memory and are discarded when you cancel, skip the version, switch packages or quit the app.
- Settings and skipped versions are saved in `updates.json` in the config directory.
- The client verifies the raw manifest bytes with the built-in Ed25519 public key, then compares final SemVer versions, rejecting downgrades, prereleases, and unexpected repos or platforms.
- Update packages are capped at 256 MiB; length, SHA-256, and Ed25519 signature are verified; downloads are cancellable, staged files are cleaned up on app exit, and "Install later" still allows continuing within the same run.
- All windows are checked before installation. Active file transfers, conflicts, unsaved files, and related running tasks block restart; after confirmation, another confirmation is required if session or forward state changed. Exiting disconnects in-process sessions, file connections, and port forwards.
- macOS and AppImage stage on the same disk and replace only after the old process exits normally; if the new process exits before signaling readiness, a helper attempts to restore the previous version; if not ready within 60 seconds, a backup is kept at `.kun-update-*/previous` beside the install directory. Windows in-app updates perform passive in-place overwrite and automatic restart via NSIS (`/P /R`), and manual NSIS upgrades and same-version reinstalls overwrite directly without prompting to uninstall first, with no automatic rollback guarantee.

| Platform | Manual Install | In-App Update |
| --- | --- | --- |
| macOS Apple Silicon / Intel | DMG, PKG | Matching-architecture `.app.zip`, verifying app identifier, version, architecture, code signature, and original signing team; move the app to a writable location first |
| Windows x64 | NSIS EXE, portable ZIP | Installed editions overwrite and relaunch via NSIS; portable editions update manually from the release page |
| Linux x64 / ARM64 | DEB, AppImage | AppImage v2 supports in-place updates; DEB updated via package manager or manually |

## 3. Release Credentials

The repository only stores the public key [packaging/update-public-key.txt](../../packaging/update-public-key.txt). The private key is Base64-encoded PKCS#8 DER and should be backed up encrypted separately. Before rotating keys, design a transition version that already-installed clients can verify, otherwise clients will reject new signatures.

To create a key from scratch for a new project:

```bash
node scripts/release.mjs keygen /absolute/path/to/nonexistent-dir
```

Then place the generated `public-key.txt` at `packaging/update-public-key.txt`. The command refuses to write into the repository or overwrite an existing directory.

Configure a protected environment in GitHub repository Settings → Environments. By default only the `release` environment is required, allowing the `main` branch and `v*` tags; restrict who can create or modify `v*` tags via repository rules. If Apple signing and notarization are enabled, also configure a `macos-signing` environment restricted to trusted release tags.

| Environment | Secret Name | Contents |
| --- | --- | --- |
| `release` | `KUN_UPDATE_PRIVATE_KEY` | Contents of the paired `private-key.txt`, provided only to the signing step |
| `macos-signing` | `KUN_APPLE_CERTIFICATES_P12` | Same-team Developer ID Application and Developer ID Installer certificates and private key, exported as one encrypted P12 and Base64-encoded |
| `macos-signing` | `KUN_APPLE_P12_PASSWORD` | P12 password |
| `macos-signing` | `KUN_APPLE_ID`, `KUN_APPLE_TEAM_ID`, `KUN_APPLE_APP_PASSWORD` | Apple account, team ID, and app-specific password for notarization |

The release workflow uses `GITHUB_TOKEN`, provided automatically by GitHub, to create Releases. Apple certificates are for signing and notarization; Ed25519 is for in-app updates — different purposes. The current workflow does not add Authenticode signing to the Windows installer.

### Optional Apple Signing and Notarization

With `macos-signing` credentials configured, add the repository variable `KUN_MACOS_NOTARIZE=true` under Settings → Secrets and variables → Actions → Variables. Pushing a new tag will then run a separate Apple signing and notarization job; missing credentials or notarization failures block the release. When the variable is unset or `false`, ad-hoc signing is used. Clients that installed a Developer ID-signed build require subsequent updates signed by the same team.

## 4. Manual Release from the GitHub Page

1. Bump the version in root `Cargo.toml` `[workspace.package]` (e.g. `1.0.5` → `1.0.6`), run `cargo check --workspace` to refresh `Cargo.lock`, update both the [Chinese release notes](../../packaging/release-notes.md) and [English release notes](../../packaging/release-notes.en.md), and merge into `main`. Manual releases create the tag automatically; do not push a same-named tag beforehand.
2. Open [Actions → KunTerminal release](https://github.com/laynotes/KunTerminal/actions/workflows/release.yml), click **Run workflow**, select **main** as the branch, and choose **release** for `mode`.
3. Wait for the five-platform builds, verification, and signing to finish. The workflow creates a draft from this run, uploads and verifies SHA-256 for all 20 assets, then publishes as [Latest](https://github.com/laynotes/KunTerminal/releases/latest). Approve the publish job if environment approval is configured.

| Manual Mode | Result | Credentials |
| --- | --- | --- |
| `check` (default) | Builds and checks artifacts only, no Release | No signing key needed |
| `draft` | Creates an unpublished draft with a test marker, Latest unchanged | `release` environment update signing key |
| `release` | Only allowed from `main`; publishes as Latest | `release` environment update signing key |

In manual modes, macOS uses ad-hoc signing and notes in the manifest and release page that it is not signed or notarized by Apple Developer ID.

## 5. Local Dry Run

The following example builds a test package for the current architecture on macOS, using an existing restricted key file outside the repository and an empty test directory. Do not enable shell command tracing or print the private key.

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

Single-platform manifests are for local verification only. Test packages use ad-hoc Apple signing and cannot overwrite an app signed with a real identity. After release you can run `cargo run --locked -p kun-core --example verify_release -- --github` to check public endpoints only, without downloading or installing.
