use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager};

use super::sdk::AppState;
use crate::core::avd_manager::{self, AvdConfig, SystemImage};
use crate::core::db::{Instance, InstanceUpdate, NewInstance};
use crate::core::emulator_manager::{self, Health, StartOptions};
use crate::core::error::{Error, Result};

/// Notify the frontend that the instance list changed; it re-fetches.
fn emit_changed(app: &AppHandle) {
    let _ = app.emit("instances-changed", ());
}

#[derive(Clone, Serialize)]
struct CreateProgress {
    step: String, // "downloading" | "unzipping" | "installing" | "creating" | "done"
    percent: u8,
}

#[tauri::command]
pub async fn list_system_images(app: AppHandle) -> Result<Vec<SystemImage>> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        state.avd_manager()?.list_system_images()
    })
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
        let avd = state.avd_manager()?;

        let progress = |step: &str, percent: u8| {
            let _ = app.emit(
                "create-progress",
                CreateProgress {
                    step: step.into(),
                    percent,
                },
            );
        };

        // 1. Ensure the system image is installed.
        if !avd.is_image_installed(&req.system_image) {
            progress("downloading", 0);
            avd.install_system_image(&req.system_image, |pct, phase| {
                progress(phase, pct);
            })?;
        }

        // 2. Create the AVD (includes the target=android-0 fix + hw profile).
        progress("creating", 0);
        let existing: Vec<String> = avd.list_avds()?.into_iter().map(|a| a.name).collect();
        let avd_name = avd_manager::avd_name_from_display(&req.name, &existing);
        let config = AvdConfig {
            system_image: req.system_image.clone(),
            resolution_width: req.resolution_width,
            resolution_height: req.resolution_height,
            dpi: req.dpi,
            ram_mb: req.ram_mb,
            cpu_cores: req.cpu_cores,
        };
        avd.create_avd(&avd_name, &config)?;

        // 3. Record it in the database.
        let api_target = req.system_image.split(';').nth(1).unwrap_or("");
        let api_level: Option<i64> = api_target
            .strip_prefix("android-")
            .and_then(|v| v.split('.').next())
            .and_then(|v| v.parse().ok());
        let instance = state.db.create_instance(&NewInstance {
            name: req.name.clone(),
            avd_name,
            android_version: api_level.map(|a| avd_manager::android_version_name(a).to_string()),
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

#[tauri::command]
pub async fn start_instance(app: AppHandle, id: String) -> Result<Instance> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let inst = state.db.get_instance(&id)?;
        if inst.status == "running" || inst.status == "booting" {
            return Ok(inst);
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

        let pid = emulator_manager::spawn_emulator(
            &state.tool("emulator")?,
            &StartOptions {
                avd_name: inst.avd_name.clone(),
                gpu_mode,
                port,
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
        std::thread::spawn(move || {
            let state = app2.state::<AppState>();
            let result = state
                .adb()
                .and_then(|adb| emulator_manager::wait_for_boot(&adb, &serial, pid, 180));
            let (status, log_level) = match &result {
                Ok(()) => ("running", "info"),
                Err(_) => ("error", "error"),
            };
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
            let _ = log_level;
            emit_changed(&app2);
        });

        Ok(updated)
    })
    .await
    .map_err(|e| Error::Other(e.to_string()))?
}

#[tauri::command]
pub async fn stop_instance(app: AppHandle, id: String) -> Result<Instance> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let inst = state.db.get_instance(&id)?;
        if let Some(serial) = &inst.adb_serial {
            let adb = state.adb()?;
            let _ = adb.emu_kill(serial);
        }
        // Windowed emulator teardown can take ~15 s; wait up to 30 s.
        if let Some(pid) = inst.emulator_pid {
            for _ in 0..60 {
                if !emulator_manager::process_alive(pid as u32) {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(500));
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
                if let Some(serial) = &inst.adb_serial {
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
/// Called on app start and periodically by the frontend.
#[tauri::command]
pub async fn refresh_instances(app: AppHandle) -> Result<Vec<Instance>> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let instances = state.db.list_instances()?;
        let adb = match state.adb() {
            Ok(adb) => adb,
            Err(_) => return Ok(instances), // no SDK: report as stored
        };

        // Adopt emulators for our AVDs that we don't have a serial for
        // (e.g. after a WAndroid restart or an externally started emulator).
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
                // Don't flip booting→error while the boot watcher is still working.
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
            state.avd_manager()?.delete_avd(&inst.avd_name)?;
        }
        state.db.delete_instance(&id)?;
        emit_changed(&app);
        Ok(())
    })
    .await
    .map_err(|e| Error::Other(e.to_string()))?
}

#[tauri::command]
pub async fn clone_device(app: AppHandle, id: String, new_name: String) -> Result<Instance> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let src = state.db.get_instance(&id)?;
        if src.status != "stopped" {
            return Err(Error::Other(
                "stop the instance before cloning (disk must not be in use)".into(),
            ));
        }
        let avd = state.avd_manager()?;
        let existing: Vec<String> = avd.list_avds()?.into_iter().map(|a| a.name).collect();
        let target_avd = avd_manager::avd_name_from_display(&new_name, &existing);
        avd.clone_avd(&src.avd_name, &target_avd)?;

        let instance = state.db.create_instance(&NewInstance {
            name: new_name,
            avd_name: target_avd,
            android_version: src.android_version.clone(),
            api_level: src.api_level,
            system_image: src.system_image.clone(),
            resolution_width: src.resolution_width,
            resolution_height: src.resolution_height,
            dpi: src.dpi,
            ram_mb: src.ram_mb,
            cpu_cores: src.cpu_cores,
        })?;
        emit_changed(&app);
        Ok(instance)
    })
    .await
    .map_err(|e| Error::Other(e.to_string()))?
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
        state.avd_manager()?.get_avd_config(&inst.avd_name)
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
    // Each instance ≈ configured RAM + ~1 GB QEMU/gfxstream overhead.
    let reserved: u64 = running.iter().map(|i| i.ram_mb as u64 + 1024).sum();
    Ok(HostResources {
        total_ram_mb,
        cpu_cores,
        running_instances: running.len() as u32,
        reserved_ram_mb: reserved,
    })
}
