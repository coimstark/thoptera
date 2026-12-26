#!/usr/bin/env bash
# Non-destructive Tibero verification. Needs Linux x86_64 with glibc, or a linux/amd64 container.
#   THOPTERA_TIBERO_ENV_FILE  dotenv file with TIBERO_HOST/PORT/DATABASE/USER/PASSWORD (read by the test only)
#   TIBERO_NATIVE_LIB_DIR     directory that holds the vendor libtbcli.so and its dependencies
set -euo pipefail
cd "$(dirname "$0")/.."

[[ "$(uname -s)-$(uname -m)" == "Linux-x86_64" ]] || { echo "Needs Linux x86_64 (the vendor client is an ELF x86_64 library)." >&2; exit 2; }
[[ -r "${THOPTERA_TIBERO_ENV_FILE:-}" ]] || { echo "Set THOPTERA_TIBERO_ENV_FILE to a readable file." >&2; exit 2; }
[[ -r "${TIBERO_NATIVE_LIB_DIR:-}/libtbcli.so" ]] || { echo "Set TIBERO_NATIVE_LIB_DIR to the directory with libtbcli.so." >&2; exit 2; }

exec cargo test --locked -p dbx-driver-tibero \
  --test native_tibero_read_only -- --include-ignored --nocapture --test-threads=1
