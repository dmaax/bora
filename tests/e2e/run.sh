#!/bin/bash
# tests/e2e/run.sh <out dir> <mc version> [component uid@version...]
#   tests/e2e/run.sh tests/e2e/out/fabric-1.21.1 1.21.1 net.fabricmc.fabric-loader@0.20.1
#
# Launches real Minecraft with `bora-cli` (Xvfb + software GL), stops at the main
# menu and reports `menu`/`exited`/`timeout` in <out>/result. Components are
# given as uid@version (net.minecraft@<mc version> is added automatically);
# component versions match the oracle scenarios. Legacy versions (LWJGL 2)
# get the Temurin 8 JRE from the image.
set -euo pipefail
root="$(cd "$(dirname "$0")/../.." && pwd)"
out="$1"; mc="${2:-1.21.4}"; shift 2 || true
comps=("$@")
(cd "$root" && cargo build -q -p bora-cli && [ -f target/java/NewLaunch.jar ] || java/build.sh >/dev/null)
docker build -q -t bora-e2e:latest -f "$root/tests/e2e/Dockerfile" "$root/tests/e2e" >/dev/null
if [ -e "$out" ] && ! rm -rf "$out" 2>/dev/null; then docker run --rm -v "$(cd "$out" && pwd):/w" bora-e2e:latest bash -c "rm -rf /w/* /w/.[!.]*"; rm -rf "$out"; fi
mkdir -p "$out/data/instances/inst"

# Java per Minecraft era (matches the versions' compatibleJavaMajors):
# 1.20.5+/1.21+ → 21, 1.17–1.20.4 → 17, ≤1.16.5 (LWJGL2) → Temurin 8.
case "$mc" in
  1.20.[5-9]*|1.21.*|1.22.*) java_bin="java" ;;
  1.17.*|1.18.*|1.19.*|1.20.*) java_bin="/usr/lib/jvm/java-17-openjdk-amd64/bin/java" ;;
  *) java_bin="/opt/java8/bin/java" ;;
esac

cat > "$out/data/prismlauncher.cfg" <<CFG
[General]
ConfigVersion=1.3
JavaPath=$java_bin
Language=en_US
MaxMemAlloc=2048
CFG
printf '[General]\nConfigVersion=1.3\nInstanceType=OneSix\nname=E2E %s\n' "$mc" > "$out/data/instances/inst/instance.cfg"
pack_components="{\"uid\":\"net.minecraft\",\"version\":\"$mc\",\"important\":true}"
for c in "${comps[@]}"; do
  uid="${c%%@*}"; ver="${c##*@}"
  pack_components="$pack_components,{\"uid\":\"$uid\",\"version\":\"$ver\"}"
done
printf '{"formatVersion":1,"components":[%s]}\n' "$pack_components" > "$out/data/instances/inst/mmc-pack.json"
# Reuse asset objects already fetched by the oracle runs (saves ~600 MB); the
# asset planner skips present objects. Libraries are NOT borrowed: the metacache
# in a fresh data dir marks every entry stale, so `bora-cli` would try to rewrite them.
mkdir -p "$out/data/assets"
ln -s /cache/assets/objects "$out/data/assets/objects"
docker run --rm -e HOST_UID="$(id -u)" -e HOST_GID="$(id -g)" -e E2E_TIMEOUT="${E2E_TIMEOUT:-600}" \
  -e E2E_LEGACY="${E2E_LEGACY:-0}" \
  -v "$root/target/debug/bora-cli:/opt/bora/bora-cli:ro" -v "$root/target/java:/opt/jars:ro" -v "$root/tests/e2e/inside.sh:/opt/inside.sh:ro" \
  -v "$(cd "$out" && pwd):/work" -v "$root/oracle/cache:/cache:ro" bora-e2e:latest bash /opt/inside.sh inst
echo "result: $(cat "$out/result")"
