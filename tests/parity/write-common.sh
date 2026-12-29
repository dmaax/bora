#!/bin/bash
# Writes the settings/accounts every oracle run needs so Prism starts without dialogs:
# no setup wizard (language, theme, Java, login), mock MSA account that refreshes
# against mock-mcauth, Java = fakejava. Scenario files win if they already exist.
set -euo pipefail
data="$1"
if [ ! -f "$data/prismlauncher.cfg" ]; then
cat > "$data/prismlauncher.cfg" <<CFG
[General]
ApplicationTheme=system
AutomaticJavaDownload=false
AutomaticJavaSwitch=false
ConfigVersion=1.3
IconTheme=flat
IgnoreJavaWizard=true
JavaPath=/opt/bora/fakejava
Language=en_US
UserAskedAboutAutomaticJavaDownload=true
CFG
fi
if [ ! -f "$data/accounts.json" ]; then
# msa-client-id must equal Prism's built-in ID or Prism refuses a silent refresh
# (MSAStep.cpp). It is only compared locally; nothing reaches Microsoft (D-007).
# profileFromJSONV3 drops the whole profile unless skin{id,url,variant} and capes[] exist.
cat > "$data/accounts.json" <<'ACC'
{"formatVersion":3,"accounts":[{"type":"MSA","active":true,
 "msa-client-id":"c36a9fb6-4f2a-41ff-90bd-ae7cc92031eb",
 "msa":{"iat":1700000000,"exp":1700086400,"token":"stale","refresh_token":"mock-refresh"},
 "profile":{"id":"c0ffee00c0ffee00c0ffee00c0ffee00","name":"MockPlayer",
   "skin":{"id":"mock-skin","url":"https://textures.minecraft.net/texture/1a4af718455d4aab528e7a61f86fa25e6a369d1768dcb13f7df319a713eb810b","variant":"CLASSIC"},
   "capes":[]},
 "entitlement":{"ownsMinecraft":true,"canPlayMinecraft":true}}]}
ACC
fi
