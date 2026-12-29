#!/bin/bash
# Inside the e2e container: start Xvfb, launch the instance with `bora-cli`, stop the game
# once the main menu has loaded (or after a timeout), report markers.
#   E2E_LEGACY=1: no modern atlas log line exists (LWJGL2-era versions);
#   "menu" = the game is still running after E2E_SETTLE seconds.
set -u
Xvfb :99 -screen 0 1280x720x24 >/dev/null 2>&1 &
export DISPLAY=:99 LIBGL_ALWAYS_SOFTWARE=1
log=/work/game.log
/opt/bora/bora-cli -d /work/data launch "$1" --offline Steve --jars /opt/jars >"$log" 2>&1 &
bora_pid=$!
deadline=$((SECONDS + ${E2E_TIMEOUT:-600}))
result=timeout
legacy_settled=0
legacy_deadline=0
while [ $SECONDS -lt $deadline ]; do
  if ! kill -0 $bora_pid 2>/dev/null; then result=exited; break; fi
  if [ "${E2E_LEGACY:-0}" = 1 ]; then
    # No atlas log line exists in LWJGL2-era versions: wait until the game
    # process is up, give it time to reach the menu, then capture.
    if grep -q "Minecraft process ID" "$log"; then
      if [ "$legacy_settled" != 1 ]; then legacy_settled=1; legacy_deadline=$((SECONDS + ${E2E_SETTLE:-90})); fi
      if [ $SECONDS -ge $legacy_deadline ]; then
        xwd -root -silent | convert xwd:- /work/screen.png 2>/dev/null; result=menu; break
      fi
    fi
  elif grep -qE "Created: [0-9]+x[0-9]+x[0-9]+ minecraft:textures/atlas" "$log"; then
    # give the title screen time to render, then capture the virtual display
    sleep "${E2E_SETTLE:-40}"; xwd -root -silent | convert xwd:- /work/screen.png 2>/dev/null; result=menu; break
  fi
  sleep 2
done
pkill -f "java" 2>/dev/null
wait $bora_pid 2>/dev/null
echo "$result" > /work/result
chown -R "${HOST_UID:-0}:${HOST_GID:-0}" /work
