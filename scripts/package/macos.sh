#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$ROOT_DIR"
VERSION="$(node scripts/release.mjs version)"
ARCH="$(uname -m)"
DIST_DIR="${KUN_DIST_DIR:-$ROOT_DIR/dist}"
SIGN_ID="${SIGN_IDENTITY:--}"
PKG_ID="${KUN_PKG_SIGN_IDENTITY:-}"
NOTARY="${KUN_NOTARY_PROFILE:-}"
if [[ -n "$NOTARY" ]]; then
  [[ "$SIGN_ID" == 'Developer ID Application: '* && "$PKG_ID" == 'Developer ID Installer: '* ]] || {
    echo "Notarization requires Developer ID Application and Developer ID Installer certificates" >&2
    exit 1
  }
fi

# CI can build with no signing credentials, then sign the exact prebuilt binary
# on a separate, protected runner. Local builds always use Cargo by default.
if [[ $# == 0 ]]; then
  cargo build --release --locked -p kun-gpui
  BIN_PATH="$ROOT_DIR/target/release/KunTerminal"
elif [[ $# == 2 && "$1" == --prebuilt ]]; then
  BIN_PATH="$2"
else
  echo "Usage: $0 [--prebuilt /path/to/KunTerminal]" >&2
  exit 2
fi
[[ -f "$BIN_PATH" ]] || { echo "Missing executable: $BIN_PATH" >&2; exit 1; }
lipo "$BIN_PATH" -verify_arch "$ARCH"

mkdir -p "$DIST_DIR"
STAGING_DIR="$(mktemp -d "$DIST_DIR/.kun-macos.XXXXXXXX")"
trap 'rm -r "$STAGING_DIR"' EXIT
APP_DIR="$STAGING_DIR/KunTerminal.app"
BASE="KunTerminal-$VERSION-$ARCH"
ZIP="$STAGING_DIR/$BASE.app.zip"
DMG="$STAGING_DIR/$BASE.dmg"
PKG="$STAGING_DIR/$BASE.pkg"
mkdir -p "$APP_DIR/Contents/MacOS" "$APP_DIR/Contents/Resources"
install -m 755 "$BIN_PATH" "$APP_DIR/Contents/MacOS/KunTerminal"
cp packaging/macos/icons.icns "$APP_DIR/Contents/Resources/icons.icns"
sed "s/__VERSION__/$VERSION/g" packaging/macos/Info.plist > "$APP_DIR/Contents/Info.plist"
plutil -lint "$APP_DIR/Contents/Info.plist"

archive_app() {
  ditto -c -k --sequesterRsrc --keepParent "$APP_DIR" "$1"
}

notarize() {
  local upload="$1" staple="$2"
  local args=(--keychain-profile "$NOTARY" --wait --timeout 25m)
  if [[ -n "${KUN_NOTARY_KEYCHAIN:-}" ]]; then
    args+=(--keychain "$KUN_NOTARY_KEYCHAIN")
  fi
  xcrun notarytool submit "$upload" "${args[@]}"
  xcrun stapler staple "$staple"
  xcrun stapler validate "$staple"
}

if [[ "$SIGN_ID" == "-" ]]; then
  codesign --force --sign - "$APP_DIR"
else
  codesign --force --options runtime --timestamp --sign "$SIGN_ID" "$APP_DIR"
fi
codesign --verify --deep --strict --verbose=2 "$APP_DIR"
if [[ -n "$NOTARY" ]]; then
  archive_app "$STAGING_DIR/submit.zip"
  notarize "$STAGING_DIR/submit.zip" "$APP_DIR"
  spctl --assess --type execute --verbose "$APP_DIR"
fi

# Stapling changes the app, so build the updater archive only afterwards.
archive_app "$ZIP"
ditto -x -k "$ZIP" "$STAGING_DIR/verify"
codesign --verify --deep --strict "$STAGING_DIR/verify/KunTerminal.app"

mkdir "$STAGING_DIR/image"
ditto "$APP_DIR" "$STAGING_DIR/image/KunTerminal.app"
ln -s /Applications "$STAGING_DIR/image/Applications"
hdiutil create -volname KunTerminal -srcfolder "$STAGING_DIR/image" -format UDZO "$DMG"
if [[ "$SIGN_ID" != "-" ]]; then
  codesign --force --timestamp --sign "$SIGN_ID" "$DMG"
fi
pkg_args=(--component "$APP_DIR" --identifier com.kunterminal.app --version "$VERSION" --install-location /Applications)
if [[ -n "$PKG_ID" ]]; then
  pkg_args+=(--sign "$PKG_ID" --timestamp)
fi
pkgbuild "${pkg_args[@]}" "$PKG"
if [[ -n "$NOTARY" ]]; then
  notarize "$DMG" "$DMG"
  notarize "$PKG" "$PKG"
  pkgutil --check-signature "$PKG"
fi
hdiutil verify "$DMG" >/dev/null

# Only replace prior outputs once every new asset has passed verification.
if [[ -e "$DIST_DIR/KunTerminal.app" ]]; then
  mv "$DIST_DIR/KunTerminal.app" "$STAGING_DIR/previous.app"
fi
mv "$APP_DIR" "$ZIP" "$PKG" "$DMG" "$DIST_DIR/"
echo "==> Packaging complete:"
du -sh "$DIST_DIR/KunTerminal.app" "$DIST_DIR/$BASE."{dmg,pkg,app.zip}
