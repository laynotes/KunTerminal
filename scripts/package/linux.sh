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
if [[ "$formats" == *appimage* && "$(uname -m)" == x86_64 ]]; then
  umask 022
  tools="${XDG_CACHE_HOME:-$HOME/.cache}/.cargo-packager/AppImage"
  mkdir -p "$tools"
  launcher="$tools/AppRun-x86_64"
  checksum="f30140a43a0a59e46db21bdefdf749b9e9f2c6946e92afabbacf98b8ae73fb4f"
  if [[ ! -f "$launcher" ]] || ! echo "$checksum  $launcher" | sha256sum --check --status; then
    tmp="$(mktemp "$tools/.AppRun.XXXXXXXX")"
    trap 'rm -f "$tmp"' EXIT
    curl --fail --silent --show-error --location --retry 3 --proto '=https' \
      https://github.com/tauri-apps/binary-releases/releases/download/apprun-old/AppRun-x86_64 -o "$tmp"
    echo "$checksum  $tmp" | sha256sum --check
    mv "$tmp" "$launcher"
    trap - EXIT
  fi
  chmod 0755 "$launcher"
fi

output="$ROOT_DIR/dist/linux"
node scripts/release.mjs package "$formats" "$output"
echo "==> Packaging complete: $output ($formats)"
