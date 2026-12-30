# fill <template>: the template with its @NAME@ placeholders replaced by the
# values of bora.conf and $version (sourced by release.sh and macos/make-app.sh;
# Prism's CMake does this with configure_file).
fill() {
  local major minor patch day
  IFS=. read -r major minor patch <<<"${version%%[-+]*}"
  day="$(date -u -d "@${SOURCE_DATE_EPOCH:-$(date +%s)}" +%Y-%m-%d 2>/dev/null || date -u -r "${SOURCE_DATE_EPOCH:-$(date +%s)}" +%Y-%m-%d)"
  local args=() pair key value
  for pair in "APP_ID=$APP_ID" "DEVELOPER_ID=$DEVELOPER_ID" "COMMON_NAME=$COMMON_NAME" "DISPLAY_NAME=$DISPLAY_NAME" \
      "BINARY_NAME=$BINARY_NAME" "SCHEME=$SCHEME" "SUMMARY=$SUMMARY" "HOMEPAGE=$HOMEPAGE" "COPYRIGHT=$COPYRIGHT" \
      "AUTHORS=$AUTHORS" "VERSION=$version" "VERSION4=${major:-0}.${minor:-0}.${patch:-0}.0" \
      "VERSION_MAJOR=${major:-0}" "VERSION_MINOR=${minor:-0}" "DATE=$day"; do
    key="${pair%%=*}"
    value="${pair#*=}"
    value="${value//\\/\\\\}"; value="${value//|/\\|}"; value="${value//&/\\&}"
    args+=(-e "s|@$key@|$value|g")
  done
  sed "${args[@]}" "$1"
}
