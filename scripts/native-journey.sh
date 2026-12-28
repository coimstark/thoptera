#!/usr/bin/env bash
# Starts PROGRAM with an empty profile and an invented SQLite file, and operates it from outside.
#
#   scripts/native-journey.sh PROGRAM REPORT.json
#
# Linux needs: xvfb openbox dbus at-spi2-core python3-venv mesa-vulkan-drivers
set -euo pipefail

[[ -n "${CI:-}" ]] || { echo "For CI only: it takes keyboard, mouse and clipboard" >&2; exit 2; }
SYSTEM="$(uname -s)"
[[ "${SYSTEM}" != Darwin ]] || { echo "A person has to allow this on macOS first" >&2; exit 2; }
if [[ "${SYSTEM}" == Linux && -z "${NATIVE_JOURNEY:-}" ]]; then
  NATIVE_JOURNEY=1 exec dbus-run-session -- bash "$0" "$@"
fi
PROGRAM="$1" REPORT="$2"
HERE="$(cd "$(dirname "$0")" && pwd)"
WORK="$(mktemp -d)"
export THOPTERA_DATA_DIR="${WORK}/profile"
native() { if [[ "${SYSTEM}" == Linux ]]; then echo "$1"; else cygpath -m "$1"; fi; }
STARTED=()
finish() { for one in "${STARTED[@]}"; do kill "${one}" 2> /dev/null || true; done; }
trap finish EXIT

if [[ "${SYSTEM}" == Linux ]]; then
  python3 -m venv "${WORK}/python"
  PYTHON="${WORK}/python/bin/python"
  export DISPLAY=:98
  Xvfb :98 -screen 0 1440x900x24 > /dev/null 2>&1 & STARTED+=($!)
  sleep 1
  openbox > /dev/null 2>&1 & STARTED+=($!)
  # Programs publish their tree only while somebody says that it is read.
  dbus-send --session --print-reply --dest=org.a11y.Bus /org/a11y/bus org.freedesktop.DBus.Properties.Set \
    string:org.a11y.Status string:IsEnabled variant:boolean:true > /dev/null
else
  THOPTERA_DATA_DIR="$(cygpath -w "${THOPTERA_DATA_DIR}")"
  python -m venv "${WORK}/python"
  PYTHON="${WORK}/python/Scripts/python.exe"
fi
"${PYTHON}" -m pip install --quiet --disable-pip-version-check --require-hashes --only-binary :all: \
  -r "$(native "${HERE}/native-journey-requirements.txt")"

SHOP="$(native "${WORK}/shop.db")"
"${PYTHON}" - "${SHOP}" <<'PYTHON'
import sqlite3, sys
with sqlite3.connect(sys.argv[1]) as shop:
    shop.executescript("create table products (id integer primary key, name text); insert into products values (1, 'Tent')")
PYTHON
"${PROGRAM}" --open-sqlite "${SHOP}" > "${WORK}/log" 2>&1 & APP=$!
STARTED+=("${APP}")
if [[ "${SYSTEM}" != Linux ]]; then
  # Git's Bash has process numbers of its own, and the one of Windows changes when the program takes over.
  for _ in {1..100}; do
    [[ "$(cat "/proc/${APP}/exename" 2> /dev/null)" == *thoptera* ]] && break
    sleep 0.1
  done
  APP="$(cat "/proc/${APP}/winpid")"
fi
"${PYTHON}" "$(native "${HERE}/native-journey.py")" "${APP}" "${SHOP}" "${REPORT}" || { tail -30 "${WORK}/log"; exit 1; }
