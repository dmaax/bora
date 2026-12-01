#!/bin/bash
# Inside the e2e container: start Xvfb, launch the instance with `rl`, stop the game
# once the main menu has loaded (or after a timeout), report markers.
set -u
Xvfb :99 -screen 0 1280x720x24 >/dev/null 2>&1 &
export DISPLAY=:99 LIBGL_ALWAYS_SOFTWARE=1
log=/work/game.log
/opt/rl/rl -d /work/data launch "$1" --offline Steve --jars /opt/jars >"$log" 2>&1 &
rl_pid=$!
deadline=$((SECONDS + ${E2E_TIMEOUT:-600}))
result=timeout
while [ $SECONDS -lt $deadline ]; do
  if ! kill -0 $rl_pid 2>/dev/null; then result=exited; break; fi
  if grep -qE "Created: [0-9]+x[0-9]+x[0-9]+ minecraft:textures/atlas" "$log"; then
    # give the title screen time to render, then capture the virtual display
    sleep "${E2E_SETTLE:-40}"; xwd -root -silent | convert xwd:- /work/screen.png 2>/dev/null; result=menu; break
  fi
  sleep 2
done
pkill -f "org.prismlauncher.EntryPoint" 2>/dev/null
wait $rl_pid 2>/dev/null
echo "$result" > /work/result
chown -R "${HOST_UID:-0}:${HOST_GID:-0}" /work
