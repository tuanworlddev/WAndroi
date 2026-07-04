//! Tauri commands for the v2.0 high-density microVM engine.

use tauri::{AppHandle, Emitter};

use crate::core::container_android::{self, AndroidVm};
use crate::core::error::{Error, Result};
use crate::core::microvm::{self, VmStatus};
use crate::core::provisioning;

/// Is the microVM engine usable in this build (helper + guest + hypervisor)?
#[tauri::command]
pub fn microvm_available() -> bool {
    microvm::available()
}

/// All microVMs known this session.
#[tauri::command]
pub fn microvm_list() -> Vec<VmStatus> {
    microvm::list()
}

#[derive(serde::Serialize, Clone)]
pub struct MicrovmStartResult {
    pub status: VmStatus,
    pub host_ram_mb: u64,
}

/// Start a Linux microVM (id + RAM). Returns once it has a NAT IP.
/// This is the density engine: each VM costs ~180–260 MB host RAM.
#[tauri::command]
pub async fn microvm_start(app: AppHandle, id: String, memory_mb: u64) -> Result<VmStatus> {
    tauri::async_runtime::spawn_blocking(move || {
        if !microvm::available() {
            return Err(Error::Other(
                "microVM engine unavailable — build guest assets (resources/vz/build-guest.sh) \
                 or check hardware virtualization"
                    .into(),
            ));
        }
        let cfg = microvm::VmConfig::linux(&id, memory_mb.clamp(256, 8192))?;
        microvm::start(&cfg)?;
        let status = microvm::wait_booted(&id, 90)?;
        let _ = app.emit("microvm-changed", ());
        Ok(status)
    })
    .await
    .map_err(|e| Error::Other(e.to_string()))?
}

#[tauri::command]
pub async fn microvm_stop(app: AppHandle, id: String) -> Result<()> {
    tauri::async_runtime::spawn_blocking(move || {
        microvm::stop(&id);
        let _ = app.emit("microvm-changed", ());
        Ok(())
    })
    .await
    .map_err(|e| Error::Other(e.to_string()))?
}

/// Start an Android-capable microVM (larger VM + persistent rootfs) and try
/// to attach adb-over-TCP. `android_ready` is false until the guest rootfs is
/// provisioned with Waydroid — see container_android::provision_script.
#[tauri::command]
pub async fn microvm_start_android(app: AppHandle, id: String) -> Result<AndroidVm> {
    tauri::async_runtime::spawn_blocking(move || {
        if !microvm::available() {
            return Err(Error::Other("microVM engine unavailable".into()));
        }
        let vm = container_android::start(&id, 2048)?;
        let _ = app.emit("microvm-changed", ());
        Ok(vm)
    })
    .await
    .map_err(|e| Error::Other(e.to_string()))?
}

/// Whether this build can run REAL Android in a microVM (binder kernel + VZ
/// engine present). The UI gates the "Launch Android" affordance on this.
#[tauri::command]
pub fn microvm_android_available() -> bool {
    container_android::available()
}

/// Whether `id` has a provisioned Android rootfs (Debian + Waydroid + the
/// downloaded Android image). If false, the UI should offer provisioning
/// instead of launch.
#[tauri::command]
pub fn microvm_android_provisioned(id: String) -> bool {
    container_android::provisioned_rootfs(&id).is_some()
}

/// Whether the shared base Android rootfs is provisioned (instances clone it).
#[tauri::command]
pub fn microvm_base_provisioned() -> bool {
    provisioning::base_provisioned()
}

#[derive(serde::Serialize, Clone)]
pub struct ProvisionProgress {
    pub percent: u8,
    pub message: String,
}

/// Provision (once) the shared base Android rootfs — debootstrap + Waydroid +
/// the ~1 GB Android image, in a builder microVM (~20-40 min). Streams
/// `microvm-provision-progress` events (percent + message) and retries the
/// whole pipeline up to twice on failure.
#[tauri::command]
pub async fn microvm_provision_base(app: AppHandle) -> Result<()> {
    tauri::async_runtime::spawn_blocking(move || {
        if !microvm::available() {
            return Err(Error::Other("microVM engine unavailable".into()));
        }
        let app2 = app.clone();
        let dir = provisioning::base_dir();
        provisioning::provision_with_retries(&dir, 2, move |percent, message| {
            let _ = app2.emit(
                "microvm-provision-progress",
                ProvisionProgress {
                    percent,
                    message: message.to_string(),
                },
            );
        })?;
        let _ = app.emit("microvm-changed", ());
        Ok(())
    })
    .await
    .map_err(|e| Error::Other(e.to_string()))?
}

/// Host memory pressure so the UI can show how many VMs still fit.
#[tauri::command]
pub fn microvm_host_free_mb() -> u64 {
    let out = std::process::Command::new("vm_stat").output();
    let Ok(out) = out else { return 0 };
    let s = String::from_utf8_lossy(&out.stdout);
    let pages = |k: &str| -> i64 {
        s.lines()
            .find(|l| l.contains(k))
            .and_then(|l| l.split_whitespace().last())
            .map(|v| v.trim_end_matches('.').parse().unwrap_or(0))
            .unwrap_or(0)
    };
    ((pages("Pages free") + pages("Pages inactive")) * 16384 / (1024 * 1024)) as u64
}
