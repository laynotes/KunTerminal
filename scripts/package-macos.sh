#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT_DIR"

VERSION="$(sed -n 's/^version = "\([^"]*\)"/\1/p' Cargo.toml | head -n 1)"
VERSION="${VERSION:-0.1.0}"
ARCH="$(uname -m)"

DIST_DIR="${KUN_DIST_DIR:-$ROOT_DIR/dist}"
APP_NAME="KunTerminal.app"
APP_DIR="$DIST_DIR/$APP_NAME"
DMG_PATH="$DIST_DIR/KunTerminal-${VERSION}-${ARCH}.dmg"
PKG_PATH="$DIST_DIR/KunTerminal-${VERSION}-${ARCH}.pkg"
PLIST_TEMPLATE="$ROOT_DIR/packaging/macos/Info.plist"
ICON_PATH="$ROOT_DIR/packaging/macos/icons.icns"

echo "==> Building KunTerminal v${VERSION} (${ARCH}) in release mode..."
cargo build --release --locked -p kun-gpui

BIN_PATH="$ROOT_DIR/target/release/KunTerminal"
if [[ ! -f "$BIN_PATH" ]]; then
  echo "error: release binary not found at $BIN_PATH" >&2
  exit 1
fi

echo "==> Assembling $APP_DIR..."
rm -rf "$APP_DIR" "$DMG_PATH"
mkdir -p "$APP_DIR/Contents/MacOS" "$APP_DIR/Contents/Resources"

cp "$BIN_PATH" "$APP_DIR/Contents/MacOS/KunTerminal"
chmod +x "$APP_DIR/Contents/MacOS/KunTerminal"
cp "$ICON_PATH" "$APP_DIR/Contents/Resources/icons.icns"
sed "s/__VERSION__/${VERSION}/g" "$PLIST_TEMPLATE" > "$APP_DIR/Contents/Info.plist"

SIGN_ID="${SIGN_IDENTITY:--}"
echo "==> Signing app bundle (identity: ${SIGN_ID})..."
codesign --force --deep --sign "$SIGN_ID" "$APP_DIR"

echo "==> Creating DMG image at $DMG_PATH..."
STAGING_DIR="$(mktemp -d)"
trap 'rm -rf "$STAGING_DIR"' EXIT
ditto "$APP_DIR" "$STAGING_DIR/$APP_NAME"
ln -s /Applications "$STAGING_DIR/Applications"

hdiutil create \
  -volname "KunTerminal" \
  -srcfolder "$STAGING_DIR" \
  -ov \
  -format UDZO \
  "$DMG_PATH"

pkg_args=()
if [[ -n "${KUN_PKG_SIGN_IDENTITY:-}" ]]; then
  pkg_args+=(--sign "$KUN_PKG_SIGN_IDENTITY")
fi
pkgbuild \
  --component "$APP_DIR" \
  --identifier com.kunterminal.app \
  --version "$VERSION" \
  --install-location /Applications \
  ${pkg_args[@]+"${pkg_args[@]}"} \
  "$PKG_PATH"

echo "==> Packaging complete:"
du -sh "$APP_DIR" "$DMG_PATH" "$PKG_PATH"
