# Imports each zip with `--import <file>` (NewInstanceDialog on the import page,
# name = file name) and presses OK. Successful imports leave instances/<name>;
# the failing one leaves an error box, whose title is recorded.
for zip in /work/input/*.zip; do
  name=$(basename "$zip" .zip)
  prism_start --import "$zip"
  w=$(wait_window "New Instance") || { shot "$name-nodialog"; prism_stop; continue; }
  sleep 2
  key "$w" Return
  if ! wait_file "/work/data/instances/$name/mmc-pack.json" 10; then
    sleep 1
    shot "$name-failed"
    e=$(wait_window "^Error" 5) && copy_text "$e" "/work/$name.error"
  fi
  prism_stop
done
