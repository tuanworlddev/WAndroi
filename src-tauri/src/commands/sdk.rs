use std::sync::Mutex;
use tauri::State;

use crate::core::android_sdk::{detect, DetectionEnv, SdkStatus};
use crate::core::config::{self, Config};
use crate::core::db::Db;
use crate::core::error::{Error, Result};

/// App-wide shared state managed by Tauri.
pub struct AppState {
    pub config: Mutex<Config>,
    pub sdk: Mutex<Option<SdkStatus>>,
    pub db: Db,
}

impl AppState {
    pub fn new() -> Self {
        Self {
            config: Mutex::new(config::load()),
            sdk: Mutex::new(None),
            db: Db::open_default().expect("failed to open ~/.wandroid/wandroid.db"),
        }
    }

    /// Current SDK status, detecting on first use.
    pub fn sdk_status(&self) -> SdkStatus {
        {
            let cached = self.sdk.lock().unwrap();
            if let Some(s) = cached.as_ref() {
                return s.clone();
            }
        }
        self.redetect()
    }

    pub fn redetect(&self) -> SdkStatus {
        let sdk_path = self.config.lock().unwrap().sdk_path.clone();
        let status = detect(&DetectionEnv::from_process(sdk_path));
        *self.sdk.lock().unwrap() = Some(status.clone());
        status
    }

    /// ADB client bound to the detected SDK.
    pub fn adb(&self) -> Result<crate::core::adb::Adb> {
        Ok(crate::core::adb::Adb::new(self.tool("adb")?))
    }

    /// AVD manager bound to the detected SDK.
    pub fn avd_manager(&self) -> Result<crate::core::avd_manager::AvdManager> {
        Ok(crate::core::avd_manager::AvdManager {
            avdmanager_path: self.tool("avdmanager")?,
            sdkmanager_path: self.tool("sdkmanager")?,
            emulator_path: self.tool("emulator")?,
        })
    }

    /// Serial of a running instance, or a friendly error.
    pub fn serial_of(&self, instance_id: &str) -> Result<String> {
        let inst = self.db.get_instance(instance_id)?;
        inst.adb_serial.ok_or(Error::AdbOffline {
            serial: format!("instance {} has no adb serial (not running?)", inst.name),
        })
    }

    /// Absolute path of a required SDK binary, or a friendly error.
    pub fn tool(&self, name: &str) -> Result<String> {
        let status = self.sdk_status();
        let bin = match name {
            "adb" => &status.adb,
            "emulator" => &status.emulator,
            "avdmanager" => &status.avdmanager,
            "sdkmanager" => &status.sdkmanager,
            _ => return Err(Error::Other(format!("unknown tool {name}"))),
        };
        bin.path.clone().ok_or_else(|| match status.sdk_root {
            None => Error::SdkNotFound,
            Some(_) => Error::ToolMissing {
                tool: name.into(),
                hint: match name {
                    "avdmanager" | "sdkmanager" => {
                        "Install the Android command-line tools (Settings → Android SDK)."
                            .to_string()
                    }
                    _ => "Reinstall the component with Android Studio's SDK Manager.".to_string(),
                },
            },
        })
    }
}

#[tauri::command]
pub fn get_android_sdk_status(state: State<'_, AppState>) -> SdkStatus {
    state.sdk_status()
}

#[tauri::command]
pub fn refresh_android_sdk_status(state: State<'_, AppState>) -> SdkStatus {
    state.redetect()
}

#[tauri::command]
pub fn set_android_sdk_path(state: State<'_, AppState>, path: Option<String>) -> Result<SdkStatus> {
    {
        let mut cfg = state.config.lock().unwrap();
        cfg.sdk_path = path.filter(|p| !p.trim().is_empty());
        config::save(&cfg)?;
    }
    Ok(state.redetect())
}
