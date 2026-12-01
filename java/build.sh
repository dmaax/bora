#!/bin/bash
# Build NewLaunch.jar and NewLaunchLegacy.jar (Java 7 bytecode, like Prism).
#   java/build.sh [output dir]   (default: target/java)
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"
out="$(mkdir -p "${1:-$root/target/java}" && cd "${1:-$root/target/java}" && pwd)"
docker run --rm -u "$(id -u):$(id -g)" -v "$root/java/launcher:/src:ro" -v "$root/java/javacheck:/javacheck:ro" -v "$root/java/build-inside.sh:/build.sh:ro" -v "$out:/out" \
  eclipse-temurin:8-jdk bash /build.sh
ls -la "$out"/*.jar
