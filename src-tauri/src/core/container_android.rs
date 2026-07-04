//! Android-in-container management inside a Linux microVM (v2.0 density path).
//!
//! Model (see docs/research/containerized-android-microvm.md): one Linux
//! microVM (`microvm.rs`) runs a minimal distro whose kernel has binder +
//! ashmem + namespaces + cgroups; inside it, **Waydroid** runs one or more
//! Android containers that share the VM's kernel. The host reaches each
//! Android via **ADB over TCP** (`adb connect <vm-ip>:<port>`), so the
//! entire existing `adb.rs` controller, apps/files/screenshot features, and
//! the scrcpy display stack keep working unchanged — a container just
//! presents as another adb serial.
//!
//! This module is the Rust control surface for that model. The heavy pieces
//! (a bundled VM rootfs with Waydroid preinstalled, an Android system image
//! built for Waydroid) are v2.0 deliverables; here we define the lifecycle
//! and the host↔guest control channel so the rest of the app can target
//! containers the same way it targets emulators.

use serde::{Deserialize, Serialize};

use super::error::{Error, Result};
use super::exec;
use super::microvm::VmConfig;
use super::paths;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AndroidContainer {
    pub id: String,
    /// The microVM hosting this container.
    pub vm_id: String,
    /// `adb connect` target, e.g. "192.168.64.7:5555".
    pub adb_endpoint: String,
    pub status: String, // "starting" | "running" | "stopped" | "error"
}

/// Guest command executed over the VM's control channel. In the prototype the
/// channel is `adb`/`ssh` into the VM; production would use a vsock agent.
pub enum GuestCommand {
    /// `waydroid session start` / a specific container.
    StartSession,
    /// `waydroid app install <apk>` etc.
    Waydroid(Vec<String>),
    Shell(String),
}

/// Connect the host adb server to a container's TCP endpoint. Reuses the
/// bundled internal adb, so a container becomes an ordinary adb serial that
/// every existing feature (apps, files, screenshot, scrcpy display) accepts.
pub fn adb_connect(endpoint: &str) -> Result<String> {
    let adb = paths::adb_bin();
    if !adb.is_file() {
        return Err(Error::Other("internal adb not installed".into()));
    }
    let out = exec::run_ok(&adb.to_string_lossy(), &["connect", endpoint], None)?;
    if out.stdout.contains("connected") || out.stdout.contains("already") {
        Ok(endpoint.to_string())
    } else {
        Err(Error::Other(format!(
            "adb connect {endpoint} failed: {}",
            out.stdout.trim()
        )))
    }
}

pub fn adb_disconnect(endpoint: &str) -> Result<()> {
    let adb = paths::adb_bin();
    let _ = exec::run(&adb.to_string_lossy(), &["disconnect", endpoint], None);
    Ok(())
}

/// Recommended VM sizing for hosting Android containers, derived from the
/// measurements: the VM base is ~150 MB; budget guest RAM for the Android
/// userspace on top. This stays far below the ~2.6 GB/instance of a full
/// emulator because the kernel and much of the runtime are shared.
pub fn recommended_vm_config(vm_id: &str, kernel: std::path::PathBuf) -> VmConfig {
    let mut cfg = VmConfig::new(vm_id, 2048, kernel);
    cfg.cpu_count = 4;
    // binder/ashmem/namespaces must be present in the guest kernel; the
    // rootfs enables ADB-over-TCP on boot (adbd listening on 5555).
    cfg.cmdline = "console=hvc0 root=/dev/vda rw quiet androidboot.hardware=waydroid".into();
    cfg
}

/// Lifecycle skeleton — returns a not-yet-shipped error with a precise
/// pointer, so the UI can advertise the capability as experimental without
/// pretending it runs.
pub fn start_container(_vm_id: &str, _container_id: &str) -> Result<AndroidContainer> {
    Err(Error::Other(
        "containerized Android is an experimental v2.0 path and is not enabled \
         in this build — see docs/research/containerized-android-microvm.md for \
         the setup and measured results"
            .into(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recommended_config_has_android_kernel_hints() {
        let cfg = recommended_vm_config("vm1", std::path::PathBuf::from("/tmp/Image"));
        assert!(cfg.cmdline.contains("waydroid"));
        assert_eq!(cfg.cpu_count, 4);
        assert!(cfg.memory_mb >= 2048);
    }

    #[test]
    fn start_container_is_explicit_about_being_experimental() {
        let err = start_container("vm1", "c1").unwrap_err().to_string();
        assert!(err.contains("v2.0"));
    }
}
