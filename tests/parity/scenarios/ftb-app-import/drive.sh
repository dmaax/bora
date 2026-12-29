# Add Instance -> FTB App Import (FTBAppInstancesPath = /work/input/ftb), pick a
# pack, OK; once per pack. Coordinates are relative to the New Instance dialog
# (rows sorted by game version, then as listed: Fabric first, then Neo).
prism_start
wait_window "^Prism Launcher" >/dev/null; sleep 3
import_row() {  # <row dy> <instance name>
  click 68 19                          # Add Instance
  d=$(wait_window "New Instance") || return 1
  click_in "$d" 91 321                 # FTB App Import
  sleep 2
  click_in "$d" 295 "$1"               # the pack
  sleep 1
  shot "$2"
  click_in "$d" 507 433                # OK
  wait_file "/work/data/instances/$2/mmc-pack.json" 20
  sleep 1
}
import_row 240 "FTB Synthetic Fabric"
import_row 298 "FTB Synthetic Neo"
shot done
prism_stop
