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

use std::path::{Path, PathBuf};
use std::sync::{Condvar, Mutex, OnceLock};

use serde::Serialize;

use super::error::{Error, Result};
use super::exec;
use super::microvm::{self, VmConfig, VmStatus};
use super::paths;

/// Booting an Android microVM is the memory-heavy phase (dex2oat, zygote,
/// every service starting — ~1.5-2.5 GB each) before it settles to ~1 GB. If
/// many are started at once they exhaust host RAM and thrash, so boots are
/// STAGGERED: only this many run concurrently; the rest queue on a permit and
/// boot as slots free. Once booted, an instance holds no permit.
const MAX_CONCURRENT_BOOTS: usize = 2;

fn boot_gate() -> &'static (Mutex<usize>, Condvar) {
    static G: OnceLock<(Mutex<usize>, Condvar)> = OnceLock::new();
    G.get_or_init(|| (Mutex::new(MAX_CONCURRENT_BOOTS), Condvar::new()))
}

/// RAII boot permit: blocks until a boot slot is free, releases on drop.
struct BootPermit;
impl BootPermit {
    fn acquire() -> Self {
        let (lock, cvar) = boot_gate();
        let mut free = lock.lock().unwrap();
        while *free == 0 {
            free = cvar.wait(free).unwrap();
        }
        *free -= 1;
        BootPermit
    }
}
impl Drop for BootPermit {
    fn drop(&mut self) {
        let (lock, cvar) = boot_gate();
        *lock.lock().unwrap() += 1;
        cvar.notify_one();
    }
}

/// The initramfs `/init` that **`switch_root`s** into the provisioned Debian +
/// Waydroid rootfs and runs `android-start.sh` as PID 1. Running Waydroid at
/// the real root (NOT inside a chroot) is what makes LXC's `pivot_root` land
/// Android's container root at `/` so zygote's boot-jar FD allowlist passes
/// (a chroot wrapper strands Android at `/mnt` → "Not allowlisted core-oj.jar").
/// Networking is brought up here because the Debian rootfs has no udhcpc; the
/// interface IP is kernel state and survives switch_root.
const SWITCH_ROOT_INIT: &str = r#"#!/bin/sh
mount -t proc none /proc; mount -t sysfs none /sys; mount -t devtmpfs none /dev 2>/dev/null
ip link set lo up; IF=$(ls /sys/class/net | grep -v lo | head -1); ip link set $IF up
udhcpc -i $IF -q -n -t 10 2>/dev/null
mkdir -p /mnt
mount -o rw /dev/vda /mnt || { echo SWROOT_MOUNT_FAIL; exec sh; }
printf 'nameserver 1.1.1.1\nnameserver 8.8.8.8\n' > /mnt/etc/resolv.conf
cp /android-start.sh /mnt/android-start.sh 2>/dev/null; chmod +x /mnt/android-start.sh
cp /adbkey.pub /mnt/adbkey.pub 2>/dev/null
[ -e /mnt/dev/console ] || mknod /mnt/dev/console c 5 1 2>/dev/null
exec switch_root /mnt /android-start.sh
"#;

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
    // Android needs the binder-enabled kernel (built-in binder/binderfs/ext4).
    let mut cfg = VmConfig::android(id, 2048)?;
    // A persistent rootfs backs Waydroid + the downloaded Android image.
    cfg.rootfs = Some(microvm::ensure_rootfs(&cfg, 12)?);
    Ok(cfg)
}

/// Whether Android-in-microVM can run here (binder kernel + engine present).
pub fn available() -> bool {
    microvm::available() && microvm::android_kernel_available()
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

/// The host's adb public key (`~/.android/adbkey.pub`), generated via the
/// bundled adb if absent. Injected into the VM's `/data/misc/adb/adb_keys` so
/// adbd authorizes the host without an on-screen "Allow" tap (ro.adb.secure=1).
pub fn host_adb_key() -> Result<PathBuf> {
    let home = std::env::var("HOME").map_err(|_| Error::Other("HOME not set".into()))?;
    let pubkey = PathBuf::from(&home).join(".android/adbkey.pub");
    if !pubkey.is_file() {
        let adb = paths::adb_bin();
        let key = format!("{home}/.android/adbkey");
        let _ = exec::run(&adb.to_string_lossy(), &["keygen", &key], None);
    }
    if pubkey.is_file() {
        Ok(pubkey)
    } else {
        Err(Error::Other("could not obtain host adb key".into()))
    }
}

/// Build the switch_root Android initramfs into `vm_dir` (base busybox
/// initramfs + [`SWITCH_ROOT_INIT`] + `android-start.sh` + the host adb key).
pub fn build_android_initrd(vm_dir: &Path) -> Result<PathBuf> {
    std::fs::create_dir_all(vm_dir)?;
    let (_, base) = microvm::bundled_guest()?;
    let android_start = microvm::vz_resource("android-start.sh")
        .ok_or_else(|| Error::Other("resources/vz/android-start.sh is missing".into()))?;
    let adb_key = host_adb_key()?;

    let work = vm_dir.join("initrd-build");
    let _ = std::fs::remove_dir_all(&work);
    std::fs::create_dir_all(&work)?;
    sh(&format!(
        "gzip -dc {b} | ( cd {w} && cpio -id 2>/dev/null )",
        b = shq(&base),
        w = shq(&work),
    ))?;
    std::fs::write(work.join("init"), SWITCH_ROOT_INIT)?;
    set_exec(&work.join("init"))?;
    std::fs::copy(&android_start, work.join("android-start.sh"))?;
    set_exec(&work.join("android-start.sh"))?;
    std::fs::copy(&adb_key, work.join("adbkey.pub"))?;

    let out = vm_dir.join("android-initrd.gz");
    sh(&format!(
        "( cd {w} && find . | cpio -o -H newc 2>/dev/null | gzip -9 ) > {o}",
        w = shq(&work),
        o = shq(&out),
    ))?;
    let _ = std::fs::remove_dir_all(&work);
    if !out.is_file() || std::fs::metadata(&out).map(|m| m.len()).unwrap_or(0) == 0 {
        return Err(Error::Other(
            "Android initramfs build produced no output".into(),
        ));
    }
    Ok(out)
}

/// Path to the provisioned Android rootfs image for `id`, if it exists and is
/// marked provisioned (a `.provisioned` sibling). Provisioning (debootstrap +
/// Waydroid + `waydroid init` downloading the Android image) is the one-time
/// pipeline in `resources/vz/{build-android-guest.sh, guest-init-android.sh}`.
pub fn provisioned_rootfs(id: &str) -> Option<PathBuf> {
    let dir = microvm::microvm_dir().join(id);
    let img = dir.join("android-rootfs.img");
    let marker = dir.join(".provisioned");
    (img.is_file() && marker.is_file()).then_some(img)
}

/// Give instance `id` its own rootfs by **APFS copy-on-write cloning** the
/// shared provisioned base (`cp -c`, instant, blocks shared until written) and
/// marking it provisioned. This is how a lightweight instance is created —
/// provisioning is paid once for the base; each instance is a thin clone with
/// its own writable Android `/data`.
pub fn clone_base_rootfs(id: &str) -> Result<PathBuf> {
    let base = super::provisioning::base_image().ok_or_else(|| {
        Error::Other(
            "the shared base Android rootfs is not provisioned — provision it \
             first (microvm_provision_base)"
                .into(),
        )
    })?;
    let dir = microvm::microvm_dir().join(id);
    std::fs::create_dir_all(&dir)?;
    let dst = dir.join("android-rootfs.img");
    if !dst.is_file() {
        // APFS clonefile via `cp -c`; falls back to a plain copy off-APFS.
        let status = std::process::Command::new("/bin/cp")
            .arg("-c")
            .arg(&base)
            .arg(&dst)
            .status();
        let ok = matches!(status, Ok(s) if s.success());
        if !ok {
            std::fs::copy(&base, &dst)?;
        }
    }
    std::fs::write(dir.join(".provisioned"), "cloned-from-base\n")?;
    Ok(dst)
}

/// Start a real-Android microVM for `id` with `memory_mb` of RAM: boots the
/// binder kernel with the switch_root initramfs against the provisioned rootfs,
/// waits for Android to reach `boot_completed` (the guest prints
/// `=== START_DONE ===`), then connects the host adb over TCP. Errors clearly if
/// the binder kernel or a provisioned rootfs is missing.
pub fn start(id: &str, memory_mb: u64) -> Result<AndroidVm> {
    if !microvm::android_kernel_available() {
        return Err(Error::Other(
            "the binder-enabled Android kernel is not built — run \
             src-tauri/resources/vz/build-kernel-android.sh"
                .into(),
        ));
    }
    let rootfs = provisioned_rootfs(id).ok_or_else(|| {
        Error::Other(format!(
            "Android rootfs for '{id}' is not provisioned — run the one-time \
             provisioning (resources/vz/build-android-guest.sh) to create \
             android-rootfs.img (debootstrap + Waydroid + Android image)"
        ))
    })?;
    let vm_dir = microvm::microvm_dir().join(id);
    let initrd = build_android_initrd(&vm_dir)?;

    // A running instance's host footprint ≈ its allocation + ~56 MB, flat and
    // constant (VZ has no way to reclaim a running guest's RAM — measured every
    // way: balloon, save/restore, balloon-launder all fail. See
    // docs/research/ram-density-50.md). So allocation IS the density lever: the
    // floor is 768 MB — Android 13 boots and stays responsive there because
    // android-start.sh auto-injects Android-Go props (ro.config.low_ram + tight
    // dalvik heaps) below 950 MB and runs an in-guest zram swap. 512 thrashes;
    // 768 is the density sweet spot; the macOS compressor absorbs the overcommit
    // when many run (49 live Android VMs verified on a 24 GB M5). Clamp whatever
    // the UI sent into the safe band.
    let mut cfg = VmConfig::android(id, memory_mb.clamp(768, 8192))?;
    cfg.initrd = initrd;
    cfg.rootfs = Some(rootfs);
    cfg.cmdline = "console=hvc0".into();
    // Helper extensions for instance VMs:
    // - --ctl + --state-dir: control socket (pause/save/vsock) + persisted
    //   MAC/machine-id, the plumbing snapshots and vsock adb ride on.
    // - --disk-sync none: instance disks are DISPOSABLE (recreatable clones of
    //   the base), so guest fsync stops forcing an APFS flush of the backing
    //   image — measured 108 → 1667 ops/s on Android's fsync-heavy I/O. A host
    //   crash may lose recent writes; base provisioning keeps full sync.
    cfg.extra_args = vec![
        "--ctl".into(),
        microvm::ctl_sock_path(id).to_string_lossy().into_owned(),
        "--state-dir".into(),
        vm_dir.join("vzstate").to_string_lossy().into_owned(),
        "--disk-sync".into(),
        "none".into(),
    ];

    // Stagger: wait for a boot slot so we don't boot too many at once and
    // thrash host RAM. Held through boot, released when this returns.
    let _permit = BootPermit::acquire();

    // Boot with retries — a rare kernel panic or a slow first boot can miss the
    // window; a fresh VM almost always succeeds on the next try.
    const ATTEMPTS: u32 = 3;
    let mut last: Option<Error> = None;
    for attempt in 1..=ATTEMPTS {
        microvm::start(&cfg)?;
        // Android first boot to boot_completed + adb exposure takes longer than
        // a plain Linux guest; the watcher flips booted on "=== START_DONE ===".
        match microvm::wait_booted(id, 240) {
            Ok(vm) => {
                // Prefer adb over VSOCK when the guest advertised its bridge
                // (immune to NAT DHCP IP churn; ~4x faster pushes), else TCP.
                let vsock_up = std::fs::read_to_string(vm_dir.join("console.log"))
                    .map(|t| t.contains("VSOCK_ADB_UP"))
                    .unwrap_or(false);
                let (endpoint, android_ready) = match vm.guest_ip.as_deref() {
                    Some(ip) => {
                        let (ep, ready) = attach_adb(id, ip, vsock_up);
                        (Some(ep), ready)
                    }
                    None => (None, false),
                };
                if android_ready {
                    if let Some(ep) = &endpoint {
                        apply_perf_settings(ep);
                    }
                }
                return Ok(AndroidVm {
                    id: id.into(),
                    vm,
                    adb_endpoint: endpoint,
                    android_ready,
                });
            }
            Err(e) => {
                log::warn!(target: "microvm", "Android VM {id} boot attempt {attempt}/{ATTEMPTS} failed: {e}");
                microvm::stop(id);
                last = Some(e);
            }
        }
    }
    Err(last.unwrap_or_else(|| Error::Other("Android VM failed to boot".into())))
}

/// Start `id` from its suspend snapshot instead of cold-booting: re-freeze the
/// disk, VZ-restore the machine state (sub-second), then reattach adb. Errors
/// when the snapshot is missing/stale/broken — the snapshot is already deleted
/// by then and the caller falls back to [`start`] (cold boot).
pub fn start_from_snapshot(id: &str, memory_mb: u64) -> Result<AndroidVm> {
    let ram = memory_mb.clamp(768, 8192);
    let t0 = std::time::Instant::now();
    let guest_ip = super::snapshot_manager::restore(id, ram)?;

    // Reattach adb: the guest's frozen TCP transports are dead; a fresh
    // connect handshakes immediately. VSOCK is attempted first (the resumed
    // guest kept its bridge if it had one; the TCP fallback covers the rest).
    // Retry once: under heavy density (many VMs restoring at once) the guest's
    // adbd/socat bridge can miss the first attach window even though the VM is
    // live — a second attempt after a short wait recovers it (this was the lone
    // failure in the 50-instance density run). Only give up (and drop the
    // snapshot for a clean cold-boot fallback) if both attempts fail.
    let (mut endpoint, mut android_ready) = attach_adb(id, &guest_ip, true);
    if !android_ready {
        log::warn!(
            target: "snapshot",
            "instance {id} adb reattach missed first window on {endpoint}; retrying once"
        );
        std::thread::sleep(std::time::Duration::from_secs(3));
        (endpoint, android_ready) = attach_adb(id, &guest_ip, true);
    }
    if !android_ready {
        // A restored-but-unreachable VM is worse than a cold boot: drop it and
        // the snapshot so the caller's fallback path starts clean.
        microvm::stop(id);
        let _ = super::snapshot_manager::delete(id);
        return Err(Error::Other(format!(
            "restored VM {id} did not answer adb on {endpoint}"
        )));
    }
    log::info!(
        target: "snapshot",
        "instance {id} restored from snapshot in {:.0} ms (adb {endpoint})",
        t0.elapsed().as_secs_f64() * 1000.0
    );
    let vm = microvm::status(id)
        .ok_or_else(|| Error::Other(format!("restored VM {id} vanished from registry")))?;
    Ok(AndroidVm {
        id: id.into(),
        vm,
        adb_endpoint: Some(endpoint),
        android_ready: true,
    })
}

/// Attach adb to a booted/restored VM: prefer the VSOCK transport (immune to
/// NAT DHCP IP churn, ~4x faster pushes), fall back to TCP `<ip>:5555`.
/// `try_vsock` is set when the guest advertised its vsock bridge
/// (`VSOCK_ADB_UP` in the boot console) or on restores (the resumed guest kept
/// whatever bridge it had; the fallback covers guests without one).
/// Returns `(endpoint, android_ready)`.
fn attach_adb(id: &str, guest_ip: &str, try_vsock: bool) -> (String, bool) {
    if try_vsock {
        if let Ok(port) = super::vsock_adb_proxy::pick_free_port() {
            let ctl = microvm::ctl_sock_path(id);
            match super::vsock_adb_proxy::start_forward(&ctl, port, 5555) {
                Ok(ep) => {
                    if wait_adb_boot_completed(&ep, std::time::Duration::from_secs(10)) {
                        log::info!(target: "microvm", "adb transport for {id}: vsock ({ep})");
                        return (ep, true);
                    }
                    log::warn!(
                        target: "microvm",
                        "vsock adb on {ep} did not come up for {id}; falling back to TCP"
                    );
                }
                Err(e) => {
                    log::warn!(target: "microvm", "vsock forward for {id} failed ({e}); using TCP");
                }
            }
        }
    }
    let ep = format!("{guest_ip}:5555");
    let ready = wait_adb_boot_completed(&ep, std::time::Duration::from_secs(20));
    log::info!(
        target: "microvm",
        "adb transport for {id}: tcp ({ep}), ready={ready}"
    );
    (ep, ready)
}

/// Poll `adb connect` + `getprop sys.boot_completed` until ready. Restarts the
/// adb server ONCE at half-timeout if nothing has connected (macOS can deny a
/// long-lived server's local-network sockets with "No route to host").
fn wait_adb_boot_completed(endpoint: &str, timeout: std::time::Duration) -> bool {
    let adb = paths::adb_bin();
    let t0 = std::time::Instant::now();
    let mut server_restarted = false;
    let _ = adb_disconnect(endpoint);
    while t0.elapsed() < timeout {
        let _ = adb_connect(endpoint);
        let ready = exec::run(
            &adb.to_string_lossy(),
            &["-s", endpoint, "shell", "getprop", "sys.boot_completed"],
            None,
        )
        .map(|o| o.stdout.trim() == "1")
        .unwrap_or(false);
        if ready {
            return true;
        }
        if !server_restarted && t0.elapsed() > timeout / 2 {
            server_restarted = true;
            log::warn!(
                target: "microvm",
                "adb still not attached to {endpoint}; restarting the adb server once"
            );
            let _ = exec::run(&adb.to_string_lossy(), &["kill-server"], None);
            let _ = exec::run(&adb.to_string_lossy(), &["start-server"], None);
        }
        std::thread::sleep(std::time::Duration::from_millis(250));
    }
    false
}

/// Snappier UI on the GPU-less, software-rendered device: halve animation
/// durations (also fewer frames for the software compositor to push over VNC).
/// Goes through `adb shell` — which has a caller package identity —because
/// `waydroid shell -- settings put` throws in AppOpsService.checkPackage.
fn apply_perf_settings(endpoint: &str) {
    let adb = paths::adb_bin();
    let put = |k: &str, v: &str| {
        let _ = exec::run(
            &adb.to_string_lossy(),
            &["-s", endpoint, "shell", "settings", "put", "global", k, v],
            None,
        );
    };
    // Snappier UI + fewer frames for the software compositor.
    put("window_animation_scale", "0.5");
    put("transition_animation_scale", "0.5");
    put("animator_duration_scale", "0.5");
    // Disable heads-up (pop-up) notifications: on this passively-watched display
    // they slide the notification shade down then back up on their own (e.g. the
    // download-complete or "configure physical keyboard" notifications), which
    // reads as the top menu "sliding down by itself". The user can still pull the
    // shade manually.
    put("heads_up_notifications_enabled", "0");
}

/// Shell-quote a path for embedding in an `sh -c` pipeline.
pub(crate) fn shq(p: &Path) -> String {
    format!("'{}'", p.to_string_lossy().replace('\'', "'\\''"))
}

/// Run a shell pipeline, erroring on non-zero exit.
pub(crate) fn sh(script: &str) -> Result<()> {
    let status = std::process::Command::new("/bin/sh")
        .arg("-c")
        .arg(script)
        .status()
        .map_err(|e| Error::Other(format!("sh: {e}")))?;
    if status.success() {
        Ok(())
    } else {
        Err(Error::Other(format!("shell step failed: {script}")))
    }
}

pub(crate) fn set_exec(p: &Path) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let mut perm = std::fs::metadata(p)?.permissions();
    perm.set_mode(0o755);
    std::fs::set_permissions(p, perm)?;
    Ok(())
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
    // This is the sequence proven live in the v2.0 bring-up (each line here
    // corresponds to a gate that was hit and cleared). The non-obvious parts:
    //   * The binder KERNEL (not a module) must provide binder/binderfs — the
    //     bundled `guest-kernel-android` does (CONFIG_ANDROID_BINDER_IPC=y).
    //   * Waydroid's container manager talks over the D-Bus SYSTEM bus, so a
    //     `dbus-daemon --system` must be running before `waydroid container
    //     start` — without it the manager dies with FileNotFound on
    //     /run/dbus/system_bus_socket.
    //   * `waydroid-net.sh` creates a `waydroid0` bridge and iptables NAT, so
    //     the kernel needs BRIDGE + IP_NF_IPTABLES/NAT/MASQUERADE built-in
    //     (else `ip link add type bridge` → "Unknown device type").
    //   * A headless Wayland compositor (weston --backend=headless) gives the
    //     session a wayland socket so Android boots without a display.
    r#"#!/bin/sh
set +e
export DEBIAN_FRONTEND=noninteractive
# 1. Waydroid + LXC + a headless compositor on a Debian/Ubuntu glibc rootfs.
apt-get update
apt-get install -y curl ca-certificates lxc python3 dbus dbus-x11 weston seatd iptables
curl -s https://repo.waydro.id | bash
apt-get install -y waydroid
# 2. Android image (GAPPS-free VANILLA).
waydroid init -s VANILLA
# 3. D-Bus system bus — the container manager registers id.waydro.Container.
mkdir -p /run/dbus /var/lib/dbus; dbus-uuidgen > /var/lib/dbus/machine-id
dbus-daemon --system --fork
# 4. Container manager (needs binder kernel + bridge/netfilter built-in).
waydroid container start &
# 5. Headless Wayland session so Android boots without a display.
export XDG_RUNTIME_DIR=/run/user/0; mkdir -p $XDG_RUNTIME_DIR; chmod 700 $XDG_RUNTIME_DIR
seatd & sleep 2
weston --backend=headless-backend.so --socket=wayland-0 --idle-time=0 &
eval "$(dbus-launch --sh-syntax)"
WAYLAND_DISPLAY=wayland-0 waydroid session start &
# 6. Wait for Android, expose adbd over TCP for the host.
until [ "$(waydroid shell -- getprop sys.boot_completed 2>/dev/null | tr -d '\r')" = 1 ]; do sleep 3; done
waydroid shell -- setprop service.adb.tcp.port 5555
waydroid shell -- stop adbd; waydroid shell -- start adbd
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
                // vCPUs scale with the host (half the cores, clamped 3-6) for
                // smoother software rendering.
                assert!((3..=6).contains(&cfg.cpu_count));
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

    #[test]
    fn switch_root_init_avoids_chroot() {
        // The winning boot path must switch_root (not chroot) or LXC's
        // pivot_root strands Android at /mnt → zygote "Not allowlisted".
        assert!(SWITCH_ROOT_INIT.contains("switch_root"));
        assert!(!SWITCH_ROOT_INIT.contains("chroot"));
        assert!(SWITCH_ROOT_INIT.contains("android-start.sh"));
    }

    #[test]
    fn unprovisioned_rootfs_is_none() {
        // A random id has no provisioned image → start() would error clearly.
        assert!(provisioned_rootfs("definitely-not-provisioned-xyz").is_none());
    }
}
