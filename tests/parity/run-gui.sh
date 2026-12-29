#!/bin/bash
# Run real Prism Launcher 12.0.0 with a GUI (Xvfb + xcb) on a GUI scenario, driven
# by xdotool, without any network (--network none):
#   tests/parity/run-gui.sh <scenario dir> <output dir>
# A GUI scenario has data/ (Prism data dir template), drive.sh (runs inside the
# container, sourcing gui-lib.sh) and optionally prepare.py (runs on the host with
# `python3 -I prepare.py <output dir>`, writes the inputs to <output>/input).
# Meta is served from oracle/cache/meta on 127.0.0.1 (MetaURLOverride); the
# updater's automatic check is off. ORACLE_DIR overrides <repo>/oracle.
set -euo pipefail
root="$(cd "$(dirname "$0")/../.." && pwd)"
scenario="$(cd "$1" && pwd)"; out="$2"
oracle="${ORACLE_DIR:-$root/oracle}"
prism="$oracle/prism-12.0.0"
[ -x "$prism/AppRun" ] || { echo "missing $prism (see docs/TESTING.md)"; exit 2; }
image=bora-prism-oracle-gui:12.0.0
docker build -q -t "$image" -f "$root/tests/parity/oracle-gui.Dockerfile" "$root/tests/parity" >/dev/null

if [ -e "$out" ] && ! rm -rf "$out" 2>/dev/null; then
  docker run --rm -v "$(cd "$out" && pwd):/w" "$image" bash -c "rm -rf /w/* /w/.[!.]*"
  rm -rf "$out"
fi
mkdir -p "$out/input" "$out/home/Desktop"
cp -a "$scenario/data" "$out/data"
"$root/tests/parity/write-common.sh" "$out/data"
printf 'MetaURLOverride=http://127.0.0.1:8765/\n' >> "$out/data/prismlauncher.cfg"
[ -f "$out/data/prismlauncher_update.cfg" ] || printf '[General]\nauto_check=false\n' > "$out/data/prismlauncher_update.cfg"
[ -f "$scenario/prepare.py" ] && python3 -I "$scenario/prepare.py" "$out"

docker run --rm --network none --name "${ORACLE_CONTAINER:-bora-oracle-gui-$$}" \
  -e HOST_UID="$(id -u)" -e HOST_GID="$(id -g)" -e HOME=/work/home \
  -v "$prism:/opt/prism:ro" -v "$oracle/cache/meta:/meta:ro" \
  -v "$root/tests/parity/gui-lib.sh:/opt/gui-lib.sh:ro" -v "${DRIVE:-$scenario/drive.sh}:/opt/drive.sh:ro" \
  -v "$(cd "$out" && pwd):/work" \
  "$image" bash -c 'source /opt/gui-lib.sh; source /opt/drive.sh; status=$?; gui_finish; exit $status'
