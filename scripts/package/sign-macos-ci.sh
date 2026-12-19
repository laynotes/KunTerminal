#!/usr/bin/env bash
# This step runs on a fresh hosted runner with an already-built executable.
# Never import signing credentials on the runners executing dependency builds.
set -euo pipefail

if [[ $# -ne 1 || ! -f "$1" ]]; then
  echo "Usage: $0 /path/to/prebuilt/KunTerminal" >&2
  exit 2
fi
prebuilt="$(cd "$(dirname "$1")" && pwd)/$(basename "$1")"
ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$ROOT_DIR"

for name in KUN_APPLE_CERTIFICATES_P12 KUN_APPLE_P12_PASSWORD KUN_APPLE_ID KUN_APPLE_TEAM_ID KUN_APPLE_APP_PASSWORD; do
  if [[ -z "${!name:-}" ]]; then
    echo "::error::Missing $name in the macos-signing environment. Use workflow_dispatch check for unsigned builds." >&2
    exit 1
  fi
done
[[ "$KUN_APPLE_TEAM_ID" =~ ^[A-Z0-9]{10}$ ]] || { echo "::error::Invalid Apple team ID" >&2; exit 1; }

umask 077
work="$(mktemp -d "$RUNNER_TEMP/kun-sign.XXXXXXXX")"
chain="$work/signing.keychain-db"
pass="$(openssl rand -hex 32)"
cleanup() {
  security delete-keychain "$chain" >/dev/null 2>&1 || true
  rm -r "$work"
}
trap cleanup EXIT
printf '%s' "$KUN_APPLE_CERTIFICATES_P12" | base64 -D > "$work/certificates.p12"
security create-keychain -p "$pass" "$chain"
security set-keychain-settings -lut 21600 "$chain"
security unlock-keychain -p "$pass" "$chain"
security import "$work/certificates.p12" -k "$chain" -P "$KUN_APPLE_P12_PASSWORD" \
  -T /usr/bin/codesign -T /usr/bin/pkgbuild -T /usr/bin/productbuild
security set-key-partition-list -S apple-tool:,apple: -s -k "$pass" "$chain" >/dev/null
security list-keychains -d user -s "$chain"
identity() {
  security find-identity -v "$chain" | awk -F'"' -v kind="$1" -v team="($KUN_APPLE_TEAM_ID)" '
    index($2, "Developer ID " kind ": ") == 1 && index($2, team) { match_count++; id = $2 }
    END { if (match_count == 1) print id }'
}
SIGN_IDENTITY="$(identity Application)"
KUN_PKG_SIGN_IDENTITY="$(identity Installer)"
[[ -n "$SIGN_IDENTITY" && -n "$KUN_PKG_SIGN_IDENTITY" ]] || {
  echo "::error::Expected one valid Developer ID Application and Installer identity for this team" >&2
  exit 1
}

export KUN_NOTARY_PROFILE=kunterminal-notary KUN_NOTARY_KEYCHAIN="$chain"
xcrun notarytool store-credentials "$KUN_NOTARY_PROFILE" --keychain "$chain" \
  --apple-id "$KUN_APPLE_ID" --team-id "$KUN_APPLE_TEAM_ID" --password "$KUN_APPLE_APP_PASSWORD"
unset KUN_APPLE_CERTIFICATES_P12 KUN_APPLE_P12_PASSWORD KUN_APPLE_APP_PASSWORD
umask 022
export SIGN_IDENTITY KUN_PKG_SIGN_IDENTITY
./scripts/package/macos.sh --prebuilt "$prebuilt"
