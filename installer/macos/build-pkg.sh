#!/usr/bin/env bash
set -euo pipefail

if [ "$#" -ne 3 ]; then
  echo "Usage: $0 <path-to-obs-now-playing-api.plugin> <version> <output.pkg>" >&2
  exit 1
fi

PLUGIN_BUNDLE="$1"
VERSION="$2"
OUTPUT_PKG="$3"

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/../.." && pwd)"

if [ ! -d "$PLUGIN_BUNDLE" ]; then
  echo "Error: plugin bundle not found: $PLUGIN_BUNDLE" >&2
  exit 1
fi

WORK_DIR="$(mktemp -d)"
trap 'rm -rf "$WORK_DIR"' EXIT

PKG_ROOT="$WORK_DIR/pkg_root"
RESOURCES_DIR="$WORK_DIR/resources"
mkdir -p "$PKG_ROOT" "$RESOURCES_DIR" "$(dirname "$OUTPUT_PKG")"

cp -R "$PLUGIN_BUNDLE" "$PKG_ROOT/obs-now-playing-api.plugin"
cp "$REPO_ROOT/LICENSE" "$RESOURCES_DIR/LICENSE"

sed "s/__VERSION__/${VERSION}/g" "$SCRIPT_DIR/distribution.xml" > "$WORK_DIR/distribution.xml"

pkgbuild \
  --root "$PKG_ROOT" \
  --identifier "com.polygonprincess.obs-now-playing-api.pkg" \
  --version "$VERSION" \
  --install-location "/Library/Application Support/obs-studio/plugins" \
  "$WORK_DIR/obs-now-playing-api-component.pkg"

productbuild \
  --distribution "$WORK_DIR/distribution.xml" \
  --resources "$RESOURCES_DIR" \
  --package-path "$WORK_DIR" \
  "$OUTPUT_PKG"

echo "Built macOS installer: $OUTPUT_PKG"
