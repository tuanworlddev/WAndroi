use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager};

use super::sdk::AppState;
use crate::core::avd::{self, AvdSpec};
use crate::core::container_android;
use crate::core::db::{Instance, InstanceUpdate, NewInstance};
use crate::core::emulator_manager::{self, Health, StartOptions};
use crate::core::error::{Error, Result};
use crate::core::images::{self, CatalogImage};
use crate::core::sdk_internal;
use crate::core::{sync_manager, vnc_video};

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

#[derive(Clone, Serialize)]
struct CreateProgress {
    step: String, // "downloading" | "unzipping" | "creating" | "done"
    percent: u8,
}

/// arm64 Google Play images (API 33+): live catalog + installed flags.
#[tauri::command]
pub async fn list_system_images() -> Result<Vec<CatalogImage>> {
    tauri::async_runtime::spawn_blocking(move || Ok(images::catalog(true)))
        .await
        .map_err(|e| Error::Other(e.to_string()))?
}

#[derive(Debug, Deserialize)]
pub struct CreateDeviceRequest {
    pub name: String,
    pub system_image: String,
    pub resolution_width: u32,
    pub resolution_height: u32,
    pub dpi: u32,
    pub ram_mb: u32,
    pub cpu_cores: u32,
}

#[tauri::command]
pub async fn create_device(app: AppHandle, req: CreateDeviceRequest) -> Result<Instance> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();

        let progress = |step: &str, percent: u8| {
            let _ = app.emit(
                "create-progress",
                CreateProgress {
                    step: step.into(),
                    percent,
                },
            );
        };

        // 1. Ensure the system image is installed (download when needed).
        if !images::is_installed(&req.system_image) {
            if !state.licenses_accepted() {
                return Err(Error::Other(
                    "please accept the Android SDK license terms first".into(),
                ));
            }
            sdk_internal::download_image(&req.system_image, &mut |_, phase, pct| {
                progress(phase, pct);
            })?;
        }

        // 2. Create the AVD (pure Rust, isolated AVD home).
        progress("creating", 0);
        let existing: Vec<String> = avd::list_avds()?.into_iter().map(|a| a.name).collect();
        let avd_name = avd::avd_name_from_display(&req.name, &existing);
        avd::create_avd(
            &avd_name,
            &AvdSpec {
                system_image: req.system_image.clone(),
                display_name: req.name.clone(),
                resolution_width: req.resolution_width,
                resolution_height: req.resolution_height,
                dpi: req.dpi,
                ram_mb: req.ram_mb,
                cpu_cores: req.cpu_cores,
            },
        )?;

        // 3. Record it in the database.
        let api_target = req.system_image.split(';').nth(1).unwrap_or("");
        let api_level: Option<i64> = api_target
            .strip_prefix("android-")
            .and_then(|v| v.split('.').next())
            .and_then(|v| v.parse().ok());
        let instance = state.db.create_instance(&NewInstance {
            name: req.name.clone(),
            avd_name,
            engine_type: "qemu".into(),
            android_version: api_level.map(|a| images::android_version_name(a).to_string()),
            api_level,
            system_image: Some(req.system_image.clone()),
            resolution_width: req.resolution_width as i64,
            resolution_height: req.resolution_height as i64,
            dpi: req.dpi as i64,
            ram_mb: req.ram_mb as i64,
            cpu_cores: req.cpu_cores as i64,
        })?;
        progress("done", 100);
        emit_changed(&app);
        Ok(instance)
    })
    .await
    .map_err(|e| Error::Other(e.to_string()))?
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

        let adb = state.adb()?;
        adb.start_server()?;
        let used: Vec<String> = adb.list_devices()?.into_iter().map(|d| d.serial).collect();
        let port = emulator_manager::pick_free_port(&used)?;
        let serial = format!("emulator-{port}");

        let gpu_mode = state
            .db
            .get_settings()?
            .get("gpu_mode")
            .cloned()
            .unwrap_or_else(|| "host".into());

        let show_window = state
            .db
            .get_settings()?
            .get("native_window")
            .map(|v| v == "true")
            .unwrap_or(false);
        let pid = emulator_manager::spawn_emulator(
            &state.emulator_bin()?,
            &StartOptions {
                avd_name: inst.avd_name.clone(),
                gpu_mode,
                port,
                show_window,
            },
        )?;

        let updated = state.db.update_instance(
            &id,
            &InstanceUpdate {
                status: Some("booting".into()),
                adb_serial: Some(Some(serial.clone())),
                emulator_pid: Some(Some(pid as i64)),
                ..Default::default()
            },
        )?;
        emit_changed(&app);

        // Background boot watcher: flips status to running/error when done.
        let app2 = app.clone();
        let id2 = id.clone();
        let boot_serial = serial.clone();
        let boot_pid = pid as i64;
        std::thread::spawn(move || {
            let state = app2.state::<AppState>();
            let result = state
                .adb()
                .and_then(|adb| emulator_manager::wait_for_boot(&adb, &serial, pid, 180));
            // The emulator has now either bound its port or exited — release the
            // reservation either way (further starts detect it via the real port).
            emulator_manager::release_port(port);
            let status = match &result {
                Ok(()) => "running",
                Err(_) => "error",
            };
            let should_finish = state
                .db
                .get_instance(&id2)
                .map(|current| {
                    current.status == "booting"
                        && current.adb_serial.as_deref() == Some(boot_serial.as_str())
                        && current.emulator_pid == Some(boot_pid)
                })
                .unwrap_or(false);
            if !should_finish {
                log::debug!(
                    target: "emulator",
                    "skipping stale boot update for instance {id2}"
                );
                return;
            }
            // Reapply the stored proxy once booted.
            if result.is_ok() {
                let proxy = state
                    .db
                    .get_instance(&id2)
                    .ok()
                    .and_then(|i| i.proxy_config);
                super::proxy::reapply_proxy(proxy.as_deref(), &serial);
            }
            let _ = state.db.update_instance(
                &id2,
                &InstanceUpdate {
                    status: Some(status.into()),
                    ..Default::default()
                },
            );
            if let Err(e) = result {
                log::warn!(target: "emulator", "boot failed: {e}");
            }
            emit_changed(&app2);
        });

        Ok(updated)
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
        // microVM instances: power off the VZ VM + disconnect adb. With fast
        // snapshots on, suspend first (pause → save → freeze disk, ~1 s) so the
        // next start restores in under a second instead of a ~40 s cold boot.
        if inst.engine_type == "microvm" {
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
            return Ok(updated);
        }
        // `emu kill` cleanly shuts a registered emulator down; if it fails (a
        // port-collided emulator that never registered its console), we fall
        // back to force-killing the process so stop never hangs "running".
        let clean_kill = match &inst.adb_serial {
            Some(serial) => state.adb().and_then(|adb| adb.emu_kill(serial)).is_ok(),
            None => false,
        };
        if let Some(pid) = inst.emulator_pid {
            let pid = pid as u32;
            // Graceful window only when the console kill was accepted (windowed
            // teardown ~15 s); otherwise force-kill promptly.
            let waits = if clean_kill { 60 } else { 6 };
            let mut alive = true;
            for _ in 0..waits {
                if !emulator_manager::process_alive(pid) {
                    alive = false;
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(500));
            }
            if alive {
                let _ = emulator_manager::force_kill(pid);
            }
        }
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
        if inst.engine_type == "microvm" {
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
            return Ok(updated);
        }
        if let Some(pid) = inst.emulator_pid {
            if emulator_manager::process_alive(pid as u32) {
                emulator_manager::force_kill(pid as u32)?;
            }
        }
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
                if inst.engine_type == "microvm" {
                    if let Some(serial) = &inst.adb_serial {
                        let _ = container_android::adb_disconnect(serial);
                    }
                    container_android::stop(&inst.avd_name);
                    vnc_video::stop_stream(&inst.id);
                } else if let Some(serial) = &inst.adb_serial {
                    let _ = state.adb()?.emu_kill(serial);
                }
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
        let adb = match state.adb() {
            Ok(adb) => adb,
            Err(_) => return Ok(instances), // tools not installed yet
        };

        // Adopt emulators for our AVDs that we don't have a serial for
        // (e.g. after a WAndroid restart).
        let attached: Vec<String> = instances
            .iter()
            .filter_map(|i| i.adb_serial.clone())
            .collect();
        for dev in adb.list_devices().unwrap_or_default() {
            if dev.state != "device" || attached.contains(&dev.serial) {
                continue;
            }
            if let Ok(avd_name) = adb.emu_avd_name(&dev.serial) {
                if let Some(inst) = instances
                    .iter()
                    .find(|i| i.avd_name == avd_name && i.adb_serial.is_none())
                {
                    let _ = state.db.update_instance(
                        &inst.id,
                        &InstanceUpdate {
                            status: Some("running".into()),
                            adb_serial: Some(Some(dev.serial.clone())),
                            ..Default::default()
                        },
                    );
                }
            }
        }
        let instances = state.db.list_instances()?;

        for inst in &instances {
            // microVM instances have no emulator process; reconcile against the
            // VZ VM registry instead. Leave "booting" alone (it flips itself).
            if inst.engine_type == "microvm" {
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
                continue;
            }
            let health = emulator_manager::health_check(
                &adb,
                inst.adb_serial.as_deref(),
                inst.emulator_pid.map(|p| p as u32),
            );
            let new_status = match health {
                Health::Running => "running",
                Health::Booting => "booting",
                Health::AdbDisconnected => "error",
                Health::Stopped => "stopped",
            };
            if new_status != inst.status
                && !(inst.status == "booting" && health == Health::AdbDisconnected)
            {
                let clear = health == Health::Stopped;
                let _ = state.db.update_instance(
                    &inst.id,
                    &InstanceUpdate {
                        status: Some(new_status.into()),
                        adb_serial: if clear { Some(None) } else { None },
                        emulator_pid: if clear { Some(None) } else { None },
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
        // microVM instances: power off + remove the cloned rootfs directory.
        if inst.engine_type == "microvm" {
            container_android::stop(&inst.avd_name);
            vnc_video::stop_stream(&id);
            if delete_avd {
                let dir = crate::core::microvm::microvm_dir().join(&inst.avd_name);
                let _ = std::fs::remove_dir_all(&dir);
            }
            state.db.delete_instance(&id)?;
            forget_sync_references(&state, &id)?;
            emit_changed(&app);
            return Ok(());
        }
        // Stop first if running.
        if let Some(pid) = inst.emulator_pid {
            if emulator_manager::process_alive(pid as u32) {
                if let Some(serial) = &inst.adb_serial {
                    let _ = state.adb()?.emu_kill(serial);
                }
                std::thread::sleep(std::time::Duration::from_secs(2));
                if emulator_manager::process_alive(pid as u32) {
                    let _ = emulator_manager::force_kill(pid as u32);
                }
            }
        }
        if delete_avd {
            avd::delete_avd(&inst.avd_name)?;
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

/// Copy-on-write clone `count` times from one source. The source's userdata
/// is frozen into a shared base once; every clone is a thin delta on it — so
/// making 20 clones costs ~20 small overlays, not 20 full-disk copies. This
/// is the v1.5 density path.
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
        if src.status != "stopped" {
            return Err(Error::Other(
                "stop the instance before cloning (disk must not be in use)".into(),
            ));
        }
        let count = count.clamp(1, 40);
        let mut created = Vec::new();

        // microVM clones: each is a fresh APFS COW clone of the shared base
        // rootfs (its own writable Android /data), so cloning is instant.
        if src.engine_type == "microvm" {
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
            return Ok(created);
        }

        for i in 0..count {
            // Numbered names when cloning many: "Name 1", "Name 2", …
            let display = if count == 1 {
                new_name.clone()
            } else {
                format!("{new_name} {}", i + 1)
            };
            let existing: Vec<String> = avd::list_avds()?.into_iter().map(|a| a.name).collect();
            let target_avd = avd::avd_name_from_display(&display, &existing);
            avd::clone_avd(&src.avd_name, &target_avd)?;

            let instance = state.db.create_instance(&NewInstance {
                name: display,
                avd_name: target_avd,
                engine_type: "qemu".into(),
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
        log::info!(target: "avd", "bulk clone: {count} COW clones of {}", src.name);
        Ok(created)
    })
    .await
    .map_err(|e| Error::Other(e.to_string()))?
}

/// Storage overview for the UI: how much the COW clones save.
#[derive(Serialize)]
pub struct StorageStats {
    pub avd_total_mb: u64,
    pub base_images_mb: u64,
    pub base_count: u32,
    /// Rough sum of each clone's virtual userdata size that is NOT physically
    /// duplicated thanks to sharing — the disk COW saved.
    pub saved_mb: u64,
}

#[tauri::command]
pub fn get_storage_stats() -> Result<StorageStats> {
    fn dir_mb(p: &std::path::Path) -> u64 {
        fn walk(p: &std::path::Path) -> u64 {
            let mut t = 0;
            if let Ok(rd) = std::fs::read_dir(p) {
                for e in rd.flatten() {
                    let path = e.path();
                    if path.is_dir() {
                        t += walk(&path);
                    } else if let Ok(m) = e.metadata() {
                        t += m.len();
                    }
                }
            }
            t
        }
        walk(p) / (1024 * 1024)
    }
    let avd_home = crate::core::paths::avd_home();
    let bases = crate::core::qcow2_manager::base_images_dir();
    let base_count = std::fs::read_dir(&bases)
        .map(|rd| {
            rd.flatten()
                .filter(|e| {
                    let n = e.file_name();
                    let n = n.to_string_lossy();
                    n.ends_with(".qcow2") && !n.ends_with("-init.qcow2")
                })
                .count() as u32
        })
        .unwrap_or(0);

    // Saved = (clones sharing a base) × base physical size. Each extra clone
    // on a base would otherwise have been a full copy of that base.
    let mut saved_mb = 0u64;
    if bases.is_dir() {
        let refs = crate::core::qcow2_manager::referenced_bases(&avd_home);
        for entry in std::fs::read_dir(&bases).into_iter().flatten().flatten() {
            let path = entry.path();
            let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if !name.ends_with(".qcow2") || name.ends_with("-init.qcow2") {
                continue;
            }
            let canon = std::fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
            // Count AVD overlays backed by this base.
            let users = std::fs::read_dir(&avd_home)
                .into_iter()
                .flatten()
                .flatten()
                .filter(|e| {
                    let ud = e.path().join("userdata-qemu.img.qcow2");
                    crate::core::qcow2_manager::verify_chain(&ud)
                        .map(|c| {
                            c.iter().any(|l| {
                                l.backing_file
                                    .as_ref()
                                    .map(|b| {
                                        std::fs::canonicalize(b).unwrap_or_else(|_| b.into())
                                            == canon
                                    })
                                    .unwrap_or(false)
                            })
                        })
                        .unwrap_or(false)
                })
                .count();
            let _ = refs;
            if users > 1 {
                let base_mb =
                    std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0) / (1024 * 1024);
                saved_mb += base_mb * (users as u64 - 1);
            }
        }
    }

    Ok(StorageStats {
        avd_total_mb: dir_mb(&avd_home),
        base_images_mb: dir_mb(&bases),
        base_count,
        saved_mb,
    })
}

/// Raw AVD config.ini of an instance (Advanced section in the UI).
#[tauri::command]
pub async fn get_avd_config(
    app: AppHandle,
    id: String,
) -> Result<std::collections::HashMap<String, String>> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let inst = state.db.get_instance(&id)?;
        avd::get_avd_config(&inst.avd_name)
    })
    .await
    .map_err(|e| Error::Other(e.to_string()))?
}

/// Create the first sample device after first-run setup, so a brand-new user
/// lands on a Dashboard that already has a ready-to-start "My Device".
/// Runs at most once (guarded by a settings flag), and only when the user
/// has no instances and an image is installed.
pub fn ensure_sample_device(db: &crate::core::db::Db) -> Result<Option<Instance>> {
    if db
        .get_settings()?
        .get("sample_device_created")
        .map(|v| v == "true")
        .unwrap_or(false)
    {
        return Ok(None);
    }
    if !db.list_instances()?.is_empty() {
        // Existing users (e.g. migrated data): never auto-create.
        db.update_setting("sample_device_created", "true")?;
        return Ok(None);
    }
    let installed = sdk_internal::installed_images();
    let Some(image) = installed.first() else {
        return Ok(None); // no image yet; caller may retry after install
    };

    let existing: Vec<String> = avd::list_avds()?.into_iter().map(|a| a.name).collect();
    let avd_name = avd::avd_name_from_display("My Device 1", &existing);
    avd::create_avd(
        &avd_name,
        &AvdSpec {
            system_image: image.clone(),
            display_name: "My Device 1".into(),
            resolution_width: 1080,
            resolution_height: 1920,
            dpi: 420,
            ram_mb: 2048,
            cpu_cores: 4,
        },
    )?;

    let api_target = image.split(';').nth(1).unwrap_or("");
    let api_level: Option<i64> = api_target
        .strip_prefix("android-")
        .and_then(|v| v.split('.').next())
        .and_then(|v| v.parse().ok());
    let instance = db.create_instance(&NewInstance {
        name: "My Device 1".into(),
        avd_name,
        engine_type: "qemu".into(),
        android_version: api_level.map(|a| images::android_version_name(a).to_string()),
        api_level,
        system_image: Some(image.clone()),
        resolution_width: 1080,
        resolution_height: 1920,
        dpi: 420,
        ram_mb: 2048,
        cpu_cores: 4,
    })?;
    db.update_setting("sample_device_created", "true")?;
    log::info!(target: "setup", "created sample device \"My Device 1\" ({image})");
    Ok(Some(instance))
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
    // Estimate reserved host RAM per running instance. The two engines have
    // very different memory models:
    //   - QEMU: the guest RAM lives on the host PLUS ~1 GB of gfxstream/host-GPU
    //     overhead on top of the configured RAM.
    //   - microVM (Waydroid in VZ): the guest kernel, Android, and the sway/wayvnc
    //     compositor all run INSIDE the VZ allocation, so the guest never exceeds
    //     its configured RAM — only ~256 MB of host-side VZ/process overhead.
    // Adding QEMU's 1 GB to a microVM over-reported it (a 4 GB device showed 5 GB).
    let reserved: u64 = running
        .iter()
        .map(|i| {
            let overhead = if i.engine_type == "microvm" {
                256
            } else {
                1024
            };
            i.ram_mb as u64 + overhead
        })
        .sum();
    Ok(HostResources {
        total_ram_mb,
        cpu_cores,
        running_instances: running.len() as u32,
        reserved_ram_mb: reserved,
    })
}
