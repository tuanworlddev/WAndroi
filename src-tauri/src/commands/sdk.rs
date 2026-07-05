use serde::Serialize;
use std::sync::Mutex;
use tauri::{AppHandle, Emitter, Manager, State};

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

    /// ADB client bound to the internal SDK.
    pub fn adb(&self) -> Result<Adb> {
        let bin = paths::adb_bin();
        if !bin.is_file() {
            return Err(Error::Other(
                "WAndroid is still setting up its Android tools — one moment".into(),
            ));
        }
        Ok(Adb::new(bin.to_string_lossy().into_owned()))
    }

    pub fn emulator_bin(&self) -> Result<String> {
        let bin = paths::emulator_bin();
        if !bin.is_file() {
            return Err(Error::Other(
                "the emulator is not installed yet — run setup from the Dashboard".into(),
            ));
        }
        Ok(bin.to_string_lossy().into_owned())
    }

    /// Serial of a running instance, or a friendly error.
    pub fn serial_of(&self, instance_id: &str) -> Result<String> {
        let inst = self.db.get_instance(instance_id)?;
        inst.adb_serial.ok_or(Error::AdbOffline {
            serial: format!("instance {} has no adb serial (not running?)", inst.name),
        })
    }

    /// Engine backing an instance ("qemu" or "microvm").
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
        if let Some(ip) =
            crate::core::microvm::status(&inst.avd_name).and_then(|vm| vm.guest_ip)
        {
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

#[derive(Clone, Serialize)]
pub struct SetupProgress {
    pub component: String,
    pub phase: String, // "copying" | "downloading" | "unzipping" | "done" | "error"
    pub percent: u8,
}

fn emit_setup(app: &AppHandle, component: &str, phase: &str, percent: u8) {
    let _ = app.emit(
        "setup-progress",
        SetupProgress {
            component: component.into(),
            phase: phase.into(),
            percent,
        },
    );
}

#[tauri::command]
pub fn get_sdk_status() -> InternalSdkStatus {
    sdk_internal::status()
}

/// Record license acceptance (required before any download from Google).
#[tauri::command]
pub fn accept_licenses(state: State<'_, AppState>) -> Result<()> {
    let mut cfg = state.config.lock().unwrap();
    cfg.licenses_accepted = true;
    config::save(&cfg)
}

/// First-run setup: install emulator/platform-tools/system image from the
/// app bundle (instant) or Google's repository (needs license acceptance).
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

        // Downloads require accepted licenses; a complete bundle needs none.
        let status = sdk_internal::status();
        let bundle_covers_everything = status.bundle_available && status.bundle_has_image;
        if !status.ready && !bundle_covers_everything && !state.licenses_accepted() {
            *state.setup_running.lock().unwrap() = false;
            return Err(Error::Other(
                "please accept the Android SDK license terms first".into(),
            ));
        }

        let app2 = app.clone();
        let result = sdk_internal::run_setup(&mut |component, phase, pct| {
            emit_setup(&app2, component, phase, pct);
        });

        *state.setup_running.lock().unwrap() = false;
        match &result {
            Ok(status) => {
                // First-run bonus: a ready-to-start sample device.
                if status.ready {
                    match super::devices::ensure_sample_device(&state.db) {
                        Ok(Some(inst)) => {
                            log::info!(target: "setup", "sample device ready: {}", inst.name);
                            let _ = app.emit("instances-changed", ());
                        }
                        Ok(None) => {}
                        Err(e) => log::warn!(target: "setup", "sample device failed: {e}"),
                    }
                }
                emit_setup(&app, "all", "done", 100);
            }
            Err(e) => {
                log::warn!(target: "setup", "setup failed: {e}");
                emit_setup(&app, "all", "error", 0);
            }
        }
        result
    })
    .await
    .map_err(|e| Error::Other(e.to_string()))?
}

/// Download an additional system image (from the Create Device picker).
#[tauri::command]
pub async fn download_system_image(app: AppHandle, package: String) -> Result<()> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        if !state.licenses_accepted() {
            return Err(Error::Other(
                "please accept the Android SDK license terms first".into(),
            ));
        }
        let app2 = app.clone();
        sdk_internal::download_image(&package, &mut |component, phase, pct| {
            emit_setup(&app2, component, phase, pct);
        })
    })
    .await
    .map_err(|e| Error::Other(e.to_string()))?
}
