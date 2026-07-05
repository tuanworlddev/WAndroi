//! Runtime readiness for the Lightweight (microVM) engine.
//!
//! WAndroid is now microVM-only, so "setup" reduces to making the bundled
//! `adb` (platform-tools) available under the app's data dir — the host talks
//! to Android over adb (vsock/TCP). No emulator, no system images, no
//! downloads: everything ships in the app bundle.

use serde::Serialize;
use std::path::Path;
use std::process::Command;

use super::error::{Error, Result};
use super::paths;

#[derive(Debug, Clone, Serialize)]
pub struct InternalSdkStatus {
    pub sdk_root: String,
    pub data_dir: String,
    /// adb present → the app can drive Lightweight devices.
    pub ready: bool,
    /// Kept for API compatibility with the frontend; equals `ready`.
    pub tools_ready: bool,
    /// Apple Hypervisor available (VZ needs it).
    pub hypervisor_ok: bool,
    /// The binder-enabled Android kernel is bundled.
    pub android_kernel_ready: bool,
    /// The shared base Android rootfs has been provisioned.
    pub base_provisioned: bool,
}

fn hypervisor_ok() -> bool {
    Command::new("sysctl")
        .args(["-n", "kern.hv_support"])
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim() == "1")
        .unwrap_or(false)
}

pub fn status() -> InternalSdkStatus {
    let adb_ready = paths::adb_bin().is_file();
    InternalSdkStatus {
        sdk_root: paths::sdk_dir().to_string_lossy().into_owned(),
        data_dir: paths::data_dir().to_string_lossy().into_owned(),
        ready: adb_ready,
        tools_ready: adb_ready,
        hypervisor_ok: hypervisor_ok(),
        android_kernel_ready: super::microvm::android_kernel_available(),
        base_provisioned: super::provisioning::base_provisioned(),
    }
}

/// First-run setup: copy the bundled `platform-tools` (adb) into the data dir
/// if it isn't there yet. adb always ships in the app bundle, so this is
/// offline and instant; there is nothing to download.
pub fn run_setup() -> Result<InternalSdkStatus> {
    std::fs::create_dir_all(paths::sdk_dir())?;
    if !paths::adb_bin().is_file() {
        let bundle = paths::bundled_sdk_dir()
            .ok_or_else(|| Error::Other("bundled platform-tools not found in the app".into()))?;
        let src = bundle.join("platform-tools");
        if !src.join("adb").is_file() {
            return Err(Error::Other(
                "the app bundle is missing platform-tools/adb".into(),
            ));
        }
        copy_tree(&src, &paths::sdk_dir().join("platform-tools"))?;
        // adb must be executable after the copy.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if let Ok(meta) = std::fs::metadata(paths::adb_bin()) {
                let mut perm = meta.permissions();
                perm.set_mode(0o755);
                let _ = std::fs::set_permissions(paths::adb_bin(), perm);
            }
        }
    }
    Ok(status())
}

/// Recursively copy `src` into `dst` (preserving unix mode bits).
fn copy_tree(src: &Path, dst: &Path) -> Result<()> {
    std::fs::create_dir_all(dst)?;
    for entry in std::fs::read_dir(src)? {
        let entry = entry?;
        let from = entry.path();
        let to = dst.join(entry.file_name());
        let ft = entry.file_type()?;
        if ft.is_dir() {
            copy_tree(&from, &to)?;
        } else if ft.is_symlink() {
            // Recreate symlinks as-is (platform-tools has a few).
            #[cfg(unix)]
            if let Ok(target) = std::fs::read_link(&from) {
                let _ = std::fs::remove_file(&to);
                std::os::unix::fs::symlink(target, &to)?;
            }
        } else {
            std::fs::copy(&from, &to)?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let mode = std::fs::metadata(&from)?.permissions().mode();
                let _ = std::fs::set_permissions(&to, std::fs::Permissions::from_mode(mode));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_reports_paths() {
        let s = status();
        assert!(s.sdk_root.ends_with("sdk"));
        assert_eq!(s.ready, s.tools_ready);
    }
}
