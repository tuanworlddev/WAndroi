use serde::{Deserialize, Serialize};
use std::path::PathBuf;

use super::error::Result;
use super::paths;

/// Persistent app configuration, stored as TOML in the app data directory.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Config {
    #[serde(default)]
    pub defaults: Defaults,
    /// User accepted the Android SDK / system-image license terms (required
    /// before WAndroid downloads components from Google's repository).
    #[serde(default)]
    pub licenses_accepted: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Defaults {
    pub ram_mb: u32,
    pub cpu_cores: u32,
    pub resolution_width: u32,
    pub resolution_height: u32,
    pub dpi: u32,
    pub gpu_mode: String,
}

impl Default for Defaults {
    fn default() -> Self {
        Self {
            ram_mb: 4096,
            cpu_cores: 4,
            resolution_width: 1080,
            resolution_height: 1920,
            dpi: 420,
            gpu_mode: "host".into(),
        }
    }
}

pub fn wandroid_dir() -> PathBuf {
    paths::data_dir()
}

pub fn load() -> Config {
    match std::fs::read_to_string(paths::config_path()) {
        Ok(text) => toml::from_str(&text).unwrap_or_default(),
        Err(_) => Config::default(),
    }
}

pub fn save(config: &Config) -> Result<()> {
    std::fs::create_dir_all(paths::data_dir())?;
    let text = toml::to_string_pretty(config)
        .map_err(|e| super::error::Error::Other(format!("config serialize: {e}")))?;
    std::fs::write(paths::config_path(), text)?;
    Ok(())
}
