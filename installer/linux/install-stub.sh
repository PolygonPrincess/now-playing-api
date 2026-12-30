#!/bin/sh
set -eu

PLUGIN_NAME="obs-now-playing-api"
XDG_DATA="${XDG_DATA_HOME:-$HOME/.local/share}"
XDG_CONFIG="${XDG_CONFIG_HOME:-$HOME/.config}"

NATIVE_PLUGINS_DIR="${XDG_DATA}/obs-studio/plugins"
FLATPAK_PLUGINS_DIR="${HOME}/.var/app/com.obsproject.Studio/data/obs-studio/plugins"
NATIVE_CONFIG_PATH="${XDG_CONFIG}/obs-studio/plugin_config/${PLUGIN_NAME}/config.toml"
FLATPAK_CONFIG_PATH="${HOME}/.var/app/com.obsproject.Studio/config/obs-studio/plugin_config/${PLUGIN_NAME}/config.toml"

MODE=""
PORTABLE_DIR=""
UNINSTALL=0
ASSUME_YES=0

usage() {
  cat <<EOF
obs-now-playing-api Linux Installer (OBS Studio 33.0+)

Usage: $0 [OPTIONS]

Options:
  --native                Install to (or uninstall from) native user OBS plugins dir
                          (${NATIVE_PLUGINS_DIR})
  --flatpak               Install to (or uninstall from) Flatpak OBS plugins dir
                          (${FLATPAK_PLUGINS_DIR})
  --all                   Apply to both native and Flatpak OBS plugins dirs
  --portable <dir>        Apply to a custom/portable OBS plugins dir (<dir>/${PLUGIN_NAME})
  --uninstall             Remove the installed plugin (preserves config.toml)
  -y, --yes               Skip confirmation prompts
  -h, --help              Show this help message
EOF
}

while [ "$#" -gt 0 ]; do
  case "$1" in
    --native)
      MODE="native"
      shift
      ;;
    --flatpak)
      MODE="flatpak"
      shift
      ;;
    --all)
      MODE="all"
      shift
      ;;
    --portable)
      if [ "$#" -lt 2 ]; then
        echo "Error: --portable requires a directory argument." >&2
        exit 1
      fi
      MODE="portable"
      PORTABLE_DIR="$2"
      shift 2
      ;;
    --uninstall)
      UNINSTALL=1
      shift
      ;;
    -y|--yes)
      ASSUME_YES=1
      shift
      ;;
    -h|--help)
      usage
      exit 0
      ;;
    *)
      echo "Unknown option: $1" >&2
      usage >&2
      exit 1
      ;;
  esac
done

resolve_targets() {
  if [ "$MODE" = "native" ]; then
    printf '%s\n' "$NATIVE_PLUGINS_DIR"
    return
  fi
  if [ "$MODE" = "flatpak" ]; then
    printf '%s\n' "$FLATPAK_PLUGINS_DIR"
    return
  fi
  if [ "$MODE" = "all" ]; then
    printf '%s\n' "$NATIVE_PLUGINS_DIR"
    printf '%s\n' "$FLATPAK_PLUGINS_DIR"
    return
  fi
  if [ "$MODE" = "portable" ]; then
    printf '%s\n' "$PORTABLE_DIR"
    return
  fi

  # Auto-detect existing OBS installations.
  found_any=0
  if [ -d "${XDG_DATA}/obs-studio" ] || [ -d "${XDG_CONFIG}/obs-studio" ]; then
    printf '%s\n' "$NATIVE_PLUGINS_DIR"
    found_any=1
  fi
  if [ -d "${HOME}/.var/app/com.obsproject.Studio" ]; then
    printf '%s\n' "$FLATPAK_PLUGINS_DIR"
    found_any=1
  fi
  if [ "$found_any" -eq 0 ]; then
    printf '%s\n' "$NATIVE_PLUGINS_DIR"
  fi
}

confirm_action() {
  if [ "$ASSUME_YES" -eq 1 ]; then
    return 0
  fi
  if [ ! -t 0 ]; then
    return 0
  fi
  printf '%s [y/N]: ' "$1"
  read -r reply || reply=""
  case "$reply" in
    y|Y|yes|YES) return 0 ;;
    *)
      echo "Cancelled."
      exit 0
      ;;
  esac
}

TARGETS="$(resolve_targets)"

if [ "$UNINSTALL" -eq 1 ]; then
  echo "Uninstalling ${PLUGIN_NAME} from:"
  printf '%s\n' "$TARGETS" | while IFS= read -r dir; do
    [ -n "$dir" ] && echo "  - ${dir}/${PLUGIN_NAME}"
  done
  confirm_action "Proceed with uninstall?"

  printf '%s\n' "$TARGETS" | while IFS= read -r dir; do
    [ -z "$dir" ] && continue
    dest="${dir}/${PLUGIN_NAME}"
    if [ -e "$dest" ]; then
      rm -rf "$dest"
      echo "Removed: $dest"
    else
      echo "Not present: $dest"
    fi
  done

  echo "Note: user configuration is preserved:"
  echo "  - Native:  ${NATIVE_CONFIG_PATH}"
  echo "  - Flatpak: ${FLATPAK_CONFIG_PATH}"
  exit 0
fi

ARCHIVE_LINE="$(awk '/^__ARCHIVE_BELOW__$/ {print NR + 1; exit 0;}' "$0")"
if [ -z "$ARCHIVE_LINE" ]; then
  echo "Error: embedded archive payload not found." >&2
  exit 1
fi

echo "Installing ${PLUGIN_NAME} (OBS Studio 33.0+) to:"
printf '%s\n' "$TARGETS" | while IFS= read -r dir; do
  [ -n "$dir" ] && echo "  - ${dir}/${PLUGIN_NAME}"
done
confirm_action "Proceed with installation?"

printf '%s\n' "$TARGETS" | while IFS= read -r dir; do
  [ -z "$dir" ] && continue
  mkdir -p "$dir"

  staging="${dir}/.${PLUGIN_NAME}.tmp.$$"
  backup="${dir}/.${PLUGIN_NAME}.bak.$$"
  dest="${dir}/${PLUGIN_NAME}"

  rm -rf "$staging" "$backup"
  mkdir -p "$staging"

  if ! tail -n +"$ARCHIVE_LINE" "$0" | tar -xzf - -C "$staging"; then
    rm -rf "$staging"
    echo "Error: failed to extract payload into $staging" >&2
    exit 1
  fi

  if [ ! -d "${staging}/${PLUGIN_NAME}" ]; then
    rm -rf "$staging"
    echo "Error: invalid archive layout (missing ${PLUGIN_NAME}/)" >&2
    exit 1
  fi

  if [ -e "$dest" ]; then
    mv "$dest" "$backup"
  fi

  if mv "${staging}/${PLUGIN_NAME}" "$dest"; then
    rm -rf "$backup" "$staging"
    echo "Installed: $dest"
  else
    if [ -e "$backup" ]; then
      mv "$backup" "$dest"
    fi
    rm -rf "$staging"
    echo "Error: failed to install to $dest" >&2
    exit 1
  fi
done

echo "Done. Restart OBS Studio (if running) and open Tools -> Now Playing API Settings."
exit 0
__ARCHIVE_BELOW__
