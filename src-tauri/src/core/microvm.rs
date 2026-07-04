//! Linux microVM management via macOS Virtualization.framework (VZ).
//!
//! MEASURED FACTS (docs/research/containerized-android-microvm.md):
//! - VZ boots a real Linux kernel on Apple Silicon with only an **ad-hoc**
//!   `com.apple.security.virtualization` entitlement — no Apple Developer
//!   provisioning profile is required (verified: config validates and the VM
//!   reaches `started=1` running Alpine's kernel+initramfs).
//! - A running Linux microVM costs **~125–193 MB of host RAM** regardless of
//!   the guest allocation (256 MB–2 GB), because VZ commits memory lazily.
//!   Compare: a full Android emulator instance costs ~2.6 GB marginal.
//!   => ~17× lighter, which is what makes 20–40 instances plausible.
//!
//! Rust ↔ VZ boundary: there is no maintained VZ crate (`apple_virt` does not
//! exist on crates.io as of this research). The production path is a small
//! bundled Objective-C helper (`wandroid-vz`, the validated `vzboot`
//! prototype) that this module configures and supervises — VZ's API is
//! Objective-C only and a full `objc2` binding is a v2.0 effort. This module
//! owns everything that is pure Rust and unit-testable: guest-kernel
//! extraction, VM configuration, and process lifecycle.

use serde::{Deserialize, Serialize};
use std::io::Read;
use std::path::{Path, PathBuf};

use super::error::{Error, Result};
use super::paths;

/// A raw ARM64 Linux kernel `Image` (VZLinuxBootLoader needs the decompressed
/// image, not the EFI-zboot `vmlinuz` wrapper distros ship).
const ARM64_IMAGE_MAGIC: &[u8; 4] = b"ARM\x64"; // at offset 56

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VmConfig {
    pub id: String,
    pub cpu_count: u32,
    pub memory_mb: u64,
    pub kernel_image: PathBuf,
    pub initrd: Option<PathBuf>,
    /// virtio-blk rootfs (ext4/erofs). Without it the kernel drops to the
    /// initramfs emergency shell (as the prototype does).
    pub rootfs: Option<PathBuf>,
    pub cmdline: String,
    /// Guest IP on the VZ NAT network; ADB connects to `<ip>:5555`.
    pub guest_adb_port: u16,
}

impl VmConfig {
    pub fn new(id: &str, memory_mb: u64, kernel_image: PathBuf) -> Self {
        Self {
            id: id.into(),
            cpu_count: 2,
            memory_mb,
            kernel_image,
            initrd: None,
            rootfs: None,
            cmdline: "console=hvc0 root=/dev/vda rw quiet".into(),
            guest_adb_port: 5555,
        }
    }
}

/// Where extracted kernels / rootfs live.
pub fn microvm_dir() -> PathBuf {
    paths::data_dir().join("microvm")
}

/// Bundled VZ helper (the signed Objective-C launcher). Absent until we ship
/// it; callers surface a clear "not available in this build" message.
pub fn vz_helper_path() -> Option<PathBuf> {
    for cand in [
        // packaged app
        std::env::current_exe()
            .ok()
            .and_then(|e| e.parent().map(|d| d.join("../Resources/wandroid-vz"))),
        // dev build
        Some(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("resources/vz/wandroid-vz")),
    ]
    .into_iter()
    .flatten()
    {
        if cand.is_file() {
            return std::fs::canonicalize(&cand).ok();
        }
    }
    None
}

/// True if `path` is a raw ARM64 kernel Image (magic `ARM\x64` at byte 56).
pub fn is_raw_arm64_image(path: &Path) -> bool {
    let mut buf = [0u8; 60];
    std::fs::File::open(path)
        .and_then(|mut f| f.read_exact(&mut buf))
        .map(|_| &buf[56..60] == ARM64_IMAGE_MAGIC)
        .unwrap_or(false)
}

/// Extract a raw ARM64 `Image` from a distro `vmlinuz` (EFI zboot: `MZ` +
/// `zimg` magic, gzip/lzma payload). Returns the raw image bytes.
/// This is the exact transform validated in the prototype.
pub fn extract_kernel_image(vmlinuz: &[u8]) -> Result<Vec<u8>> {
    // Already a raw Image?
    if vmlinuz.len() > 60 && &vmlinuz[56..60] == ARM64_IMAGE_MAGIC {
        return Ok(vmlinuz.to_vec());
    }
    // EFI zboot: "MZ\0\0" then "zimg" at offset 4.
    if vmlinuz.len() < 0x28 || &vmlinuz[0..2] != b"MZ" || &vmlinuz[4..8] != b"zimg" {
        return Err(Error::Other(
            "not a raw ARM64 Image or EFI-zboot vmlinuz".into(),
        ));
    }
    let off = u32::from_le_bytes(vmlinuz[0x08..0x0c].try_into().unwrap()) as usize;
    let size = u32::from_le_bytes(vmlinuz[0x0c..0x10].try_into().unwrap()) as usize;
    let comp = {
        let raw = &vmlinuz[0x18..0x28];
        let end = raw.iter().position(|&b| b == 0).unwrap_or(raw.len());
        std::str::from_utf8(&raw[..end]).unwrap_or("").to_string()
    };
    if off + size > vmlinuz.len() {
        return Err(Error::Other("zboot payload out of bounds".into()));
    }
    let payload = &vmlinuz[off..off + size];
    let raw = match comp.as_str() {
        "gzip" => decompress_gzip(payload)?,
        other => {
            return Err(Error::Other(format!(
                "unsupported zboot compression '{other}' (bundle a raw Image instead)"
            )))
        }
    };
    if raw.len() < 60 || &raw[56..60] != ARM64_IMAGE_MAGIC {
        return Err(Error::Other(
            "decompressed payload is not an ARM64 Image".into(),
        ));
    }
    Ok(raw)
}

/// Minimal gzip inflate via the system `gzip -dc` (no crate dependency; the
/// same tool the prototype used). Kernel images are a few MB, so a subprocess
/// is fine and keeps the dependency surface at zero.
fn decompress_gzip(data: &[u8]) -> Result<Vec<u8>> {
    use std::io::Write;
    use std::process::{Command, Stdio};
    let mut child = Command::new("/usr/bin/gzip")
        .args(["-dc"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| Error::Other(format!("gzip: {e}")))?;
    child
        .stdin
        .take()
        .unwrap()
        .write_all(data)
        .map_err(|e| Error::Other(format!("gzip write: {e}")))?;
    let out = child
        .wait_with_output()
        .map_err(|e| Error::Other(format!("gzip wait: {e}")))?;
    if !out.status.success() {
        return Err(Error::Other("gzip decompression failed".into()));
    }
    Ok(out.stdout)
}

/// Prepare a bootable kernel in `microvm_dir()` from a distro vmlinuz,
/// returning the raw Image path (idempotent, content-addressed by size).
pub fn prepare_kernel(vmlinuz_path: &Path) -> Result<PathBuf> {
    let bytes = std::fs::read(vmlinuz_path)?;
    let raw = extract_kernel_image(&bytes)?;
    let dir = microvm_dir();
    std::fs::create_dir_all(&dir)?;
    let out = dir.join(format!("Image-{}", raw.len()));
    if !out.is_file() {
        std::fs::write(&out, &raw)?;
    }
    Ok(out)
}

/// Whether this build can launch microVMs (helper present + HV support).
pub fn available() -> bool {
    vz_helper_path().is_some() && super::sdk_internal::status().hypervisor_ok
}

/// Launch a microVM via the bundled helper. Returns the child PID.
/// (Skeleton: wired for when `wandroid-vz` ships; errors clearly otherwise.)
pub fn start(config: &VmConfig) -> Result<u32> {
    let helper = vz_helper_path().ok_or_else(|| {
        Error::Other(
            "microVM support is not built into this WAndroid (no VZ helper). \
             It is an experimental v2.0 path — see docs/research/containerized-android-microvm.md"
                .into(),
        )
    })?;
    if !is_raw_arm64_image(&config.kernel_image) {
        return Err(Error::Other(
            "kernel is not a raw ARM64 Image — run prepare_kernel first".into(),
        ));
    }
    let mut cmd = std::process::Command::new(helper);
    cmd.arg(&config.kernel_image)
        .arg(config.initrd.as_deref().unwrap_or(Path::new("")))
        .arg(config.memory_mb.to_string())
        .arg(config.cpu_count.to_string())
        .arg(&config.cmdline);
    if let Some(rootfs) = &config.rootfs {
        cmd.arg(rootfs);
    }
    let child = cmd
        .spawn()
        .map_err(|e| Error::Other(format!("failed to launch VZ helper: {e}")))?;
    Ok(child.id())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn raw_image_passthrough() {
        // A fake raw Image: 60 bytes with ARM64 magic at 56.
        let mut img = vec![0u8; 100];
        img[56..60].copy_from_slice(ARM64_IMAGE_MAGIC);
        let out = extract_kernel_image(&img).unwrap();
        assert_eq!(out.len(), 100);
    }

    #[test]
    fn extracts_gzip_zboot() {
        // Build a raw Image, gzip it, wrap in a minimal EFI-zboot header.
        let mut raw = vec![0u8; 200];
        raw[56..60].copy_from_slice(ARM64_IMAGE_MAGIC);
        raw[0] = 0x11; // some content
        let gz = {
            use std::io::Write;
            use std::process::{Command, Stdio};
            let mut c = Command::new("/usr/bin/gzip")
                .arg("-c")
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()
                .unwrap();
            c.stdin.take().unwrap().write_all(&raw).unwrap();
            c.wait_with_output().unwrap().stdout
        };
        let off = 0x40usize;
        let mut vmlinuz = vec![0u8; off + gz.len()];
        vmlinuz[0..2].copy_from_slice(b"MZ");
        vmlinuz[4..8].copy_from_slice(b"zimg");
        vmlinuz[0x08..0x0c].copy_from_slice(&(off as u32).to_le_bytes());
        vmlinuz[0x0c..0x10].copy_from_slice(&(gz.len() as u32).to_le_bytes());
        vmlinuz[0x18..0x1c].copy_from_slice(b"gzip");
        vmlinuz[off..].copy_from_slice(&gz);

        let out = extract_kernel_image(&vmlinuz).unwrap();
        assert_eq!(out.len(), 200);
        assert_eq!(&out[56..60], ARM64_IMAGE_MAGIC);
        assert_eq!(out[0], 0x11);
    }

    #[test]
    fn rejects_garbage() {
        assert!(extract_kernel_image(b"not a kernel at all").is_err());
    }

    #[test]
    fn config_defaults() {
        let c = VmConfig::new("vm1", 512, PathBuf::from("/tmp/Image"));
        assert_eq!(c.cpu_count, 2);
        assert_eq!(c.guest_adb_port, 5555);
        assert!(c.cmdline.contains("console=hvc0"));
    }

    #[test]
    fn start_without_helper_is_clear() {
        // In dev/test there is no bundled helper; the error must be explicit.
        if vz_helper_path().is_none() {
            let c = VmConfig::new("vm1", 512, PathBuf::from("/tmp/Image"));
            let err = start(&c).unwrap_err().to_string();
            assert!(err.contains("microVM"), "unexpected: {err}");
        }
    }
}
