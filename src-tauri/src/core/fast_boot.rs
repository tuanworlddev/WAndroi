//! D1 research prototype: (near-)instant Android microVM start via VZ
//! machine-state snapshots (`saveMachineStateToURL` / `restoreMachineStateFromURL`,
//! macOS 14+), driven through the extended `wandroid-vz` helper.
//!
//! Protocol (all verified live on macOS 26.5 / M5 — see
//! docs/research/breakthrough-performance.md for numbers):
//! 1. Cold-boot a VM with `--ctl <sock> --state-dir <dir>` (the state dir
//!    persists the MAC + VZ machine identifier — restore REQUIRES an
//!    identical configuration, and both are randomized per process without it).
//! 2. When the guest is ready: `pause` → `save <file>` → clone the disk
//!    (APFS COW, [`apfs_vm_clone`]) → kill the VM. State file + disk clone
//!    together are the snapshot; they must stay paired (the memory image
//!    references exactly that disk content).
//! 3. Later: re-clone the snapshot disk over the live disk and relaunch the
//!    helper with `--restore <file>` + the same state dir. The guest resumes
//!    where it was — no kernel boot, no Android boot, no Waydroid session
//!    start. adb reconnects over TCP to the same IP (same MAC → same NAT
//!    DHCP lease).
//!
//! This module is deliberately self-contained (spawns the helper itself) so
//! the production `microvm::start` path stays untouched while the approach is
//! validated; integration is sketched in the research doc's roadmap.

use std::io::{BufRead, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use super::apfs_vm_clone;
use super::error::{Error, Result};
use super::microvm::{self, VmConfig};

/// Everything needed to bring a saved VM back, stored beside the two big
/// artifacts (`vm.vzstate` machine state + `disk.img` frozen rootfs clone).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SnapshotMeta {
    pub vm_id: String,
    pub guest_ip: Option<String>,
    pub ram_mb: u64,
    pub cpu_count: u32,
    pub cmdline: String,
    pub kernel: PathBuf,
    pub initrd: PathBuf,
    /// Directory holding machine-id.bin + mac.txt (must be reused on restore).
    pub state_dir: PathBuf,
    /// Staleness signature of the boot stack this snapshot was taken on
    /// (see snapshot_manager::stack_signature). Empty = research snapshots.
    #[serde(default)]
    pub signature: String,
    /// RFC3339 creation time (for the UI).
    #[serde(default)]
    pub created_at: String,
}

/// A snapshot directory: `vm.vzstate` + `disk.img` + `meta.json`.
#[derive(Debug, Clone)]
pub struct Snapshot {
    pub dir: PathBuf,
}

impl Snapshot {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self { dir: dir.into() }
    }
    pub fn state_file(&self) -> PathBuf {
        self.dir.join("vm.vzstate")
    }
    pub fn disk_file(&self) -> PathBuf {
        self.dir.join("disk.img")
    }
    pub fn meta_file(&self) -> PathBuf {
        self.dir.join("meta.json")
    }
    pub fn exists(&self) -> bool {
        self.state_file().is_file() && self.disk_file().is_file() && self.meta_file().is_file()
    }
    pub fn load_meta(&self) -> Result<SnapshotMeta> {
        let raw = std::fs::read_to_string(self.meta_file())?;
        serde_json::from_str(&raw).map_err(|e| Error::Other(format!("snapshot meta: {e}")))
    }
}

/// Send one line command to the helper's control socket, return its reply.
/// Replies are `ok[ info]` / `err message`; `err` becomes an [`Error`].
pub fn ctl(sock: &Path, cmd: &str) -> Result<String> {
    let mut conn = std::os::unix::net::UnixStream::connect(sock)
        .map_err(|e| Error::Other(format!("ctl connect {}: {e}", sock.display())))?;
    conn.set_read_timeout(Some(Duration::from_secs(120)))?;
    conn.write_all(format!("{cmd}\n").as_bytes())?;
    let mut reader = std::io::BufReader::new(&mut conn);
    let mut line = String::new();
    reader.read_line(&mut line)?;
    let line = line.trim().to_string();
    match line.strip_prefix("err ") {
        Some(msg) => Err(Error::Other(format!("vz ctl {cmd}: {msg}"))),
        None if line.starts_with("ok") => Ok(line),
        None => Err(Error::Other(format!("vz ctl {cmd}: bad reply '{line}'"))),
    }
}

/// Timings + sizes from [`save_snapshot`], for the research benchmarks.
#[derive(Debug, Clone, Serialize)]
pub struct SaveStats {
    pub pause_ms: u128,
    pub save_ms: u128,
    pub state_bytes: u64,
    pub disk_clone_ms: u128,
}

/// Pause the VM behind `ctl_sock`, save its machine state, and freeze the
/// disk beside it (APFS clone). The VM is left PAUSED — callers either
/// `resume` it or (typical) kill it, since the snapshot replaces it.
pub fn save_snapshot(
    ctl_sock: &Path,
    live_disk: &Path,
    snap: &Snapshot,
    meta: &SnapshotMeta,
) -> Result<SaveStats> {
    std::fs::create_dir_all(&snap.dir)?;

    let t = Instant::now();
    ctl(ctl_sock, "pause")?;
    let pause_ms = t.elapsed().as_millis();

    let t = Instant::now();
    let state = snap.state_file();
    let _ = std::fs::remove_file(&state);
    ctl(ctl_sock, &format!("save {}", state.display()))?;
    let save_ms = t.elapsed().as_millis();
    let state_bytes = std::fs::metadata(&state)?.len();

    // Disk must be captured at exactly this paused point.
    let t = Instant::now();
    apfs_vm_clone::clone_or_copy(live_disk, &snap.disk_file())?;
    let disk_clone_ms = t.elapsed().as_millis();

    std::fs::write(
        snap.meta_file(),
        serde_json::to_string_pretty(meta).map_err(|e| Error::Other(e.to_string()))?,
    )?;

    Ok(SaveStats {
        pause_ms,
        save_ms,
        state_bytes,
        disk_clone_ms,
    })
}

/// A restored (or cold-booted) helper process plus where its console goes.
pub struct HelperVm {
    pub child: Child,
    pub console_log: PathBuf,
    pub ctl_sock: PathBuf,
}

impl HelperVm {
    pub fn kill(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Spawn the helper for `config` with a control socket + state dir (cold boot).
/// Mirrors `microvm::start`'s spawn but returns the raw child so research code
/// owns the lifecycle; the production registry is not involved.
pub fn spawn_cold(
    config: &VmConfig,
    ctl_sock: &Path,
    state_dir: &Path,
    console_log: &Path,
) -> Result<HelperVm> {
    let helper =
        microvm::vz_helper_path().ok_or_else(|| Error::Other("no VZ helper built".into()))?;
    let log = std::fs::File::create(console_log)?;
    let log_err = log.try_clone()?;
    let mut cmd = Command::new(helper);
    cmd.arg(&config.kernel_image)
        .arg(&config.initrd)
        .arg(config.memory_mb.to_string())
        .arg(config.cpu_count.to_string())
        .arg(&config.cmdline);
    if let Some(disk) = &config.rootfs {
        cmd.arg(disk);
    }
    cmd.arg("--ctl")
        .arg(ctl_sock)
        .arg("--state-dir")
        .arg(state_dir);
    let child = cmd
        .stdout(Stdio::from(log))
        .stderr(Stdio::from(log_err))
        .stdin(Stdio::null())
        .spawn()
        .map_err(|e| Error::Other(format!("spawn helper: {e}")))?;
    Ok(HelperVm {
        child,
        console_log: console_log.to_path_buf(),
        ctl_sock: ctl_sock.to_path_buf(),
    })
}

/// Restore a snapshot: re-freeze the live disk from the snapshot's copy and
/// relaunch the helper with `--restore`. Returns once the helper reports
/// `restored+resumed` (guest running). adb reattach is the caller's business
/// (poll `getprop sys.boot_completed` — see examples/fast_boot.rs).
pub fn restore_snapshot(
    snap: &Snapshot,
    live_disk: &Path,
    ctl_sock: &Path,
    console_log: &Path,
    timeout: Duration,
) -> Result<(HelperVm, u128)> {
    let meta = snap.load_meta()?;
    let helper =
        microvm::vz_helper_path().ok_or_else(|| Error::Other("no VZ helper built".into()))?;

    // The memory image references the disk exactly as frozen — never restore
    // against a dirtied live disk.
    apfs_vm_clone::clone_or_copy(&snap.disk_file(), live_disk)?;

    let t0 = Instant::now();
    let log = std::fs::File::create(console_log)?;
    let log_err = log.try_clone()?;
    let child = Command::new(helper)
        .arg(&meta.kernel)
        .arg(&meta.initrd)
        .arg(meta.ram_mb.to_string())
        .arg(meta.cpu_count.to_string())
        .arg(&meta.cmdline)
        .arg(live_disk)
        .arg("--ctl")
        .arg(ctl_sock)
        .arg("--state-dir")
        .arg(&meta.state_dir)
        .arg("--restore")
        .arg(snap.state_file())
        .stdout(Stdio::from(log))
        .stderr(Stdio::from(log_err))
        .stdin(Stdio::null())
        .spawn()
        .map_err(|e| Error::Other(format!("spawn helper (restore): {e}")))?;

    let mut vm = HelperVm {
        child,
        console_log: console_log.to_path_buf(),
        ctl_sock: ctl_sock.to_path_buf(),
    };

    // The helper prints `[vz] restored+resumed in N ms` (or `restore failed`).
    let deadline = Instant::now() + timeout;
    loop {
        let text = read_to_string_lossy(console_log);
        if text.contains("restored+resumed") {
            return Ok((vm, t0.elapsed().as_millis()));
        }
        if text.contains("restore failed") || text.contains("invalid config") {
            vm.kill();
            let line = text
                .lines()
                .find(|l| l.contains("restore failed") || l.contains("invalid config"))
                .unwrap_or("restore failed")
                .to_string();
            return Err(Error::Other(line));
        }
        if let Ok(Some(status)) = vm.child.try_wait() {
            return Err(Error::Other(format!(
                "helper exited during restore: {status} — {}",
                read_to_string_lossy(console_log)
            )));
        }
        if Instant::now() > deadline {
            vm.kill();
            return Err(Error::Other("restore timed out".into()));
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn read_to_string_lossy(path: &Path) -> String {
    let mut buf = Vec::new();
    if let Ok(mut f) = std::fs::File::open(path) {
        let _ = f.read_to_end(&mut buf);
    }
    String::from_utf8_lossy(&buf).into_owned()
}

/// Wait for a marker line (e.g. `=== START_DONE ===`) in a console log,
/// returning the elapsed time. Used by the cold-boot benchmark leg.
pub fn wait_console_marker(log: &Path, marker: &str, timeout: Duration) -> Result<Duration> {
    let t0 = Instant::now();
    let deadline = t0 + timeout;
    loop {
        if read_to_string_lossy(log).contains(marker) {
            return Ok(t0.elapsed());
        }
        if Instant::now() > deadline {
            return Err(Error::Other(format!("timeout waiting for '{marker}'")));
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snapshot_paths() {
        let s = Snapshot::new("/tmp/x");
        assert!(s.state_file().ends_with("vm.vzstate"));
        assert!(s.disk_file().ends_with("disk.img"));
        assert!(!s.exists());
    }

    #[test]
    fn meta_roundtrip() {
        let m = SnapshotMeta {
            vm_id: "lab".into(),
            guest_ip: Some("192.168.64.9".into()),
            ram_mb: 2048,
            cpu_count: 5,
            cmdline: "console=hvc0".into(),
            kernel: "/k".into(),
            initrd: "/i".into(),
            state_dir: "/s".into(),
            signature: String::new(),
            created_at: String::new(),
        };
        let j = serde_json::to_string(&m).unwrap();
        let back: SnapshotMeta = serde_json::from_str(&j).unwrap();
        assert_eq!(back.vm_id, "lab");
        assert_eq!(back.ram_mb, 2048);
    }
}
