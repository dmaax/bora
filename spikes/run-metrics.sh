#!/bin/bash
# S-UI-1 metrics run: build the app (release, stripped), run it in the metrics
# container (Xvfb + fonts), capture the PHASE/STAT log.
#   spikes/run-metrics.sh slint-ui [egui-ui]
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"
app="${1:-slint-ui}"
adir="$root/spikes/$app"
source ~/.cargo/env
(cd "$adir" && cargo build --release >/dev/null)
bin="$(ls "$adir/target/release/" | grep -v '^lib\|^deps\|^\.\|^build\|^incremental\|^examples\|^\.fingerprint\|^\.cargo-lock' | grep -E '^[a-z].*$' | head -1)"
strip -s "$adir/target/release/$bin" 2>/dev/null || true
size=$(stat -c%s "$adir/target/release/$bin")
echo "binary: $bin ($(( size / 1024 / 1024 )) MB)"

docker build -q -t bora-ui-metrics:latest -f "$root/spikes/Dockerfile.metrics" "$root/spikes" >/dev/null
mkdir -p "$root/spikes/out"
docker run --rm \
  -e SPIKE_FIXTURES=/common \
  -v "$adir/target/release/$bin:/opt/app:ro" \
  -v "$root/spikes/common:/common:ro" \
  bora-ui-metrics:latest bash -c "Xvfb :99 -screen 0 1280x720x24 >/dev/null 2>&1 & sleep 0.5; DISPLAY=:99 /opt/app" \
  >"$root/spikes/out/$app.log" 2>&1 || true
cat "$root/spikes/out/$app.log"