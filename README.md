# obs-now-playing-api

A native Rust plugin for **OBS Studio 33.0+** that shows your currently playing music in OBS with zero external scripts, no Python, and no player-specific setup. Works automatically with Spotify, Apple Music, web browsers (YouTube, Twitch, SoundCloud), VLC, Strawberry, Cider, and any player supported by Windows SMTC, macOS Music/Spotify, or Linux MPRIS2.

---

## Quick Start

### 1. Install the Plugin

**Requirement:** **OBS Studio 33.0+**

| OS | Recommended Installer | Notes |
| --- | --- | --- |
| **Windows** | `obs-now-playing-api-windows-x64-installer.exe` | Installs to `C:\ProgramData\obs-studio\plugins\obs-now-playing-api` (requires admin). |
| **macOS** | `obs-now-playing-api-macos-universal.pkg` | Installs to `~/Library/Application Support/obs-studio/plugins/` (no root needed). |
| **Linux (Any / Flatpak)** | `obs-now-playing-api-linux-x86_64-installer.sh` | Run `chmod +x ... && ./obs-now-playing-api-linux-x86_64-installer.sh` (auto-detects native & Flatpak OBS; supports `--uninstall`). |
| **Debian / Ubuntu** | `obs-now-playing-api-linux-x86_64.deb` | Run `sudo apt install ./obs-now-playing-api-linux-x86_64.deb`. |

> **Unsigned installers:** Windows SmartScreen may show a prompt (**More info → Run anyway**). On macOS, right-click the `.pkg` → **Open** (or allow it in **System Settings → Privacy & Security**).

### 2. Add the Overlay in OBS Studio

1. Open **Tools → Now Playing API Settings** in OBS Studio.
2. Click **Add / Update Browser Source in Current Scene**.
   - This automatically creates **"Now Playing Overlay"** (`420×136`) in your active scene.
   - If you change the **HTTP host** or **HTTP port** later, click **Add / Update Browser Source in Current Scene** again to update the existing source URL in place.

*Prefer manual setup?* Click **Copy Overlay URL** (or copy the **Overlay URL (420x136)** box), add a **Browser** source (`420×136`), leave **Local file** unchecked, and paste the URL (default `http://127.0.0.1:8080/overlay`).

---

## Customizing the Overlay

Append query parameters to your Browser Source URL to customize the built-in overlay without editing any HTML:

| Parameter | Values | Effect |
| --- | --- | --- |
| `theme` | `dark` (default), `light`, `transparent` | Changes the card background and text contrast. |
| `accent` | Hex color (e.g. `1DB954` or `%231DB954`) | Sets the progress bar accent color. |
| `hide` | Comma-separated: `album`, `progress`, `player`, `status`, `art`, `artist` | Hides selected elements cleanly. |
| `pauseHide` | Seconds (e.g. `10`) | Hides the card after staying paused for that many seconds. |
| `marquee` | `1` (default) or `0` | Scrolls overflowing titles/artists (`1`) or truncates with `...` (`0`). |

Examples:
- `http://127.0.0.1:8080/overlay?theme=light&accent=1DB954`
- `http://127.0.0.1:8080/overlay?theme=transparent&hide=album,status&pauseHide=10`

---

## Settings

Open **Tools → Now Playing API Settings** to see detected players and adjust behavior. Every change saves to `config.toml` and applies **immediately without restarting OBS**, including changing **HTTP host** or **HTTP port**.

- **Allowed players / pin players**: Only allow matching players (empty = allow all). Pinning a browser here overrides **Ignore web browsers**.
- **Ignored players**: Substrings to always exclude (e.g., `vlc`, `mpv`).
- **Ignore web browsers**: Excludes browsers while keeping Electron desktop music apps (Spotify, Cider).
- **Prefer dedicated music players**: Ranks dedicated music apps above browsers when both are playing.

**Filter order:** `ignored_players` → `allowed_players` → `ignore_browsers` → `prefer_dedicated_players`.

<details>
<summary>Manual <code>config.toml</code> paths &amp; example</summary>

- **Windows:** `%APPDATA%\obs-studio\plugin_config\obs-now-playing-api\config.toml` (Portable Mode uses the portable OBS config folder automatically)
- **macOS:** `~/Library/Application Support/obs-studio/plugin_config/obs-now-playing-api/config.toml`
- **Linux (Native):** `~/.config/obs-studio/plugin_config/obs-now-playing-api/config.toml`
- **Linux (Flatpak):** `~/.var/app/com.obsproject.Studio/config/obs-studio/plugin_config/obs-now-playing-api/config.toml`

```toml
host = "127.0.0.1"
port = 8080
interval = 1.0 # Poll interval in seconds (0.1..=60.0)
allowed_players = []
ignored_players = []
ignore_browsers = false
prefer_dedicated_players = true
```

</details>

---

## Advanced & Developer Reference

<details>
<summary>Portable &amp; Manual Installs (<code>.zip</code> / <code>.tar.gz</code>)</summary>

Extract the flat OBS 33.0+ archive (`obs-now-playing-api/` containing the plugin binary + `data/locale/en-US.ini`) into your plugins directory:

- **Windows (`obs-now-playing-api-windows-x64.zip`):**
  - Standard: `C:\ProgramData\obs-studio\plugins\obs-now-playing-api\`
  - Portable: `<portable-root>\plugins\obs-now-playing-api\` (or point the `.exe` installer to `<portable-root>\plugins`)
- **macOS (`obs-now-playing-api-macos-universal.tar.gz`):**
  - Extract `obs-now-playing-api.plugin` to `~/Library/Application Support/obs-studio/plugins/`
  - Clear quarantine after extracting:
    ```bash
    xattr -cr ~/Library/Application\ Support/obs-studio/plugins/obs-now-playing-api.plugin
    ```
- **Linux (`obs-now-playing-api-linux-x86_64.tar.gz`):**
  - Native user-local: `~/.local/share/obs-studio/plugins/`
  - Flatpak: `~/.var/app/com.obsproject.Studio/data/obs-studio/plugins/`
  - System-wide: `${LIBDIR}/obs-modules/plugins/obs-now-playing-api.so` and `/usr/share/obs/obs-modules/plugins/obs-now-playing-api/`

</details>

<details>
<summary>HTTP &amp; SSE API Endpoints</summary>

All endpoints include `Access-Control-Allow-Origin: *`.

| Endpoint | Description |
| --- | --- |
| `GET /api/events` | Real-time Server-Sent Events (`text/event-stream`, 15s keep-alive) pushing `TrackInfo` JSON on connect and on updates. |
| `GET /api/now-playing` | Current `TrackInfo` JSON (`Cache-Control: no-store`). |
| `GET /api/players` | JSON array of detected players (`name`, `id`, `status`, `isBrowser`, `ignored`, `allowed`, `active`). |
| `GET /api/history` | JSON array of up to 20 recently played tracks from the current session (newest first). |
| `GET /album-art/{hash}` | Cached album artwork (`image/png`, `jpeg`, `webp`, or `gif`) with `Cache-Control: public, max-age=3600`. |
| `GET /overlay` (`GET /`) | Built-in customizable overlay HTML. |
| `GET /play.svg` | Fallback play icon for the built-in overlay. |

Example `GET /api/now-playing` response:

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

</details>

<details>
<summary>Custom HTML Overlays</summary>

To build your own overlay, copy [`examples/overlay.html`](examples/overlay.html) (and [`examples/play.svg`](examples/play.svg) if keeping the fallback icon) to a local folder and edit as needed.

- **Windows / macOS:** Check **Local file** in the OBS Browser source and select your HTML file (or use `file:///...`).
- **Linux:** Leave **Local file** unchecked and set **URL** to `file:///home/yourname/path/to/overlay.html` (OBS's Linux `Local file` loader uses `http://absolute/`, which can block fetches to `127.0.0.1`).

</details>

<details>
<summary>Building from Source</summary>

Requires **OBS Studio 33.0+** and a stable **Rust** toolchain (plus `libdbus-1-dev` and `pkg-config` on Linux).

```bash
cargo test
cargo build --release
```

To target a specific OBS ABI version (defaults to `pkg-config libobs` on Linux or `33.0.0` fallback):

```bash
LIBOBS_API_VER=33.0.0 cargo build --release
```

</details>

---

## Troubleshooting

- **Overlay cannot connect / port conflict / D-Bus issues:** Check **Help → Log Files** in OBS Studio and the status line at the top of **Tools → Now Playing API Settings** for bind errors (e.g. port `8080` already in use) or D-Bus warnings.
- **macOS Music / Spotify not detected:** Grant OBS Studio **Automation** permission for **Music** and/or **Spotify** in **System Settings → Privacy & Security → Automation**.

---

## License & Credits

Licensed under **GPL-3.0-or-later** ([`LICENSE`](LICENSE)).  
Inspired by [octaviospain/now-playing-server](https://github.com/octaviospain/now-playing-server). Built with [axum](https://github.com/tokio-rs/axum), [tokio](https://github.com/tokio-rs/tokio), [arboard](https://github.com/1Password/arboard), [mpris-rs](https://github.com/Mange/mpris-rs), and [windows-rs](https://github.com/microsoft/windows-rs).
