use std::env;
use std::fs;
use std::path::PathBuf;

/// Fallback ABI version: OBS 33.0.0 (`MAKE_SEMANTIC_VERSION(33, 0, 0)`).
const FALLBACK_OBS_API_VER: u32 = make_semantic_version(33, 0, 0);

const fn make_semantic_version(major: u32, minor: u32, patch: u32) -> u32 {
    ((major & 0xFF) << 24) | ((minor & 0xFF) << 16) | (patch & 0xFFFF)
}

fn parse_version_str(raw: &str) -> Option<u32> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }

    if let Some(hex) = trimmed.strip_prefix("0x").or_else(|| trimmed.strip_prefix("0X")) {
        return u32::from_str_radix(hex, 16).ok();
    }

    let parts: Vec<&str> = trimmed.split('.').collect();
    if parts.len() == 1 {
        return trimmed.parse::<u32>().ok();
    }

    if parts.len() == 2 || parts.len() == 3 {
        let major: u32 = parts[0].parse().ok()?;
        let minor: u32 = parts[1].parse().ok()?;
        let patch: u32 = if parts.len() == 3 {
            // Strip any pre-release suffix like "33.0.3-rc1"
            let patch_part = parts[2].split(['-', '+']).next().unwrap_or("0");
            patch_part.parse().ok()?
        } else {
            0
        };
        return Some(make_semantic_version(major, minor, patch));
    }

    None
}

fn resolve_obs_api_ver() -> u32 {
    if let Ok(env_ver) = env::var("LIBOBS_API_VER") {
        if let Some(parsed) = parse_version_str(&env_ver) {
            return parsed;
        }
        println!(
            "cargo:warning=Invalid LIBOBS_API_VER='{}', falling back",
            env_ver
        );
    }

    if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("linux") {
        // Probe version metadata only; never link libobs directly so the plugin
        // remains portable across OBS 33.0+ releases.
        if let Ok(lib) = pkg_config::Config::new()
            .cargo_metadata(false)
            .probe("libobs")
        {
            if let Some(parsed) = parse_version_str(&lib.version) {
                return parsed;
            }
        }
    }

    FALLBACK_OBS_API_VER
}

fn main() {
    println!("cargo:rerun-if-env-changed=LIBOBS_API_VER");

    let api_ver = resolve_obs_api_ver();
    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR must be set"));
    let dest = out_dir.join("obs_ver.rs");
    let contents = format!("pub const LIBOBS_API_VER: u32 = 0x{api_ver:08X};\n");
    fs::write(&dest, contents).expect("failed to write obs_ver.rs");
}
