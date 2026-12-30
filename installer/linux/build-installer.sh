#!/usr/bin/env bash
set -euo pipefail

if [ "$#" -ne 3 ]; then
  echo "Usage: $0 <path-to-.so> <path-to-data-dir> <output-installer.sh>" >&2
  exit 1
fi

SO_PATH="$1"
DATA_DIR="$2"
OUTPUT_SH="$3"

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
STUB_PATH="$SCRIPT_DIR/install-stub.sh"

if [ ! -f "$SO_PATH" ]; then
  echo "Error: shared library not found: $SO_PATH" >&2
  exit 1
fi
if [ ! -d "$DATA_DIR" ]; then
  echo "Error: data directory not found: $DATA_DIR" >&2
  exit 1
fi
if [ ! -f "$STUB_PATH" ]; then
  echo "Error: install-stub.sh not found: $STUB_PATH" >&2
  exit 1
fi

WORK_DIR="$(mktemp -d)"
trap 'rm -rf "$WORK_DIR"' EXIT

STAGE_DIR="$WORK_DIR/stage/obs-now-playing-api"
mkdir -p "$STAGE_DIR/data" "$(dirname "$OUTPUT_SH")"

cp "$SO_PATH" "$STAGE_DIR/obs-now-playing-api.so"
chmod 755 "$STAGE_DIR/obs-now-playing-api.so"
cp -R "$DATA_DIR"/. "$STAGE_DIR/data/"

tar -C "$WORK_DIR/stage" -czf "$WORK_DIR/payload.tar.gz" obs-now-playing-api

cat "$STUB_PATH" "$WORK_DIR/payload.tar.gz" > "$OUTPUT_SH"
chmod 755 "$OUTPUT_SH"

echo "Built Linux self-extracting installer: $OUTPUT_SH"
