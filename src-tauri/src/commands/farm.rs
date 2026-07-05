//! Auto Farm Management commands + background loop runner.
//!
//! The pure tier/selection engine lives in [`crate::core::background_loop`];
//! this is the app-integrated shell: the 30 s loop thread, the park/wake
//! actions that touch the DB + snapshots, and the Tauri commands the UI drives.
//! Off by default — the loop no-ops until the user flips the toggle.

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use tauri::{AppHandle, Emitter, Manager};

use super::sdk::AppState;
use crate::core::background_loop::{self as farm, FarmStatus, FarmTier};
use crate::core::db::{Instance, InstanceUpdate};
use crate::core::error::{Error, Result};
use crate::core::{container_android, snapshot_manager, vnc_video};

/// Running Lightweight (microVM) instances — the only ones the farm parks.
fn running_microvms(state: &AppState) -> Vec<Instance> {
    state
        .db
        .list_instances()
        .unwrap_or_default()
        .into_iter()
        .filter(|i| i.status == "running" && i.engine_type == "microvm")
        .collect()
}

fn parked_ids(state: &AppState) -> Vec<String> {
    state
        .db
        .list_instances()
        .unwrap_or_default()
        .into_iter()
        .filter(|i| i.status == "parked")
        .map(|i| i.id)
        .collect()
}

/// Instance ids whose display is currently being viewed (an active VNC stream).
/// An open display keeps an instance in the Active tier — never parked.
fn open_display_ids(running: &[Instance]) -> Vec<String> {
    running
        .iter()
        .filter(|i| vnc_video::get_stream(&i.id).is_some())
        .map(|i| i.id.clone())
        .collect()
}

/// Park one running instance: **snapshot first** (a park that can't be woken is
/// worse than no park — if the save fails we leave it running), then stop the VM
/// and mark it `parked`. Mirrors the manual-stop suspend path.
fn park_one(app: &AppHandle, inst: &Instance) -> Result<()> {
    // The snapshot IS the way back. If it fails, do not park.
    snapshot_manager::save(&inst.avd_name, false).map_err(|e| {
        Error::Other(format!(
            "snapshot of {} failed, not parking: {e}",
            inst.name
        ))
    })?;
    if let Some(serial) = &inst.adb_serial {
        let _ = container_android::adb_disconnect(serial);
    }
    container_android::stop(&inst.avd_name);
    vnc_video::stop_stream(&inst.id);
    let state = app.state::<AppState>();
    state.db.update_instance(
        &inst.id,
        &InstanceUpdate {
            status: Some("parked".into()),
            adb_serial: Some(None),
            ..Default::default()
        },
    )?;
    farm::forget(&inst.id);
    let _ = app.emit("instances-changed", ());
    log::info!(target: "farm", "parked {} (snapshot + stop)", inst.name);
    Ok(())
}

/// One loop tick: while enabled AND the host is over the parking trigger, park
/// the least-recently-used Idle instance, re-check, and stop when relieved.
/// Instances whose snapshot fails are skipped for the rest of the tick so a
/// broken one can't spin the loop.
pub fn farm_tick(app: &AppHandle) {
    if !farm::is_enabled() {
        return;
    }
    let mut mem = crate::core::density_scheduler::MemFacts::read_live();
    if !farm::should_park(&mem) {
        return;
    }
    let state = app.state::<AppState>();
    let mut skip: HashSet<String> = HashSet::new();
    // Bound iterations by the running count so a pathological state can't loop.
    for _ in 0..64 {
        if farm::relieved(&mem) {
            break;
        }
        let running = running_microvms(&state);
        let opens = open_display_ids(&running);
        let ids: Vec<String> = running
            .iter()
            .map(|i| i.id.clone())
            .filter(|id| !skip.contains(id))
            .collect();
        let cands = farm::candidates(&ids, &opens, Instant::now());
        let Some(victim) = farm::pick_park_victim(&cands) else {
            break; // no Idle left
        };
        let Some(inst) = running.into_iter().find(|i| i.id == victim) else {
            break;
        };
        match park_one(app, &inst) {
            Ok(()) => {}
            Err(e) => {
                log::warn!(target: "farm", "{e}");
                skip.insert(victim); // don't reconsider it this tick
            }
        }
        mem = crate::core::density_scheduler::MemFacts::read_live();
    }
}

/// Start the background loop exactly once. It runs regardless of the toggle but
/// no-ops each tick while disabled, so flipping the toggle is instant.
pub fn start_farm_loop(app: AppHandle) {
    static STARTED: AtomicBool = AtomicBool::new(false);
    if STARTED.swap(true, Ordering::SeqCst) {
        return;
    }
    std::thread::Builder::new()
        .name("farm-loop".into())
        .spawn(move || loop {
            std::thread::sleep(farm::TICK);
            farm_tick(&app);
        })
        .ok();
}

// ---- commands -------------------------------------------------------------

/// Turn auto farm management on/off (opt-in; default off).
#[tauri::command]
pub fn set_farm_toggle(app: AppHandle, enabled: bool) -> Result<()> {
    farm::set_enabled(enabled);
    log::info!(target: "farm", "auto farm management {}", if enabled { "ON" } else { "OFF" });
    let _ = app.emit("farm-changed", ());
    Ok(())
}

/// Live farm status for the DensityLab panel.
#[tauri::command]
pub fn get_farm_status(state: tauri::State<'_, AppState>) -> Result<FarmStatus> {
    let running = running_microvms(&state);
    let running_ids: Vec<String> = running.iter().map(|i| i.id.clone()).collect();
    let opens = open_display_ids(&running);
    let parked = parked_ids(&state);
    Ok(farm::status(&running_ids, &parked, &opens))
}

/// Per-instance tiers (id → "active"/"idle"/"parked") for badging. The UI
/// merges this onto the instance list.
#[tauri::command]
pub fn get_farm_tiers(state: tauri::State<'_, AppState>) -> Result<Vec<(String, FarmTier)>> {
    let running = running_microvms(&state);
    let running_ids: Vec<String> = running.iter().map(|i| i.id.clone()).collect();
    let opens = open_display_ids(&running);
    let parked = parked_ids(&state);
    Ok(farm::tiers_for(
        &running_ids,
        &parked,
        &opens,
        Instant::now(),
    ))
}

/// Record an interaction with `id` (called by the UI while a Display view is
/// open, and by backend interaction points). Keeps it in the Active tier.
#[tauri::command]
pub fn mark_instance_interaction(id: String) -> Result<()> {
    farm::mark_interaction(&id);
    Ok(())
}
