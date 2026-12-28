#!/usr/bin/env bash
set -Eeuo pipefail
trap 'echo "$0: line ${LINENO} failed with status $?: ${BASH_COMMAND}" >&2' ERR

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
APP_NAME="Thoptera"
BIN_NAME="thoptera"
DIST_DIR="${ROOT_DIR}/dist"
APP_DIR="${DIST_DIR}/${APP_NAME}.app"
TARGET_TRIPLE=""
SKIP_BUILD=0
DMG=0

while [[ $# -gt 0 ]]; do
  case "$1" in
    --target)
      TARGET_TRIPLE="${2:?--target needs a value}"
      shift 2
      ;;
    --dmg)
      DMG=1
      shift
      ;;
    --skip-build)
      SKIP_BUILD=1
      shift
      ;;
    *)
      echo "Unknown option: $1" >&2
      exit 2
      ;;
  esac
done

METADATA="$(cd "${ROOT_DIR}" && cargo metadata --format-version 1 --no-deps --offline)"
TARGET_DIR="$(python3 -c "import json,sys; print(json.load(sys.stdin)['target_directory'])" <<<"${METADATA}")"
VERSION="$(python3 -c "import json,sys; print(next(p['version'] for p in json.load(sys.stdin)['packages'] if p['name'] == 'thoptera-desktop'))" <<<"${METADATA}")"
BUILD_ARGS=(build --release -p thoptera-desktop --locked)
if [[ -n "${TARGET_TRIPLE}" ]]; then
  BUILD_ARGS+=(--target "${TARGET_TRIPLE}")
fi
BIN_SRC="${TARGET_DIR}/${TARGET_TRIPLE:+${TARGET_TRIPLE}/}release/${BIN_NAME}"

# Cargo decides what is out of date; an existing binary may be from older sources.
if [[ "${SKIP_BUILD}" -eq 0 ]]; then
  (cd "${ROOT_DIR}" && cargo "${BUILD_ARGS[@]}")
fi
if [[ ! -x "${BIN_SRC}" ]]; then
  echo "Release binary not found at ${BIN_SRC}" >&2
  exit 1
fi

rm -rf "${APP_DIR}"
mkdir -p "${APP_DIR}/Contents/MacOS" "${APP_DIR}/Contents/Resources"

cp "${BIN_SRC}" "${APP_DIR}/Contents/MacOS/${BIN_NAME}"
strip "${APP_DIR}/Contents/MacOS/${BIN_NAME}" || true
chmod +x "${APP_DIR}/Contents/MacOS/${BIN_NAME}"

cat > "${APP_DIR}/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleDevelopmentRegion</key>
  <string>en</string>
  <key>CFBundleExecutable</key>
  <string>thoptera</string>
  <key>CFBundleIconFile</key>
  <string>AppIcon</string>
  <key>CFBundleIdentifier</key>
  <string>uk.coim.thoptera</string>
  <key>CFBundleInfoDictionaryVersion</key>
  <string>6.0</string>
  <key>CFBundleName</key>
  <string>Thoptera</string>
  <key>CFBundleDisplayName</key>
  <string>Thoptera</string>
  <key>CFBundlePackageType</key>
  <string>APPL</string>
  <key>CFBundleShortVersionString</key>
  <string>${VERSION}</string>
  <key>CFBundleVersion</key>
  <string>${VERSION}</string>
  <key>LSApplicationCategoryType</key>
  <string>public.app-category.developer-tools</string>
  <key>NSHumanReadableCopyright</key>
  <string>COIM. Built on DBX, Apache-2.0.</string>
  <key>LSMinimumSystemVersion</key>
  <string>14.0</string>
  <key>NSHighResolutionCapable</key>
  <true/>
  <key>NSPrincipalClass</key>
  <string>NSApplication</string>
</dict>
</plist>
PLIST

cp "${ROOT_DIR}/app-icon/thoptera.icns" "${APP_DIR}/Contents/Resources/AppIcon.icns"
# Apache-2.0 requires both files to accompany the binary.
cp "${ROOT_DIR}/LICENSE" "${ROOT_DIR}/NOTICE" "${APP_DIR}/Contents/Resources/"
cp "${ROOT_DIR}/assets/icons/fluent/LICENSE" "${APP_DIR}/Contents/Resources/LICENSE-fluent-icons"
python3 "${ROOT_DIR}/scripts/third-party-licenses.py" --target "${TARGET_TRIPLE:-$(rustc -vV | sed -n 's/^host: //p')}" \
  "${APP_DIR}/Contents/Resources/THIRD-PARTY-LICENSES.txt"

codesign --force --deep --sign - "${APP_DIR}"
codesign --verify --deep --strict "${APP_DIR}"

if [[ "${DMG}" -eq 1 ]]; then
  ARCH="$(lipo -archs "${APP_DIR}/Contents/MacOS/${BIN_NAME}")"
  STAGE="$(mktemp -d)"
  ditto "${APP_DIR}" "${STAGE}/${APP_NAME}.app"
  ln -s /Applications "${STAGE}/Applications"
  # Not -quiet: that also hides why hdiutil failed.
  if ! hdiutil create -ov -format UDZO -volname "${APP_NAME}" -srcfolder "${STAGE}" \
    "${DIST_DIR}/thoptera-${VERSION}-macos-${ARCH}.dmg"; then
    echo "hdiutil could not create the image. Its message is above; free space and attached images:" >&2
    df -h "${DIST_DIR}" "${STAGE}" >&2
    hdiutil info >&2
    exit 1
  fi
  rm -rf "${STAGE}"
fi

echo "Packaged ${APP_DIR} ($(du -sh "${APP_DIR}" | awk '{print $1}'))"
