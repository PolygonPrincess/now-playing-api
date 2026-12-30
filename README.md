# obs-now-playing-api

A cross-platform, player-agnostic native Rust plugin for **OBS Studio 33.0+** that automatically starts an embedded local HTTP API when OBS launches and shuts down cleanly when OBS exits.

No Python scripts, no `/proc` polling, no shell wrappers, and no hardcoded media players.

## Features

- **Native OBS Studio lifecycle & Settings UI**: Starts automatically in `obs_module_load`, exposes **Tools → Now Playing API Settings** inside OBS Studio, and stops cleanly in `obs_module_unload`.
- **Cross-platform & player-agnostic**:
  - **Linux**: MPRIS2 over D-Bus (`org.mpris.MediaPlayer2.*`) — works with Spotify, Strawberry, VLC, Cider, Firefox/Chromium, mpv, etc.
  - **Windows**: Windows System Media Transport Controls (SMTC) — works with Spotify, Apple Music, browsers, Foobar2000, VLC, etc., including in-memory album art thumbnails.
  - **macOS**: JXA / `osascript` integration for Music.app and Spotify.
- **Zero-config by default**: Works out of the box on `http://127.0.0.1:8080`, with live host/port rebinding from the OBS settings dialog (no restart required).
- **Real-time SSE + REST API**: Pushes instant track updates over `GET /api/events` (Server-Sent Events) alongside `GET /api/now-playing`, `GET /api/players`, and `GET /api/history`.
- **Cached album art proxy**: Serves local `file://` artwork and in-memory SMTC thumbnails via `/album-art/{hash}` with CORS headers enabled.
- **URL-customizable overlay**: Includes [`examples/overlay.html`](examples/overlay.html) served at `/overlay` with query-parameter theming (`theme`, `accent`, `hide`, `pauseHide`, `marquee`) and SSE-first updates.

---

## Installation

**Minimum requirement:** **OBS Studio 33.0+**

### Recommended Installers

- **Windows (`obs-now-playing-api-windows-x64-installer.exe`)**:
  Run the Inno Setup wizard (requires administrator privileges). Standard installs default to `C:\ProgramData\obs-studio\plugins\obs-now-playing-api`. For Windows Portable Mode, extract `obs-now-playing-api-windows-x64.zip` into `<portable-root>\plugins\obs-now-playing-api\` (or point the installer's destination picker to `<portable-root>\plugins`).
  *Note: Because the installer is unsigned, Windows SmartScreen may show a prompt; click **More info → Run anyway**.*
- **macOS (`obs-now-playing-api-macos-universal.pkg`)**:
  Double-click the `.pkg` to install `obs-now-playing-api.plugin` into `~/Library/Application Support/obs-studio/plugins/` (no root password required).
  *Note: Because the `.pkg` is unsigned/ad-hoc signed, Gatekeeper may block double-clicking; right-click (Control-click) the `.pkg` and choose **Open**, or allow it in **System Settings → Privacy & Security**.*
- **Linux Universal Installer (`obs-now-playing-api-linux-x86_64-installer.sh`)**:
  No `sudo` required. Auto-detects native and Flatpak OBS Studio installations:
  ```bash
  chmod +x obs-now-playing-api-linux-x86_64-installer.sh
  ./obs-now-playing-api-linux-x86_64-installer.sh
  ```
  Useful flags: `--native`, `--flatpak`, `--all`, `--portable <plugins_dir>`, `--uninstall` (preserves `config.toml`), `-y` / `--yes`.
- **Debian / Ubuntu (`obs-now-playing-api-linux-x86_64.deb`)**:
  Installs into `/usr/lib/x86_64-linux-gnu/obs-modules/plugins/` and `/usr/share/obs/obs-modules/plugins/obs-now-playing-api/`:
  ```bash
  sudo apt install ./obs-now-playing-api-linux-x86_64.deb
  ```

### Portable & Manual Installs

Download the flat archive for your OS and extract it into your OBS Studio plugins directory:

#### Linux (`obs-now-playing-api-linux-x86_64.tar.gz`)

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

Open **Tools → Now Playing API Settings** in OBS Studio to view the overlay URL, inspect detected media players (with a **Refresh players** button), and edit settings directly. All changes are saved to `config.toml` and applied immediately without restarting OBS Studio, including changing **HTTP host** or **HTTP port** (live rebind).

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
allowed_players = [] # Case-insensitive substrings to pin/allow only matching players (empty = allow all)
ignored_players = [] # Case-insensitive substrings (e.g., ["vlc", "mpv"])
ignore_browsers = false # Ignore all web browsers without listing each one (keeps Electron apps like Spotify/Cider)
prefer_dedicated_players = true # Prioritize dedicated players over browsers when both are playing
```

**Player filtering precedence:**
1. Explicit `ignored_players` always excludes a player.
2. If `allowed_players` is non-empty, only matching players are eligible (an explicit allowlist match overrides `ignore_browsers`, allowing you to pin a browser).
3. If `allowed_players` is empty, `ignore_browsers` excludes web browsers while preserving Electron desktop music apps (e.g. Spotify, Cider).
4. `prefer_dedicated_players` (`true` by default) ranks dedicated players above browsers among eligible candidates.

---

## HTTP API

### `GET /api/events` (Server-Sent Events)

Real-time `text/event-stream` (`Cache-Control: no-cache`, `Access-Control-Allow-Origin: *`) that immediately emits the current `TrackInfo` JSON snapshot on connect, then pushes updates whenever track metadata, status, or playback position changes, with 15s keep-alive comments.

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

### `GET /api/players`

Returns `200 OK` JSON array (`Cache-Control: no-store`) of currently detected media players, including `name`, `id`, `status`, `isBrowser`, `ignored`, `allowed`, and `active`.

### `GET /api/history`

Returns `200 OK` JSON array (`Cache-Control: no-store`) of up to 20 recently played tracks from the current session (newest first), with `artist`, `title`, `album`, `artUrl`, `player`, `length`, and `playedAt`.

### `GET /album-art/{hash}`

Serves cached album artwork (`image/png`, `image/jpeg`, `image/webp`, or `image/gif`) with `Cache-Control: public, max-age=3600` and `Access-Control-Allow-Origin: *`. Returns `404` JSON `{"error": "Album art not found"}` if not in cache.

### `GET /overlay` (alias `GET /`) & `GET /play.svg`

Serves the built-in example overlay HTML (`text/html; charset=utf-8`) and its fallback play icon (`image/svg+xml`) directly from the plugin so no separate files are required.

---

## Using the Example Overlay

### One-Click Setup (Recommended)

1. In OBS Studio, open **Tools → Now Playing API Settings**.
2. Click **Add / Update Browser Source in Current Scene** to automatically create `"Now Playing Overlay"` (`420×136`) pointing to your live overlay URL in the active scene.
3. If you change **HTTP host** or **HTTP port** later, click **Add / Update Browser Source in Current Scene** again to update the existing `"Now Playing Overlay"` source URL in place without creating duplicates.

### Manual Setup

1. Open **Tools → Now Playing API Settings** and click **Copy Overlay URL** (or select and copy the **Overlay URL (420x136)** text box directly).
2. In OBS Studio, add a **Browser** source, leave **Local file** unchecked, and paste the URL (default `http://127.0.0.1:8080/overlay`).
3. Set **Width** to `420` and **Height** to `136`.

### Overlay URL Query Parameters

Customize the built-in `/overlay` without editing HTML by appending query parameters:

- `theme`: `dark` (default), `light`, or `transparent`
- `accent`: hex color for the progress bar (e.g. `1DB954` or `%231DB954`)
- `hide`: comma-separated elements to hide: `album`, `progress`, `player`, `status`, `art`, `artist`
- `pauseHide`: seconds to wait before hiding the card when paused (e.g. `10`)
- `marquee`: `1` (default, scrolls overflowing title/artist) or `0` (ellipsis)

Examples:
- `http://127.0.0.1:8080/overlay?theme=light&accent=1DB954`
- `http://127.0.0.1:8080/overlay?theme=transparent&hide=album,status&pauseHide=10`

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
