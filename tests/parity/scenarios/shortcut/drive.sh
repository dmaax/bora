# Instance toolbar -> Create Shortcut, twice (HOME=/work/home, no XDG variables:
# desktop = ~/Desktop, applications = ~/.local/share/applications).
#  1. Save To: Desktop, the default name (the instance's: "Shortcut: Test!").
#  2. Save To: Applications, name "Join Server", override the account
#     (MockPlayer) and join the server mc.example.org:25565.
# Dialog coordinates are relative to the dialog (Xvfb 1280x1024, DejaVu fonts).
prism_start
wait_window "^Prism Launcher" >/dev/null; sleep 3
click 55 100      # the instance
click 712 385     # Create Shortcut
d=$(wait_window "Create Instance Shortcut")
shot case1
click_in "$d" 427 346   # OK
i=$(wait_window "^Create Shortcut") && copy_text "$i" /work/case1.info && key "$i" Return

click 712 385
d=$(wait_window "Create Instance Shortcut")
click_in "$d" 357 33    # Save To
key "$d" Down Return
click_in "$d" 357 73    # Name
xdotool type --delay 50 "Join Server"
click_in "$d" 18 113    # Override the default account
click_in "$d" 18 195    # Select a target to join on launch
click_in "$d" 332 236   # Server Address
xdotool type --delay 50 "mc.example.org:25565"
sleep 0.5
shot case2
click_in "$d" 427 346   # OK
i=$(wait_window "^Create Shortcut") && copy_text "$i" /work/case2.info && key "$i" Return
sleep 1
shot done
prism_stop
