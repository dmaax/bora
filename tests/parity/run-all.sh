#!/bin/bash
# Run every scenario (or the ones given) through the oracle and refresh fixtures.
#   tests/parity/run-all.sh [scenario...]
set -uo pipefail
root="$(cd "$(dirname "$0")/../.." && pwd)"
cd "$root"
names=("$@")
[ ${#names[@]} -eq 0 ] && names=($(ls tests/parity/scenarios))
for n in "${names[@]}"; do
  start=$(date +%s)
  if tests/parity/run-prism.sh "tests/parity/scenarios/$n" "tests/parity/out/$n" >"tests/parity/out/$n.log" 2>&1 \
     && python3 -I tests/parity/capture.py "tests/parity/out/$n" "tests/fixtures/prism-12/$n" "tests/parity/scenarios/$n" >>"tests/parity/out/$n.log" 2>&1; then
    echo "OK   $n ($(( $(date +%s) - start ))s): $(tail -1 "tests/parity/out/$n.log")"
  else
    echo "FAIL $n ($(( $(date +%s) - start ))s): $(tail -3 "tests/parity/out/$n.log" | tr '\n' ' ')"
  fi
done
