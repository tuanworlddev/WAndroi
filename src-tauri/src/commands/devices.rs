use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};

use super::sdk::AppState;
use crate::core::container_android;
use crate::core::db::{Instance, InstanceUpdate, NewInstance};
use crate::core::density_scheduler::{self, DensityPolicy, MemFacts};
use crate::core::error::{Error, Result};
use crate::core::{microvm, sync_manager, vnc_video};

/// Notify the frontend that the instance list changed; it re-fetches.
fn emit_changed(app: &AppHandle) {
    let _ = app.emit("instances-changed", ());
}

fn forget_sync_references(state: &AppState, instance_id: &str) -> Result<()> {
    let groups = state.db.forget_instance_from_sync_groups(instance_id)?;
    sync_manager::replace_groups(groups);
    sync_manager::forget_instance(instance_id);
    Ok(())
}

/// Create a lightweight (microVM / Waydroid) instance. Requires the shared base
/// rootfs to be provisioned; the instance gets an instant APFS COW clone of it
/// with its own writable Android `/data`. Stored with `engine_type = "microvm"`
/// and `avd_name` holding the VM id.
#[tauri::command]
pub async fn create_microvm_instance(
    app: AppHandle,
    name: String,
    ram_mb: Option<u32>,
) -> Result<Instance> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        if !container_android::available() {
            return Err(Error::Other(
                "the microVM Android engine is unavailable — the binder kernel \
                 isn't built (build-kernel-android.sh)"
                    .into(),
            ));
        }
        if !crate::core::provisioning::base_provisioned() {
            return Err(Error::Other(
                "the shared base Android rootfs is not provisioned yet — run \
                 provisioning first"
                    .into(),
            ));
        }
        let vm_id = format!("android-{}", &uuid::Uuid::new_v4().to_string()[..8]);
        container_android::clone_base_rootfs(&vm_id)?;
        let instance = state.db.create_instance(&NewInstance {
            name,
            avd_name: vm_id,
            engine_type: "microvm".into(),
            // Waydroid VANILLA = Android 13 / API 33, GAPPS-free.
            android_version: Some("13".into()),
            api_level: Some(33),
            system_image: Some("waydroid;VANILLA;arm64".into()),
            resolution_width: 1024,
            resolution_height: 608,
            dpi: 220,
            // The VZ VM allocation (clamped at boot). Default 1.5 GB — the
            // in-guest zram swap keeps low-RAM instances stable, so the host
            // pays less per instance and more of them fit.
            ram_mb: ram_mb.unwrap_or(1536).clamp(1024, 8192) as i64,
            cpu_cores: 2,
        })?;
        emit_changed(&app);
        Ok(instance)
    })
    .await
    .map_err(|e| Error::Other(e.to_string()))?
}

#[tauri::command]
pub async fn start_instance(app: AppHandle, id: String) -> Result<Instance> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let inst = state.db.get_instance(&id)?;
        if inst.status == "running" || inst.status == "booting" {
            return Ok(inst);
        }
        // Waking a parked instance (auto farm management): the host must be able
        // to take it. When auto-management is on, refuse with a friendly message
        // rather than thrashing; a manual start of a stopped instance is not
        // gated (the user is explicitly asking for it).
        if inst.status == "parked"
            && crate::core::background_loop::is_enabled()
            && !crate::core::background_loop::can_wake()
        {
            return Err(Error::Other(
                "Không đủ RAM để đánh thức máy này. Hãy dừng bớt instance khác.".into(),
            ));
        }
        // Any start is an interaction — keep it Active so the loop won't
        // immediately re-park what the user just asked for.
        crate::core::background_loop::mark_interaction(&id);

        // Lightweight (microVM) instances boot Waydroid Android in a VZ Linux
        // VM; container_android::start also connects the host adb. It blocks
        // through boot, so run it in the background and return "booting".
        if inst.engine_type == "microvm" {
            let booting = state.db.update_instance(
                &id,
                &InstanceUpdate {
                    status: Some("booting".into()),
                    ..Default::default()
                },
            )?;
            emit_changed(&app);
            let app2 = app.clone();
            let id2 = id.clone();
            let vm_id = inst.avd_name.clone();
            let mem_mb = inst.ram_mb.max(1024) as u64;
            let boot_updated_at = booting.updated_at.clone();
            let use_snapshot = fast_snapshot_enabled(&state);
            std::thread::spawn(move || {
                let state = app2.state::<AppState>();
                // Fast path: restore the suspend snapshot (sub-second) when one
                // exists and is fresh; any restore problem deletes it and falls
                // through to a clean cold boot.
                let mut restored = false;
                let result = if use_snapshot
                    && crate::core::snapshot_manager::status(&vm_id).exists
                {
                    match container_android::start_from_snapshot(&vm_id, mem_mb) {
                        Ok(vm) => {
                            restored = true;
                            Ok(vm)
                        }
                        Err(e) => {
                            log::info!(
                                target: "snapshot",
                                "restore of {vm_id} unavailable ({e}); cold booting"
                            );
                            container_android::start(&vm_id, mem_mb)
                        }
                    }
                } else {
                    container_android::start(&vm_id, mem_mb)
                };
                // After a successful COLD boot, save a snapshot in the
                // background (pause ≈ 0.8 s once settled) so the NEXT start is
                // instant even if the app quits without a clean stop.
                if use_snapshot && !restored {
                    if let Ok(vm) = &result {
                        if vm.android_ready {
                            let vm_id3 = vm_id.clone();
                            std::thread::spawn(move || {
                                std::thread::sleep(std::time::Duration::from_secs(8));
                                match crate::core::snapshot_manager::save(&vm_id3, true) {
                                    Ok(_) => log::info!(target: "snapshot", "post-boot snapshot saved for {vm_id3}"),
                                    Err(e) => log::warn!(target: "snapshot", "post-boot snapshot of {vm_id3} failed: {e}"),
                                }
                            });
                        }
                    }
                }
                let should_finish = state
                    .db
                    .get_instance(&id2)
                    .map(|current| {
                        current.status == "booting" && current.updated_at == boot_updated_at
                    })
                    .unwrap_or(false);
                if !should_finish {
                    if state
                        .db
                        .get_instance(&id2)
                        .map(|current| current.status == "stopped")
                        .unwrap_or(false)
                    {
                        container_android::stop(&vm_id);
                    }
                    log::debug!(
                        target: "microvm",
                        "skipping stale boot update for instance {id2}"
                    );
                    return;
                }
                let update = match result {
                    Ok(vm) => {
                        // Reapply the stored proxy now that adb is up.
                        if let Some(ep) = &vm.adb_endpoint {
                            let proxy = state
                                .db
                                .get_instance(&id2)
                                .ok()
                                .and_then(|i| i.proxy_config);
                            super::proxy::reapply_proxy(proxy.as_deref(), ep);
                        }
                        InstanceUpdate {
                            status: Some(if vm.android_ready { "running" } else { "error" }.into()),
                            adb_serial: Some(vm.adb_endpoint),
                            ..Default::default()
                        }
                    }
                    Err(e) => {
                        log::warn!(target: "microvm", "Android VM boot failed: {e}");
                        InstanceUpdate {
                            status: Some("error".into()),
                            ..Default::default()
                        }
                    }
                };
                let _ = state.db.update_instance(&id2, &update);
                emit_changed(&app2);
            });
            return Ok(booting);
        }

        Err(Error::Other(
            "unknown engine (this build runs Lightweight devices only)".into(),
        ))
    })
    .await
    .map_err(|e| Error::Other(e.to_string()))?
}

/// Whether fast suspend/resume snapshots are enabled (Settings toggle,
/// default ON — absence of the key means enabled).
fn fast_snapshot_enabled(state: &AppState) -> bool {
    state
        .db
        .get_settings()
        .map(|s| s.get("fast_snapshot").map(|v| v != "false").unwrap_or(true))
        .unwrap_or(true)
}

#[tauri::command]
pub async fn stop_instance(app: AppHandle, id: String) -> Result<Instance> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let inst = state.db.get_instance(&id)?;
        // Power off the VZ VM + disconnect adb. With fast snapshots on, suspend
        // first (pause → save → freeze disk, ~1 s) so the next start restores in
        // under a second instead of a ~40 s cold boot.
        let vm_running = crate::core::microvm::status(&inst.avd_name)
            .map(|v| v.running)
            .unwrap_or(false);
        if vm_running && fast_snapshot_enabled(&state) {
            // Suspend: pause → save state → freeze disk. On failure just
            // stop cold — a stop must never fail because a save did.
            if let Err(e) = crate::core::snapshot_manager::save(&inst.avd_name, false) {
                log::warn!(target: "snapshot", "suspend of {} failed ({e}); stopping cold", inst.avd_name);
            }
        }
        // Drop the adb transport by its STORED serial — with vsock it is
        // 127.0.0.1:<port>, which container stop (ip-based) can't know.
        if let Some(serial) = &inst.adb_serial {
            let _ = container_android::adb_disconnect(serial);
        }
        container_android::stop(&inst.avd_name);
        vnc_video::stop_stream(&id);
        let updated = state.db.update_instance(
            &id,
            &InstanceUpdate {
                status: Some("stopped".into()),
                adb_serial: Some(None),
                emulator_pid: Some(None),
                ..Default::default()
            },
        )?;
        emit_changed(&app);
        Ok(updated)
    })
    .await
    .map_err(|e| Error::Other(e.to_string()))?
}

#[tauri::command]
pub async fn force_stop_instance(app: AppHandle, id: String) -> Result<Instance> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let inst = state.db.get_instance(&id)?;
        if let Some(serial) = &inst.adb_serial {
            let _ = container_android::adb_disconnect(serial);
        }
        container_android::stop(&inst.avd_name);
        vnc_video::stop_stream(&id);
        let updated = state.db.update_instance(
            &id,
            &InstanceUpdate {
                status: Some("stopped".into()),
                adb_serial: Some(None),
                emulator_pid: Some(None),
                ..Default::default()
            },
        )?;
        emit_changed(&app);
        Ok(updated)
    })
    .await
    .map_err(|e| Error::Other(e.to_string()))?
}

#[tauri::command]
pub async fn stop_all_instances(app: AppHandle) -> Result<()> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        for inst in state.db.list_instances()? {
            if inst.status == "running" || inst.status == "booting" {
                if let Some(serial) = &inst.adb_serial {
                    let _ = container_android::adb_disconnect(serial);
                }
                container_android::stop(&inst.avd_name);
                vnc_video::stop_stream(&inst.id);
                let _ = state.db.update_instance(
                    &inst.id,
                    &InstanceUpdate {
                        status: Some("stopped".into()),
                        adb_serial: Some(None),
                        emulator_pid: Some(None),
                        ..Default::default()
                    },
                );
            }
        }
        emit_changed(&app);
        Ok(())
    })
    .await
    .map_err(|e| Error::Other(e.to_string()))?
}

/// Reconcile DB status with reality (adb devices + process table).
#[tauri::command]
pub async fn refresh_instances(app: AppHandle) -> Result<Vec<Instance>> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let instances = state.db.list_instances()?;

        for inst in &instances {
            // Reconcile against the VZ VM registry. Leave "booting" alone (the
            // boot watcher flips it itself).
            let vm = container_android::status(&inst.avd_name);
            let running = vm.as_ref().map(|v| v.vm.running).unwrap_or(false);
            let desired = if running {
                "running"
            } else if inst.status == "booting" {
                "booting"
            } else {
                "stopped"
            };
            if desired != inst.status && inst.status != "booting" {
                let _ = state.db.update_instance(
                    &inst.id,
                    &InstanceUpdate {
                        status: Some(desired.into()),
                        adb_serial: if running { None } else { Some(None) },
                        ..Default::default()
                    },
                );
            }
        }
        state.db.list_instances()
    })
    .await
    .map_err(|e| Error::Other(e.to_string()))?
}

#[tauri::command]
pub async fn delete_device(app: AppHandle, id: String, delete_avd: bool) -> Result<()> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let inst = state.db.get_instance(&id)?;
        // Power off + remove the cloned rootfs directory.
        container_android::stop(&inst.avd_name);
        vnc_video::stop_stream(&id);
        if delete_avd {
            let dir = crate::core::microvm::microvm_dir().join(&inst.avd_name);
            let _ = std::fs::remove_dir_all(&dir);
        }
        state.db.delete_instance(&id)?;
        forget_sync_references(&state, &id)?;
        emit_changed(&app);
        Ok(())
    })
    .await
    .map_err(|e| Error::Other(e.to_string()))?
}

#[tauri::command]
pub async fn clone_device(app: AppHandle, id: String, new_name: String) -> Result<Instance> {
    let mut list = clone_device_bulk(app, id, new_name, 1).await?;
    list.pop()
        .ok_or_else(|| Error::Other("clone produced no instance".into()))
}

/// Instant APFS copy-on-write clone `count` times: each clone is a fresh COW
/// clone of the shared base rootfs (its own writable Android `/data`).
#[tauri::command]
pub async fn clone_device_bulk(
    app: AppHandle,
    id: String,
    new_name: String,
    count: u32,
) -> Result<Vec<Instance>> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let src = state.db.get_instance(&id)?;
        let count = count.clamp(1, 40);
        let mut created = Vec::new();
        for i in 0..count {
            let display = if count == 1 {
                new_name.clone()
            } else {
                format!("{new_name} {}", i + 1)
            };
            let vm_id = format!("android-{}", &uuid::Uuid::new_v4().to_string()[..8]);
            container_android::clone_base_rootfs(&vm_id)?;
            let instance = state.db.create_instance(&NewInstance {
                name: display,
                avd_name: vm_id,
                engine_type: "microvm".into(),
                android_version: src.android_version.clone(),
                api_level: src.api_level,
                system_image: src.system_image.clone(),
                resolution_width: src.resolution_width,
                resolution_height: src.resolution_height,
                dpi: src.dpi,
                ram_mb: src.ram_mb,
                cpu_cores: src.cpu_cores,
            })?;
            created.push(instance);
        }
        emit_changed(&app);
        Ok(created)
    })
    .await
    .map_err(|e| Error::Other(e.to_string()))?
}

/// Host resource facts for multi-instance warnings.
#[derive(Serialize)]
pub struct HostResources {
    pub total_ram_mb: u64,
    pub cpu_cores: u32,
    pub running_instances: u32,
    pub reserved_ram_mb: u64,
}

#[tauri::command]
pub fn get_host_resources(state: tauri::State<'_, AppState>) -> Result<HostResources> {
    let total_ram_mb = {
        let out = std::process::Command::new("sysctl")
            .args(["-n", "hw.memsize"])
            .output()?;
        String::from_utf8_lossy(&out.stdout)
            .trim()
            .parse::<u64>()
            .unwrap_or(0)
            / (1024 * 1024)
    };
    let cpu_cores = std::thread::available_parallelism()
        .map(|n| n.get() as u32)
        .unwrap_or(4);
    let instances = state.db.list_instances()?;
    let running: Vec<_> = instances
        .iter()
        .filter(|i| i.status == "running" || i.status == "booting")
        .collect();
    // Reserved host RAM per running instance: the guest kernel, Android, and
    // the sway/wayvnc compositor all run INSIDE the VZ allocation, so the guest
    // never exceeds its configured RAM — only ~256 MB of host-side overhead.
    let reserved: u64 = running.iter().map(|i| i.ram_mb as u64 + 256).sum();
    Ok(HostResources {
        total_ram_mb,
        cpu_cores,
        running_instances: running.len() as u32,
        reserved_ram_mb: reserved,
    })
}

/// Density read-out for the UI: how many live Android instances the host can
/// hold right now vs how many are running, plus the raw memory facts and the
/// governor verdict. Read-only — it never parks or wakes anything (the
/// density_scheduler engine's pure `plan` handles that once a background loop
/// is wired). See docs/research/ram-density-50.md.
#[derive(Serialize)]
pub struct DensityStatus {
    pub capacity: usize,
    pub live: usize,
    pub can_promote: bool,
    pub mem: MemFacts,
}

#[tauri::command]
pub fn get_density_status() -> Result<DensityStatus> {
    let mem = MemFacts::read_live();
    let policy = DensityPolicy::default();
    let live = microvm::list().iter().filter(|v| v.running).count();
    Ok(DensityStatus {
        capacity: density_scheduler::hot_set_capacity(&mem, &policy),
        live,
        can_promote: density_scheduler::can_promote(&mem, &policy),
        mem,
    })
}
