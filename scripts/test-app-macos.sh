#!/usr/bin/env bash
# Runs the app for hand and tool driven tests, apart from an installed Thoptera.
#
#   scripts/test-app-macos.sh start DIR [app arguments]   DIR is new, empty, or was used before
#   scripts/test-app-macos.sh pid DIR                     fails unless exactly this app runs
#   scripts/test-app-macos.sh stop DIR
#
# The test app has its own bundle identifier, name and executable, so no tool can mistake it
# for the installed app. Its profile and the key for its passwords are in DIR and are named in
# the bundle itself: started from Finder, `open` or an automation tool, it still cannot open the
# real profile, and it never asks the keychain. Build first: cargo build -p thoptera-desktop
set -euo pipefail

BUNDLE_ID="uk.coim.thoptera.test"
NAME="Thoptera Test"
EXE="thoptera-test"
MARKER=".thoptera-test"
ROOT="$(cd "$(dirname "$0")/.." && pwd)"

fail() { echo "$*" >&2; exit 1; }
[[ $# -ge 2 ]] || fail "usage: $0 start|pid|stop DIR [app arguments]"
ACTION="$1" DIR="$2"
shift 2

# Any test app counts, whichever directory it belongs to.
running() { pgrep -x "${EXE}" || true; }
own_pid() {
  local pids
  pids="$(running)"
  [[ "${pids}" =~ ^[0-9]+$ ]] || fail "Expected one running test app, found: ${pids:-none}"
  [[ "$(ps -o comm= -p "${pids}")" == "${APP}/Contents/MacOS/${EXE}" ]] || fail "Process ${pids} belongs to another directory"
  lsof -a -p "${pids}" -Fn 2>/dev/null | grep -Fqx "n${DIR}/profile/dbx.db" || fail "Process ${pids} did not open the test profile"
  echo "${pids}"
}

if [[ "${ACTION}" == start ]]; then
  if [[ -d "${DIR}" && ! -e "${DIR}/${MARKER}" && -n "$(ls -A "${DIR}")" ]]; then
    fail "${DIR} is not empty and is not a test directory"
  fi
  mkdir -p "${DIR}/profile"
  touch "${DIR}/${MARKER}"
fi
DIR="$(cd "${DIR}" && pwd -P)"
[[ -e "${DIR}/${MARKER}" ]] || fail "${DIR} is not a test directory"
APP="${DIR}/${NAME}.app"

case "${ACTION}" in
  pid) own_pid ;;
  stop) kill "$(own_pid)" ;;
  start)
    [[ -z "$(running)" ]] || fail "A test app is already running: $(running)"
    TARGET="$(cd "${ROOT}" && cargo metadata --no-deps --format-version 1 | python3 -c 'import json, sys; print(json.load(sys.stdin)["target_directory"])')"
    [[ -s "${DIR}/key" ]] || (umask 077 && openssl rand -base64 32 | tr -d '=\n' > "${DIR}/key")
    rm -rf "${APP}"
    mkdir -p "${APP}/Contents/MacOS" "${APP}/Contents/Resources"
    cp -c "${THOPTERA_BIN:-${TARGET}/debug/thoptera}" "${APP}/Contents/MacOS/${EXE}"
    cp "${ROOT}/apps/native-desktop/app-icon/thoptera.icns" "${APP}/Contents/Resources/AppIcon.icns"
    PLIST="${APP}/Contents/Info.plist"
    plutil -create xml1 "${PLIST}"
    set_key() { plutil -insert "$1" "-$2" "$3" "${PLIST}"; }
    set_key CFBundleIdentifier string "${BUNDLE_ID}"
    set_key CFBundleName string "${NAME}"
    set_key CFBundleDisplayName string "${NAME}"
    set_key CFBundleExecutable string "${EXE}"
    set_key CFBundleIconFile string AppIcon
    set_key CFBundlePackageType string APPL
    set_key CFBundleShortVersionString string 0
    set_key LSMinimumSystemVersion string 14.0
    set_key NSHighResolutionCapable bool YES
    set_key NSPrincipalClass string NSApplication
    set_key LSEnvironment json '{}'
    set_key LSEnvironment.THOPTERA_DATA_DIR string "${DIR}/profile"
    set_key LSEnvironment.DBX_SECRET_KEY_FILE string "${DIR}/key"
    codesign --force --sign - "${APP}" 2>/dev/null
    # In the background: the owner of the computer keeps the keyboard.
    open -n -g "${APP}" ${1:+--args "$@"}
    for _ in $(seq 40); do
      sleep 0.25
      if (own_pid) 2>/dev/null; then exit 0; fi
    done
    own_pid || { pkill -x "${EXE}"; exit 1; }
    ;;
  *) fail "unknown action ${ACTION}" ;;
esac
