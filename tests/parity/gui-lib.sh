# Helpers for GUI oracle scenarios (sourced inside the container by run-gui.sh).
# Prism's log goes to /work/prism-<n>.log, screenshots to /work/shots/.
set -u
mkdir -p /work/shots
(cd /meta && python3 -m http.server 8765 --bind 127.0.0.1 >/work/meta.log 2>&1 &)
Xvfb :99 -screen 0 1280x1024x24 >/dev/null 2>&1 &
for _ in $(seq 50); do xdpyinfo >/dev/null 2>&1 && break; sleep 0.1; done
PRISM_RUN=0

# prism_start [args...]: starts Prism on /work/data with these arguments.
prism_start() {
  PRISM_RUN=$((PRISM_RUN + 1))
  /opt/prism/AppRun -d /work/data "$@" >"/work/prism-$PRISM_RUN.log" 2>&1 &
  PRISM_PID=$!
}

# prism_stop: closes Prism (SIGTERM) and waits for it.
prism_stop() {
  kill "$PRISM_PID" 2>/dev/null
  for _ in $(seq 100); do kill -0 "$PRISM_PID" 2>/dev/null || break; sleep 0.1; done
  kill -9 "$PRISM_PID" 2>/dev/null
  wait "$PRISM_PID" 2>/dev/null
  return 0
}

# wait_window <title regex> [seconds]: prints the window id once it is mapped.
wait_window() {
  local w
  for _ in $(seq $(( ${2:-30} * 4 ))); do
    w=$(xdotool search --onlyvisible --name "$1" 2>/dev/null | tail -1)
    [ -n "$w" ] && { sleep 1; echo "$w"; return 0; }
    sleep 0.25
  done
  echo "window '$1' not found" >&2
  return 1
}

# wait_file <path> [seconds]
wait_file() {
  for _ in $(seq $(( ${2:-30} * 4 ))); do [ -e "$1" ] && { sleep 1; return 0; }; sleep 0.25; done
  echo "file '$1' not found" >&2
  return 1
}

# key <window> <keys...>: sends keys to a window (no window manager: focus it first).
key() {
  local w="$1"; shift
  xdotool windowfocus --sync "$w" 2>/dev/null
  xdotool key --delay 100 "$@"
  sleep 0.5
}

# click <x> <y>: left click at screen coordinates.
click() { xdotool mousemove --sync "$1" "$2" click 1; sleep 0.5; }

# shot <name>: screenshot of the whole screen.
shot() { import -window root "/work/shots/$1.png" 2>/dev/null; }

# windows: the titles of the visible windows.
windows() { xdotool search --onlyvisible --name "" getwindowname %@ 2>/dev/null | sort -u; }

gui_finish() {
  kill "${PRISM_PID:-0}" 2>/dev/null
  chown -R "${HOST_UID:-0}:${HOST_GID:-0}" /work
}

# copy_text <window> <file>: the text of a message box. Prism's boxes are
# selectable (CustomMessageBox): click into the text, select all, copy, and
# read the clipboard.
copy_text() {
  eval "$(xdotool getwindowgeometry --shell "$1")"
  xdotool mousemove --sync $((X + 100)) $((Y + 18)) click 1
  sleep 0.3
  xdotool key ctrl+a
  sleep 0.3
  xdotool key ctrl+c
  sleep 0.5
  xclip -o -selection clipboard > "$2" 2>/dev/null
}

# click_in <window> <dx> <dy>: left click relative to a window's top left corner.
click_in() {
  eval "$(xdotool getwindowgeometry --shell "$1")"
  click $((X + $2)) $((Y + $3))
}
