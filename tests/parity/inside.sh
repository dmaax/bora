#!/bin/bash
# Runs inside the oracle container. Expects /work/data (Prism data dir), /opt/prism,
# /opt/bora (fakejava, mock-mcauth). Args: <instance id> [extra prism args...]
set -u
inst="$1"; shift
# Default account selection unless the scenario passes its own (--profile/--offline).
if [ $# -gt 0 ]; then args=("$@"); else args=(--profile MockPlayer); fi
/opt/bora/mock-mcauth --ca-out /usr/local/share/ca-certificates/bora-mock.crt --log /work/auth.jsonl 2>/work/mock.log &
for _ in $(seq 50); do [ -s /usr/local/share/ca-certificates/bora-mock.crt ] && break; sleep 0.1; done
update-ca-certificates >/dev/null 2>&1
FAKEJAVA_OUT=/work/fakejava.jsonl timeout "${ORACLE_TIMEOUT:-900}" \
  /opt/prism/AppRun -d /work/data --launch "$inst" "${args[@]}" >/work/prism.stdout 2>&1
echo "$?" > /work/prism.exit
chown -R "${HOST_UID:-0}:${HOST_GID:-0}" /work
