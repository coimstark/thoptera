#!/usr/bin/env bash
# Starts the packaged app once, with an empty profile of its own, on a machine for tests.
#
#   scripts/start-package.sh DIRECTORY-WITH-THE-PACKAGE [SCREENSHOT.png [JOURNEY.json]]
#
# Passes when the app opened its profile and still runs after 20 seconds. That is a start,
# not a test of its functions. The screenshot shows what was drawn; a person looks at it.
# With JOURNEY.json the same program is then operated by native-journey.sh, on Linux and Windows.
set -euo pipefail

[[ -n "${CI:-}" ]] || { echo "For CI only: it would open a window on this computer" >&2; exit 2; }
DIST="$1" SHOT="${2:-}" JOURNEY="${3:-}"
HERE="$(cd "$(dirname "$0")" && pwd)"
ICONS="$(cd "$(dirname "$0")/../app-icon" && pwd)"
WORK="$(mktemp -d)"
LOG="${WORK}/log"
export THOPTERA_DATA_DIR="${WORK}/profile"

case "$(uname -s)" in
  Darwin)
    hdiutil attach -nobrowse -readonly -mountpoint "${WORK}/dmg" "${DIST}"/*.dmg > /dev/null
    codesign --verify --deep --strict "${WORK}/dmg/Thoptera.app"
    cmp "${ICONS}/thoptera.icns" "${WORK}/dmg/Thoptera.app/Contents/Resources/AppIcon.icns"
    "${WORK}/dmg/Thoptera.app/Contents/MacOS/thoptera" > "${LOG}" 2>&1 &
    ;;
  Linux)
    export DISPLAY=:99
    Xvfb :99 -screen 0 1440x900x24 > /dev/null 2>&1 &
    tar -xzf "${DIST}"/*.tar.gz -C "${WORK}"
    # Both packages hold the same program. The Debian package is installed already.
    cmp "${WORK}"/thoptera-*/bin/thoptera /usr/bin/thoptera
    ! ldd /usr/bin/thoptera | grep "not found"
    for size in 16 24 32 48 64 128 256 512; do
      cmp "${ICONS}/thoptera-${size}.png" "/usr/share/icons/hicolor/${size}x${size}/apps/uk.coim.thoptera.png"
    done
    cmp "${ICONS}/thoptera.svg" /usr/share/icons/hicolor/scalable/apps/uk.coim.thoptera.svg
    sleep 1
    PROGRAM=/usr/bin/thoptera
    thoptera > "${LOG}" 2>&1 &
    ;;
  *)
    THOPTERA_DATA_DIR="$(cygpath -w "${THOPTERA_DATA_DIR}")"
    # The runners have no `unzip`, and Git's own `tar` reads no zip files.
    "$(cygpath "${SYSTEMROOT}")/System32/tar.exe" -xf "$(cygpath -w "${DIST}"/*.zip)" -C "$(cygpath -w "${WORK}")"
    # Both packages hold the same program. The installed one is started.
    "${DIST}"/*-setup.exe //VERYSILENT //SUPPRESSMSGBOXES //CURRENTUSER
    INSTALLED="$(cygpath "${LOCALAPPDATA}")/Programs/Thoptera"
    cmp "${WORK}"/thoptera-*/thoptera.exe "${INSTALLED}/thoptera.exe"
    # Windows stores every image of the .ico unchanged in the program and in the installer.
    python - "${ICONS}/thoptera.ico" "${INSTALLED}/thoptera.exe" "${DIST}"/*-setup.exe <<'PYTHON'
import struct, sys
ico, *programs = (open(path, "rb").read() for path in sys.argv[1:])
for entry in range(struct.unpack_from("<H", ico, 4)[0]):
    length, offset = struct.unpack_from("<II", ico, 6 + 16 * entry + 8)
    for path, program in zip(sys.argv[2:], programs):
        assert ico[offset:offset + length] in program, f"{path} lacks image {entry} of the icon"
PYTHON
    PROGRAM="${INSTALLED}/thoptera.exe"
    "${PROGRAM}" > "${LOG}" 2>&1 &
    ;;
esac
APP=$!
sleep 20

case "$(uname -s)" in
  Darwin) [[ -z "${SHOT}" ]] || screencapture -x "${SHOT}" || true ;;
  Linux) [[ -z "${SHOT}" ]] || import -window root "${SHOT}" || true ;;
  *)
    [[ -z "${SHOT}" ]] || powershell -NoProfile -Command "Add-Type -AssemblyName System.Windows.Forms, System.Drawing
      \$b = [Windows.Forms.Screen]::PrimaryScreen.Bounds; \$i = New-Object Drawing.Bitmap \$b.Width, \$b.Height
      [Drawing.Graphics]::FromImage(\$i).CopyFromScreen(\$b.Location, [Drawing.Point]::Empty, \$b.Size); \$i.Save('${SHOT}')" || true
    ;;
esac

cat "${LOG}"
kill -0 "${APP}" 2>/dev/null || { echo "The app ended by itself" >&2; exit 1; }
[[ -s "${WORK}/profile/dbx.db" ]] || { echo "The app did not open its profile" >&2; exit 1; }
if [[ "$(uname -s)" == Linux ]]; then
  xdotool search --name '^Thoptera$' > /dev/null || { echo "The app has no window" >&2; exit 1; }
fi
kill "${APP}"
echo "Started"
if [[ -n "${JOURNEY}" ]]; then
  bash "${HERE}/native-journey.sh" "${PROGRAM:?No native journey on this system}" "${JOURNEY}"
fi
