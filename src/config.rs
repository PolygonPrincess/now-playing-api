use serde::{Deserialize, Serialize};
use std::fs;
use std::net::{IpAddr, Ipv6Addr};
use std::path::{Path, PathBuf};
use std::time::Duration;

const DEFAULT_HOST: &str = "127.0.0.1";
const DEFAULT_PORT: u16 = 8080;
const DEFAULT_INTERVAL_SECS: f64 = 1.0;
pub const MIN_INTERVAL_SECS: f64 = 0.1;
pub const MAX_INTERVAL_SECS: f64 = 60.0;

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq)]
#[serde(default)]
pub struct Config {
    pub host: String,
    pub port: u16,
    pub interval: f64,
    pub ignored_players: Vec<String>,
    pub allowed_players: Vec<String>,
    pub ignore_browsers: bool,
    pub prefer_dedicated_players: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            host: DEFAULT_HOST.to_string(),
            port: DEFAULT_PORT,
            interval: DEFAULT_INTERVAL_SECS,
            ignored_players: Vec::new(),
            allowed_players: Vec::new(),
            ignore_browsers: false,
            prefer_dedicated_players: true,
        }
    }
}

impl Config {
    /// Returns the OBS plugin config path. When running inside OBS Studio, uses
    /// `obs_module_get_config_path` (which respects Windows Portable Mode and
    /// Flatpak sandboxes), falling back to `<config_dir>/obs-studio/plugin_config/obs-now-playing-api/config.toml`.
    pub fn config_path() -> Option<PathBuf> {
        if let Some(path) = crate::obs_ffi::obs_module_config_path(b"config.toml\0") {
            return Some(path);
        }
        dirs::config_dir().map(|dir| {
            dir.join("obs-studio")
                .join("plugin_config")
                .join("obs-now-playing-api")
                .join("config.toml")
        })
    }

    /// Loads configuration from the default OBS plugin config path, falling back
    /// silently to defaults if the file does not exist.
    pub fn load() -> Self {
        match Self::config_path() {
            Some(path) => Self::load_from_path(&path),
            None => {
                tracing::debug!("Could not determine config directory; using default config");
                Self::default()
            }
        }
    }

    /// Loads configuration from an explicit path, falling back to defaults on
    /// missing or malformed files.
    pub fn load_from_path(path: &Path) -> Self {
        if !path.exists() {
            tracing::debug!(path = %path.display(), "Config file not found; using defaults");
            return Self::default();
        }

        let raw = match fs::read_to_string(path) {
            Ok(content) => content,
            Err(err) => {
                tracing::warn!(path = %path.display(), error = %err, "Failed to read config.toml; using defaults");
                return Self::default();
            }
        };

        match toml::from_str::<Config>(&raw) {
            Ok(mut cfg) => {
                cfg.sanitize();
                cfg
            }
            Err(err) => {
                tracing::warn!(path = %path.display(), error = %err, "Failed to parse config.toml; using defaults");
                Self::default()
            }
        }
    }

    pub fn sanitize(&mut self) {
        self.host = self.host.trim().to_string();
        if !is_valid_host(&self.host) {
            tracing::warn!(
                host = %self.host,
                fallback = DEFAULT_HOST,
                "Invalid host in config; falling back to default"
            );
            self.host = DEFAULT_HOST.to_string();
        }
        if self.port == 0 {
            self.port = DEFAULT_PORT;
        }
        if !self.interval.is_finite() || self.interval <= 0.0 {
            self.interval = DEFAULT_INTERVAL_SECS;
        } else {
            self.interval = self.interval.clamp(MIN_INTERVAL_SECS, MAX_INTERVAL_SECS);
        }
        self.ignored_players = self
            .ignored_players
            .iter()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
        self.allowed_players = self
            .allowed_players
            .iter()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
    }

    /// Saves configuration to the default OBS plugin config path.
    pub fn save(&self) -> Result<PathBuf, String> {
        let Some(path) = Self::config_path() else {
            return Err("Could not determine config directory".to_string());
        };
        self.save_to_path(&path)?;
        Ok(path)
    }

    /// Saves configuration to an explicit TOML path, creating parent directories if needed.
    pub fn save_to_path(&self, path: &Path) -> Result<(), String> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("Failed to create config directory {}: {e}", parent.display()))?;
        }

        let mut sanitized = self.clone();
        sanitized.sanitize();
        let toml_str = toml::to_string_pretty(&sanitized)
            .map_err(|e| format!("Failed to serialize config: {e}"))?;

        fs::write(path, toml_str)
            .map_err(|e| format!("Failed to write config {}: {e}", path.display()))
    }

    pub fn poll_duration(&self) -> Duration {
        let secs = if self.interval.is_finite() && self.interval > 0.0 {
            self.interval.clamp(MIN_INTERVAL_SECS, MAX_INTERVAL_SECS)
        } else {
            DEFAULT_INTERVAL_SECS
        };
        Duration::from_secs_f64(secs)
    }

    pub fn update_interval_ms(&self) -> u64 {
        (self.poll_duration().as_secs_f64() * 1000.0).round() as u64
    }
}

pub fn format_bind_address(host: &str, port: u16) -> String {
    if host.contains(':') && !(host.starts_with('[') && host.ends_with(']')) {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    }
}

fn is_valid_host(host: &str) -> bool {
    if host.is_empty() || host.len() > 253 {
        return false;
    }
    if host.parse::<IpAddr>().is_ok() {
        return true;
    }
    if let Some(inner) = host.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
        return inner.parse::<Ipv6Addr>().is_ok();
    }
    if host.eq_ignore_ascii_case("localhost") {
        return true;
    }

    let labels: Vec<&str> = host.split('.').collect();
    if labels.iter().any(|label| {
        label.is_empty()
            || label.len() > 63
            || label.starts_with('-')
            || label.ends_with('-')
            || !label.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
    }) {
        return false;
    }

    // Reject malformed numeric IPv4-like strings such as "127.0.0.999".
    if let Some(last) = labels.last() {
        if last.bytes().all(|b| b.is_ascii_digit()) {
            return false;
        }
    }

    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use tempfile::NamedTempFile;

    #[test]
    fn defaults_match_spec() {
        let cfg = Config::default();
        assert_eq!(cfg.host, "127.0.0.1");
        assert_eq!(cfg.port, 8080);
        assert!((cfg.interval - 1.0).abs() < f64::EPSILON);
        assert!(cfg.ignored_players.is_empty());
        assert!(cfg.allowed_players.is_empty());
        assert!(!cfg.ignore_browsers);
        assert!(cfg.prefer_dedicated_players);
        assert_eq!(cfg.update_interval_ms(), 1000);
    }

    #[test]
    fn missing_file_returns_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("does-not-exist.toml");
        let cfg = Config::load_from_path(&missing);
        assert_eq!(cfg, Config::default());
    }

    #[test]
    fn partial_toml_overrides_only_specified_fields() {
        let mut file = NamedTempFile::new().unwrap();
        writeln!(
            file,
            r#"
port = 9090
ignored_players = ["firefox", "Chromium"]
ignore_browsers = true
prefer_dedicated_players = false
"#
        )
        .unwrap();

        let cfg = Config::load_from_path(file.path());
        assert_eq!(cfg.host, "127.0.0.1");
        assert_eq!(cfg.port, 9090);
        assert!((cfg.interval - 1.0).abs() < f64::EPSILON);
        assert_eq!(cfg.ignored_players, vec!["firefox", "Chromium"]);
        assert!(cfg.allowed_players.is_empty());
        assert!(cfg.ignore_browsers);
        assert!(!cfg.prefer_dedicated_players);
    }

    #[test]
    fn invalid_toml_falls_back_to_defaults() {
        let mut file = NamedTempFile::new().unwrap();
        writeln!(file, "port = [not a valid port").unwrap();

        let cfg = Config::load_from_path(file.path());
        assert_eq!(cfg, Config::default());
    }

    #[test]
    fn interval_is_sanitized_and_clamped() {
        let mut file = NamedTempFile::new().unwrap();
        writeln!(file, "interval = -5.0").unwrap();
        let cfg = Config::load_from_path(file.path());
        assert!((cfg.interval - 1.0).abs() < f64::EPSILON);

        let mut file_low = NamedTempFile::new().unwrap();
        writeln!(file_low, "interval = 0.01").unwrap();
        let cfg_low = Config::load_from_path(file_low.path());
        assert!((cfg_low.interval - 0.1).abs() < f64::EPSILON);
        assert_eq!(cfg_low.update_interval_ms(), 100);

        let mut file_high = NamedTempFile::new().unwrap();
        writeln!(file_high, "interval = 120.0").unwrap();
        let cfg_high = Config::load_from_path(file_high.path());
        assert!((cfg_high.interval - 60.0).abs() < f64::EPSILON);
    }

    #[test]
    fn save_and_reload_round_trips_all_fields() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nested").join("config.toml");

        let cfg = Config {
            host: "0.0.0.0".to_string(),
            port: 9123,
            interval: 0.5,
            ignored_players: vec!["vlc".to_string(), "mpv".to_string()],
            allowed_players: vec!["spotify".to_string(), "cider".to_string()],
            ignore_browsers: true,
            prefer_dedicated_players: false,
        };

        cfg.save_to_path(&path).unwrap();
        let reloaded = Config::load_from_path(&path);
        assert_eq!(reloaded, cfg);
    }

    #[test]
    fn allowed_players_sanitizes_whitespace_and_empty_entries() {
        let mut cfg = Config {
            allowed_players: vec![
                "  spotify ".to_string(),
                "".to_string(),
                "   ".to_string(),
                "firefox".to_string(),
            ],
            ..Config::default()
        };
        cfg.sanitize();
        assert_eq!(cfg.allowed_players, vec!["spotify", "firefox"]);
    }

    #[test]
    fn v01_toml_without_allowed_players_loads_cleanly() {
        let mut file = NamedTempFile::new().unwrap();
        writeln!(
            file,
            r#"
host = "0.0.0.0"
port = 8081
interval = 0.5
ignored_players = ["mpv"]
ignore_browsers = true
prefer_dedicated_players = false
"#
        )
        .unwrap();

        let cfg = Config::load_from_path(file.path());
        assert_eq!(cfg.host, "0.0.0.0");
        assert_eq!(cfg.port, 8081);
        assert!(cfg.allowed_players.is_empty());
        assert_eq!(cfg.ignored_players, vec!["mpv"]);
        assert!(cfg.ignore_browsers);
        assert!(!cfg.prefer_dedicated_players);
    }

    #[test]
    fn host_validation_preserves_valid_and_falls_back_on_invalid() {
        for invalid in [
            "",
            "   ",
            "http://127.0.0.1",
            "127.0.0.1:8080",
            "bad host",
            "127.0.0.999",
            "-leading.dash",
        ] {
            let mut cfg = Config {
                host: invalid.to_string(),
                ..Config::default()
            };
            cfg.sanitize();
            assert_eq!(cfg.host, "127.0.0.1", "expected fallback for {invalid:?}");
        }

        for valid in ["127.0.0.1", "0.0.0.0", "::1", "[::1]", "localhost", "my-host.local"] {
            let mut cfg = Config {
                host: valid.to_string(),
                ..Config::default()
            };
            cfg.sanitize();
            assert_eq!(cfg.host, valid, "expected valid host preserved for {valid:?}");
        }
    }

    #[test]
    fn format_bind_address_handles_ipv4_ipv6_and_hostnames() {
        assert_eq!(format_bind_address("127.0.0.1", 8080), "127.0.0.1:8080");
        assert_eq!(format_bind_address("localhost", 8080), "localhost:8080");
        assert_eq!(format_bind_address("::1", 8080), "[::1]:8080");
        assert_eq!(format_bind_address("[::1]", 8080), "[::1]:8080");
        assert_eq!(format_bind_address("::", 9000), "[::]:9000");
    }
}
