#!/bin/bash
# Run real Prism Launcher 12.0.0 headless on a scenario and collect what it does.
#   tests/parity/run-prism.sh <scenario dir> <output dir>
# The scenario's data/ template is copied to <output>/data; shared game files are
# cached in oracle/cache (libraries, assets, meta) across runs.
set -euo pipefail
root="$(cd "$(dirname "$0")/../.." && pwd)"
scenario="$(cd "$1" && pwd)"; out="$2"
inst="$(cat "$scenario/instance-id" 2>/dev/null || echo inst)"
# Java version fakejava reports; must be in the components' compatibleJavaMajors
# or Prism's VerifyJavaInstall fails the launch (modal error = hang).
java_version="$(cat "$scenario/java-version" 2>/dev/null || echo 21.0.5)"
# Extra Prism CLI arguments (one per line), e.g. --offline/<name> or --profile/<name>.
extra=()
[ -f "$scenario/prism-args" ] && mapfile -t extra < "$scenario/prism-args"
prism="$root/oracle/prism-12.0.0"
[ -x "$prism/AppRun" ] || { echo "missing $prism (see docs/TESTING.md)"; exit 2; }
(cd "$root" && cargo build -q -p bora-fakejava -p bora-mock-mcauth)
docker build -q -t bora-prism-oracle:12.0.0 -f "$root/tests/parity/oracle.Dockerfile" "$root/tests/parity" >/dev/null

# Files from an interrupted run may be root-owned (container); clean those as root.
if [ -e "$out" ] && ! rm -rf "$out" 2>/dev/null; then
  docker run --rm -v "$(cd "$out" && pwd):/w" bora-prism-oracle:12.0.0 bash -c "rm -rf /w/* /w/.[!.]*"
  rm -rf "$out"
fi
mkdir -p "$out" "$root/oracle/cache"/{libraries,assets,meta}
cp -a "$scenario/data" "$out/data"
"$root/tests/parity/write-common.sh" "$out/data"
for d in libraries assets meta; do ln -sfn "/cache/$d" "$out/data/$d"; done

hosts=()
for h in login.microsoftonline.com login.live.com user.auth.xboxlive.com xsts.auth.xboxlive.com api.minecraftservices.com; do
  hosts+=(--add-host "$h:127.0.0.1")
done
docker run --rm "${hosts[@]}" \
  -e FAKEJAVA_VERSION="$java_version" -e HOST_UID="$(id -u)" -e HOST_GID="$(id -g)" -e ORACLE_TIMEOUT="${ORACLE_TIMEOUT:-900}" \
  -v "$prism:/opt/prism:ro" -v "$root/target/debug:/opt/bora:ro" \
  -v "$root/tests/parity/inside.sh:/opt/inside.sh:ro" \
  -v "$(cd "$out" && pwd):/work" -v "$root/oracle/cache:/cache" \
  bora-prism-oracle:12.0.0 bash /opt/inside.sh "$inst" "${extra[@]}"
echo "prism exit: $(cat "$out/prism.exit")"
