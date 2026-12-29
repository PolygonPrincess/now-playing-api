# obs-now-playing-api

A cross-platform, player-agnostic native Rust plugin for **OBS Studio 33.0+** that automatically starts an embedded local HTTP API when OBS launches and shuts down cleanly when OBS exits.

No Python scripts, no `/proc` polling, no shell wrappers, and no hardcoded media players.

## Features

- **Native OBS Studio lifecycle & Settings UI**: Starts automatically in `obs_module_load`, exposes **Tools → Now Playing API Settings** inside OBS Studio, and stops cleanly in `obs_module_unload`.
- **Cross-platform & player-agnostic**:
  - **Linux**: MPRIS2 over D-Bus (`org.mpris.MediaPlayer2.*`) — works with Spotify, Strawberry, VLC, Cider, Firefox/Chromium, mpv, etc.
  - **Windows**: Windows System Media Transport Controls (SMTC) — works with Spotify, Apple Music, browsers, Foobar2000, VLC, etc., including in-memory album art thumbnails.
  - **macOS**: JXA / `osascript` integration for Music.app and Spotify.
- **Zero-config by default**: Works out of the box on `http://127.0.0.1:8080`.
- **Cached album art proxy**: Serves local `file://` artwork and in-memory SMTC thumbnails via `/album-art/{hash}` with CORS headers enabled.
- **Ready-to-use overlay**: Includes [`examples/overlay.html`](examples/overlay.html) for instant testing in an OBS Browser Source.

---

## Installation

**Minimum requirement:** **OBS Studio 33.0+**

Download the release archive for your OS and extract it into your OBS Studio plugins directory:

### Linux (`obs-now-playing-api-linux-x86_64.tar.gz`)

The archive uses the flat OBS 33.0+ plugin layout:

```text
obs-now-playing-api/
├── obs-now-playing-api.so
└── data/
    └── locale/
        └── en-US.ini
```

- **User-local install (no `sudo` required):**
  - Native (all distros): `~/.local/share/obs-studio/plugins/` (or `$XDG_DATA_HOME/obs-studio/plugins/`)
  - Flatpak: `~/.var/app/com.obsproject.Studio/data/obs-studio/plugins/`
- **Optional system-wide install:**
  - Binary: `${LIBDIR}/obs-modules/plugins/obs-now-playing-api.so`
    - Arch / CachyOS: `/usr/lib/obs-modules/plugins/obs-now-playing-api.so`
    - Debian / Ubuntu: `/usr/lib/x86_64-linux-gnu/obs-modules/plugins/obs-now-playing-api.so`
  - Data: `/usr/share/obs/obs-modules/plugins/obs-now-playing-api/*`

### Windows (`obs-now-playing-api-windows-x64.zip`)

The archive uses the flat OBS 33.0+ plugin layout:

```text
obs-now-playing-api/
├── obs-now-playing-api.dll
└── data/
    └── locale/
        └── en-US.ini
```

- **Standard install:**
  - Module: `C:\ProgramData\obs-studio\plugins\obs-now-playing-api\obs-now-playing-api.dll`
  - Data: `C:\ProgramData\obs-studio\plugins\obs-now-playing-api\data\*`
- **Portable mode:**
  - Module: `<portable-root>\plugins\obs-now-playing-api\obs-now-playing-api.dll`
  - Data: `<portable-root>\plugins\obs-now-playing-api\data\*`

### macOS (`obs-now-playing-api-macos-universal.tar.gz`)

Extract `obs-now-playing-api.plugin` to:

- `~/Library/Application Support/obs-studio/plugins/obs-now-playing-api.plugin`

Bundle layout:

```text
obs-now-playing-api.plugin/
└── Contents/
    ├── Info.plist
    ├── MacOS/
    │   └── obs-now-playing-api
    └── Resources/
        └── locale/
            └── en-US.ini
```

Because release builds are ad-hoc signed, macOS may quarantine the `.plugin` bundle on first download. Clear the quarantine attribute after extracting:

```bash
xattr -cr ~/Library/Application\ Support/obs-studio/plugins/obs-now-playing-api.plugin
```

---

## Configuration

The plugin works out of the box with zero configuration.

### In-OBS Settings UI (`Tools → Now Playing API Settings`)

Open **Tools → Now Playing API Settings** in OBS Studio to view the overlay URL, inspect detected media players (with a **Refresh players** button), and edit settings directly. Changes are saved to `config.toml`:

- **Hot-reloaded immediately:** `interval`, `ignore_browsers`, `prefer_dedicated_players`, `ignored_players`
- **Requires OBS restart:** `host`, `port`

### Manual `config.toml`

Settings are persisted at:

- **Linux (Native)**: `~/.config/obs-studio/plugin_config/obs-now-playing-api/config.toml`
- **Linux (Flatpak)**: `~/.var/app/com.obsproject.Studio/config/obs-studio/plugin_config/obs-now-playing-api/config.toml`
- **Windows**: `%APPDATA%\obs-studio\plugin_config\obs-now-playing-api\config.toml` (Portable Mode stores `config.toml` inside the portable OBS config directory automatically)
- **macOS**: `~/Library/Application Support/obs-studio/plugin_config/obs-now-playing-api/config.toml`

```toml
host = "127.0.0.1"
port = 8080
interval = 1.0 # Poll interval in seconds (0.1..=60.0)
ignored_players = [] # Case-insensitive substrings (e.g., ["vlc", "mpv"])
ignore_browsers = false # Ignore all web browsers without listing each one (keeps Electron apps like Spotify/Cider)
prefer_dedicated_players = true # Prioritize dedicated players over browsers when both are playing
```

- **`prefer_dedicated_players` (`true` by default):** Dedicated media players (e.g., Strawberry, Sidra, Spotify Desktop, Cider, VLC) take priority over web browsers when both are playing. If no dedicated player is actively playing (e.g., only a YouTube Music browser tab is playing), the browser still populates the overlay.
- **`ignore_browsers` (`false` by default):** Ignores web browsers automatically while preserving Electron-based desktop music players whose D-Bus bus name contains `chromium`.

---

## HTTP API

### `GET /api/now-playing`

Returns `200 OK` with `Content-Type: application/json`, `Access-Control-Allow-Origin: *`, and `Cache-Control: no-store`.

```json
{
  "artist": "No music playing",
  "title": "",
  "album": "",
  "status": "Stopped",
  "position": 0.0,
  "length": 0.0,
  "progress": 0.0,
  "artUrl": "",
  "updateInterval": 1000,
  "timestamp": 0,
  "player": ""
}
```

- `position` and `length` are in seconds.
- `progress` is clamped to `0.0..=100.0`.
- `status` is `"Playing"`, `"Paused"`, or `"Stopped"`.

### `GET /album-art/{hash}`

Serves cached album artwork (`image/png`, `image/jpeg`, `image/webp`, or `image/gif`) with `Cache-Control: public, max-age=3600` and `Access-Control-Allow-Origin: *`. Returns `404` JSON `{"error": "Album art not found"}` if not in cache.

### `GET /overlay` (alias `GET /`) & `GET /play.svg`

Serves the built-in example overlay HTML (`text/html; charset=utf-8`) and its fallback play icon (`image/svg+xml`) directly from the plugin so no separate files are required.

---

## Using the Example Overlay

1. In OBS Studio, add a **Browser** source.
2. Leave **Local file** unchecked and set **URL** to `http://127.0.0.1:8080/overlay` (adjust host/port if customized in `config.toml`).
3. Set **Width** to `420` and **Height** to `136`.

---

## Custom Overlays

To customize the built-in overlay, copy [`examples/overlay.html`](examples/overlay.html) (and [`examples/play.svg`](examples/play.svg) if keeping the fallback play icon) to a local folder and edit the HTML/CSS/JS as needed. If you changed `host` or `port` in `config.toml`, update the fallback `http://127.0.0.1:8080` URL in your local copy.

Load your custom HTML file into an OBS **Browser** source depending on your OS:

- **Windows**: Check **Local file** and browse to your `overlay.html`, or leave **Local file** unchecked and set **URL** to `file:///C:/path/to/overlay.html`.
- **macOS**: Check **Local file** and browse to your `overlay.html`, or leave **Local file** unchecked and set **URL** to `file:///Users/yourname/path/to/overlay.html`.
- **Linux**: Leave **Local file** unchecked and set **URL** to `file:///home/yourname/path/to/overlay.html`. (OBS's Linux `Local file` loader uses `http://absolute/`, which can block fetches to `127.0.0.1`.)

---

## Building from Source

### Prerequisites

- OBS Studio 33.0+
- Rust toolchain (stable)
- On Linux: `libdbus-1-dev` and `pkg-config` (optional: `libobs` headers/pkg-config, or set `LIBOBS_API_VER=33.0.0`)

### Build & Test

```bash
cargo test
cargo build --release
```

To target a specific OBS ABI version (defaults to `pkg-config libobs` on Linux or `33.0.0` fallback):

```bash
LIBOBS_API_VER=33.0.0 cargo build --release
```

---

## Troubleshooting

- **Overlay cannot connect / port conflict / D-Bus issues**: Check **Help → Log Files** in OBS Studio and the status line at the top of **Tools → Now Playing API Settings** for HTTP bind errors (such as port `8080` already in use) or D-Bus/permission warnings.
- **macOS Music / Spotify not detected**: Grant OBS Studio **Automation** permission for **Music** and/or **Spotify** in **System Settings → Privacy & Security → Automation** when prompted.

---

## License

Licensed under the **GNU General Public License v3.0 or later** ([`LICENSE`](LICENSE)).

## Credits

- Inspired by [octaviospain/now-playing-server](https://github.com/octaviospain/now-playing-server).
- Built with [axum](https://github.com/tokio-rs/axum), [tokio](https://github.com/tokio-rs/tokio), [mpris-rs](https://github.com/Mange/mpris-rs), and [windows-rs](https://github.com/microsoft/windows-rs).
