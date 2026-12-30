#!/bin/bash
# Bora.app and Bora-macOS-<v>.zip (PLAT-03). Port of Prism's macOS install
# layout (CMakeLists.txt: BINARY_DEST_DIR "<name>.app/Contents/MacOS",
# JARS_DEST_DIR ".../MacOS/jars", RESOURCES_DEST_DIR ".../Resources" with the
# .icns) and of .github/actions/package/macos (codesign with the entitlements,
# notarytool, ditto). Bora has no macOS updater (Prism uses Sparkle; D-047).
#
#   packaging/macos/make-app.sh --bin-dir DIR --jars DIR --out DIR [--sign IDENTITY]
#
#   --bin-dir DIR    where bora and bora-cli were built (cargo build --release)
#   --jars DIR       NewLaunch.jar, NewLaunchLegacy.jar, JavaCheck.jar (java/build.sh)
#   --sign IDENTITY  a Developer ID; without it the bundle is signed ad hoc
#                    (codesign runs only on macOS)
#   notarization when APPLE_ID, APPLE_TEAM_ID and APPLE_PASSWORD are set
#
# Then sign the zip like the other assets: minisign -S -s KEY -m Bora-macOS-<v>.zip
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
root="$(cd "$here/../.." && pwd)"
# shellcheck source=../bora.conf
. "$here/../bora.conf"
# shellcheck source=../fill.sh
. "$here/../fill.sh"

bin="" jars="" out="" identity=""
while [ $# -gt 0 ]; do
  case "$1" in
    --bin-dir) bin="$2"; shift 2 ;;
    --jars) jars="$2"; shift 2 ;;
    --out) out="$2"; shift 2 ;;
    --sign) identity="$2"; shift 2 ;;
    *) echo "unknown option: $1" >&2; exit 2 ;;
  esac
done
[ -n "$bin" ] && [ -n "$jars" ] && [ -n "$out" ] || { sed -n '2,16p' "$0"; exit 2; }
version="$(sed -n '/^\[workspace.package\]/,/^\[/{s/^version *= *"\(.*\)"/\1/p}' "$root/Cargo.toml")"

mkdir -p "$out"
app="$out/$COMMON_NAME.app"
rm -rf "$app"
mkdir -p "$app/Contents/MacOS/jars" "$app/Contents/Resources"
fill "$here/Info.plist.in" >"$app/Contents/Info.plist"
printf 'APPL????' >"$app/Contents/PkgInfo"
install -m755 "$bin/bora" "$bin/bora-cli" "$app/Contents/MacOS/"
install -m644 "$jars/NewLaunch.jar" "$jars/NewLaunchLegacy.jar" "$jars/JavaCheck.jar" "$app/Contents/MacOS/jars/"
install -m644 "$here/../icons/bora.icns" "$app/Contents/Resources/$COMMON_NAME.icns"
install -m644 "$root/LICENSE" "$app/Contents/Resources/LICENSE"

if [ "$(uname)" = Darwin ]; then
  if [ -n "$identity" ]; then
    entitlements="$here/App.entitlements"
  else
    identity=-
    entitlements="$here/AdhocSignedApp.entitlements"
    echo "warning: ad-hoc signature (no --sign identity)" >&2
  fi
  codesign --sign "$identity" --deep --force --entitlements "$entitlements" --options runtime "$app"
  zip="$out/Bora-macOS-$version.zip"
  if [ -n "${APPLE_PASSWORD:-}" ]; then
    ditto -c -k --sequesterRsrc --keepParent "$app" "$zip"
    xcrun notarytool submit "$zip" --wait --apple-id "$APPLE_ID" --team-id "$APPLE_TEAM_ID" --password "$APPLE_PASSWORD"
    xcrun stapler staple "$app"
  fi
  rm -f "$zip"
  ditto -c -k --sequesterRsrc --keepParent "$app" "$zip"
  echo "$zip"
else
  echo "$app (layout only: codesign, notarization and the zip need macOS)"
fi
