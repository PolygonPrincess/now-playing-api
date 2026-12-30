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
pub const MAX_HISTORY_ENTRIES: usize = 20;
pub const HUNDRED_NS_PER_SEC: f64 = 10_000_000.0;
const UNIX_TO_WINRT_SECS: i64 = 11_644_473_600;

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

pub fn current_winrt_universal_time() -> i64 {
    let Ok(dur) = SystemTime::now().duration_since(UNIX_EPOCH) else {
        return 0;
    };
    let secs = i64::try_from(dur.as_secs()).unwrap_or(0);
    let subsec_ticks = i64::from(dur.subsec_nanos() / 100);
    secs.saturating_add(UNIX_TO_WINRT_SECS)
        .saturating_mul(10_000_000)
        .saturating_add(subsec_ticks)
}

/// Extrapolates Windows SMTC playback position when `is_playing` is true using
/// `LastUpdatedTime` (WinRT 100ns ticks since 1601-01-01 UTC) and `playback_rate`.
pub fn extrapolate_smtc_position(
    rel_pos: f64,
    len: f64,
    is_playing: bool,
    last_updated_universal: i64,
    now_universal: i64,
    playback_rate: Option<f64>,
) -> f64 {
    let mut pos = if rel_pos.is_finite() {
        rel_pos.max(0.0)
    } else {
        0.0
    };

    if is_playing && last_updated_universal > 0 && now_universal > last_updated_universal {
        let rate = playback_rate
            .filter(|r| r.is_finite() && *r >= 0.0)
            .unwrap_or(1.0);
        let elapsed_ticks = now_universal.saturating_sub(last_updated_universal) as f64;
        pos += (elapsed_ticks / HUNDRED_NS_PER_SEC) * rate;
    }

    if len.is_finite() && len > 0.0 {
        pos.clamp(0.0, len)
    } else {
        pos.max(0.0)
    }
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
        let mut hasher = Md5::new();
        hasher.update(path.to_string_lossy().as_bytes());
        if let Ok(meta) = std::fs::metadata(&path) {
            hasher.update(b"\0");
            hasher.update(meta.len().to_le_bytes());
            if let Ok(mtime) = meta.modified() {
                let dur = mtime.duration_since(UNIX_EPOCH).unwrap_or_default();
                hasher.update(dur.as_secs().to_le_bytes());
                hasher.update(dur.subsec_nanos().to_le_bytes());
            }
        }
        let hash = hex::encode(hasher.finalize());
        self.insert_entry(hash.clone(), CachedArt::FilePath(path));
        format!("/album-art/{hash}")
    }

    pub fn insert_bytes(&self, data: Vec<u8>, content_type: String) -> String {
        let hash = Self::md5_hex(&data);
        self.insert_entry(hash.clone(), CachedArt::Bytes { data, content_type });
        format!("/album-art/{hash}")
    }

    fn touch_order(order: &mut VecDeque<String>, hash: &str) {
        if order.back().is_some_and(|back| back == hash) {
            return;
        }
        if let Some(pos) = order.iter().position(|existing| existing == hash) {
            order.remove(pos);
        }
        order.push_back(hash.to_string());
    }

    fn insert_entry(&self, hash: String, art: CachedArt) {
        let mut guard = self.inner.write().unwrap_or_else(|e| e.into_inner());
        if guard.entries.contains_key(&hash) {
            Self::touch_order(&mut guard.order, &hash);
            guard.entries.insert(hash, art);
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

    pub fn contains(&self, hash: &str) -> bool {
        let guard = self.inner.read().unwrap_or_else(|e| e.into_inner());
        guard.entries.contains_key(hash)
    }

    pub fn get(&self, hash: &str) -> Option<CachedArt> {
        let mut guard = self.inner.write().unwrap_or_else(|e| e.into_inner());
        let art = guard.entries.get(hash)?.clone();
        Self::touch_order(&mut guard.order, hash);
        Some(art)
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
    const UNAMBIGUOUS_BROWSERS: &[&str] = &[
        "firefox",
        "chromium",
        "chrome",
        "brave",
        "vivaldi",
        "safari",
        "msedge",
        "librewolf",
        "floorp",
        "waterfox",
        "epiphany",
        "midori",
        "thorium",
        "qutebrowser",
        "falkon",
        "konqueror",
        "plasma-browser-integration",
        "plasma browser integration",
    ];
    if UNAMBIGUOUS_BROWSERS.iter().any(|b| lower.contains(b)) {
        return true;
    }

    let tokens: Vec<&str> = lower
        .split(|c: char| !c.is_alphanumeric())
        .filter(|t| !t.is_empty())
        .collect();

    if tokens.iter().any(|t| matches!(*t, "arc" | "zen" | "edge")) {
        return true;
    }

    if tokens.contains(&"opera")
        && (tokens.first() == Some(&"opera")
            || lower.contains("opera browser")
            || lower.starts_with("org.mpris.mediaplayer2.")
            || lower.starts_with("com.opera")
            || lower.contains("operasoftware"))
    {
        return true;
    }

    false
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

/// Returns true if `allowed_players` contains at least one non-empty pattern.
pub fn has_allowlist(allowed_players: &[String]) -> bool {
    allowed_players.iter().any(|p| !p.trim().is_empty())
}

/// Returns true when `allowed_players` is empty (or contains only whitespace),
/// or when any non-empty entry matches `identity` or `secondary_id` as a
/// case-insensitive substring.
pub fn is_player_allowed(
    identity: &str,
    secondary_id: &str,
    allowed_players: &[String],
) -> bool {
    if !has_allowlist(allowed_players) {
        return true;
    }

    let id_lower = identity.to_lowercase();
    let sec_lower = secondary_id.to_lowercase();

    allowed_players.iter().any(|pattern| {
        let p = pattern.trim().to_lowercase();
        !p.is_empty() && (id_lower.contains(&p) || sec_lower.contains(&p))
    })
}

/// Returns true if a player is excluded due to `ignored_players` or `ignore_browsers`
/// (excluding players that are only filtered out because `allowed_players` is non-empty).
/// Note: when `allowed_players` is non-empty, `ignore_browsers` does not mark players as ignored.
pub fn is_player_excluded_as_ignored(
    identity: &str,
    secondary_id: &str,
    config: &Config,
) -> bool {
    if is_player_ignored(identity, secondary_id, &config.ignored_players) {
        return true;
    }
    if !has_allowlist(&config.allowed_players)
        && config.ignore_browsers
        && is_browser_identity(identity, secondary_id)
    {
        return true;
    }
    false
}

/// Returns true if a player should be excluded based on the 4-step precedence:
/// 1. Explicit `ignored_players` always excludes a player.
/// 2. If `allowed_players` is non-empty, only matching players are eligible
///    (overriding `ignore_browsers`).
/// 3. If `allowed_players` is empty, `ignore_browsers` excludes browser players.
pub fn should_ignore_player(identity: &str, secondary_id: &str, config: &Config) -> bool {
    if is_player_ignored(identity, secondary_id, &config.ignored_players) {
        return true;
    }
    if has_allowlist(&config.allowed_players) {
        return !is_player_allowed(identity, secondary_id, &config.allowed_players);
    }
    config.ignore_browsers && is_browser_identity(identity, secondary_id)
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

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DetectedPlayer {
    pub name: String,
    pub id: String,
    pub status: String,
    pub is_browser: bool,
    pub ignored: bool,
    pub allowed: bool,
    pub active: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct HistoryEntry {
    pub artist: String,
    pub title: String,
    pub album: String,
    pub art_url: String,
    pub player: String,
    pub length: f64,
    pub played_at: u64,
}

#[derive(Debug, Clone, Default)]
pub struct TrackHistory {
    entries: VecDeque<HistoryEntry>,
}

impl TrackHistory {
    pub fn new() -> Self {
        Self::default()
    }

    /// Records a track into session history if it is actively playing with
    /// non-empty metadata and differs from the most recent recorded entry.
    pub fn record(&mut self, track: &TrackInfo) -> bool {
        if track.status != "Playing" {
            return false;
        }
        let has_title = !track.title.trim().is_empty();
        let has_artist = !track.artist.trim().is_empty() && track.artist.trim() != "No music playing";
        if !has_title && !has_artist {
            return false;
        }

        if let Some(latest) = self.entries.front() {
            if latest.player == track.player
                && latest.artist == track.artist
                && latest.title == track.title
                && latest.album == track.album
            {
                return false;
            }
        }

        let played_at = if track.timestamp > 0 {
            track.timestamp
        } else {
            current_unix_timestamp()
        };

        self.entries.push_front(HistoryEntry {
            artist: track.artist.clone(),
            title: track.title.clone(),
            album: track.album.clone(),
            art_url: track.art_url.clone(),
            player: track.player.clone(),
            length: track.length,
            played_at,
        });

        while self.entries.len() > MAX_HISTORY_ENTRIES {
            self.entries.pop_back();
        }

        true
    }

    pub fn list(&self) -> Vec<HistoryEntry> {
        self.entries.iter().cloned().collect()
    }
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
            } else if !p.allowed {
                tags.push("not in allowlist");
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
                allowed: true,
                active: true,
            },
            DetectedPlayer {
                name: "firefox".into(),
                id: "org.mpris.MediaPlayer2.firefox".into(),
                status: "Paused".into(),
                is_browser: true,
                ignored: true,
                allowed: true,
                active: false,
            },
            DetectedPlayer {
                name: "vlc".into(),
                id: "org.mpris.MediaPlayer2.vlc".into(),
                status: "Playing".into(),
                is_browser: false,
                ignored: false,
                allowed: false,
                active: false,
            },
        ]);
        assert_eq!(
            formatted,
            "• strawberry — Playing [active]\n• firefox — Paused [browser, ignored]\n• vlc — Playing [not in allowlist]"
        );
    }

    #[test]
    fn allowed_players_precedence_and_browser_pinning() {
        // 1. Empty allowlist allows everything not ignored
        assert!(is_player_allowed("Spotify", "org.mpris.MediaPlayer2.spotify", &[]));

        // 2. Non-empty allowlist pins matching players
        let mut cfg = Config {
            allowed_players: vec!["firefox".to_string()],
            ignore_browsers: true,
            ..Config::default()
        };
        // Explicit allowlist match overrides ignore_browsers = true
        assert!(!should_ignore_player(
            "Mozilla Firefox",
            "org.mpris.MediaPlayer2.firefox",
            &cfg
        ));
        assert!(!is_player_excluded_as_ignored(
            "Mozilla Firefox",
            "org.mpris.MediaPlayer2.firefox",
            &cfg
        ));
        assert!(is_player_allowed(
            "Mozilla Firefox",
            "org.mpris.MediaPlayer2.firefox",
            &cfg.allowed_players
        ));

        // Non-allowlisted player is excluded by allowlist, not flagged as ignored
        assert!(should_ignore_player(
            "Strawberry",
            "org.mpris.MediaPlayer2.strawberry",
            &cfg
        ));
        assert!(!is_player_excluded_as_ignored(
            "Strawberry",
            "org.mpris.MediaPlayer2.strawberry",
            &cfg
        ));
        assert!(!is_player_allowed(
            "Strawberry",
            "org.mpris.MediaPlayer2.strawberry",
            &cfg.allowed_players
        ));

        // 3. Explicit ignored_players overrides allowed_players
        cfg.ignored_players = vec!["firefox".to_string()];
        assert!(should_ignore_player(
            "Mozilla Firefox",
            "org.mpris.MediaPlayer2.firefox",
            &cfg
        ));
        assert!(is_player_excluded_as_ignored(
            "Mozilla Firefox",
            "org.mpris.MediaPlayer2.firefox",
            &cfg
        ));
    }

    #[test]
    fn detected_player_serializes_camel_case_with_allowed_field() {
        let player = DetectedPlayer {
            name: "spotify".into(),
            id: "org.mpris.MediaPlayer2.spotify".into(),
            status: "Playing".into(),
            is_browser: false,
            ignored: false,
            allowed: true,
            active: true,
        };
        let val = serde_json::to_value(&player).unwrap();
        assert_eq!(
            val,
            serde_json::json!({
                "name": "spotify",
                "id": "org.mpris.MediaPlayer2.spotify",
                "status": "Playing",
                "isBrowser": false,
                "ignored": false,
                "allowed": true,
                "active": true
            })
        );
    }

    #[test]
    fn track_history_records_deduplicates_and_caps_at_20() {
        let mut history = TrackHistory::new();

        // Stopped or empty tracks are not recorded
        assert!(!history.record(&TrackInfo::stopped(1000)));
        assert!(!history.record(&TrackInfo {
            status: "Paused".to_string(),
            title: "Paused Song".to_string(),
            artist: "Artist".to_string(),
            ..TrackInfo::stopped(1000)
        }));
        assert!(!history.record(&TrackInfo {
            status: "Playing".to_string(),
            title: "   ".to_string(),
            artist: "No music playing".to_string(),
            ..TrackInfo::stopped(1000)
        }));
        assert!(history.list().is_empty());

        // Playing track is recorded
        let t1 = TrackInfo {
            artist: "Daft Punk".to_string(),
            title: "Voyager".to_string(),
            album: "Discovery".to_string(),
            status: "Playing".to_string(),
            position: 10.0,
            length: 227.0,
            progress: 4.4,
            art_url: "/album-art/1".to_string(),
            update_interval: 1000,
            timestamp: 1700000001,
            player: "spotify".to_string(),
        };
        assert!(history.record(&t1));
        assert_eq!(history.list().len(), 1);

        // Consecutive poll / position update / pause-resume of same track is deduplicated
        let mut t1_later = t1.clone();
        t1_later.position = 25.0;
        t1_later.timestamp = 1700000016;
        assert!(!history.record(&t1_later));
        assert_eq!(history.list().len(), 1);

        // Cap at MAX_HISTORY_ENTRIES (20), newest first
        for i in 2..=25 {
            let track = TrackInfo {
                artist: format!("Artist {i}"),
                title: format!("Track {i}"),
                album: format!("Album {i}"),
                status: "Playing".to_string(),
                position: 0.0,
                length: 180.0,
                progress: 0.0,
                art_url: String::new(),
                update_interval: 1000,
                timestamp: 1700000000 + i as u64,
                player: "spotify".to_string(),
            };
            assert!(history.record(&track));
        }

        let entries = history.list();
        assert_eq!(entries.len(), MAX_HISTORY_ENTRIES);
        assert_eq!(entries[0].title, "Track 25");
        assert_eq!(entries[19].title, "Track 6");
    }

    #[test]
    fn artwork_cache_reuses_different_hash_when_temp_file_changes() {
        let dir = tempfile::tempdir().unwrap();
        let file_path = dir.path().join("cover.png");
        std::fs::write(&file_path, b"first-image-bytes").unwrap();

        let cache = ArtworkCache::new();
        let url1 = cache.insert_file(file_path.clone());

        std::fs::write(&file_path, b"second-image-bytes-longer").unwrap();
        let url2 = cache.insert_file(file_path);

        assert_ne!(url1, url2);
    }

    #[test]
    fn artwork_cache_eviction_is_true_lru() {
        let cache = ArtworkCache::new();
        let mut urls = Vec::new();
        for i in 0..MAX_CACHED_ART_ENTRIES {
            let url = cache.insert_bytes(vec![i as u8; 4], "image/png".to_string());
            urls.push(url);
        }

        let first_hash = urls[0].strip_prefix("/album-art/").unwrap();
        let second_hash = urls[1].strip_prefix("/album-art/").unwrap();

        // Touch the oldest entry so the second entry becomes the LRU victim.
        assert!(cache.get(first_hash).is_some());

        // Insert 64 newer entries? Actually inserting 1 newer entry evicts `second_hash`
        // while keeping `first_hash` alive, and we can also insert 63 more to verify
        // `first_hash` survives if re-accessed.
        cache.insert_bytes(vec![200u8; 4], "image/png".to_string());
        assert!(cache.contains(first_hash));
        assert!(!cache.contains(second_hash));

        // Re-touch first_hash and insert 63 more entries (total 64 newer insertions).
        assert!(cache.get(first_hash).is_some());
        for i in 1..64 {
            cache.insert_bytes(vec![201u8, i as u8, 0, 0], "image/png".to_string());
        }
        assert!(cache.contains(first_hash));
    }

    #[test]
    fn browser_token_matching_avoids_false_positives() {
        for non_browser in [
            "Metropolitan Opera",
            "Citizen Player",
            "Search Music",
            "Knowledge Radio",
            "Cider",
            "Spotify",
        ] {
            assert!(
                !is_browser_player(non_browser),
                "expected {non_browser:?} not to match as browser"
            );
        }

        for browser in [
            "Opera",
            "Opera GX",
            "Zen Browser",
            "Microsoft Edge",
            "Arc",
            "Plasma Browser Integration",
            "Brave Origin",
            "org.mpris.MediaPlayer2.opera.instance1",
        ] {
            assert!(
                is_browser_player(browser),
                "expected {browser:?} to match as browser"
            );
        }

        assert!(!is_browser_identity(
            "Cider",
            "org.mpris.MediaPlayer2.chromium.instance1234"
        ));
        assert!(!is_browser_identity(
            "Spotify",
            "org.mpris.MediaPlayer2.chromium.instance99"
        ));
    }

    #[test]
    fn extrapolate_smtc_position_handles_playing_paused_rates_and_bounds() {
        let last_updated: i64 = 133_000_000_000_000_000;
        let five_secs_later = last_updated + 50_000_000;

        // Playing at 1.0x advances by 5s.
        let pos = extrapolate_smtc_position(10.0, 100.0, true, last_updated, five_secs_later, None);
        assert!((pos - 15.0).abs() < 1e-6);

        // Playing at 1.5x advances by 7.5s.
        let pos_fast = extrapolate_smtc_position(
            10.0,
            100.0,
            true,
            last_updated,
            five_secs_later,
            Some(1.5),
        );
        assert!((pos_fast - 17.5).abs() < 1e-6);

        // Clamps to track length.
        let pos_clamped = extrapolate_smtc_position(
            98.0,
            100.0,
            true,
            last_updated,
            five_secs_later,
            Some(1.0),
        );
        assert!((pos_clamped - 100.0).abs() < 1e-6);

        // Paused does not advance.
        let pos_paused = extrapolate_smtc_position(
            10.0,
            100.0,
            false,
            last_updated,
            five_secs_later,
            Some(1.0),
        );
        assert!((pos_paused - 10.0).abs() < 1e-6);

        // Zero or future LastUpdatedTime does not advance.
        assert!(
            (extrapolate_smtc_position(10.0, 100.0, true, 0, five_secs_later, None) - 10.0).abs()
                < 1e-6
        );
        assert!(
            (extrapolate_smtc_position(10.0, 100.0, true, five_secs_later, last_updated, None)
                - 10.0)
                .abs()
                < 1e-6
        );

        // Negative / NaN playback rate falls back safely to 1.0.
        assert!(
            (extrapolate_smtc_position(
                10.0,
                100.0,
                true,
                last_updated,
                five_secs_later,
                Some(-2.0)
            ) - 15.0)
                .abs()
                < 1e-6
        );
        assert!(
            (extrapolate_smtc_position(
                10.0,
                100.0,
                true,
                last_updated,
                five_secs_later,
                Some(f64::NAN)
            ) - 15.0)
                .abs()
                < 1e-6
        );
    }
}
