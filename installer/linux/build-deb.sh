#!/usr/bin/env bash
set -euo pipefail

if [ "$#" -ne 4 ]; then
  echo "Usage: $0 <path-to-.so> <path-to-data-dir> <version> <output.deb>" >&2
  exit 1
fi

SO_PATH="$1"
DATA_DIR="$2"
VERSION="$3"
OUTPUT_DEB="$4"

if [ ! -f "$SO_PATH" ]; then
  echo "Error: shared library not found: $SO_PATH" >&2
  exit 1
fi
if [ ! -d "$DATA_DIR" ]; then
  echo "Error: data directory not found: $DATA_DIR" >&2
  exit 1
fi

WORK_DIR="$(mktemp -d)"
trap 'rm -rf "$WORK_DIR"' EXIT

PKG_DIR="$WORK_DIR/pkg"
PLUGIN_LIB_DIR="$PKG_DIR/usr/lib/x86_64-linux-gnu/obs-modules/plugins"
PLUGIN_DATA_DIR="$PKG_DIR/usr/share/obs/obs-modules/plugins/now-playing-api"
mkdir -p "$PKG_DIR/DEBIAN" "$PLUGIN_LIB_DIR" "$PLUGIN_DATA_DIR" "$(dirname "$OUTPUT_DEB")"
chmod 755 "$PKG_DIR" "$PKG_DIR/DEBIAN"

cp "$SO_PATH" "$PLUGIN_LIB_DIR/now-playing-api.so"
cp -R "$DATA_DIR"/. "$PLUGIN_DATA_DIR/"
find "$PKG_DIR/usr" -type d -exec chmod 755 {} +
find "$PLUGIN_DATA_DIR" -type f -exec chmod 644 {} +
chmod 755 "$PLUGIN_LIB_DIR/now-playing-api.so"

cat > "$PKG_DIR/DEBIAN/control" <<EOF
Package: now-playing-api
Version: ${VERSION}
Architecture: amd64
Maintainer: PolygonPrincess <noreply@github.com>
Depends: libc6 (>= 2.34), libdbus-1-3
Conflicts: obs-now-playing-api
Replaces: obs-now-playing-api
Section: video
Priority: optional
Homepage: https://github.com/PolygonPrincess/now-playing-api
Description: Cross-platform Now Playing HTTP/SSE API plugin for OBS Studio 33.0+
 Native Rust plugin for OBS Studio 33.0+ that exposes current media track
 metadata, album art, playback history, and real-time Server-Sent Events (SSE)
 over an embedded local HTTP server with an in-OBS settings UI.
EOF

dpkg-deb --build --root-owner-group "$PKG_DIR" "$OUTPUT_DEB"
echo "Built Debian package: $OUTPUT_DEB"
