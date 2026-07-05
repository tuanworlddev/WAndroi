//! Suspend/resume snapshots for Lightweight (microVM) instances — the
//! sub-second start path (see core/snapshot_manager.rs). QEMU instances have
//! their own AVD snapshot story and are rejected here.

use tauri::{AppHandle, Emitter, Manager};

use super::sdk::AppState;
use crate::core::db::{Instance, InstanceUpdate};
use crate::core::error::{Error, Result};
use crate::core::snapshot_manager::{self, SnapshotStatus};
use crate::core::{container_android, vnc_video};

fn microvm_instance(state: &AppState, id: &str) -> Result<Instance> {
    let inst = state.db.get_instance(id)?;
    if inst.engine_type != "microvm" {
        return Err(Error::Other(
            "snapshots are a Lightweight-instance feature".into(),
        ));
    }
    Ok(inst)
}

/// Snapshot presence/freshness for an instance card.
#[tauri::command]
pub async fn has_snapshot(app: AppHandle, id: String) -> Result<SnapshotStatus> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let inst = microvm_instance(&state, &id)?;
        Ok(snapshot_manager::status(&inst.avd_name))
    })
    .await
    .map_err(|e| Error::Other(e.to_string()))?
}

/// Save a snapshot of a RUNNING instance (pauses it for well under a second,
/// then resumes). The snapshot replaces any previous one.
#[tauri::command]
pub async fn save_instance_snapshot(app: AppHandle, id: String) -> Result<SnapshotStatus> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let inst = microvm_instance(&state, &id)?;
        if inst.status != "running" {
            return Err(Error::Other("start the instance first".into()));
        }
        snapshot_manager::save(&inst.avd_name, true)
    })
    .await
    .map_err(|e| Error::Other(e.to_string()))?
}

/// Restore a STOPPED instance from its snapshot (sub-second start). Errors if
/// the snapshot is missing or stale — use start_instance for the cold-boot
/// fallback flow; this command is the explicit "resume exactly this" action.
#[tauri::command]
pub async fn restore_instance_snapshot(app: AppHandle, id: String) -> Result<Instance> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let inst = microvm_instance(&state, &id)?;
        if inst.status == "running" || inst.status == "booting" {
            return Err(Error::Other("instance is already running".into()));
        }
        let vm = container_android::start_from_snapshot(&inst.avd_name, inst.ram_mb as u64)?;
        let updated = state.db.update_instance(
            &id,
            &InstanceUpdate {
                status: Some("running".into()),
                adb_serial: Some(vm.adb_endpoint.clone()),
                ..Default::default()
            },
        )?;
        let _ = app.emit("instances-changed", ());
        Ok(updated)
    })
    .await
    .map_err(|e| Error::Other(e.to_string()))?
}

/// Drop an instance's snapshot (next start cold-boots and re-saves).
#[tauri::command]
pub async fn delete_snapshot(app: AppHandle, id: String) -> Result<()> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let inst = microvm_instance(&state, &id)?;
        // Refuse while a restore/save could be touching the files.
        if inst.status == "booting" {
            return Err(Error::Other("instance is booting".into()));
        }
        vnc_video::stop_stream(&id); // no-op unless streaming
        snapshot_manager::delete(&inst.avd_name)
    })
    .await
    .map_err(|e| Error::Other(e.to_string()))?
}
