#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$ROOT_DIR"

usage() {
  echo "Usage: $0 [all|deb|appimage]" >&2
  exit 2
}

[[ $# -le 1 ]] || usage
case "${1:-all}" in
  all) formats=deb,appimage ;;
  deb|appimage) formats="$1" ;;
  *) usage ;;
esac

# cargo-packager 0.11.8 defaults to 0764 for a fresh AppRun. Pre-seed
# the same upstream asset with 0755 so appimagetool accepts the launcher.
apprun_arch=""
apprun_checksum=""
case "$(uname -m)" in
  x86_64) apprun_arch=x86_64; apprun_checksum=f30140a43a0a59e46db21bdefdf749b9e9f2c6946e92afabbacf98b8ae73fb4f ;;
  aarch64|arm64) apprun_arch=aarch64; apprun_checksum=072f17c0895a85c490282fe5395c5007e5fc75da727e553b3b8fb680feb11578 ;;
esac
if [[ "$formats" == *appimage* && -n "$apprun_arch" ]]; then
  umask 022
  tools="${XDG_CACHE_HOME:-$HOME/.cache}/.cargo-packager/AppImage"
  mkdir -p "$tools"
  launcher="$tools/AppRun-$apprun_arch"
  if [[ ! -f "$launcher" ]] || ! echo "$apprun_checksum  $launcher" | sha256sum --check --status; then
    tmp="$(mktemp "$tools/.AppRun.XXXXXXXX")"
    trap 'rm -f "$tmp"' EXIT
    curl --fail --silent --show-error --location --retry 3 --proto '=https' \
      "https://github.com/tauri-apps/binary-releases/releases/download/apprun-old/AppRun-$apprun_arch" -o "$tmp"
    echo "$apprun_checksum  $tmp" | sha256sum --check
    mv "$tmp" "$launcher"
    trap - EXIT
  fi
  chmod 0755 "$launcher"
fi

output="$ROOT_DIR/dist/linux"
node scripts/release.mjs package "$formats" "$output"
echo "==> Packaging complete: $output ($formats)"
