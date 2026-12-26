#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
APP_ID="uk.coim.thoptera"
BIN_NAME="thoptera"
DIST_DIR="${ROOT_DIR}/dist"

SKIP_BUILD=0
TARGET_TRIPLE=""

while [[ $# -gt 0 ]]; do
  case "$1" in
    --skip-build)
      SKIP_BUILD=1
      shift
      ;;
    --target)
      TARGET_TRIPLE="${2:-}"
      shift 2
      ;;
    *)
      echo "Unknown option: $1" >&2
      exit 2
      ;;
  esac
done

ARCH="$(uname -m)"
if [[ -n "${TARGET_TRIPLE}" ]]; then
  ARCH="${TARGET_TRIPLE%%-*}"
fi

METADATA="$(cd "${ROOT_DIR}" && cargo metadata --format-version 1 --no-deps --offline)"
TARGET_DIR="$(python3 -c "import json,sys; print(json.load(sys.stdin)['target_directory'])" <<<"${METADATA}")"
VERSION="$(python3 -c "import json,sys; print(next(p['version'] for p in json.load(sys.stdin)['packages'] if p['name'] == 'thoptera-desktop'))" <<<"${METADATA}")"
if [[ -n "${TARGET_TRIPLE}" ]]; then
  BIN_SRC="${TARGET_DIR}/${TARGET_TRIPLE}/release/${BIN_NAME}"
else
  BIN_SRC="${TARGET_DIR}/release/${BIN_NAME}"
fi

BUILD_ARGS=(build --release -p thoptera-desktop --locked)
if [[ -n "${TARGET_TRIPLE}" ]]; then
  BUILD_ARGS+=(--target "${TARGET_TRIPLE}")
fi

# Cargo decides what is out of date; an existing binary may be from older sources.
if [[ "${SKIP_BUILD}" -eq 0 ]]; then
  echo "Building ${BIN_NAME} (${BUILD_ARGS[*]})..."
  (cd "${ROOT_DIR}" && cargo "${BUILD_ARGS[@]}")
fi

if [[ ! -x "${BIN_SRC}" ]]; then
  echo "Release binary not found at ${BIN_SRC}" >&2
  exit 1
fi

STAGE_NAME="thoptera-${VERSION}-linux-${ARCH}"
STAGE_DIR="$(mktemp -d)/${STAGE_NAME}"
mkdir -p "${STAGE_DIR}/bin" "${STAGE_DIR}/share/applications" "${STAGE_DIR}/share/icons/hicolor/scalable/apps" "${STAGE_DIR}/notices" "${DIST_DIR}"

cp "${BIN_SRC}" "${STAGE_DIR}/bin/${BIN_NAME}"
strip "${STAGE_DIR}/bin/${BIN_NAME}" || true
chmod +x "${STAGE_DIR}/bin/${BIN_NAME}"

cat > "${STAGE_DIR}/share/applications/${APP_ID}.desktop" <<'DESKTOP'
[Desktop Entry]
Type=Application
Name=Thoptera
Comment=Native cross-platform database management workspace powered by DBX
Exec=thoptera
Icon=uk.coim.thoptera
Terminal=false
Categories=Development;Database;
Keywords=SQL;Database;Tibero;PostgreSQL;MySQL;
StartupWMClass=uk.coim.thoptera
DESKTOP

cp "${ROOT_DIR}/apps/native-desktop/app-icon/thoptera.svg" "${STAGE_DIR}/share/icons/hicolor/scalable/apps/${APP_ID}.svg"
for size in 256 512; do
  mkdir -p "${STAGE_DIR}/share/icons/hicolor/${size}x${size}/apps"
  cp "${ROOT_DIR}/apps/native-desktop/app-icon/thoptera-${size}.png" "${STAGE_DIR}/share/icons/hicolor/${size}x${size}/apps/${APP_ID}.png"
done
# Apache-2.0 requires both files to accompany the binary.
cp "${ROOT_DIR}/LICENSE" "${ROOT_DIR}/NOTICE" "${STAGE_DIR}/notices/"
cp "${ROOT_DIR}/apps/native-desktop/assets/icons/fluent/LICENSE" "${STAGE_DIR}/notices/LICENSE-fluent-icons"
python3 "${ROOT_DIR}/scripts/third-party-licenses.py" --target "${TARGET_TRIPLE:-$(rustc -vV | sed -n 's/^host: //p')}" \
  "${STAGE_DIR}/notices/THIRD-PARTY-LICENSES.txt"

ARCHIVE_PATH="${DIST_DIR}/${STAGE_NAME}.tar.gz"
tar -C "$(dirname "${STAGE_DIR}")" -czf "${ARCHIVE_PATH}" "${STAGE_NAME}"

# The same files as a Debian package, whose dependencies the system installs.
if command -v dpkg-deb >/dev/null 2>&1; then
  DEB_ARCH="$(case "${ARCH}" in x86_64) echo amd64 ;; aarch64) echo arm64 ;; *) echo "${ARCH}" ;; esac)"
  DEB_DIR="$(mktemp -d)"
  mkdir -p "${DEB_DIR}/DEBIAN" "${DEB_DIR}/usr/share/doc"
  cp -R "${STAGE_DIR}/bin" "${DEB_DIR}/usr/"
  cp -R "${STAGE_DIR}/share/." "${DEB_DIR}/usr/share/"
  cp -R "${STAGE_DIR}/notices" "${DEB_DIR}/usr/share/doc/${BIN_NAME}"
  cp "${ROOT_DIR}/LICENSE" "${DEB_DIR}/usr/share/doc/${BIN_NAME}/copyright"
  cat > "${DEB_DIR}/DEBIAN/control" <<CONTROL
Package: ${BIN_NAME}
Version: ${VERSION}
Architecture: ${DEB_ARCH}
Maintainer: COIM <https://github.com/coimstark/thoptera/issues>
Homepage: https://github.com/coimstark/thoptera
Section: database
Priority: optional
Installed-Size: $(du -sk "${DEB_DIR}/usr" | cut -f1)
Depends: libc6 (>= 2.35), libstdc++6, libdbus-1-3, libfontconfig1, libvulkan1, libwayland-client0, libxcb-shape0, libxcb-xfixes0, libxkbcommon0, libxkbcommon-x11-0
Recommends: mesa-vulkan-drivers, ca-certificates
Description: Native database manager
 Browses, queries and edits databases, on the engine of DBX.
CONTROL
  chmod 755 "${DEB_DIR}"
  dpkg-deb --root-owner-group --build "${DEB_DIR}" "${DIST_DIR}/${BIN_NAME}_${VERSION}_${DEB_ARCH}.deb"
fi

# Optional AppImage packaging when appimagetool is available on runner.
if command -v appimagetool >/dev/null 2>&1; then
  APPDIR="$(mktemp -d)/Thoptera.AppDir"
  mkdir -p "${APPDIR}/usr/bin"
  cp "${STAGE_DIR}/bin/${BIN_NAME}" "${APPDIR}/usr/bin/${BIN_NAME}"
  cp "${STAGE_DIR}/share/applications/uk.coim.thoptera.desktop" "${APPDIR}/uk.coim.thoptera.desktop"
  cp "${STAGE_DIR}/share/icons/hicolor/scalable/apps/${APP_ID}.svg" "${APPDIR}/${APP_ID}.svg"
  cp -R "${STAGE_DIR}/notices" "${APPDIR}/notices"
  cat > "${APPDIR}/AppRun" <<'APPRUN'
#!/usr/bin/env bash
HERE="$(dirname "$(readlink -f "$0")")"
exec "${HERE}/usr/bin/thoptera" "$@"
APPRUN
  chmod +x "${APPDIR}/AppRun"
  APPIMAGE_PATH="${DIST_DIR}/Thoptera-${VERSION}-${ARCH}.AppImage"
  appimagetool "${APPDIR}" "${APPIMAGE_PATH}"
fi

echo "Packaged Linux archive: ${ARCHIVE_PATH}"
ls -lh "${ARCHIVE_PATH}"
