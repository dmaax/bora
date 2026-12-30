#!/bin/bash
# Runs inside the oracle container. Expects /work/data (Prism data dir), /opt/prism,
# /opt/bora (fakejava, mock-mcauth). Args: <instance id> [extra prism args...]
set -u
inst="$1"; shift
# Default account selection unless the scenario passes its own (--profile/--offline).
if [ $# -gt 0 ]; then args=("$@"); else args=(--profile MockPlayer); fi
# shellcheck disable=SC2086 # MOCK_ARGS: the scenario's mock-args, split on spaces
/opt/bora/mock-mcauth ${MOCK_ARGS:-} --ca-out /usr/local/share/ca-certificates/bora-mock.crt --log /work/auth.jsonl 2>/work/mock.log &
for _ in $(seq 50); do [ -s /usr/local/share/ca-certificates/bora-mock.crt ] && break; sleep 0.1; done
update-ca-certificates >/dev/null 2>&1
if [ -f /opt/drive.sh ]; then
  # GUI-driven: Prism on Xvfb; drive.sh answers its dialogs, then Prism ends
  # with the launch as usual.
  source /opt/gui-lib.sh
  FAKEJAVA_OUT=/work/fakejava.jsonl timeout "${ORACLE_TIMEOUT:-900}" \
    /opt/prism/AppRun -d /work/data --launch "$inst" "${args[@]}" >/work/prism.stdout 2>&1 &
  PRISM_PID=$!
  source /opt/drive.sh
  wait "$PRISM_PID"
  echo "$?" > /work/prism.exit
else
  FAKEJAVA_OUT=/work/fakejava.jsonl timeout "${ORACLE_TIMEOUT:-900}" \
    /opt/prism/AppRun -d /work/data --launch "$inst" "${args[@]}" >/work/prism.stdout 2>&1
  echo "$?" > /work/prism.exit
fi
chown -R "${HOST_UID:-0}:${HOST_GID:-0}" /work
