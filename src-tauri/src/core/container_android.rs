//! Android inside a Linux microVM — the v2.0 high-density engine control
//! surface.
//!
//! Model (docs/research/containerized-android-microvm.md): a `microvm.rs`
//! Linux VM (~177 MB host RAM, verified) runs Android via Waydroid; the host
//! reaches it over **ADB-over-TCP** (`adb connect <vm-ip>:5555`). Because a
//! VM's Android presents as an ordinary adb serial, every existing feature —
//! `adb.rs`, apps/files/screenshot, and the scrcpy embedded display — targets
//! it unchanged. That reuse is the whole point of this design.
//!
//! What runs today (all Rust here, verified): start/stop a Linux microVM with
//! NAT networking and a persistent rootfs, discover the guest IP, and
//! connect the host adb to it. What still needs the guest image work (v2.0
//! deliverable, honest gap): a rootfs with Waydroid + an Android system image
//! that `waydroid init` downloads. `provision_script()` is the exact guest
//! setup; it runs once the guest rootfs is a Waydroid-capable distro.

use serde::Serialize;

use super::error::{Error, Result};
use super::exec;
use super::microvm::{self, VmConfig, VmStatus};
use super::paths;

#[derive(Debug, Clone, Serialize)]
pub struct AndroidVm {
    pub id: String,
    pub vm: VmStatus,
    /// `adb connect` target once the guest IP is known, e.g. "192.168.64.4:5555".
    pub adb_endpoint: Option<String>,
    pub android_ready: bool,
}

/// Recommended sizing for hosting Android via Waydroid. The VM base is
/// ~177 MB; budget guest RAM for the Android userspace on top — still far
/// below the ~2.6 GB/instance of a full emulator because the kernel and much
/// of the runtime are shared inside one VM.
pub fn recommended_config(id: &str) -> Result<VmConfig> {
    let mut cfg = VmConfig::linux(id, 2048)?;
    cfg.cpu_count = 4;
    // A persistent rootfs backs Waydroid + the downloaded Android image.
    cfg.rootfs = Some(microvm::ensure_rootfs(&cfg, 12)?);
    cfg.cmdline = "console=hvc0 quiet".into();
    Ok(cfg)
}

/// Connect the host adb server to a VM's Android over TCP. Reuses the bundled
/// internal adb, so the VM's Android becomes a normal adb serial.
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

/// Start the Linux microVM for an Android instance and wait until it has an
/// IP. Android itself (Waydroid) is started by the guest once its rootfs is
/// provisioned; `android_ready` reflects whether adb reaches it.
pub fn start(id: &str) -> Result<AndroidVm> {
    let cfg = recommended_config(id)?;
    microvm::start(&cfg)?;
    let vm = microvm::wait_booted(id, 90)?;
    let endpoint = vm.guest_ip.as_ref().map(|ip| format!("{ip}:5555"));

    // Try to attach adb if the guest already exposes Android over TCP.
    let android_ready = match &endpoint {
        Some(ep) => adb_connect(ep).is_ok(),
        None => false,
    };
    Ok(AndroidVm {
        id: id.into(),
        vm,
        adb_endpoint: endpoint,
        android_ready,
    })
}

pub fn stop(id: &str) {
    if let Some(vm) = microvm::status(id) {
        if let Some(ip) = vm.guest_ip {
            let _ = adb_disconnect(&format!("{ip}:5555"));
        }
    }
    microvm::stop(id);
}

pub fn status(id: &str) -> Option<AndroidVm> {
    microvm::status(id).map(|vm| {
        let endpoint = vm.guest_ip.as_ref().map(|ip| format!("{ip}:5555"));
        AndroidVm {
            id: id.into(),
            vm,
            adb_endpoint: endpoint,
            android_ready: false,
        }
    })
}

/// The exact one-time guest provisioning for Android via Waydroid, run inside
/// the VM (over vsock/ssh) when the rootfs is a Waydroid-capable distro. Kept
/// here as the executable spec of the v2.0 Android layer.
pub fn provision_script() -> &'static str {
    r#"#!/bin/sh
set -e
# Waydroid needs a glibc distro with LXC + a binder/ashmem-capable kernel.
# On a Debian/Ubuntu guest rootfs:
apt-get update
apt-get install -y curl ca-certificates lxc python3 wget
# Install Waydroid from its official repo.
curl -s https://repo.waydro.id | bash
apt-get install -y waydroid
# Download the Android image (GAPPS-free by default) and start the session.
waydroid init -s VANILLA
systemctl enable --now waydroid-container || waydroid container start &
# Expose Android's adbd over TCP for the host to connect.
waydroid shell -- setprop service.adb.tcp.port 5555 || true
waydroid shell -- stop adbd || true
waydroid shell -- start adbd || true
echo "WAYDROID_READY"
"#
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recommended_config_or_build_error() {
        match recommended_config("vm1") {
            Ok(cfg) => {
                assert_eq!(cfg.cpu_count, 4);
                assert!(cfg.memory_mb >= 2048);
                assert!(cfg.rootfs.is_some());
            }
            Err(e) => assert!(e.to_string().contains("build-guest")),
        }
    }

    #[test]
    fn provision_script_is_waydroid() {
        let s = provision_script();
        assert!(s.contains("waydroid init"));
        assert!(s.contains("service.adb.tcp.port"));
    }
}
