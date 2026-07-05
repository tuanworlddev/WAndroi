use std::sync::Mutex;
use tauri::{AppHandle, Manager};

use crate::core::adb::Adb;
use crate::core::config::{self, Config};
use crate::core::db::Db;
use crate::core::error::{Error, Result};
use crate::core::paths;
use crate::core::sdk_internal::{self, InternalSdkStatus};

/// App-wide shared state managed by Tauri.
pub struct AppState {
    pub config: Mutex<Config>,
    pub db: Db,
    pub setup_running: Mutex<bool>,
    sync_groups_loaded: Mutex<bool>,
}

impl Default for AppState {
    fn default() -> Self {
        Self::new()
    }
}

impl AppState {
    pub fn new() -> Self {
        Self {
            config: Mutex::new(config::load()),
            db: Db::open_default().expect("failed to open the WAndroid database"),
            setup_running: Mutex::new(false),
            sync_groups_loaded: Mutex::new(false),
        }
    }

    /// ADB client bound to the bundled platform-tools.
    pub fn adb(&self) -> Result<Adb> {
        let bin = paths::adb_bin();
        if !bin.is_file() {
            return Err(Error::Other(
                "WAndroid is still setting up its Android tools — one moment".into(),
            ));
        }
        Ok(Adb::new(bin.to_string_lossy().into_owned()))
    }

    /// Serial of a running instance, or a friendly error.
    pub fn serial_of(&self, instance_id: &str) -> Result<String> {
        let inst = self.db.get_instance(instance_id)?;
        inst.adb_serial.ok_or(Error::AdbOffline {
            serial: format!("instance {} has no adb serial (not running?)", inst.name),
        })
    }

    /// Engine backing an instance (always "microvm" on this build).
    pub fn engine_of(&self, instance_id: &str) -> Result<String> {
        Ok(self.db.get_instance(instance_id)?.engine_type)
    }

    /// For a running microVM, the guest VM IP — wayvnc for the embedded
    /// display listens on `<ip>:5900`. Prefer the VM registry (authoritative;
    /// the adb serial may be a vsock endpoint like `127.0.0.1:<port>` and no
    /// longer carry the VM address), falling back to parsing the serial for
    /// instances adopted from an older app run.
    pub fn microvm_ip_of(&self, instance_id: &str) -> Result<String> {
        let inst = self.db.get_instance(instance_id)?;
        if let Some(ip) = crate::core::microvm::status(&inst.avd_name).and_then(|vm| vm.guest_ip) {
            return Ok(ip);
        }
        let serial = inst.adb_serial.ok_or(Error::AdbOffline {
            serial: format!("instance {} has no adb serial (not running?)", inst.name),
        })?;
        Ok(serial.split(':').next().unwrap_or(&serial).to_string())
    }

    pub fn licenses_accepted(&self) -> bool {
        self.config.lock().unwrap().licenses_accepted
    }

    pub fn ensure_sync_groups_loaded(&self) -> Result<()> {
        let mut loaded = self.sync_groups_loaded.lock().unwrap();
        if !*loaded {
            let groups = self.db.list_sync_groups()?;
            crate::core::sync_manager::replace_groups(groups);
            *loaded = true;
        }
        Ok(())
    }
}

#[tauri::command]
pub fn get_sdk_status() -> InternalSdkStatus {
    sdk_internal::status()
}

/// First-run setup: make the bundled adb available under the data dir. adb
/// always ships in the app, so this is offline and instant — nothing to
/// download and no licenses to accept.
#[tauri::command]
pub async fn run_internal_setup(app: AppHandle) -> Result<InternalSdkStatus> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        {
            let mut running = state.setup_running.lock().unwrap();
            if *running {
                return Err(Error::Other("setup is already running".into()));
            }
            *running = true;
        }
        let result = sdk_internal::run_setup();
        *state.setup_running.lock().unwrap() = false;
        if let Err(e) = &result {
            log::warn!(target: "setup", "setup failed: {e}");
        }
        result
    })
    .await
    .map_err(|e| Error::Other(e.to_string()))?
}
