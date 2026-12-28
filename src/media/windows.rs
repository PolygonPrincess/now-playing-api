use super::{
    compute_progress, current_unix_timestamp, infer_browser_website, is_browser_identity,
    should_ignore_player, ArtworkCache, DetectedPlayer, MediaBackend, PlayerCandidate,
    PlayerSelector, PollResult, TrackInfo,
};
use crate::config::Config;
use windows::Media::Control::{
    GlobalSystemMediaTransportControlsSession, GlobalSystemMediaTransportControlsSessionManager,
    GlobalSystemMediaTransportControlsSessionPlaybackStatus,
};
use windows::Storage::Streams::DataReader;

const MAX_THUMBNAIL_BYTES: u64 = 10 * 1024 * 1024;
const HUNDRED_NS_PER_SEC: f64 = 10_000_000.0;

pub struct WindowsBackend {
    manager: Option<GlobalSystemMediaTransportControlsSessionManager>,
    selector: PlayerSelector,
}

impl WindowsBackend {
    pub fn new() -> Self {
        Self {
            manager: None,
            selector: PlayerSelector::new(),
        }
    }

    fn ensure_manager(&mut self) -> Option<&GlobalSystemMediaTransportControlsSessionManager> {
        if self.manager.is_none() {
            match GlobalSystemMediaTransportControlsSessionManager::RequestAsync()
                .and_then(|op| op.get())
            {
                Ok(mgr) => self.manager = Some(mgr),
                Err(err) => {
                    tracing::debug!(error = %err, "Failed to acquire Windows SMTC session manager");
                    return None;
                }
            }
        }
        self.manager.as_ref()
    }
}

fn normalize_app_name(raw_id: &str) -> String {
    let trimmed = raw_id.trim();
    let base = trimmed.rsplit('!').next().unwrap_or(trimmed);
    let base = base.strip_suffix(".exe").unwrap_or(base);
    base.to_lowercase()
}

fn sniff_image_content_type(bytes: &[u8]) -> &'static str {
    if bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
        "image/png"
    } else if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        "image/jpeg"
    } else if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        "image/webp"
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        "image/gif"
    } else {
        "image/jpeg"
    }
}

fn read_thumbnail(
    session: &GlobalSystemMediaTransportControlsSession,
    art_cache: &ArtworkCache,
) -> String {
    let Ok(props) = session.TryGetMediaPropertiesAsync().and_then(|op| op.get()) else {
        return String::new();
    };
    let Ok(thumb_ref) = props.Thumbnail() else {
        return String::new();
    };
    let Ok(stream) = thumb_ref.OpenReadAsync().and_then(|op| op.get()) else {
        return String::new();
    };
    let Ok(size) = stream.Size() else {
        return String::new();
    };
    if size == 0 || size > MAX_THUMBNAIL_BYTES {
        return String::new();
    }

    let size_u32 = size as u32;
    let Ok(input_stream) = stream.GetInputStreamAt(0) else {
        return String::new();
    };
    let Ok(reader) = DataReader::CreateDataReader(&input_stream) else {
        return String::new();
    };
    if reader.LoadAsync(size_u32).and_then(|op| op.get()).is_err() {
        return String::new();
    }

    let mut buf = vec![0u8; size_u32 as usize];
    if reader.ReadBytes(&mut buf).is_err() {
        return String::new();
    }

    let content_type = stream
        .ContentType()
        .ok()
        .map(|s| s.to_string_lossy())
        .filter(|s| s.starts_with("image/"))
        .unwrap_or_else(|| sniff_image_content_type(&buf).to_string());

    art_cache.insert_bytes(buf, content_type)
}

impl MediaBackend for WindowsBackend {
    fn poll(&mut self, config: &Config, art_cache: &ArtworkCache) -> PollResult {
        let update_interval_ms = config.update_interval_ms();
        let Some(manager) = self.ensure_manager() else {
            return PollResult {
                track: TrackInfo::stopped(update_interval_ms),
                players: Vec::new(),
            };
        };

        let sessions = match manager.GetSessions() {
            Ok(list) => list,
            Err(err) => {
                tracing::debug!(error = %err, "SMTC GetSessions failed; resetting manager");
                self.manager = None;
                self.selector.clear();
                return PollResult {
                    track: TrackInfo::stopped(update_interval_ms),
                    players: Vec::new(),
                };
            }
        };

        let mut detected: Vec<DetectedPlayer> = Vec::new();
        let mut candidates: Vec<
            PlayerCandidate<(String, String, GlobalSystemMediaTransportControlsSession)>,
        > = Vec::new();

        for session in sessions {
            let raw_id = session
                .SourceAppUserModelId()
                .map(|s| s.to_string_lossy())
                .unwrap_or_default();
            let normalized = normalize_app_name(&raw_id);
            let ignored = should_ignore_player(&normalized, &raw_id, config);
            let is_browser = is_browser_identity(&normalized, &raw_id);

            let (status_str, is_playing_opt) = match session
                .GetPlaybackInfo()
                .and_then(|info| info.PlaybackStatus())
            {
                Ok(GlobalSystemMediaTransportControlsSessionPlaybackStatus::Playing) => {
                    ("Playing", Some(true))
                }
                Ok(GlobalSystemMediaTransportControlsSessionPlaybackStatus::Paused) => {
                    ("Paused", Some(false))
                }
                Ok(GlobalSystemMediaTransportControlsSessionPlaybackStatus::Stopped) => {
                    ("Stopped", None)
                }
                _ => ("Unknown", None),
            };

            detected.push(DetectedPlayer {
                name: normalized.clone(),
                id: raw_id.clone(),
                status: status_str.to_string(),
                is_browser,
                ignored,
                active: false,
            });

            if ignored {
                continue;
            }
            let Some(is_playing) = is_playing_opt else {
                continue;
            };

            candidates.push(PlayerCandidate {
                id: raw_id.clone(),
                is_playing,
                is_browser,
                payload: (raw_id, normalized, session),
            });
        }

        let Some(((chosen_id, player_name, chosen), status_str)) = self
            .selector
            .select(candidates, config.prefer_dedicated_players)
        else {
            return PollResult {
                track: TrackInfo::stopped(update_interval_ms),
                players: detected,
            };
        };

        for p in &mut detected {
            if p.id == chosen_id {
                p.active = true;
                break;
            }
        }

        let Ok(media_props) = chosen.TryGetMediaPropertiesAsync().and_then(|op| op.get()) else {
            return PollResult {
                track: TrackInfo::stopped(update_interval_ms),
                players: detected,
            };
        };

        let mut artist = media_props
            .Artist()
            .map(|s| s.to_string_lossy())
            .unwrap_or_default();
        let title = media_props
            .Title()
            .map(|s| s.to_string_lossy())
            .unwrap_or_default();
        if artist.trim().is_empty() {
            if let Some(site) = infer_browser_website(&player_name, &title, None) {
                artist = site;
            }
        }
        let album = media_props
            .AlbumTitle()
            .map(|s| s.to_string_lossy())
            .unwrap_or_default();

        let (position, length) = match chosen.GetTimelineProperties() {
            Ok(timeline) => {
                let start = timeline
                    .StartTime()
                    .map(|t| t.Duration as f64 / HUNDRED_NS_PER_SEC)
                    .unwrap_or(0.0);
                let end = timeline
                    .EndTime()
                    .map(|t| t.Duration as f64 / HUNDRED_NS_PER_SEC)
                    .unwrap_or(0.0);
                let pos = timeline
                    .Position()
                    .map(|t| t.Duration as f64 / HUNDRED_NS_PER_SEC)
                    .unwrap_or(0.0);
                let len = (end - start).max(0.0);
                let rel_pos = (pos - start).max(0.0);
                (rel_pos, len)
            }
            Err(_) => (0.0, 0.0),
        };

        let progress = compute_progress(position, length);
        let art_url = read_thumbnail(&chosen, art_cache);

        PollResult {
            track: TrackInfo {
                artist,
                title,
                album,
                status: status_str.to_string(),
                position,
                length,
                progress,
                art_url,
                update_interval: update_interval_ms,
                timestamp: current_unix_timestamp(),
                player: player_name,
            },
            players: detected,
        }
    }
}
