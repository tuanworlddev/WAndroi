use serde::{Deserialize, Serialize};
use std::path::PathBuf;

use super::error::Result;

/// Persistent app configuration, stored as TOML at `~/.wandroid/config.toml`.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Config {
    /// User-selected SDK root; overrides auto-detection when set.
    pub sdk_path: Option<String>,
    #[serde(default)]
    pub defaults: Defaults,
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
    dirs::home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".wandroid")
}

pub fn config_path() -> PathBuf {
    wandroid_dir().join("config.toml")
}

pub fn load() -> Config {
    match std::fs::read_to_string(config_path()) {
        Ok(text) => toml::from_str(&text).unwrap_or_default(),
        Err(_) => Config::default(),
    }
}

pub fn save(config: &Config) -> Result<()> {
    let dir = wandroid_dir();
    std::fs::create_dir_all(&dir)?;
    let text = toml::to_string_pretty(config)
        .map_err(|e| super::error::Error::Other(format!("config serialize: {e}")))?;
    std::fs::write(config_path(), text)?;
    Ok(())
}
