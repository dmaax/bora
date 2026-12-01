#!/bin/bash
# tests/e2e/run.sh <out dir> [mc version]   — real Minecraft launched by `rl`.
set -euo pipefail
root="$(cd "$(dirname "$0")/../.." && pwd)"
out="$1"; mc="${2:-1.21.4}"
(cd "$root" && cargo build -q -p rl-cli && [ -f target/java/NewLaunch.jar ] || java/build.sh >/dev/null)
docker build -q -t rl-e2e:latest -f "$root/tests/e2e/Dockerfile" "$root/tests/e2e" >/dev/null
if [ -e "$out" ] && ! rm -rf "$out" 2>/dev/null; then docker run --rm -v "$(cd "$out" && pwd):/w" rl-e2e:latest bash -c "rm -rf /w/* /w/.[!.]*"; rm -rf "$out"; fi
mkdir -p "$out/data/instances/inst"
cat > "$out/data/prismlauncher.cfg" <<CFG
[General]
ConfigVersion=1.3
JavaPath=java
Language=en_US
MaxMemAlloc=2048
CFG
printf '[General]\nConfigVersion=1.3\nInstanceType=OneSix\nname=E2E %s\n' "$mc" > "$out/data/instances/inst/instance.cfg"
printf '{"formatVersion":1,"components":[{"uid":"net.minecraft","version":"%s","important":true}]}\n' "$mc" > "$out/data/instances/inst/mmc-pack.json"
# Reuse asset objects already fetched by the oracle runs (saves ~600 MB); the asset
# index and everything else is downloaded by rl.
mkdir -p "$out/data/assets"
ln -s /cache/assets/objects "$out/data/assets/objects"
docker run --rm -e HOST_UID="$(id -u)" -e HOST_GID="$(id -g)" -e E2E_TIMEOUT="${E2E_TIMEOUT:-600}" \
  -v "$root/target/debug/rl:/opt/rl/rl:ro" -v "$root/target/java:/opt/jars:ro" -v "$root/tests/e2e/inside.sh:/opt/inside.sh:ro" \
  -v "$(cd "$out" && pwd):/work" -v "$root/oracle/cache:/cache:ro" rl-e2e:latest bash /opt/inside.sh inst
echo "result: $(cat "$out/result")"
