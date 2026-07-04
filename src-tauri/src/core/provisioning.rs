//! One-time provisioning of an Android microVM rootfs, in Rust.
//!
//! macOS can't run `debootstrap`/Waydroid, so provisioning happens INSIDE a
//! builder microVM: this module boots the binder kernel with an initramfs whose
//! `/init` is `resources/vz/provision-android.sh`, against a fresh ext4 disk.
//! That script builds a Debian arm64 rootfs + Waydroid + the downloaded Android
//! image, printing `PROGRESS <pct> <msg>` lines that we forward to a callback,
//! then powers off. The disk (`android-rootfs.img`) persists; a `.provisioned`
//! marker records success. `container_android::start` boots it later.

use std::io::BufRead;
use std::path::{Path, PathBuf};
use std::process::Command;

use super::container_android::{set_exec, shq};
use super::error::{Error, Result};
use super::microvm;

/// Rootfs size for a provisioned Android instance (sparse; Debian ~1.5 GB +
/// the Android image ~1.6 GB + headroom).
const ROOTFS_BYTES: u64 = 16 * 1024 * 1024 * 1024;
/// Provisioning is a long download-heavy build; cap the wait generously.
const PROVISION_TIMEOUT_SECS: u64 = 50 * 60;

/// Whether `dir` holds a fully provisioned Android rootfs.
pub fn is_provisioned(dir: &Path) -> bool {
    dir.join(".provisioned").is_file() && dir.join("android-rootfs.img").is_file()
}

/// The shared base rootfs directory. It is provisioned once (~20-40 min); each
/// microVM instance gets an instant APFS copy-on-write clone of the base image
/// (see `container_android::clone_base_rootfs`), so provisioning is paid once.
pub fn base_dir() -> PathBuf {
    microvm::microvm_dir().join("base-android")
}

/// Whether the shared base rootfs is provisioned.
pub fn base_provisioned() -> bool {
    is_provisioned(&base_dir())
}

/// Path to the provisioned base image, if present.
pub fn base_image() -> Option<PathBuf> {
    base_provisioned().then(|| base_dir().join("android-rootfs.img"))
}

/// Provision an Android rootfs image under `dir` (idempotent: returns
/// immediately if already provisioned). Calls `progress(percent, message)` as
/// the builder VM reports progress. On failure the partial image is removed so
/// a retry starts clean (the debootstrap pipeline isn't resumable mid-step).
pub fn provision_microvm_rootfs(dir: &Path, progress: impl Fn(u8, &str)) -> Result<PathBuf> {
    let img = dir.join("android-rootfs.img");
    let marker = dir.join(".provisioned");
    if marker.is_file() && img.is_file() {
        progress(100, "Already provisioned");
        return Ok(img);
    }

    let helper = microvm::vz_helper_path()
        .ok_or_else(|| Error::Other("microVM support is not built (no VZ helper)".into()))?;
    let kernel = microvm::vz_resource("guest-kernel-android").ok_or_else(|| {
        Error::Other(
            "the binder-enabled Android kernel is not built — run \
             src-tauri/resources/vz/build-kernel-android.sh"
                .into(),
        )
    })?;
    let script = microvm::vz_resource("provision-android.sh")
        .ok_or_else(|| Error::Other("resources/vz/provision-android.sh is missing".into()))?;

    std::fs::create_dir_all(dir)?;
    // Fresh sparse rootfs (drop any partial image from a prior failed run).
    let _ = std::fs::remove_file(&img);
    let f = std::fs::File::create(&img)?;
    f.set_len(ROOTFS_BYTES)?;
    drop(f);

    let initrd = build_provision_initrd(dir, &script)?;

    let log = dir.join("provision.log");
    let _ = std::fs::remove_file(&log);
    let logf = std::fs::File::create(&log)?;
    progress(1, "Starting the provisioning VM");
    let mut child = Command::new(&helper)
        .arg(&kernel)
        .arg(&initrd)
        .arg("4096")
        .arg("4")
        .arg("console=hvc0")
        .arg(&img)
        .stdout(std::process::Stdio::from(logf.try_clone()?))
        .stderr(std::process::Stdio::from(logf))
        .stdin(std::process::Stdio::null())
        .spawn()
        .map_err(|e| Error::Other(format!("failed to launch provisioning VM: {e}")))?;

    let result = watch_provision(&log, child.id(), &progress);

    // Stop the builder VM regardless of outcome.
    let _ = child.kill();
    let _ = child.wait();
    let _ = std::fs::remove_file(&initrd);

    match result {
        Ok(()) => {
            std::fs::write(
                &marker,
                chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
            )?;
            progress(100, "Provisioned");
            Ok(img)
        }
        Err(e) => {
            let _ = std::fs::remove_file(&img);
            Err(e)
        }
    }
}

/// Provision with up to `attempts` clean retries (debootstrap/downloads are
/// flaky). Each attempt re-runs the whole pipeline on a fresh disk.
pub fn provision_with_retries(
    dir: &Path,
    attempts: u8,
    progress: impl Fn(u8, &str),
) -> Result<PathBuf> {
    let mut last = Error::Other("no provisioning attempt ran".into());
    for attempt in 1..=attempts.max(1) {
        match provision_microvm_rootfs(dir, &progress) {
            Ok(p) => return Ok(p),
            Err(e) => {
                progress(
                    0,
                    &format!("Attempt {attempt} failed: {e}. Retrying from the start…"),
                );
                last = e;
            }
        }
    }
    Err(last)
}

/// Build the provisioning initramfs: the base busybox initramfs with its
/// `/init` replaced by `provision-android.sh`.
fn build_provision_initrd(dir: &Path, script: &Path) -> Result<PathBuf> {
    let (_, base) = microvm::bundled_guest()?;
    let work = dir.join("prov-initrd-build");
    let _ = std::fs::remove_dir_all(&work);
    std::fs::create_dir_all(&work)?;
    super::container_android::sh(&format!(
        "gzip -dc {b} | ( cd {w} && cpio -id 2>/dev/null )",
        b = shq(&base),
        w = shq(&work),
    ))?;
    std::fs::copy(script, work.join("init"))?;
    set_exec(&work.join("init"))?;
    let out = dir.join("provision-initrd.gz");
    super::container_android::sh(&format!(
        "( cd {w} && find . | cpio -o -H newc 2>/dev/null | gzip -9 ) > {o}",
        w = shq(&work),
        o = shq(&out),
    ))?;
    let _ = std::fs::remove_dir_all(&work);
    if !out.is_file() || std::fs::metadata(&out).map(|m| m.len()).unwrap_or(0) == 0 {
        return Err(Error::Other("provisioning initramfs build failed".into()));
    }
    Ok(out)
}

/// Tail the builder console, forwarding `PROGRESS` lines to `progress` until a
/// terminal marker, VM exit, or timeout.
fn watch_provision(log: &Path, pid: u32, progress: &impl Fn(u8, &str)) -> Result<()> {
    let deadline =
        std::time::Instant::now() + std::time::Duration::from_secs(PROVISION_TIMEOUT_SECS);
    let mut seen_lines = 0usize;
    loop {
        if let Ok(f) = std::fs::File::open(log) {
            let lines: Vec<String> = std::io::BufReader::new(f)
                .lines()
                .map_while(std::io::Result::ok)
                .collect();
            for line in lines.iter().skip(seen_lines) {
                if let Some((pct, msg)) = parse_progress(line) {
                    progress(pct, msg);
                }
                if line.contains("PROVISION_COMPLETE") {
                    return Ok(());
                }
                if let Some(step) = line.strip_prefix("PROVISION_FAIL ") {
                    return Err(Error::Other(format!(
                        "provisioning failed at step '{}'",
                        step.trim()
                    )));
                }
            }
            seen_lines = lines.len();
        }
        // VM exited without a terminal marker?
        if unsafe { libc_kill(pid as i32, 0) } != 0 {
            return Err(Error::Other(
                "provisioning VM exited before completing".into(),
            ));
        }
        if std::time::Instant::now() > deadline {
            return Err(Error::Other("provisioning timed out".into()));
        }
        std::thread::sleep(std::time::Duration::from_millis(500));
    }
}

/// Parse a `PROGRESS <pct> <message>` console line.
pub fn parse_progress(line: &str) -> Option<(u8, &str)> {
    let rest = line.strip_prefix("PROGRESS ")?;
    let (num, msg) = rest.split_once(' ')?;
    let pct: u8 = num.trim().parse().ok()?;
    Some((pct.min(100), msg.trim()))
}

extern "C" {
    #[link_name = "kill"]
    fn libc_kill(pid: i32, sig: i32) -> i32;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_progress_lines() {
        assert_eq!(
            parse_progress("PROGRESS 45 Installing Waydroid"),
            Some((45, "Installing Waydroid"))
        );
        assert_eq!(parse_progress("PROGRESS 100 Done"), Some((100, "Done")));
        assert_eq!(parse_progress("PROGRESS 250 over"), Some((100, "over")));
        assert_eq!(parse_progress("not a progress line"), None);
        assert_eq!(parse_progress("PROGRESS bad"), None);
    }

    #[test]
    fn unprovisioned_dir() {
        let d = std::env::temp_dir().join("wandroid-prov-test-none");
        let _ = std::fs::remove_dir_all(&d);
        assert!(!is_provisioned(&d));
    }
}
