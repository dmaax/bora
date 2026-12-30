#!/bin/bash
# Smoke tests of the release assets (M61, D-048b), offline:
#
#   packaging/test.sh [DIST]
#
# With no DIST it makes a throwaway minisign key and runs packaging/release.sh
# into a temporary folder first. Then, in the builder container:
#   1. every asset has a signature that minisign accepts with the public key;
#   2. the updater of the portable Linux build updates it from a local
#      GitHub-format release list of these assets (selection, download,
#      signature against the built-in key, backup, unpack, hand-over, finish);
#   3. the portable Linux build starts in portable mode (data next to the
#      binaries, nothing in $HOME) and shows its window under Xvfb;
#   4. the AppImage starts the GUI under Xvfb, with the data in $HOME and the
#      window class of the .desktop file's StartupWMClass;
#   5. the Windows programs are GUI/console as intended, need only system
#      DLLs and carry their resources; the installer is an NSIS installer;
#   6. the .desktop file, the AppStream data and the Info.plist are valid.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
root="$(cd "$here/.." && pwd)"
image="${BORA_BUILDER_IMAGE:-bora-pkg-builder}"

if [ "${1:-}" != "--inside" ]; then
  dist="${1:-}"
  work="$(mktemp -d)"
  trap 'rm -rf "$work"' EXIT
  if [ -z "$dist" ]; then
    docker build -q -t "$image" -f "$here/docker/builder.Dockerfile" "$here/docker" >/dev/null
    mkdir -p "$work/keys"
    docker run --rm -u "$(id -u):$(id -g)" -v "$work/keys:/k" "$image" minisign -G -W -p /k/test.pub -s /k/test.key >/dev/null
    dist="$work/dist"
    "$here/release.sh" --key "$work/keys/test.key" --out "$dist"
  fi
  dist="$(cd "$dist" && pwd)"
  # the key the assets were signed with (a DIST of your own: BORA_TEST_PUBKEY)
  pub="${BORA_TEST_PUBKEY:-$work/keys/test.pub}"
  [ -f "$pub" ] || { echo "no public key: set BORA_TEST_PUBKEY" >&2; exit 2; }
  docker run --rm --name "${BORA_TEST_CONTAINER:-bora-gui-test}" -u "$(id -u):$(id -g)" -e HOME=/tmp/home \
    -v "$root:/src:ro" -v "$dist:/dist:ro" -v "$pub:/keys/release.pub:ro" \
    "$image" bash /src/packaging/test.sh --inside
  exit 0
fi

# ------------------------------------------------------------ inside
# shellcheck source=bora.conf
. /src/packaging/bora.conf
fail() { echo "FAIL: $*" >&2; exit 1; }
ok() { echo "ok - $*"; }
mkdir -p "$HOME"
cd /dist
version="$(ls Bora-Linux-x86_64-portable-*.tar.gz | sed 's/.*portable-\(.*\)\.tar\.gz/\1/')"
t="$(mktemp -d)"

# 1. signatures
for f in Bora-*; do
  case "$f" in *.minisig) continue ;; esac
  [ -f "$f.minisig" ] || fail "$f has no signature"
  minisign -V -q -p /keys/release.pub -m "$f" -x "$f.minisig" || fail "bad signature of $f"
  grep -q "file:$f" "$f.minisig" || fail "the trusted comment of $f.minisig does not name it"
done
ok "signatures of $(ls Bora-* | grep -vc minisig) assets"

# 2. the updater, from a local release list
mkdir -p "$t/srv" "$t/old"
cp Bora-* "$t/srv/"
python3 - "$t/srv" "$version" <<'EOF'
import json, os, sys
srv, version = sys.argv[1], sys.argv[2]
assets = [{"id": i, "name": n, "label": "", "content_type": "application/octet-stream", "size": os.path.getsize(os.path.join(srv, n)),
           "created_at": "2026-12-30T00:00:00Z", "updated_at": "2026-12-30T00:00:00Z", "browser_download_url": "http://127.0.0.1:8771/" + n}
          for i, n in enumerate(sorted(os.listdir(srv)))]
rel = [{"id": 1, "tag_name": "v" + version, "name": "Bora " + version, "body": "notes", "draft": False, "prerelease": False,
        "created_at": "2026-12-30T00:00:00Z", "published_at": "2026-12-30T00:00:00Z", "assets": assets}]
open(os.path.join(srv, "releases"), "w").write(json.dumps(rel))
EOF
(cd "$t/srv" && exec python3 -m http.server 8771 --bind 127.0.0.1 >"$t/http.log" 2>&1) &
http=$!
for _ in $(seq 50); do curl -sf http://127.0.0.1:8771/releases >/dev/null && break; sleep 0.1; done
tar -xzf "Bora-Linux-x86_64-portable-$version.tar.gz" -C "$t/old"
(cd "$t/old" && env -u DISPLAY ./bora-updater -V 0.0.1 -U http://127.0.0.1:8771/releases --debug) >"$t/updater.log" 2>&1 || { cat "$t/updater.log"; fail "the updater failed"; }
for _ in $(seq 100); do [ -e "$t/old/.bora_update.success" ] || [ -e "$t/old/.bora_update.fail" ] && break; sleep 0.2; done
[ -e "$t/old/.bora_update.success" ] || { cat "$t/updater.log" "$t/old/logs/bora_update.log" 2>/dev/null; fail "no .bora_update.success"; }
grep -q "will install Bora-Linux-x86_64-portable-$version.tar.gz" "$t/old/logs/bora_update.log" || fail "the updater chose another asset"
grep -q "Signature verified" "$t/old/logs/bora_update.log" || fail "no signature check in the log"
ls -d "$t/old"/backup_* >/dev/null || fail "no backup"
cmp "$t/old/bora" "$t/old/bora_update_release/bora" || fail "bora was not installed"
kill "$http"
ok "portable Linux build updated itself from the release (asset, signature, backup, install)"

# GUI helpers
Xvfb :77 -screen 0 1280x1024x24 >/dev/null 2>&1 &
export DISPLAY=:77
for _ in $(seq 50); do xdpyinfo >/dev/null 2>&1 && break; sleep 0.1; done
settings() { # the setup wizard's answers (tests/parity/write-common.sh)
  mkdir -p "$1"
  printf '[General]\nApplicationTheme=system\nConfigVersion=1.3\nIconTheme=flat\nLanguage=en_US\nUserAskedAboutAutomaticJavaDownload=true\n' >"$1/prismlauncher.cfg"
}
wait_window() {
  for _ in $(seq 120); do
    w="$(xdotool search --onlyvisible --name "^$1\$" 2>/dev/null | tail -1)"
    [ -n "$w" ] && { echo "$w"; return 0; }
    sleep 0.25
  done
  return 1
}
stop() { kill "$1" 2>/dev/null; for _ in $(seq 40); do kill -0 "$1" 2>/dev/null || break; sleep 0.1; done; kill -9 "$1" 2>/dev/null || true; wait "$1" 2>/dev/null || true; }

# 3. portable mode
p="$t/portable"
mkdir -p "$p"
tar -xzf "Bora-Linux-x86_64-portable-$version.tar.gz" -C "$p"
settings "$p"
rm -rf "$HOME/.local/share/Bora"
"$p/bora" >"$t/portable.log" 2>&1 &
pid=$!
w="$(wait_window "$DISPLAY_NAME")" || { cat "$t/portable.log"; fail "no window from the portable build"; }
ls "$p"/logs/*.log >/dev/null 2>&1 || fail "no log in the portable folder"
[ ! -e "$HOME/.local/share/Bora" ] || fail "the portable build wrote to \$HOME"
grep -q "Data dir: $p" "$p"/logs/*.log || fail "the data dir is not the portable folder"
stop "$pid"
ok "portable Linux build: window $w, data in its own folder"

# 4. the AppImage
settings "$HOME/.local/share/Bora"
cp "Bora-Linux-x86_64-$version.AppImage" "$t/"
(cd "$t" && exec "./Bora-Linux-x86_64-$version.AppImage" --appimage-extract-and-run) >"$t/appimage.log" 2>&1 &
pid=$!
w="$(wait_window "$DISPLAY_NAME")" || { cat "$t/appimage.log"; fail "no window from the AppImage"; }
class="$(xprop -id "$w" WM_CLASS)"
echo "$class" | grep -q "\"$BINARY_NAME\"" || fail "WM_CLASS is $class, the .desktop file says StartupWMClass=$BINARY_NAME"
grep -q "Data dir: $HOME/.local/share/Bora" "$HOME/.local/share/Bora"/logs/*.log || fail "the AppImage's data dir is not ~/.local/share/Bora"
stop "$pid"
ok "AppImage: window $w ($class), data in ~/.local/share/Bora"

# 5. Windows
mkdir -p "$t/win"
(cd "$t/win" && unzip -q "/dist/Bora-Windows-x86_64-portable-$version.zip")
sub() { x86_64-w64-mingw32-objdump -p "$1" | sed -n 's/^Subsystem.*(\(.*\))/\1/p'; }
[ "$(sub "$t/win/bora.exe")" = "Windows GUI" ] || fail "bora.exe is not a GUI program"
[ "$(sub "$t/win/bora-updater.exe")" = "Windows GUI" ] || fail "bora-updater.exe is not a GUI program"
[ "$(sub "$t/win/bora-cli.exe")" = "Windows CUI" ] || fail "bora-cli.exe is not a console program"
for exe in "$t"/win/*.exe; do
  bad="$(x86_64-w64-mingw32-objdump -p "$exe" | sed -n 's/.*DLL Name: //p' | tr 'A-Z' 'a-z' | sort -u |
    grep -vE '^(kernel32|user32|gdi32|advapi32|shell32|ole32|oleaut32|comctl32|comdlg32|ws2_32|bcrypt|bcryptprimitives|crypt32|ncrypt|secur32|ntdll|msvcrt|userenv|iphlpapi|shlwapi|rpcrt4|ktmw32|propsys|uiautomationcore|dwmapi|dwrite|imm32|opengl32|uxtheme|combase|api-ms-win-.*)\.dll$' || true)"
  [ -z "$bad" ] || fail "$(basename "$exe") needs $bad"
done
x86_64-w64-mingw32-objdump -h "$t/win/bora.exe" | grep -q '\.rsrc' || fail "bora.exe has no resources (icon, manifest)"
strings -el "$t/win/bora.exe" | grep -qx "$DISPLAY_NAME" || fail "bora.exe has no version information"
file "Bora-Windows-x86_64-Setup-$version.exe" | grep -q "Nullsoft Installer" || fail "the Setup is not an NSIS installer"
ok "Windows: subsystems, system DLLs only, resources, NSIS installer"

# 6. metadata
mkdir -p "$t/ai"
(cd "$t/ai" && "/dist/Bora-Linux-x86_64-$version.AppImage" --appimage-extract >/dev/null)
desktop-file-validate "$t/ai/squashfs-root/usr/share/applications/$APP_ID.desktop" | grep -v hint: && fail "invalid .desktop file"
grep -q "x-scheme-handler/$SCHEME;" "$t/ai/squashfs-root/usr/share/applications/$APP_ID.desktop" || fail "no $SCHEME:// handler in the .desktop file"
appstreamcli validate --no-net "$t/ai/squashfs-root/usr/share/metainfo/$APP_ID.metainfo.xml" >/dev/null || fail "invalid AppStream data"
sed -e "s|@SCHEME@|$SCHEME|g" -e "s|@[A-Z_0-9]*@|x|g" /src/packaging/macos/Info.plist.in >"$t/Info.plist"
python3 -I -c "import plistlib,sys; d=plistlib.load(open(sys.argv[1],'rb')); assert any('$SCHEME' in t['CFBundleURLSchemes'] for t in d['CFBundleURLTypes'])" "$t/Info.plist" || fail "invalid Info.plist"
# the macOS bundle's layout (built from the Linux binaries: only the layout is checked)
bash /src/packaging/macos/make-app.sh --bin-dir "$p" --jars "$p/jars" --out "$t/mac" >/dev/null
for f in Contents/Info.plist Contents/PkgInfo Contents/MacOS/bora Contents/MacOS/bora-cli Contents/MacOS/jars/NewLaunch.jar \
    Contents/MacOS/jars/JavaCheck.jar "Contents/Resources/$COMMON_NAME.icns"; do
  [ -e "$t/mac/$COMMON_NAME.app/$f" ] || fail "$COMMON_NAME.app has no $f"
done
python3 -I -c "import plistlib,sys; d=plistlib.load(open(sys.argv[1],'rb')); assert d['CFBundleIdentifier']=='$APP_ID' and d['CFBundleExecutable']=='$BINARY_NAME' and d['CFBundleIconFile']=='$COMMON_NAME'" \
  "$t/mac/$COMMON_NAME.app/Contents/Info.plist" || fail "the bundle's Info.plist"
ok ".desktop, AppStream, Info.plist, $COMMON_NAME.app layout"
echo "all packaging smoke tests passed"
