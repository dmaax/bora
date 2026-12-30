#!/bin/bash
# Runs inside the JDK container: /src = java/launcher, /javacheck = java/javacheck, /out = output dir.
# JAVA_SRC, JAVACHECK_SRC and JARS_OUT name other folders (the Flatpak build, packaging/linux).
set -euo pipefail
out="${JARS_OUT:-/out}"
javacheck="${JAVACHECK_SRC:-/javacheck}"
cd "${JAVA_SRC:-/src}"
SRC=(org/prismlauncher/EntryPoint.java org/prismlauncher/launcher/Launcher.java
  org/prismlauncher/launcher/impl/AbstractLauncher.java org/prismlauncher/launcher/impl/StandardLauncher.java
  org/prismlauncher/exception/ParameterNotFoundException.java org/prismlauncher/exception/ParseException.java
  org/prismlauncher/utils/Parameters.java org/prismlauncher/utils/ReflectionUtils.java
  org/prismlauncher/utils/logging/Level.java org/prismlauncher/utils/logging/Log.java
  org/prismlauncher/legacy/LegacyProxy.java)
LEGACY_SRC=(legacy/org/prismlauncher/legacy/LegacyFrame.java legacy/org/prismlauncher/legacy/LegacyLauncher.java
  legacy/org/prismlauncher/legacy/fix/online/Handler.java legacy/org/prismlauncher/legacy/fix/online/OnlineFixes.java
  legacy/org/prismlauncher/legacy/fix/online/OnlineModeFix.java legacy/org/prismlauncher/legacy/fix/online/SkinFix.java
  legacy/org/prismlauncher/legacy/utils/Base64.java legacy/org/prismlauncher/legacy/utils/api/MojangApi.java
  legacy/org/prismlauncher/legacy/utils/api/Texture.java legacy/org/prismlauncher/legacy/utils/json/JsonParseException.java
  legacy/org/prismlauncher/legacy/utils/json/JsonParser.java legacy/org/prismlauncher/legacy/utils/url/ByteArrayUrlConnection.java
  legacy/org/prismlauncher/legacy/utils/url/UrlUtils.java legacy/net/minecraft/Launcher.java
  legacy/org/prismlauncher/legacy/LegacyProxy.java)
b=$(mktemp -d)
mkdir -p "$b/main" "$b/legacy"
javac -nowarn -encoding UTF-8 -source 7 -target 7 -d "$b/main" "${SRC[@]}"
printf 'Main-Class: org.prismlauncher.EntryPoint\n' > "$b/manifest"
jar cfm "$out"/NewLaunch.jar "$b/manifest" -C "$b/main" .
javac -nowarn -encoding UTF-8 -source 7 -target 7 -cp "$out"/NewLaunch.jar -d "$b/legacy" "${LEGACY_SRC[@]}"
jar cf "$out"/NewLaunchLegacy.jar -C "$b/legacy" .
mkdir -p "$b/check"
javac -nowarn -encoding UTF-8 -source 7 -target 7 -d "$b/check" "$javacheck"/JavaCheck.java
printf 'Main-Class: JavaCheck\n' > "$b/check-manifest"
jar cfm "$out"/JavaCheck.jar "$b/check-manifest" -C "$b/check" .
