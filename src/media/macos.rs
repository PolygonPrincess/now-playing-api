use super::{
    compute_progress, current_unix_timestamp, is_browser_identity, resolve_art_url,
    should_ignore_player, ArtworkCache, DetectedPlayer, MediaBackend, PlayerCandidate,
    PlayerSelector, PollResult, TrackInfo,
};
use crate::config::Config;
use serde::Deserialize;
use std::process::Command;

const JXA_SCRIPT: &str = r#"
(function () {
    const se = Application("System Events");
    const running = se.processes.name();
    const out = [];

    function queryApp(name, isSpotify) {
        if (!running.includes(name)) return;
        try {
            const app = Application(name);
            const state = String(app.playerState());
            if (state !== "playing" && state !== "paused") return;
            const track = app.currentTrack();
            const rawLen = Number(track.duration()) || 0;
            const length = isSpotify ? rawLen / 1000.0 : rawLen;
            const position = Number(app.playerPosition()) || 0;
            let artUrl = "";
            if (isSpotify) {
                try { artUrl = String(track.artworkUrl() || ""); } catch (_) {}
            }
            out.push({
                player: name.toLowerCase(),
                status: state === "playing" ? "Playing" : "Paused",
                artist: String(track.artist() || ""),
                title: String(track.name() || ""),
                album: String(track.album() || ""),
                position: position,
                length: length,
                artUrl: artUrl
            });
        } catch (_) {}
    }

    queryApp("Music", false);
    queryApp("Spotify", true);
    return JSON.stringify(out);
})();
"#;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct JxaCandidate {
    player: String,
    status: String,
    artist: String,
    title: String,
    album: String,
    position: f64,
    length: f64,
    art_url: String,
}

pub struct MacOsBackend {
    selector: PlayerSelector,
    warned_osascript: bool,
}

impl MacOsBackend {
    pub fn new() -> Self {
        Self {
            selector: PlayerSelector::new(),
            warned_osascript: false,
        }
    }
}

impl MediaBackend for MacOsBackend {
    fn poll(&mut self, config: &Config, art_cache: &ArtworkCache) -> PollResult {
        let update_interval_ms = config.update_interval_ms();

        let output = match Command::new("osascript")
            .args(["-l", "JavaScript", "-e", JXA_SCRIPT])
            .output()
        {
            Ok(out) => out,
            Err(err) => {
                if !self.warned_osascript {
                    tracing::warn!(error = %err, "Failed to run osascript for macOS media backend");
                    self.warned_osascript = true;
                }
                return PollResult {
                    track: TrackInfo::stopped(update_interval_ms),
                    players: Vec::new(),
                };
            }
        };

        if !output.status.success() {
            if !self.warned_osascript {
                let stderr = String::from_utf8_lossy(&output.stderr);
                tracing::warn!(stderr = %stderr.trim(), "osascript returned non-zero status");
                self.warned_osascript = true;
            }
            return PollResult {
                track: TrackInfo::stopped(update_interval_ms),
                players: Vec::new(),
            };
        }

        let raw_candidates: Vec<JxaCandidate> = match serde_json::from_slice(&output.stdout) {
            Ok(parsed) => parsed,
            Err(err) => {
                tracing::debug!(error = %err, "Failed to parse JXA media output");
                return PollResult {
                    track: TrackInfo::stopped(update_interval_ms),
                    players: Vec::new(),
                };
            }
        };

        let mut detected: Vec<DetectedPlayer> = Vec::new();
        let mut candidates: Vec<PlayerCandidate<JxaCandidate>> = Vec::new();

        for c in raw_candidates {
            let ignored = should_ignore_player(&c.player, &c.player, config);
            let is_browser = is_browser_identity(&c.player, &c.player);
            let is_playing_opt = match c.status.as_str() {
                "Playing" => Some(true),
                "Paused" => Some(false),
                _ => None,
            };

            detected.push(DetectedPlayer {
                name: c.player.clone(),
                id: c.player.clone(),
                status: c.status.clone(),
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
                id: c.player.clone(),
                is_playing,
                is_browser,
                payload: c,
            });
        }

        let Some((chosen, status_str)) = self
            .selector
            .select(candidates, config.prefer_dedicated_players)
        else {
            return PollResult {
                track: TrackInfo::stopped(update_interval_ms),
                players: detected,
            };
        };

        for p in &mut detected {
            if p.id == chosen.player {
                p.active = true;
                break;
            }
        }

        let progress = compute_progress(chosen.position, chosen.length);
        let art_url = resolve_art_url(&chosen.art_url, art_cache);

        PollResult {
            track: TrackInfo {
                artist: chosen.artist,
                title: chosen.title,
                album: chosen.album,
                status: status_str.to_string(),
                position: chosen.position,
                length: chosen.length,
                progress,
                art_url,
                update_interval: update_interval_ms,
                timestamp: current_unix_timestamp(),
                player: chosen.player,
            },
            players: detected,
        }
    }
}
