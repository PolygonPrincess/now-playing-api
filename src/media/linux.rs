use super::{
    compute_progress, current_unix_timestamp, infer_browser_website, is_browser_identity,
    is_player_allowed, is_player_excluded_as_ignored, resolve_art_url, ArtworkCache,
    DetectedPlayer, MediaBackend, PlayerCandidate, PlayerSelector, PollResult, TrackInfo,
};
use crate::config::Config;
use mpris::{PlaybackStatus, Player, PlayerFinder};

pub struct LinuxBackend {
    finder: Option<PlayerFinder>,
    selector: PlayerSelector,
    warned_dbus: bool,
}

impl LinuxBackend {
    pub fn new() -> Self {
        Self {
            finder: None,
            selector: PlayerSelector::new(),
            warned_dbus: false,
        }
    }

    fn ensure_finder(&mut self) -> Option<&PlayerFinder> {
        if self.finder.is_none() {
            match PlayerFinder::new() {
                Ok(finder) => self.finder = Some(finder),
                Err(err) => {
                    if !self.warned_dbus {
                        tracing::warn!(error = %err, "Failed to connect to D-Bus session bus for MPRIS");
                        self.warned_dbus = true;
                    } else {
                        tracing::debug!(error = %err, "Failed to connect to D-Bus session bus for MPRIS");
                    }
                    return None;
                }
            }
        }
        self.finder.as_ref()
    }
}

fn display_player_name(player: &Player) -> String {
    let identity = player.identity().trim();
    if !identity.is_empty() {
        identity.to_lowercase()
    } else {
        player.bus_name_trimmed().to_lowercase()
    }
}

impl MediaBackend for LinuxBackend {
    fn poll(&mut self, config: &Config, art_cache: &ArtworkCache) -> PollResult {
        let update_interval_ms = config.update_interval_ms();
        let Some(finder) = self.ensure_finder() else {
            return PollResult {
                track: TrackInfo::stopped(update_interval_ms),
                players: Vec::new(),
            };
        };

        let players = match finder.find_all() {
            Ok(list) => {
                self.warned_dbus = false;
                list
            }
            Err(err) => {
                if !self.warned_dbus {
                    tracing::warn!(error = %err, "MPRIS find_all failed; resetting D-Bus finder");
                    self.warned_dbus = true;
                } else {
                    tracing::debug!(error = %err, "MPRIS find_all failed; resetting D-Bus finder");
                }
                self.finder = None;
                self.selector.clear();
                return PollResult {
                    track: TrackInfo::stopped(update_interval_ms),
                    players: Vec::new(),
                };
            }
        };

        let mut detected: Vec<DetectedPlayer> = Vec::new();
        let mut candidates: Vec<PlayerCandidate<(String, Player)>> = Vec::new();

        for player in players {
            let bus_name = player.bus_name().to_string();
            let name = display_player_name(&player);
            let ignored = is_player_excluded_as_ignored(player.identity(), &bus_name, config);
            let allowed = is_player_allowed(player.identity(), &bus_name, &config.allowed_players);
            let is_browser = is_browser_identity(player.identity(), &bus_name);

            let (status_str, is_playing_opt) = match player.get_playback_status() {
                Ok(PlaybackStatus::Playing) => ("Playing", Some(true)),
                Ok(PlaybackStatus::Paused) => ("Paused", Some(false)),
                Ok(PlaybackStatus::Stopped) => ("Stopped", None),
                Err(_) => ("Unknown", None),
            };

            detected.push(DetectedPlayer {
                name,
                id: bus_name.clone(),
                status: status_str.to_string(),
                is_browser,
                ignored,
                allowed,
                active: false,
            });

            if ignored || !allowed {
                continue;
            }
            let Some(is_playing) = is_playing_opt else {
                continue;
            };

            candidates.push(PlayerCandidate {
                id: bus_name.clone(),
                is_playing,
                is_browser,
                payload: (bus_name, player),
            });
        }

        let Some(((chosen_bus, chosen), status_str)) = self
            .selector
            .select(candidates, config.prefer_dedicated_players)
        else {
            return PollResult {
                track: TrackInfo::stopped(update_interval_ms),
                players: detected,
            };
        };

        for p in &mut detected {
            if p.id == chosen_bus {
                p.active = true;
                break;
            }
        }

        let player_name = display_player_name(&chosen);
        let metadata = match chosen.get_metadata() {
            Ok(meta) => meta,
            Err(err) => {
                tracing::debug!(player = %player_name, error = %err, "Failed to read MPRIS metadata");
                return PollResult {
                    track: TrackInfo::stopped(update_interval_ms),
                    players: detected,
                };
            }
        };

        let mut artist = metadata
            .artists()
            .map(|artists| artists.join(", "))
            .unwrap_or_default();
        let title = metadata.title().unwrap_or_default().to_string();
        if artist.trim().is_empty() {
            if let Some(site) = infer_browser_website(&player_name, &title, metadata.url()) {
                artist = site;
            }
        }
        let album = metadata.album_name().unwrap_or_default().to_string();
        let length = metadata.length().map(|d| d.as_secs_f64()).unwrap_or(0.0);
        let position = chosen
            .get_position()
            .map(|d| d.as_secs_f64())
            .unwrap_or(0.0);
        let progress = compute_progress(position, length);
        let art_url = metadata
            .art_url()
            .map(|url| resolve_art_url(url, art_cache))
            .unwrap_or_default();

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
