//! V1.3 device-like extras: GPS spoofing, notification mirroring control,
//! camera MVP.

use tauri::{AppHandle, Manager};

use super::sdk::AppState;
use crate::core::error::{Error, Result};
use crate::core::notifications;

/// Send a GPS fix to the emulator (console command; emulator-only).
#[tauri::command]
pub async fn set_gps_location(
    app: AppHandle,
    instance_id: String,
    latitude: f64,
    longitude: f64,
) -> Result<()> {
    tauri::async_runtime::spawn_blocking(move || {
        if !(-90.0..=90.0).contains(&latitude) || !(-180.0..=180.0).contains(&longitude) {
            return Err(Error::Other("coordinates out of range".into()));
        }
        let state = app.state::<AppState>();
        let serial = state.serial_of(&instance_id)?;
        // Note: `geo fix` takes LONGITUDE first.
        let adb = state.adb()?;
        crate::core::exec::run_ok(
            &adb.adb_path,
            &[
                "-s",
                &serial,
                "emu",
                "geo",
                "fix",
                &format!("{longitude}"),
                &format!("{latitude}"),
            ],
            None,
        )?;
        log::info!(target: "sensors", "GPS fix {latitude},{longitude} → {serial}");
        Ok(())
    })
    .await
    .map_err(|e| Error::Other(e.to_string()))?
}

/// Open the camera app (emulator virtual scene). Virtual webcam injection is
/// documented as future work in docs/research/virtual-camera-macos.md.
#[tauri::command]
pub async fn open_camera(app: AppHandle, instance_id: String) -> Result<()> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let serial = state.serial_of(&instance_id)?;
        state
            .adb()?
            .shell(
                &serial,
                "am start -a android.media.action.STILL_IMAGE_CAMERA",
            )
            .map(|_| ())
    })
    .await
    .map_err(|e| Error::Other(e.to_string()))?
}

/// Apply notification-mirroring settings and (idempotently) start the poller.
#[tauri::command]
pub fn configure_notification_mirroring(
    app: AppHandle,
    enabled: bool,
    interval_secs: u64,
) -> Result<()> {
    notifications::configure(enabled, interval_secs);
    if enabled {
        let app = app.clone();
        notifications::ensure_mirror(move || {
            let state = app.state::<AppState>();
            state
                .db
                .list_instances()
                .map(|list| {
                    list.into_iter()
                        .filter(|i| i.status == "running")
                        .filter_map(|i| i.adb_serial)
                        .collect()
                })
                .unwrap_or_default()
        });
    }
    Ok(())
}
