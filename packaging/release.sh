#!/bin/bash
# Builds Bora's release assets and signs every one with minisign (PLAT-01..03,
# D-047a, D-048b).
#
#   packaging/release.sh --key KEY [--pubkey KEY.pub] [--out DIR] [--targets LIST]
#                        [--update-url URL] [--version V] [--interactive]
#
#   --key KEY        minisign secret key; never commit one (tests make their own)
#   --pubkey PUB     its public key (default: KEY with .key replaced by .pub, or KEY.pub);
#                    built into the binaries as BORA_UPDATE_PUBKEY
#   --out DIR        where the assets go (default: dist/)
#   --targets LIST   comma-separated: linux, windows, source (default: all three);
#                    macOS: packaging/macos/make-app.sh on a Mac
#   --update-url URL built in as BORA_UPDATE_URL (D-047); none: updates come only
#                    from bora_update.cfg or --update-url
#   --version V      refuse to build unless the workspace version is V
#   --interactive    the key has a password: run the container with a terminal
#
# Environment: BORA_BUILDER_IMAGE (image name, default bora-pkg-builder),
# BORA_RELEASE_TARGET_DIR (cargo's target dir, default target/release-build).
#
# On the host it builds the builder image (packaging/docker/builder.Dockerfile)
# and the Java helpers (java/build.sh), makes the source archive, and runs the
# rest inside the container (--inside). The assets, as the updater selects
# them (crates/update/src/assets.rs):
#
#   Bora-Linux-x86_64-<v>.AppImage             AppImage (replaced in place)
#   Bora-Linux-x86_64-portable-<v>.tar.gz      portable Linux (portable.txt)
#   Bora-Windows-x86_64-Setup-<v>.exe          NSIS installer (installed Windows)
#   Bora-Windows-x86_64-portable-<v>.zip       portable Windows (portable.txt)
#   Bora-<v>.tar.gz                            source, with <app id>.yml (Flatpak)
#   <each of them>.minisig
#
# Port of Prism's release packaging: .github/actions/package/{linux,windows,macos}
# and .github/workflows/release.yml (asset names, manifest.txt, portable.txt,
# archives with the files at their root).
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
root="$(cd "$here/.." && pwd)"
# shellcheck source=bora.conf
. "$here/bora.conf"

key="" pub="" out="$root/dist" targets="linux,windows,source" update_url="" want_version="" inside=0 interactive=0
while [ $# -gt 0 ]; do
  case "$1" in
    --key) key="$2"; shift 2 ;;
    --pubkey) pub="$2"; shift 2 ;;
    --out) out="$2"; shift 2 ;;
    --targets) targets="$2"; shift 2 ;;
    --update-url) update_url="$2"; shift 2 ;;
    --version) want_version="$2"; shift 2 ;;
    --interactive) interactive=1; shift ;;
    --inside) inside=1; shift ;;
    -h|--help) sed -n '2,35p' "$0"; exit 0 ;;
    *) echo "unknown option: $1" >&2; exit 2 ;;
  esac
done
has() { [[ ",$targets," == *",$1,"* ]]; }

version="$(sed -n '/^\[workspace.package\]/,/^\[/{s/^version *= *"\(.*\)"/\1/p}' "$root/Cargo.toml")"
if [ -n "$want_version" ] && [ "$want_version" != "$version" ] && [ "v$version" != "$want_version" ]; then
  echo "the workspace version is $version, not $want_version" >&2
  exit 1
fi
[ -n "$key" ] && [ -f "$key" ] || { echo "--key: a minisign secret key is needed" >&2; exit 2; }
if [ -z "$pub" ]; then
  if [ -f "${key%.key}.pub" ]; then pub="${key%.key}.pub"; else pub="$key.pub"; fi
fi
[ -f "$pub" ] || { echo "--pubkey: $pub does not exist" >&2; exit 2; }
key="$(cd "$(dirname "$key")" && pwd)/$(basename "$key")"
pub="$(cd "$(dirname "$pub")" && pwd)/$(basename "$pub")"
mkdir -p "$out"
out="$(cd "$out" && pwd)"

# shellcheck source=fill.sh
. "$here/fill.sh"

if [ "$inside" = 0 ]; then
  # ---------------------------------------------------------------- host side
  image="${BORA_BUILDER_IMAGE:-bora-pkg-builder}"
  docker build -q -t "$image" -f "$here/docker/builder.Dockerfile" "$here/docker" >/dev/null
  jars="$root/target/java"
  [ -f "$jars/NewLaunch.jar" ] && [ -f "$jars/JavaCheck.jar" ] || "$root/java/build.sh" "$jars"
  export SOURCE_DATE_EPOCH="${SOURCE_DATE_EPOCH:-$(git -C "$root" log -1 --format=%ct)}"
  if has source; then
    # the source as committed, plus the generated packaging files the Flatpak build installs
    tmp="$(mktemp -d)"
    git -C "$root" archive --format=tar --prefix="Bora-$version/" HEAD | tar -x -C "$tmp"
    mkdir -p "$tmp/Bora-$version/packaging/build"
    fill "$here/linux/bora.desktop.in" >"$tmp/Bora-$version/packaging/build/$APP_ID.desktop"
    fill "$here/linux/bora.metainfo.xml.in" >"$tmp/Bora-$version/packaging/build/$APP_ID.metainfo.xml"
    tar --sort=name --owner=0 --group=0 --numeric-owner --mtime="@$SOURCE_DATE_EPOCH" -C "$tmp" -czf "$out/Bora-$version.tar.gz" "Bora-$version"
    rm -rf "$tmp"
    fill "$here/linux/flatpak.yml.in" >"$out/$APP_ID.yml"
  fi
  tty=()
  [ "$interactive" = 1 ] && tty=(-it)
  cargo_home="${CARGO_HOME:-$HOME/.cargo}"
  target_dir="${BORA_RELEASE_TARGET_DIR:-$root/target/release-build}"
  # made by us, not by docker (as root)
  mkdir -p "$cargo_home/registry" "$target_dir"
  docker run --rm "${tty[@]}" --name "$image-release" -u "$(id -u):$(id -g)" \
    -v "$root:/src:ro" -v "$out:/out" -v "$jars:/jars:ro" \
    -v "$key:/keys/release.key:ro" -v "$pub:/keys/release.pub:ro" \
    -v "$target_dir:/target" \
    -v "$cargo_home/registry:/usr/local/cargo/registry" \
    -e CARGO_TARGET_DIR=/target -e HOME=/tmp -e SOURCE_DATE_EPOCH -e BORA_GIT_COMMIT="$(git -C "$root" rev-parse --short HEAD)" \
    -w /src "$image" bash /src/packaging/release.sh --inside --key /keys/release.key --pubkey /keys/release.pub \
      --out /out --targets "$targets" --update-url "$update_url"
  ls -l "$out"
  exit 0
fi

# ---------------------------------------------------------- inside the builder
jars=/jars
stage="$(mktemp -d)"
trap 'rm -rf "$stage"' EXIT
export BORA_UPDATE_PUBKEY
BORA_UPDATE_PUBKEY="$(sed -n 2p "$pub")"
export BORA_UPDATE_URL="$update_url"
export SOURCE_DATE_EPOCH="${SOURCE_DATE_EPOCH:-$(date +%s)}"
bins=(bora bora-cli bora-updater)

build() { # build <rust target> <artifact>
  BORA_BUILD_ARTIFACT="$2" cargo build --release --locked --target "$1" -p bora-gui -p bora-cli -p bora-updater
}

# manifest.txt: every file below the folder, itself included (Prism: find … > manifest.txt)
manifest() {
  (cd "$1" && touch manifest.txt && find . \( -type f -o -type l \) | sed 's|^\./||' | LC_ALL=C sort >manifest.txt)
}

# the files of an installation, as the updater's best guess knows them (D-047)
install_tree() { # install_tree <dir> <bin dir> <exe suffix>
  mkdir -p "$1/jars"
  for b in "${bins[@]}"; do install -m755 "$2/$b$3" "$1/$b$3"; done
  install -m644 "$jars"/NewLaunch.jar "$jars"/NewLaunchLegacy.jar "$jars"/JavaCheck.jar "$1/jars/"
  install -m644 /src/LICENSE "$1/LICENSE"
}

archive_tar() { # archive_tar <dir> <file>: the files at the archive's root, as Prism's `tar -czf … *`
  (cd "$1" && tar --sort=name --owner=0 --group=0 --numeric-owner --mtime="@$SOURCE_DATE_EPOCH" -czf "$2" -- *)
}

archive_zip() {
  (cd "$1" && find . -exec touch -h -d "@$SOURCE_DATE_EPOCH" {} + && rm -f "$2" && zip -q -X -r -9 "$2" -- *)
}

if has linux; then
  t=x86_64-unknown-linux-gnu
  build "$t" Linux
  bin="/target/$t/release"
  strip "${bins[@]/#/$bin/}"

  # portable tarball: .github/actions/package/linux "Package portable tarball"
  p="$stage/linux-portable"
  install_tree "$p" "$bin" ""
  install -m644 /src/packaging/portable.txt "$p/portable.txt"
  manifest "$p"
  archive_tar "$p" "/out/Bora-Linux-x86_64-portable-$version.tar.gz"

  # AppImage: "Package AppImage" (Prism: cmake --install into an AppDir, sharun, mkappimage)
  a="$stage/AppDir"
  mkdir -p "$a/usr/bin" "$a/usr/share/bora" "$a/usr/share/applications" "$a/usr/share/metainfo" \
    "$a/usr/share/mime/packages" "$a/usr/share/icons/hicolor/256x256/apps" "$a/usr/share/icons/hicolor/scalable/apps"
  for b in "${bins[@]}"; do install -m755 "$bin/$b" "$a/usr/bin/$b"; done
  install -m644 "$jars"/NewLaunch.jar "$jars"/NewLaunchLegacy.jar "$jars"/JavaCheck.jar "$a/usr/share/bora/"
  fill /src/packaging/linux/bora.desktop.in >"$a/usr/share/applications/$APP_ID.desktop"
  fill /src/packaging/linux/bora.metainfo.xml.in >"$a/usr/share/metainfo/$APP_ID.metainfo.xml"
  ln -s "$APP_ID.metainfo.xml" "$a/usr/share/metainfo/$APP_ID.appdata.xml"
  install -m644 /src/packaging/linux/bora.mime.xml "$a/usr/share/mime/packages/$APP_ID.xml"
  install -m644 /src/packaging/icons/bora_256.png "$a/usr/share/icons/hicolor/256x256/apps/$APP_ID.png"
  install -m644 /src/packaging/icons/bora.svg "$a/usr/share/icons/hicolor/scalable/apps/$APP_ID.svg"
  install -m644 /src/LICENSE "$a/usr/share/bora/LICENSE"
  ln -s "usr/share/applications/$APP_ID.desktop" "$a/$APP_ID.desktop"
  ln -s "usr/share/icons/hicolor/256x256/apps/$APP_ID.png" "$a/$APP_ID.png"
  ln -s "$APP_ID.png" "$a/.DirIcon"
  install -m755 /src/packaging/linux/AppRun "$a/AppRun"
  desktop-file-validate "$a/usr/share/applications/$APP_ID.desktop"
  appstreamcli validate --no-net --explain "$a/usr/share/metainfo/$APP_ID.metainfo.xml"
  ARCH=x86_64 appimagetool --appimage-extract-and-run --no-appstream --runtime-file /usr/local/share/appimage-runtime-x86_64 \
    "$a" "/out/Bora-Linux-x86_64-$version.AppImage"
fi

if has windows; then
  t=x86_64-pc-windows-gnu
  build "$t" Windows
  bin="/target/$t/release"
  for b in "${bins[@]}"; do x86_64-w64-mingw32-strip "$bin/$b.exe"; done

  # portable zip: "Package (MinGW, portable)"
  p="$stage/windows-portable"
  install_tree "$p" "$bin" .exe
  install -m644 /src/packaging/portable.txt "$p/portable.txt"
  manifest "$p"
  archive_zip "$p" "/out/Bora-Windows-x86_64-portable-$version.zip"

  # installer: "Package (installer)", makensis on program_info/win_install.nsi
  i="$stage/windows-install"
  install_tree "$i" "$bin" .exe
  install -m644 /src/packaging/icons/bora.ico "$i/bora.ico"
  manifest "$i"
  fill /src/packaging/windows/bora.nsi.in >"$stage/bora.nsi"
  (cd "$i" && makensis -V2 -NOCD -DOUTFILE="/out/Bora-Windows-x86_64-Setup-$version.exe" "$stage/bora.nsi")
fi

# minisign signatures (D-047a): the default trusted comment names the file
cd /out
for f in Bora-*; do
  case "$f" in *.minisig) continue ;; esac
  rm -f "$f.minisig"
  minisign -S -s "$key" -m "$f" -x "$f.minisig" >/dev/null
  minisign -V -q -p "$pub" -m "$f" -x "$f.minisig"
done
echo "signed: $(ls Bora-* | grep -vc '\.minisig$') assets"
