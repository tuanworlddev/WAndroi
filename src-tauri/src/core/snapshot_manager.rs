//! Product snapshot manager: suspend/resume Lightweight (microVM) instances
//! via VZ machine-state snapshots — the D1 research
//! (docs/research/breakthrough-performance.md) turned into the engine feature.
//!
//! A snapshot is the PAIR {machine state, frozen disk} plus metadata:
//!   <microvm>/<vm_id>/snapshot/vm.vzstate   VZ memory/device state
//!   <microvm>/<vm_id>/snapshot/disk.img     APFS clone of the rootfs at save
//!   <microvm>/<vm_id>/snapshot/meta.json    config identity + staleness sig
//! Restore REQUIRES the identical VM configuration (machine-id + MAC persist
//! under <vm_id>/vzstate/, RAM/vCPUs/kernel/initrd come from meta), and the
//! live disk is re-frozen from the snapshot copy first — the memory image
//! references the disk exactly as it was at `pause`.
//!
//! Staleness: a snapshot resumes a RUNNING system, so it bakes in the boot
//! stack that produced it. `stack_signature` fingerprints the guest kernel and
//! android-start.sh (size+mtime — content hashes of a 40 MB kernel per start
//! are not worth it); RAM/vCPU changes are caught by comparing meta against
//! the requested config. Any mismatch ⇒ the snapshot is deleted and the caller
//! cold-boots (then re-saves).

use std::path::PathBuf;

use super::apfs_vm_clone;
use super::error::{Error, Result};
use super::fast_boot::{self, Snapshot, SnapshotMeta};
use super::microvm;

/// Snapshot paths for an instance VM id.
pub fn snapshot_for(vm_id: &str) -> Snapshot {
    Snapshot::new(microvm::microvm_dir().join(vm_id).join("snapshot"))
}

/// Fingerprint of the boot stack a snapshot depends on: guest kernel +
/// android-start.sh, by (size, mtime-seconds). App updates change both files'
/// mtimes → old snapshots invalidate exactly when the stack changes.
pub fn stack_signature() -> String {
    fn sig(p: Option<PathBuf>) -> String {
        p.and_then(|p| std::fs::metadata(&p).ok())
            .map(|m| {
                let mtime = m
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                    .map(|d| d.as_secs())
                    .unwrap_or(0);
                format!("{}:{}", m.len(), mtime)
            })
            .unwrap_or_else(|| "missing".into())
    }
    format!(
        "kernel={}|start={}",
        sig(microvm::vz_resource("guest-kernel-android")),
        sig(microvm::vz_resource("android-start.sh")),
    )
}

/// What the UI needs to render "Snapshot ready" on an instance card.
#[derive(Debug, Clone, serde::Serialize)]
pub struct SnapshotStatus {
    pub exists: bool,
    /// False when the boot stack changed since the snapshot (next start will
    /// cold-boot and replace it).
    pub fresh: bool,
    pub created_at: Option<String>,
    pub state_bytes: u64,
}

pub fn status(vm_id: &str) -> SnapshotStatus {
    let snap = snapshot_for(vm_id);
    if !snap.exists() {
        return SnapshotStatus {
            exists: false,
            fresh: false,
            created_at: None,
            state_bytes: 0,
        };
    }
    let meta = snap.load_meta().ok();
    let fresh = meta
        .as_ref()
        .map(|m| m.signature == stack_signature())
        .unwrap_or(false);
    SnapshotStatus {
        exists: true,
        fresh,
        created_at: meta.and_then(|m| (!m.created_at.is_empty()).then_some(m.created_at)),
        state_bytes: std::fs::metadata(snap.state_file())
            .map(|m| m.len())
            .unwrap_or(0),
    }
}

pub fn delete(vm_id: &str) -> Result<()> {
    let snap = snapshot_for(vm_id);
    if snap.dir.exists() {
        std::fs::remove_dir_all(&snap.dir)?;
    }
    Ok(())
}

/// Save a snapshot of the RUNNING VM `vm_id` (pause → save state → freeze
/// disk). The VM is left paused; callers either resume it (background save on
/// boot) or kill it right after (suspend-on-stop). Any failure cleans up the
/// half-written snapshot and resumes the VM so it is never left paused.
pub fn save(vm_id: &str, resume_after: bool) -> Result<SnapshotStatus> {
    let vm_dir = microvm::microvm_dir().join(vm_id);
    let live_disk = vm_dir.join("android-rootfs.img");
    if !live_disk.is_file() {
        return Err(Error::Other(format!("no rootfs for {vm_id}")));
    }
    let vm = microvm::status(vm_id)
        .filter(|s| s.running)
        .ok_or_else(|| Error::Other(format!("VM {vm_id} is not running")))?;
    let ctl = microvm::ctl_sock_path(vm_id);
    let initrd = vm_dir.join("android-initrd.gz");
    let kernel = microvm::vz_resource("guest-kernel-android")
        .ok_or_else(|| Error::Other("android kernel missing".into()))?;

    // The helper knows the true RAM/vCPU it was launched with only via its
    // argv; we rebuild them the same way container_android::start did. RAM is
    // taken from the DB by the caller — here we read the live process argv to
    // stay exact even if defaults change.
    let (ram_mb, cpu_count) = helper_ram_cpus(vm.pid.unwrap_or(0))
        .ok_or_else(|| Error::Other(format!("cannot read helper argv for {vm_id} (pid gone?)")))?;

    let snap = snapshot_for(vm_id);
    let meta = SnapshotMeta {
        vm_id: vm_id.into(),
        guest_ip: vm.guest_ip.clone(),
        ram_mb,
        cpu_count,
        cmdline: "console=hvc0".into(),
        kernel,
        initrd,
        state_dir: vm_dir.join("vzstate"),
        signature: stack_signature(),
        created_at: chrono::Utc::now().to_rfc3339(),
    };

    let result = fast_boot::save_snapshot(&ctl, &live_disk, &snap, &meta);
    match result {
        Ok(stats) => {
            if resume_after {
                let _ = fast_boot::ctl(&ctl, "resume");
            }
            log::info!(
                target: "snapshot",
                "saved snapshot for {vm_id}: pause {}ms save {}ms ({:.0} MB) freeze {}ms",
                stats.pause_ms, stats.save_ms,
                stats.state_bytes as f64 / 1e6, stats.disk_clone_ms
            );
            Ok(status(vm_id))
        }
        Err(e) => {
            // Never leave a half-written snapshot or a paused VM behind.
            let _ = delete(vm_id);
            let _ = fast_boot::ctl(&ctl, "resume");
            Err(e)
        }
    }
}

/// RAM/cpus from a running helper's argv (positional args 3 and 4).
fn helper_ram_cpus(pid: u32) -> Option<(u64, u32)> {
    let out = std::process::Command::new("/bin/ps")
        .args(["-o", "command=", "-p", &pid.to_string()])
        .output()
        .ok()?;
    let line = String::from_utf8_lossy(&out.stdout);
    // argv: helper kernel initrd ram cpus cmdline [...] — paths may contain
    // spaces, so scan for the first "<number> <number>" pair instead.
    let toks: Vec<&str> = line.split_whitespace().collect();
    for w in toks.windows(2) {
        if let (Ok(ram), Ok(cpus)) = (w[0].parse::<u64>(), w[1].parse::<u32>()) {
            if (256..=65536).contains(&ram) && (1..=64).contains(&cpus) {
                return Some((ram, cpus));
            }
        }
    }
    None
}

/// Restore `vm_id` from its snapshot: re-freeze the live disk, relaunch the
/// helper with `--restore`, wait for resume. Fails (and DELETES the snapshot)
/// if it is missing, stale, or the restore errors — the caller cold-boots.
/// Returns the restored guest IP.
pub fn restore(vm_id: &str, requested_ram_mb: u64) -> Result<String> {
    let snap = snapshot_for(vm_id);
    if !snap.exists() {
        return Err(Error::Other("no snapshot".into()));
    }
    let meta = snap.load_meta().inspect_err(|_| {
        let _ = delete(vm_id);
    })?;
    // Staleness gates: boot stack + config identity (a RAM change in the UI
    // means the snapshot's frozen 2 GB machine can't serve a 4 GB request).
    if meta.signature != stack_signature() {
        let _ = delete(vm_id);
        return Err(Error::Other("snapshot stale (boot stack changed)".into()));
    }
    if meta.ram_mb != requested_ram_mb {
        let _ = delete(vm_id);
        return Err(Error::Other(format!(
            "snapshot stale (RAM {} → {} MB)",
            meta.ram_mb, requested_ram_mb
        )));
    }
    if !meta.kernel.is_file() || !meta.initrd.is_file() {
        let _ = delete(vm_id);
        return Err(Error::Other("snapshot stale (kernel/initrd gone)".into()));
    }
    let guest_ip = meta
        .guest_ip
        .clone()
        .ok_or_else(|| Error::Other("snapshot has no guest IP".into()))?;

    let vm_dir = microvm::microvm_dir().join(vm_id);
    let live_disk = vm_dir.join("android-rootfs.img");
    // The memory image pairs with the disk EXACTLY as frozen.
    apfs_vm_clone::clone_or_copy(&snap.disk_file(), &live_disk)?;

    let cfg = microvm::VmConfig {
        id: vm_id.into(),
        cpu_count: meta.cpu_count,
        memory_mb: meta.ram_mb,
        kernel_image: meta.kernel.clone(),
        initrd: meta.initrd.clone(),
        rootfs: Some(live_disk),
        cmdline: meta.cmdline.clone(),
        extra_args: vec![
            "--ctl".into(),
            microvm::ctl_sock_path(vm_id).to_string_lossy().into_owned(),
            "--state-dir".into(),
            meta.state_dir.to_string_lossy().into_owned(),
            "--disk-sync".into(),
            "none".into(),
        ],
    };
    microvm::start_with(
        &cfg,
        microvm::StartExtras {
            restore_state: Some(snap.state_file()),
            known_ip: Some(guest_ip.clone()),
        },
    )?;
    // The watcher flips booted on the helper's "restored+resumed" marker;
    // restore failure exits the helper → wait_booted errors fast.
    match microvm::wait_booted(vm_id, 30) {
        Ok(_) => Ok(guest_ip),
        Err(e) => {
            microvm::stop(vm_id);
            let _ = delete(vm_id);
            Err(Error::Other(format!("snapshot restore failed: {e}")))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signature_is_stable_within_a_run() {
        assert_eq!(stack_signature(), stack_signature());
    }

    #[test]
    fn status_of_missing_snapshot() {
        let s = status("no-such-vm-id-xyz");
        assert!(!s.exists);
        assert!(!s.fresh);
    }

    #[test]
    fn helper_argv_parse_finds_ram_cpus() {
        // Simulated: the scan looks for the first plausible "<ram> <cpus>" pair.
        let toks = [
            "/x/wandroid-vz",
            "/k with space",
            "8192",
            "5",
            "console=hvc0",
        ];
        let mut found = None;
        for w in toks.windows(2) {
            if let (Ok(ram), Ok(cpus)) = (w[0].parse::<u64>(), w[1].parse::<u32>()) {
                if (256..=65536).contains(&ram) && (1..=64).contains(&cpus) {
                    found = Some((ram, cpus));
                    break;
                }
            }
        }
        assert_eq!(found, Some((8192, 5)));
    }
}
