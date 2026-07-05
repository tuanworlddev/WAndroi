//! Linux microVM management via macOS Virtualization.framework (VZ) — the
//! v2.0 high-density engine.
//!
//! MEASURED FACTS (docs/research/containerized-android-microvm.md):
//! - VZ boots a real Linux kernel on Apple Silicon with only an **ad-hoc**
//!   `com.apple.security.virtualization` entitlement — no Apple Developer
//!   provisioning profile. NAT networking, vsock and virtio-blk are all
//!   allowed ad-hoc (verified: guest reaches full Alpine userspace, gets a
//!   192.168.64.x address via NAT DHCP, and reaches the internet).
//! - A running full-userspace Linux microVM (network + disk) costs
//!   **~177 MB of host RAM** (allocation 1 GB), flat across sizes because VZ
//!   commits memory lazily. A full Android emulator instance costs ~2.6 GB
//!   marginal → **~17× lighter**, the basis for 20–40 instances.
//!
//! Rust ↔ VZ boundary: no maintained VZ crate exists (`apple_virt` is not on
//! crates.io). We ship a small bundled Objective-C helper (`wandroid-vz`)
//! that this module configures and supervises. Everything host-side —
//! kernel prep, disk provisioning, process lifecycle, console watching, and
//! guest-IP discovery — is pure Rust here.

use serde::{Deserialize, Serialize};
use std::io::{BufRead, Read};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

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
    pub initrd: PathBuf,
    /// virtio-blk rootfs (created on demand). Persists guest state.
    pub rootfs: Option<PathBuf>,
    pub cmdline: String,
    /// Extra helper flags appended after the positional args (`--ctl <sock>`,
    /// `--state-dir <dir>`, `--disk-sync none`, …). Empty for callers that
    /// predate them — the helper's 5/6-arg form is unchanged.
    #[serde(default)]
    pub extra_args: Vec<String>,
}

impl VmConfig {
    /// A default Linux microVM using the bundled base guest assets.
    pub fn linux(id: &str, memory_mb: u64) -> Result<Self> {
        let (kernel, initrd) = bundled_guest()?;
        Ok(Self {
            id: id.into(),
            cpu_count: 2,
            memory_mb,
            kernel_image: kernel,
            initrd,
            rootfs: None,
            cmdline: "console=hvc0 quiet".into(),
            extra_args: Vec::new(),
        })
    }

    /// An Android-capable microVM: uses the binder-enabled kernel
    /// (`guest-kernel-android`, built by build-guest with
    /// CONFIG_ANDROID_BINDER_IPC/BINDERFS/EXT4/OVERLAY/VIRTIO built-in). Falls
    /// back to the base kernel with a clear error if the Android kernel isn't
    /// built yet.
    pub fn android(id: &str, memory_mb: u64) -> Result<Self> {
        let kernel = resource("guest-kernel-android").ok_or_else(|| {
            Error::Other(
                "the binder-enabled Android kernel is not built — run \
                 src-tauri/resources/vz/build-guest.sh (it compiles a kernel \
                 with CONFIG_ANDROID_BINDER_IPC built in)"
                    .into(),
            )
        })?;
        let initrd = resource("guest-initramfs-android.gz")
            .or_else(|| resource("guest-initramfs.gz"))
            .ok_or_else(|| Error::Other("Android guest initramfs missing".into()))?;
        // The display is software-rendered (pixman) and the compositor + Android
        // are CPU-bound, so more vCPUs make it noticeably smoother. Scale with
        // the host but leave headroom for macOS + other instances: half the
        // cores, clamped to 3-6.
        let host_cores = std::thread::available_parallelism()
            .map(|n| n.get() as u32)
            .unwrap_or(4);
        let cpu_count = (host_cores / 2).clamp(3, 6);
        Ok(Self {
            id: id.into(),
            cpu_count,
            memory_mb,
            kernel_image: kernel,
            initrd,
            rootfs: None,
            cmdline: "console=hvc0 quiet".into(),
            extra_args: Vec::new(),
        })
    }
}

/// Whether the binder-enabled Android kernel is bundled.
pub fn android_kernel_available() -> bool {
    resource("guest-kernel-android").is_some()
}

/// Live state of a running microVM.
#[derive(Debug, Clone, Serialize)]
pub struct VmStatus {
    pub id: String,
    pub running: bool,
    pub booted: bool,
    pub guest_ip: Option<String>,
    pub pid: Option<u32>,
}

struct VmHandle {
    id: String,
    pid: u32,
    booted: Arc<AtomicBool>,
    guest_ip: Arc<Mutex<Option<String>>>,
    stop: Arc<AtomicBool>,
    log_path: PathBuf,
}

fn registry() -> &'static Mutex<std::collections::HashMap<String, Arc<VmHandle>>> {
    static R: OnceLock<Mutex<std::collections::HashMap<String, Arc<VmHandle>>>> = OnceLock::new();
    R.get_or_init(|| Mutex::new(std::collections::HashMap::new()))
}

pub fn microvm_dir() -> PathBuf {
    paths::data_dir().join("microvm")
}

/// Deterministic helper control-socket path for a VM id. Lives in the OS temp
/// dir because AF_UNIX `sun_path` is 104 bytes on macOS and the app-data path
/// is too long; deterministic so snapshot/vsock code can find a running VM's
/// socket without extra registry state.
pub fn ctl_sock_path(id: &str) -> PathBuf {
    std::env::temp_dir().join(format!("wvz-{id}.sock"))
}

/// Bundled VZ helper.
pub fn vz_helper_path() -> Option<PathBuf> {
    resource("wandroid-vz")
}

/// Bundled guest kernel + initramfs, or an error explaining the build step.
pub fn bundled_guest() -> Result<(PathBuf, PathBuf)> {
    let kernel = resource("guest-kernel");
    let initrd = resource("guest-initramfs.gz");
    match (kernel, initrd) {
        (Some(k), Some(i)) => Ok((k, i)),
        _ => Err(Error::Other(
            "microVM guest assets are not built — run \
             src-tauri/resources/vz/build-guest.sh"
                .into(),
        )),
    }
}

/// Public accessor for a bundled `resources/vz/<name>` file (used by
/// `container_android` to locate `android-start.sh` etc.).
pub fn vz_resource(name: &str) -> Option<PathBuf> {
    resource(name)
}

fn resource(name: &str) -> Option<PathBuf> {
    for cand in [
        std::env::current_exe().ok().and_then(|e| {
            e.parent()
                .map(|d| d.join(format!("../Resources/resources/vz/{name}")))
        }),
        std::env::current_exe().ok().and_then(|e| {
            e.parent()
                .map(|d| d.join(format!("../Resources/vz/{name}")))
        }),
        Some(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(format!("resources/vz/{name}"))),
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

/// Extract a raw ARM64 `Image` from a distro `vmlinuz` (EFI zboot).
pub fn extract_kernel_image(vmlinuz: &[u8]) -> Result<Vec<u8>> {
    if vmlinuz.len() > 60 && &vmlinuz[56..60] == ARM64_IMAGE_MAGIC {
        return Ok(vmlinuz.to_vec());
    }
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
                "unsupported zboot compression '{other}'"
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
    child.stdin.take().unwrap().write_all(data).ok();
    let out = child
        .wait_with_output()
        .map_err(|e| Error::Other(format!("gzip wait: {e}")))?;
    if !out.status.success() {
        return Err(Error::Other("gzip decompression failed".into()));
    }
    Ok(out.stdout)
}

/// Whether this build can launch microVMs.
pub fn available() -> bool {
    vz_helper_path().is_some()
        && bundled_guest().is_ok()
        && super::sdk_internal::status().hypervisor_ok
}

/// Provision a blank raw rootfs disk of `size_gb` for a VM (sparse file).
pub fn ensure_rootfs(config: &VmConfig, size_gb: u64) -> Result<PathBuf> {
    let dir = microvm_dir().join(&config.id);
    std::fs::create_dir_all(&dir)?;
    let disk = dir.join("rootfs.img");
    if !disk.is_file() {
        let f = std::fs::File::create(&disk)?;
        f.set_len(size_gb * 1024 * 1024 * 1024)?; // sparse
    }
    Ok(disk)
}

/// Restore-aware start options. `restore_state` relaunches from a VZ machine
/// snapshot instead of cold-booting; `known_ip` pre-fills the guest IP for
/// restored VMs (their console never re-prints the boot markers).
#[derive(Debug, Default)]
pub struct StartExtras {
    pub restore_state: Option<PathBuf>,
    pub known_ip: Option<String>,
}

/// Start a microVM and supervise it. Returns immediately after spawn; the
/// console watcher fills in booted/guest_ip as the guest comes up.
pub fn start(config: &VmConfig) -> Result<VmStatus> {
    start_with(config, StartExtras::default())
}

/// [`start`] with restore support — the registry, reaper, console watcher and
/// [`stop`] all work identically for restored VMs.
pub fn start_with(config: &VmConfig, extras: StartExtras) -> Result<VmStatus> {
    let helper = vz_helper_path()
        .ok_or_else(|| Error::Other("microVM support is not built (no VZ helper)".into()))?;
    if !is_raw_arm64_image(&config.kernel_image) {
        return Err(Error::Other(
            "kernel is not a raw ARM64 Image (run build-guest.sh)".into(),
        ));
    }
    stop(&config.id); // replace any previous VM with this id

    let dir = microvm_dir().join(&config.id);
    std::fs::create_dir_all(&dir)?;
    let log_path = dir.join("console.log");
    let log = std::fs::File::create(&log_path)?;

    let mut cmd = std::process::Command::new(&helper);
    cmd.arg(&config.kernel_image)
        .arg(&config.initrd)
        .arg(config.memory_mb.to_string())
        .arg(config.cpu_count.to_string())
        .arg(&config.cmdline);
    if let Some(rootfs) = &config.rootfs {
        cmd.arg(rootfs);
    }
    cmd.args(&config.extra_args);
    if let Some(state) = &extras.restore_state {
        cmd.arg("--restore").arg(state);
    }
    // stdout = guest console → log file (we tail it for IP); stdin null.
    let log_err = log.try_clone()?;
    let mut child = cmd
        .stdout(std::process::Stdio::from(log))
        .stderr(std::process::Stdio::from(log_err))
        .stdin(std::process::Stdio::null())
        .spawn()
        .map_err(|e| Error::Other(format!("failed to launch VZ helper: {e}")))?;
    let pid = child.id();

    let handle = Arc::new(VmHandle {
        id: config.id.clone(),
        pid,
        booted: Arc::new(AtomicBool::new(false)),
        guest_ip: Arc::new(Mutex::new(extras.known_ip)),
        stop: Arc::new(AtomicBool::new(false)),
        log_path: log_path.clone(),
    });

    // Reaper.
    {
        let handle = handle.clone();
        std::thread::spawn(move || {
            let _ = child.wait();
            handle.stop.store(true, Ordering::Relaxed);
            handle.booted.store(false, Ordering::Relaxed);
        });
    }
    // Console watcher: parse "inet 192.168.64.x" and the READY marker.
    {
        let handle = handle.clone();
        std::thread::spawn(move || watch_console(&handle));
    }

    registry()
        .lock()
        .unwrap()
        .insert(config.id.clone(), handle.clone());
    log::info!(target: "microvm", "started VM {} (pid {pid})", config.id);
    Ok(status_of(&handle))
}

fn watch_console(handle: &VmHandle) {
    // Poll the growing log for the guest IP and READY marker.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    loop {
        if handle.stop.load(Ordering::Relaxed) || std::time::Instant::now() > deadline {
            return;
        }
        if let Ok(f) = std::fs::File::open(&handle.log_path) {
            let reader = std::io::BufReader::new(f);
            for line in reader.lines().map_while(std::io::Result::ok) {
                if let Some(ip) = parse_guest_ip(&line) {
                    *handle.guest_ip.lock().unwrap() = Some(ip);
                }
                // The Linux guest prints "GUEST_IP=x"; the Android guest
                // (android-start.sh) prints "GUEST_IP=" and "ANDROID_ADB=x:5555".
                if let Some(ip) = parse_marker_ip(&line) {
                    *handle.guest_ip.lock().unwrap() = Some(ip);
                }
                // Ready when the base guest prints READY, the Android guest
                // finishes its startup (START_DONE, after boot_completed), or a
                // snapshot restore resumes (the helper prints the marker; the
                // guest console never re-prints its boot lines).
                if line.contains("=== READY ===")
                    || line.contains("=== START_DONE ===")
                    || line.contains("restored+resumed")
                {
                    handle.booted.store(true, Ordering::Relaxed);
                    log::info!(
                        target: "microvm",
                        "VM {} booted, ip={:?}",
                        handle.id,
                        handle.guest_ip.lock().unwrap().clone()
                    );
                    return;
                }
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(400));
    }
}

/// Extract "192.168.64.x" from an `ip addr` line (skip loopback).
pub fn parse_guest_ip(line: &str) -> Option<String> {
    let idx = line.find("inet ")?;
    let rest = &line[idx + 5..];
    let addr = rest.split('/').next()?.split_whitespace().next()?;
    if addr.starts_with("127.") {
        return None;
    }
    // Must look like an IPv4 in the VZ NAT range.
    let ok = addr.split('.').count() == 4
        && addr.split('.').all(|o| o.parse::<u8>().is_ok())
        && !addr.starts_with("127.");
    ok.then(|| addr.to_string())
}

/// Extract the guest IP from an explicit marker line the guest init prints:
/// `GUEST_IP=192.168.64.x` or `ANDROID_ADB=192.168.64.x:5555`.
pub fn parse_marker_ip(line: &str) -> Option<String> {
    let val = line
        .strip_prefix("GUEST_IP=")
        .or_else(|| line.strip_prefix("ANDROID_ADB="))?;
    let addr = val.trim().split(':').next()?.trim();
    let ok = !addr.is_empty()
        && !addr.starts_with("127.")
        && addr.split('.').count() == 4
        && addr.split('.').all(|o| o.parse::<u8>().is_ok());
    ok.then(|| addr.to_string())
}

fn status_of(h: &VmHandle) -> VmStatus {
    VmStatus {
        id: h.id.clone(),
        running: !h.stop.load(Ordering::Relaxed),
        booted: h.booted.load(Ordering::Relaxed),
        guest_ip: h.guest_ip.lock().unwrap().clone(),
        pid: Some(h.pid),
    }
}

pub fn status(id: &str) -> Option<VmStatus> {
    registry().lock().unwrap().get(id).map(|h| status_of(h))
}

pub fn list() -> Vec<VmStatus> {
    registry()
        .lock()
        .unwrap()
        .values()
        .map(|h| status_of(h))
        .collect()
}

/// Wait until the guest prints READY (network up) or a timeout.
pub fn wait_booted(id: &str, timeout_secs: u64) -> Result<VmStatus> {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(timeout_secs);
    loop {
        let Some(h) = registry().lock().unwrap().get(id).cloned() else {
            return Err(Error::Other(format!("VM {id} not found")));
        };
        if h.booted.load(Ordering::Relaxed) {
            return Ok(status_of(&h));
        }
        if h.stop.load(Ordering::Relaxed) {
            return Err(Error::Other(format!("VM {id} exited before boot")));
        }
        if std::time::Instant::now() > deadline {
            return Err(Error::BootTimeout { timeout_secs });
        }
        std::thread::sleep(std::time::Duration::from_millis(300));
    }
}

/// Stop every running microVM (app-exit cleanup — VZ VMs are child processes
/// that must be powered off so they don't linger).
pub fn stop_all() {
    let ids: Vec<String> = registry().lock().unwrap().keys().cloned().collect();
    for id in ids {
        stop(&id);
    }
}

pub fn stop(id: &str) {
    if let Some(h) = registry().lock().unwrap().remove(id) {
        h.stop.store(true, Ordering::Relaxed);
        // SIGTERM the helper; VZ powers the guest off cleanly.
        unsafe {
            libc_kill(h.pid as i32, 15);
        }
        for _ in 0..20 {
            if unsafe { libc_kill(h.pid as i32, 0) } != 0 {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(200));
        }
        unsafe {
            libc_kill(h.pid as i32, 9);
        }
        log::info!(target: "microvm", "stopped VM {id}");
    }
}

extern "C" {
    #[link_name = "kill"]
    fn libc_kill(pid: i32, sig: i32) -> i32;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn raw_image_passthrough() {
        let mut img = vec![0u8; 100];
        img[56..60].copy_from_slice(ARM64_IMAGE_MAGIC);
        assert_eq!(extract_kernel_image(&img).unwrap().len(), 100);
    }

    #[test]
    fn extracts_gzip_zboot() {
        let mut raw = vec![0u8; 200];
        raw[56..60].copy_from_slice(ARM64_IMAGE_MAGIC);
        raw[0] = 0x11;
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
        let mut v = vec![0u8; off + gz.len()];
        v[0..2].copy_from_slice(b"MZ");
        v[4..8].copy_from_slice(b"zimg");
        v[0x08..0x0c].copy_from_slice(&(off as u32).to_le_bytes());
        v[0x0c..0x10].copy_from_slice(&(gz.len() as u32).to_le_bytes());
        v[0x18..0x1c].copy_from_slice(b"gzip");
        v[off..].copy_from_slice(&gz);
        let out = extract_kernel_image(&v).unwrap();
        assert_eq!(out.len(), 200);
        assert_eq!(&out[56..60], ARM64_IMAGE_MAGIC);
    }

    #[test]
    fn parses_guest_ip() {
        assert_eq!(
            parse_guest_ip("    inet 192.168.64.4/24 scope global eth0"),
            Some("192.168.64.4".into())
        );
        assert_eq!(parse_guest_ip("    inet 127.0.0.1/8 scope host lo"), None);
        assert_eq!(parse_guest_ip("no inet here"), None);
    }

    #[test]
    fn parses_marker_ip() {
        assert_eq!(
            parse_marker_ip("GUEST_IP=192.168.64.7"),
            Some("192.168.64.7".into())
        );
        assert_eq!(
            parse_marker_ip("ANDROID_ADB=192.168.64.55:5555"),
            Some("192.168.64.55".into())
        );
        assert_eq!(parse_marker_ip("GUEST_IP="), None);
        assert_eq!(parse_marker_ip("GUEST_IP=127.0.0.1"), None);
        assert_eq!(parse_marker_ip("unrelated line"), None);
    }

    #[test]
    fn config_uses_bundled_guest_or_errors() {
        // In a dev checkout the guest may or may not be built; both are fine.
        match VmConfig::linux("vm1", 512) {
            Ok(c) => {
                assert!(c.cmdline.contains("console=hvc0"));
                assert_eq!(c.cpu_count, 2);
            }
            Err(e) => assert!(e.to_string().contains("build-guest")),
        }
    }
}
