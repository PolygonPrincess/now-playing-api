use crate::config::Config;
use md5::{Digest, Md5};
use percent_encoding::percent_decode_str;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::RwLock;
use std::time::{SystemTime, UNIX_EPOCH};
use url::Url;

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "windows")]
mod windows;

const MAX_CACHED_ART_ENTRIES: usize = 64;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct TrackInfo {
    pub artist: String,
    pub title: String,
    pub album: String,
    pub status: String,
    pub position: f64,
    pub length: f64,
    pub progress: f64,
    pub art_url: String,
    pub update_interval: u64,
    pub timestamp: u64,
    pub player: String,
}

impl TrackInfo {
    pub fn stopped(update_interval: u64) -> Self {
        Self {
            artist: "No music playing".to_string(),
            title: String::new(),
            album: String::new(),
            status: "Stopped".to_string(),
            position: 0.0,
            length: 0.0,
            progress: 0.0,
            art_url: String::new(),
            update_interval,
            timestamp: 0,
            player: String::new(),
        }
    }
}

pub fn compute_progress(position: f64, length: f64) -> f64 {
    if !position.is_finite() || !length.is_finite() || length <= 0.0 {
        return 0.0;
    }
    ((position / length) * 100.0).clamp(0.0, 100.0)
}

pub fn current_unix_timestamp() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CachedArt {
    FilePath(PathBuf),
    Bytes { data: Vec<u8>, content_type: String },
}

#[derive(Debug, Default)]
struct ArtCacheInner {
    entries: HashMap<String, CachedArt>,
    order: VecDeque<String>,
}

#[derive(Debug, Default)]
pub struct ArtworkCache {
    inner: RwLock<ArtCacheInner>,
}

impl ArtworkCache {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn md5_hex(bytes: &[u8]) -> String {
        let mut hasher = Md5::new();
        hasher.update(bytes);
        hex::encode(hasher.finalize())
    }

    pub fn insert_file(&self, path: PathBuf) -> String {
        let hash = Self::md5_hex(path.to_string_lossy().as_bytes());
        self.insert_entry(hash.clone(), CachedArt::FilePath(path));
        format!("/album-art/{hash}")
    }

    pub fn insert_bytes(&self, data: Vec<u8>, content_type: String) -> String {
        let hash = Self::md5_hex(&data);
        self.insert_entry(hash.clone(), CachedArt::Bytes { data, content_type });
        format!("/album-art/{hash}")
    }

    fn insert_entry(&self, hash: String, art: CachedArt) {
        let mut guard = self.inner.write().unwrap_or_else(|e| e.into_inner());
        if guard.entries.contains_key(&hash) {
            return;
        }
        if guard.order.len() >= MAX_CACHED_ART_ENTRIES {
            if let Some(oldest) = guard.order.pop_front() {
                guard.entries.remove(&oldest);
            }
        }
        guard.order.push_back(hash.clone());
        guard.entries.insert(hash, art);
    }

    pub fn get(&self, hash: &str) -> Option<CachedArt> {
        let guard = self.inner.read().unwrap_or_else(|e| e.into_inner());
        guard.entries.get(hash).cloned()
    }
}

/// Resolves an artwork URL into either a pass-through `http(s)://` URL or a
/// cached `/album-art/{hash}` path for local `file://` URLs.
pub fn resolve_art_url(raw_url: &str, art_cache: &ArtworkCache) -> String {
    let trimmed = raw_url.trim();
    if trimmed.is_empty() {
        return String::new();
    }

    if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
        return trimmed.to_string();
    }

    if trimmed.starts_with("file://") {
        let path_opt = Url::parse(trimmed)
            .ok()
            .and_then(|u| u.to_file_path().ok())
            .or_else(|| {
                let raw_path = trimmed.strip_prefix("file://")?;
                let decoded = percent_decode_str(raw_path).decode_utf8().ok()?;
                Some(PathBuf::from(decoded.as_ref()))
            });

        if let Some(path) = path_opt {
            if path.is_file() {
                return art_cache.insert_file(path);
            }
        }
    }

    String::new()
}

/// Returns true if any non-empty entry in `ignored_players` matches either
/// `identity` or `secondary_id` as a case-insensitive substring.
pub fn is_player_ignored(
    identity: &str,
    secondary_id: &str,
    ignored_players: &[String],
) -> bool {
    if ignored_players.is_empty() {
        return false;
    }

    let id_lower = identity.to_lowercase();
    let sec_lower = secondary_id.to_lowercase();

    ignored_players.iter().any(|pattern| {
        let p = pattern.trim().to_lowercase();
        !p.is_empty() && (id_lower.contains(&p) || sec_lower.contains(&p))
    })
}

/// Returns true if `player` appears to be a web browser (case-insensitive).
pub fn is_browser_player(player: &str) -> bool {
    let lower = player.to_lowercase();
    const BROWSERS: &[&str] = &[
        "brave",
        "firefox",
        "chrome",
        "chromium",
        "edge",
        "msedge",
        "vivaldi",
        "opera",
        "safari",
        "zen",
        "librewolf",
        "floorp",
        "waterfox",
        "arc",
        "epiphany",
        "midori",
        "thorium",
        "qutebrowser",
        "falkon",
        "konqueror",
    ];
    BROWSERS.iter().any(|b| lower.contains(b))
}

/// Classifies whether a player is a web browser without misclassifying Electron
/// desktop apps (such as Cider, Spotify, or Feishin) whose D-Bus bus name
/// contains `chromium.instance*`. When `identity` is non-empty, only `identity`
/// is checked; `secondary_id` is used only when `identity` is empty.
pub fn is_browser_identity(identity: &str, secondary_id: &str) -> bool {
    if !identity.trim().is_empty() {
        is_browser_player(identity)
    } else {
        is_browser_player(secondary_id)
    }
}

/// Returns true if a player should be ignored based on `config.ignored_players`
/// or `config.ignore_browsers`.
pub fn should_ignore_player(identity: &str, secondary_id: &str, config: &Config) -> bool {
    is_player_ignored(identity, secondary_id, &config.ignored_players)
        || (config.ignore_browsers && is_browser_identity(identity, secondary_id))
}

pub struct PlayerCandidate<T> {
    pub id: String,
    pub is_playing: bool,
    pub is_browser: bool,
    pub payload: T,
}

#[derive(Debug, Default)]
pub struct PlayerSelector {
    last_active_id: Option<String>,
    known_playing: HashSet<String>,
}

impl PlayerSelector {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn clear(&mut self) {
        self.known_playing.clear();
    }

    fn pick_from_tier<T>(
        &self,
        mut tier: Vec<PlayerCandidate<T>>,
        prefer_newly_playing: bool,
    ) -> PlayerCandidate<T> {
        let newly_playing_idx = if prefer_newly_playing {
            tier.iter().position(|c| !self.known_playing.contains(&c.id))
        } else {
            None
        };
        let last_active_idx = self
            .last_active_id
            .as_ref()
            .and_then(|last| tier.iter().position(|c| &c.id == last));

        let idx = newly_playing_idx.or(last_active_idx).unwrap_or(0);
        tier.swap_remove(idx)
    }

    /// Selects the highest-priority player candidate.
    ///
    /// When `prefer_dedicated_players` is true:
    /// 1. Dedicated player (`!is_browser`) that is `Playing`
    /// 2. Browser (`is_browser`) that is `Playing`
    /// 3. Dedicated player (`!is_browser`) that is `Paused`
    /// 4. Browser (`is_browser`) that is `Paused`
    ///
    /// When `prefer_dedicated_players` is false:
    /// 1. Any `Playing` player (preferring newly started ones)
    /// 2. Any `Paused` player
    pub fn select<T>(
        &mut self,
        candidates: Vec<PlayerCandidate<T>>,
        prefer_dedicated_players: bool,
    ) -> Option<(T, &'static str)> {
        if candidates.is_empty() {
            self.known_playing.clear();
            return None;
        }

        let current_playing: HashSet<String> = candidates
            .iter()
            .filter(|c| c.is_playing)
            .map(|c| c.id.clone())
            .collect();

        let (chosen, status_str) = if prefer_dedicated_players {
            let mut ded_playing = Vec::new();
            let mut brw_playing = Vec::new();
            let mut ded_paused = Vec::new();
            let mut brw_paused = Vec::new();

            for c in candidates {
                match (c.is_playing, c.is_browser) {
                    (true, false) => ded_playing.push(c),
                    (true, true) => brw_playing.push(c),
                    (false, false) => ded_paused.push(c),
                    (false, true) => brw_paused.push(c),
                }
            }

            if !ded_playing.is_empty() {
                (self.pick_from_tier(ded_playing, true), "Playing")
            } else if !brw_playing.is_empty() {
                (self.pick_from_tier(brw_playing, true), "Playing")
            } else if !ded_paused.is_empty() {
                (self.pick_from_tier(ded_paused, false), "Paused")
            } else {
                (self.pick_from_tier(brw_paused, false), "Paused")
            }
        } else {
            let mut playing = Vec::new();
            let mut paused = Vec::new();
            for c in candidates {
                if c.is_playing {
                    playing.push(c);
                } else {
                    paused.push(c);
                }
            }

            if !playing.is_empty() {
                (self.pick_from_tier(playing, true), "Playing")
            } else {
                (self.pick_from_tier(paused, false), "Paused")
            }
        };

        self.last_active_id = Some(chosen.id);
        self.known_playing = current_playing;
        Some((chosen.payload, status_str))
    }
}

fn website_name_from_host(host: &str) -> String {
    let h = host.trim().to_ascii_lowercase();
    if h == "music.youtube.com" {
        return "YouTube Music".to_string();
    }
    if h == "youtube.com" || h.ends_with(".youtube.com") || h == "youtu.be" {
        return "YouTube".to_string();
    }
    if h == "twitch.tv" || h.ends_with(".twitch.tv") {
        return "Twitch".to_string();
    }
    if h == "soundcloud.com" || h.ends_with(".soundcloud.com") {
        return "SoundCloud".to_string();
    }
    if h == "open.spotify.com" || h == "spotify.com" || h.ends_with(".spotify.com") {
        return "Spotify".to_string();
    }
    if h == "bandcamp.com" || h.ends_with(".bandcamp.com") {
        return "Bandcamp".to_string();
    }
    if h == "vimeo.com" || h.ends_with(".vimeo.com") {
        return "Vimeo".to_string();
    }
    if h == "music.apple.com" {
        return "Apple Music".to_string();
    }
    if h == "tidal.com" || h.ends_with(".tidal.com") {
        return "TIDAL".to_string();
    }
    if h == "deezer.com" || h.ends_with(".deezer.com") {
        return "Deezer".to_string();
    }
    if h == "mixcloud.com" || h.ends_with(".mixcloud.com") {
        return "Mixcloud".to_string();
    }
    if h == "kick.com" || h.ends_with(".kick.com") {
        return "Kick".to_string();
    }
    if h == "netflix.com" || h.ends_with(".netflix.com") {
        return "Netflix".to_string();
    }
    h.strip_prefix("www.")
        .or_else(|| h.strip_prefix("m."))
        .unwrap_or(&h)
        .to_string()
}

/// For browser players, infers a website name from `media_url` (HTTP/HTTPS host)
/// or from a trailing title separator (` - `, ` | `, ` — `, ` · `).
pub fn infer_browser_website(
    player: &str,
    title: &str,
    media_url: Option<&str>,
) -> Option<String> {
    if !is_browser_player(player) {
        return None;
    }

    if let Some(raw_url) = media_url {
        let trimmed = raw_url.trim();
        if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
            if let Ok(parsed) = Url::parse(trimmed) {
                if let Some(host) = parsed.host_str() {
                    let name = website_name_from_host(host);
                    if !name.is_empty() {
                        return Some(name);
                    }
                }
            }
        }
    }

    for sep in [" - ", " | ", " — ", " · "] {
        if let Some((_, suffix)) = title.rsplit_once(sep) {
            let candidate = suffix.trim();
            if !candidate.is_empty() && candidate.chars().count() <= 32 {
                let lower = candidate.to_ascii_lowercase();
                if lower != "official video"
                    && lower != "official audio"
                    && lower != "lyrics"
                    && !candidate.chars().all(|c| c.is_ascii_digit() || c == ':')
                {
                    return Some(candidate.to_string());
                }
            }
        }
    }

    None
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DetectedPlayer {
    pub name: String,
    pub id: String,
    pub status: String,
    pub is_browser: bool,
    pub ignored: bool,
    pub active: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PollResult {
    pub track: TrackInfo,
    pub players: Vec<DetectedPlayer>,
}

pub fn format_detected_players(players: &[DetectedPlayer]) -> String {
    if players.is_empty() {
        return "No media players currently detected.".to_string();
    }

    players
        .iter()
        .map(|p| {
            let mut tags = Vec::new();
            if p.active {
                tags.push("active");
            }
            if p.is_browser {
                tags.push("browser");
            }
            if p.ignored {
                tags.push("ignored");
            }
            let suffix = if tags.is_empty() {
                String::new()
            } else {
                format!(" [{}]", tags.join(", "))
            };
            format!("• {} — {}{}", p.name, p.status, suffix)
        })
        .collect::<Vec<_>>()
        .join("\n")
}

pub trait MediaBackend {
    fn poll(&mut self, config: &Config, art_cache: &ArtworkCache) -> PollResult;
}

pub fn create_backend() -> Box<dyn MediaBackend> {
    #[cfg(target_os = "linux")]
    {
        Box::new(linux::LinuxBackend::new())
    }
    #[cfg(target_os = "windows")]
    {
        Box::new(windows::WindowsBackend::new())
    }
    #[cfg(target_os = "macos")]
    {
        Box::new(macos::MacOsBackend::new())
    }
    #[cfg(not(any(target_os = "linux", target_os = "windows", target_os = "macos")))]
    {
        Box::new(UnsupportedBackend)
    }
}

#[cfg(not(any(target_os = "linux", target_os = "windows", target_os = "macos")))]
struct UnsupportedBackend;

#[cfg(not(any(target_os = "linux", target_os = "windows", target_os = "macos")))]
impl MediaBackend for UnsupportedBackend {
    fn poll(&mut self, config: &Config, _art_cache: &ArtworkCache) -> PollResult {
        PollResult {
            track: TrackInfo::stopped(config.update_interval_ms()),
            players: Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn stopped_track_info_serializes_to_exact_schema() {
        let stopped = TrackInfo::stopped(1000);
        let value: serde_json::Value = serde_json::to_value(&stopped).unwrap();
        let expected = serde_json::json!({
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
        });
        assert_eq!(value, expected);
    }

    #[test]
    fn playing_track_info_serializes_camel_case_fields() {
        let track = TrackInfo {
            artist: "Daft Punk".to_string(),
            title: "Voyager".to_string(),
            album: "Discovery".to_string(),
            status: "Playing".to_string(),
            position: 45.0,
            length: 227.0,
            progress: compute_progress(45.0, 227.0),
            art_url: "/album-art/abc123".to_string(),
            update_interval: 1000,
            timestamp: 1700000000,
            player: "strawberry".to_string(),
        };
        let value: serde_json::Value = serde_json::to_value(&track).unwrap();
        assert_eq!(value["artist"], "Daft Punk");
        assert_eq!(value["title"], "Voyager");
        assert_eq!(value["album"], "Discovery");
        assert_eq!(value["status"], "Playing");
        assert_eq!(value["artUrl"], "/album-art/abc123");
        assert_eq!(value["updateInterval"], 1000);
        assert_eq!(value["player"], "strawberry");
    }

    #[test]
    fn progress_is_clamped_and_safe_for_zero_length() {
        assert_eq!(compute_progress(10.0, 0.0), 0.0);
        assert_eq!(compute_progress(10.0, -5.0), 0.0);
        assert_eq!(compute_progress(-5.0, 100.0), 0.0);
        assert_eq!(compute_progress(150.0, 100.0), 100.0);
        assert!((compute_progress(25.0, 100.0) - 25.0).abs() < 1e-6);
    }

    #[test]
    fn ignored_players_matches_case_insensitively() {
        let ignored = vec!["Firefox".to_string(), "  chromium  ".to_string(), "".to_string()];
        assert!(is_player_ignored(
            "Mozilla Firefox",
            "org.mpris.MediaPlayer2.firefox.instance123",
            &ignored
        ));
        assert!(is_player_ignored(
            "Chrome",
            "org.mpris.MediaPlayer2.chromium.instance99",
            &ignored
        ));
        assert!(!is_player_ignored(
            "Strawberry",
            "org.mpris.MediaPlayer2.strawberry",
            &ignored
        ));
        assert!(!is_player_ignored("VLC", "org.mpris.MediaPlayer2.vlc", &[]));
    }

    #[test]
    fn artwork_cache_stores_and_retrieves_file_and_bytes() {
        let cache = ArtworkCache::new();

        let file_path = PathBuf::from("/tmp/cover.png");
        let url1 = cache.insert_file(file_path.clone());
        let hash1 = url1.strip_prefix("/album-art/").unwrap();
        assert_eq!(cache.get(hash1), Some(CachedArt::FilePath(file_path)));

        let bytes = vec![1u8, 2, 3, 4];
        let url2 = cache.insert_bytes(bytes.clone(), "image/png".to_string());
        let hash2 = url2.strip_prefix("/album-art/").unwrap();
        assert_eq!(
            cache.get(hash2),
            Some(CachedArt::Bytes {
                data: bytes,
                content_type: "image/png".to_string()
            })
        );
    }

    #[test]
    fn resolve_art_url_handles_http_https_and_file_urls() {
        let cache = ArtworkCache::new();

        assert_eq!(
            resolve_art_url("https://example.com/art.jpg", &cache),
            "https://example.com/art.jpg"
        );
        assert_eq!(
            resolve_art_url("http://example.com/art.png", &cache),
            "http://example.com/art.png"
        );
        assert_eq!(
            resolve_art_url("file:///nonexistent/path/to/cover.jpg", &cache),
            ""
        );

        let dir = tempfile::tempdir().unwrap();
        let file_path = dir.path().join("my cover.png");
        let mut f = std::fs::File::create(&file_path).unwrap();
        f.write_all(b"pngdata").unwrap();

        let file_url = Url::from_file_path(&file_path).unwrap().to_string();
        let resolved = resolve_art_url(&file_url, &cache);
        assert!(resolved.starts_with("/album-art/"));
        let hash = resolved.strip_prefix("/album-art/").unwrap();
        assert_eq!(cache.get(hash), Some(CachedArt::FilePath(file_path)));
    }

    #[test]
    fn infer_browser_website_extracts_from_url_and_title_for_browsers_only() {
        assert_eq!(
            infer_browser_website(
                "brave origin",
                "Some Video",
                Some("https://www.youtube.com/watch?v=dQw4w9WgXcQ")
            ),
            Some("YouTube".to_string())
        );
        assert_eq!(
            infer_browser_website(
                "firefox",
                "Track",
                Some("https://music.youtube.com/watch?v=123")
            ),
            Some("YouTube Music".to_string())
        );
        assert_eq!(
            infer_browser_website(
                "chromium",
                "Stream",
                Some("https://www.twitch.tv/someone")
            ),
            Some("Twitch".to_string())
        );
        assert_eq!(
            infer_browser_website(
                "firefox",
                "Article",
                Some("https://news.example.org/listen")
            ),
            Some("news.example.org".to_string())
        );
        assert_eq!(
            infer_browser_website(
                "brave origin",
                "I Used Precise CHEESE To Beat This UNCLEARED Level - YouTube",
                None
            ),
            Some("YouTube".to_string())
        );
        assert_eq!(
            infer_browser_website("strawberry", "Song Title - Artist Name", None),
            None
        );
        assert_eq!(
            infer_browser_website(
                "spotify",
                "Track - Album",
                Some("https://open.spotify.com/track/123")
            ),
            None
        );
    }

    #[test]
    fn browser_identity_does_not_misclassify_electron_apps() {
        assert!(!is_browser_identity(
            "Cider",
            "org.mpris.MediaPlayer2.chromium.instance1234"
        ));
        assert!(!is_browser_identity(
            "Spotify",
            "org.mpris.MediaPlayer2.chromium.instance99"
        ));
        assert!(is_browser_identity(
            "Brave Origin",
            "org.mpris.MediaPlayer2.chromium.instance55"
        ));
        assert!(is_browser_identity(
            "",
            "org.mpris.MediaPlayer2.chromium.instance55"
        ));
    }

    #[test]
    fn should_ignore_player_respects_ignore_browsers_flag() {
        let mut cfg = Config::default();
        cfg.ignore_browsers = true;

        assert!(should_ignore_player(
            "Brave Origin",
            "org.mpris.MediaPlayer2.chromium.instance55",
            &cfg
        ));
        assert!(should_ignore_player(
            "Mozilla Firefox",
            "org.mpris.MediaPlayer2.firefox",
            &cfg
        ));
        assert!(!should_ignore_player(
            "Strawberry",
            "org.mpris.MediaPlayer2.strawberry",
            &cfg
        ));
        assert!(!should_ignore_player(
            "Cider",
            "org.mpris.MediaPlayer2.chromium.instance1234",
            &cfg
        ));
    }

    #[test]
    fn player_selector_prioritizes_dedicated_players_when_enabled() {
        let mut selector = PlayerSelector::new();

        // Dedicated playing first
        let (picked, status) = selector
            .select(
                vec![PlayerCandidate {
                    id: "strawberry".into(),
                    is_playing: true,
                    is_browser: false,
                    payload: "strawberry",
                }],
                true,
            )
            .unwrap();
        assert_eq!(picked, "strawberry");
        assert_eq!(status, "Playing");

        // Newly started browser playing while dedicated is still playing -> dedicated keeps priority
        let (picked, status) = selector
            .select(
                vec![
                    PlayerCandidate {
                        id: "strawberry".into(),
                        is_playing: true,
                        is_browser: false,
                        payload: "strawberry",
                    },
                    PlayerCandidate {
                        id: "brave".into(),
                        is_playing: true,
                        is_browser: true,
                        payload: "brave",
                    },
                ],
                true,
            )
            .unwrap();
        assert_eq!(picked, "strawberry");
        assert_eq!(status, "Playing");

        // Dedicated paused while browser is playing -> playing browser wins
        let (picked, status) = selector
            .select(
                vec![
                    PlayerCandidate {
                        id: "strawberry".into(),
                        is_playing: false,
                        is_browser: false,
                        payload: "strawberry",
                    },
                    PlayerCandidate {
                        id: "brave".into(),
                        is_playing: true,
                        is_browser: true,
                        payload: "brave",
                    },
                ],
                true,
            )
            .unwrap();
        assert_eq!(picked, "brave");
        assert_eq!(status, "Playing");

        // Both paused -> dedicated wins
        let (picked, status) = selector
            .select(
                vec![
                    PlayerCandidate {
                        id: "brave".into(),
                        is_playing: false,
                        is_browser: true,
                        payload: "brave",
                    },
                    PlayerCandidate {
                        id: "strawberry".into(),
                        is_playing: false,
                        is_browser: false,
                        payload: "strawberry",
                    },
                ],
                true,
            )
            .unwrap();
        assert_eq!(picked, "strawberry");
        assert_eq!(status, "Paused");

        // Only browser playing -> browser populates overlay
        let (picked, status) = selector
            .select(
                vec![PlayerCandidate {
                    id: "brave".into(),
                    is_playing: true,
                    is_browser: true,
                    payload: "brave",
                }],
                true,
            )
            .unwrap();
        assert_eq!(picked, "brave");
        assert_eq!(status, "Playing");
    }

    #[test]
    fn player_selector_allows_browser_takeover_when_prefer_dedicated_disabled() {
        let mut selector = PlayerSelector::new();

        selector.select(
            vec![PlayerCandidate {
                id: "strawberry".into(),
                is_playing: true,
                is_browser: false,
                payload: "strawberry",
            }],
            false,
        );

        let (picked, status) = selector
            .select(
                vec![
                    PlayerCandidate {
                        id: "strawberry".into(),
                        is_playing: true,
                        is_browser: false,
                        payload: "strawberry",
                    },
                    PlayerCandidate {
                        id: "brave".into(),
                        is_playing: true,
                        is_browser: true,
                        payload: "brave",
                    },
                ],
                false,
            )
            .unwrap();
        assert_eq!(picked, "brave");
        assert_eq!(status, "Playing");
    }

    #[test]
    fn format_detected_players_handles_empty_and_tags() {
        assert_eq!(
            format_detected_players(&[]),
            "No media players currently detected."
        );

        let formatted = format_detected_players(&[
            DetectedPlayer {
                name: "strawberry".into(),
                id: "org.mpris.MediaPlayer2.strawberry".into(),
                status: "Playing".into(),
                is_browser: false,
                ignored: false,
                active: true,
            },
            DetectedPlayer {
                name: "firefox".into(),
                id: "org.mpris.MediaPlayer2.firefox".into(),
                status: "Paused".into(),
                is_browser: true,
                ignored: true,
                active: false,
            },
        ]);
        assert_eq!(
            formatted,
            "• strawberry — Playing [active]\n• firefox — Paused [browser, ignored]"
        );
    }
}
