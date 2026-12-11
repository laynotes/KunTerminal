#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT_DIR"

case "${1:-all}" in
  all) formats=deb,appimage ;;
  deb|appimage) formats="$1" ;;
  *) echo "Usage: $0 [all|deb|appimage]" >&2; exit 2 ;;
esac

cargo packager --release --formats "$formats" --out-dir "$ROOT_DIR/dist/linux"
