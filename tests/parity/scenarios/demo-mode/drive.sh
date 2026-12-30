# AUTH-11: an MSA account that does not own Minecraft (mock-args --no-ownership).
#  1. The setup wizard (its login page: no account owns the game): Escape.
#  2. "Play demo?" (LaunchController::askPlayDemo): Play Demo (Cancel is the default).
#  3. "Player name" (askOfflineName, "Player" prefilled): Return.
# Then Prism launches in demo mode; fakejava records the launch.
w=$(wait_window "Quick Setup" 60)
key "$w" Escape
d=$(wait_window "^Play demo" 60)
copy_text "$d" /work/play-demo.txt
shot play-demo
click_in "$d" 302 90    # Play Demo
n=$(wait_window "^Player name" 30)
shot player-name
key "$n" Return
