#!/bin/bash
# Run real Prism Launcher 12.0.0 headless on a scenario and collect what it does.
#   tests/parity/run-prism.sh <scenario dir> <output dir>
# The scenario's data/ template is copied to <output>/data; shared game files are
# cached in oracle/cache (libraries, assets, meta) across runs. A scenario with a
# drive.sh runs Prism on Xvfb (oracle-gui image, xcb) and answers its dialogs
# with that script (sourced inside, with gui-lib.sh's helpers). ORACLE_DIR
# overrides <repo>/oracle.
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
# Extra mock-mcauth arguments (one line), e.g. --no-ownership.
mock_args="$(cat "$scenario/mock-args" 2>/dev/null || true)"
oracle="${ORACLE_DIR:-$root/oracle}"
prism="$oracle/prism-12.0.0"
image=bora-prism-oracle:12.0.0; dockerfile=oracle.Dockerfile; drive=()
if [ -f "$scenario/drive.sh" ]; then
  image=bora-prism-oracle-gui:12.0.0; dockerfile=oracle-gui.Dockerfile
  drive=(-v "$scenario/drive.sh:/opt/drive.sh:ro" -v "$root/tests/parity/gui-lib.sh:/opt/gui-lib.sh:ro")
fi
[ -x "$prism/AppRun" ] || { echo "missing $prism (see docs/TESTING.md)"; exit 2; }
(cd "$root" && cargo build -q -p bora-fakejava -p bora-mock-mcauth)
docker build -q -t "$image" -f "$root/tests/parity/$dockerfile" "$root/tests/parity" >/dev/null

# Files from an interrupted run may be root-owned (container); clean those as root.
if [ -e "$out" ] && ! rm -rf "$out" 2>/dev/null; then
  docker run --rm -v "$(cd "$out" && pwd):/w" "$image" bash -c "rm -rf /w/* /w/.[!.]*"
  rm -rf "$out"
fi
mkdir -p "$out" "$oracle/cache"/{libraries,assets,meta}
cp -a "$scenario/data" "$out/data"
"$root/tests/parity/write-common.sh" "$out/data"
for d in libraries assets meta; do ln -sfn "/cache/$d" "$out/data/$d"; done

hosts=()
for h in login.microsoftonline.com login.live.com user.auth.xboxlive.com xsts.auth.xboxlive.com api.minecraftservices.com; do
  hosts+=(--add-host "$h:127.0.0.1")
done
docker run --rm "${hosts[@]}" \
  -e FAKEJAVA_VERSION="$java_version" -e MOCK_ARGS="$mock_args" -e HOST_UID="$(id -u)" -e HOST_GID="$(id -g)" -e ORACLE_TIMEOUT="${ORACLE_TIMEOUT:-900}" \
  -v "$prism:/opt/prism:ro" -v "$root/target/debug:/opt/bora:ro" \
  -v "$root/tests/parity/inside.sh:/opt/inside.sh:ro" \
  -v "$(cd "$out" && pwd):/work" -v "$oracle/cache:/cache" "${drive[@]}" \
  "$image" bash /opt/inside.sh "$inst" "${extra[@]}"
echo "prism exit: $(cat "$out/prism.exit")"
