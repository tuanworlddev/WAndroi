//! D2 benchmark: virtio-fs (host directory share) vs virtio-blk (raw ext4
//! image) I/O, measured INSIDE a minimal Linux guest — no Android, no noise.
//!
//! The guest boots a purpose-built initramfs that mounts
//!   /blk ← /dev/vda            (APFS-cloned ext4 rootfs image, virtio-blk)
//!   /vfs ← virtiofs tag "data" (host APFS directory via VZSharedDirectory)
//! and runs identical dd workloads on both, printing `BENCH <fs> <op> …`
//! lines that this example parses from the console.
//!
//! Also records whether a config WITH a directory-sharing device still
//! supports VZ save/restore (the helper prints the validate verdict at boot).
//!
//! Run: cargo run --example virtiofs_bench

use std::path::Path;
use std::process::Command;
use std::time::Duration;

use wandroid_lib::core_api::{apfs_vm_clone, fast_boot, microvm, provisioning};

const ID: &str = "virtiofs-lab";

/// The in-guest benchmark, executed as the initramfs /init.
/// busybox dd prints "N bytes (…) copied, S seconds, R MB/s" — we tag and
/// forward those lines over the console.
const BENCH_INIT: &str = r#"#!/bin/sh
mount -t proc none /proc; mount -t sysfs none /sys; mount -t devtmpfs none /dev
echo "=== BENCH_BOOT ==="
grep -o virtiofs /proc/filesystems || echo NO_VIRTIOFS_IN_KERNEL
mkdir -p /blk /vfs
mount -o noatime /dev/vda /blk 2>&1 || echo BLK_MOUNT_FAIL
mount -t virtiofs data /vfs 2>&1 || echo VFS_MOUNT_FAIL
bench() { # $1 label  $2 dir
  d="$2/wandroid-bench"; rm -rf "$d"; mkdir -p "$d" || { echo "BENCH $1 mkdir_fail"; return; }
  sync; echo 3 > /proc/sys/vm/drop_caches
  echo "BENCH $1 seqwrite1g: $(dd if=/dev/zero of=$d/big bs=1M count=1024 conv=fsync 2>&1 | tail -1)"
  sync; echo 3 > /proc/sys/vm/drop_caches
  echo "BENCH $1 seqread1g: $(dd if=$d/big of=/dev/null bs=1M 2>&1 | tail -1)"
  # Small-op/metadata path (where virtiofs FUSE round-trips hurt): 300 create+
  # write4k+fsync cycles, timed via /proc/uptime (busybox has no oflag=sync).
  t0=$(cut -d' ' -f1 /proc/uptime)
  i=0; while [ $i -lt 300 ]; do dd if=/dev/zero of=$d/f$i bs=4k count=1 conv=fsync 2>/dev/null; i=$((i+1)); done
  t1=$(cut -d' ' -f1 /proc/uptime)
  echo "BENCH $1 create4kfsync_x300: $(awk "BEGIN{d=$t1-$t0; printf \"%.2f s (%.0f ops/s)\", d, 300/d}")"
  # metadata: stat all 300 back after a cache drop
  sync; echo 3 > /proc/sys/vm/drop_caches
  t0=$(cut -d' ' -f1 /proc/uptime)
  ls -la "$d" >/dev/null 2>&1
  t1=$(cut -d' ' -f1 /proc/uptime)
  echo "BENCH $1 stat300_cold: $(awk "BEGIN{printf \"%.3f s\", $t1-$t0}")"
  rm -rf "$d"
}
bench blk /blk
bench vfs /vfs
echo "=== BENCH_DONE ==="
sync
poweroff -f
"#;

fn sh(cmd: &str) -> bool {
    Command::new("/bin/sh")
        .arg("-c")
        .arg(cmd)
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

fn shq(p: &Path) -> String {
    format!("'{}'", p.display().to_string().replace('\'', r"'\''"))
}

fn main() {
    let base = provisioning::base_image().unwrap_or_else(|| {
        eprintln!("base rootfs not provisioned");
        std::process::exit(1);
    });
    let (_, base_initrd) = microvm::bundled_guest().expect("guest assets");
    let kernel = microvm::vz_resource("guest-kernel-android").expect("android kernel");

    let lab = microvm::microvm_dir().join(ID);
    let _ = std::fs::remove_dir_all(&lab);
    std::fs::create_dir_all(&lab).unwrap();

    // Bench initramfs: base busybox initramfs with our /init.
    let work = lab.join("initrd-build");
    std::fs::create_dir_all(&work).unwrap();
    assert!(
        sh(&format!(
            "gzip -dc {} | ( cd {} && cpio -id 2>/dev/null )",
            shq(&base_initrd),
            shq(&work)
        )),
        "unpack initramfs"
    );
    std::fs::write(work.join("init"), BENCH_INIT).unwrap();
    sh(&format!("chmod +x {}/init", shq(&work)));
    let initrd = lab.join("bench-initrd.gz");
    assert!(
        sh(&format!(
            "( cd {} && find . | cpio -o -H newc 2>/dev/null | gzip -3 ) > {}",
            shq(&work),
            shq(&initrd)
        )),
        "repack initramfs"
    );

    // virtio-blk target: APFS clone of the real ext4 rootfs (same fs family the
    // product uses); virtio-fs target: a host APFS directory.
    let disk = lab.join("blk.img");
    apfs_vm_clone::clone_or_copy(&base, &disk).expect("clone ext4 image");
    let share = lab.join("share");
    std::fs::create_dir_all(&share).unwrap();

    // Boot with the share attached (helper: --share data=<dir>).
    let helper = microvm::vz_helper_path().expect("helper");
    let console = lab.join("console.log");
    let log = std::fs::File::create(&console).unwrap();
    let log2 = log.try_clone().unwrap();
    println!("booting bench guest (2 GB, share={})…", share.display());
    let mut child = Command::new(&helper)
        .arg(&kernel)
        .arg(&initrd)
        .arg("2048")
        .arg("4")
        .arg("console=hvc0")
        .arg(&disk)
        .arg("--share")
        .arg(format!("data={}", share.display()))
        .stdout(std::process::Stdio::from(log))
        .stderr(std::process::Stdio::from(log2))
        .stdin(std::process::Stdio::null())
        .spawn()
        .expect("spawn helper");

    // The guest powers off when done (helper exits 0).
    let res =
        fast_boot::wait_console_marker(&console, "=== BENCH_DONE ===", Duration::from_secs(300));
    let _ = child.wait();
    if res.is_err() {
        eprintln!(
            "bench did not complete — console tail:\n{}",
            std::fs::read_to_string(&console)
                .unwrap_or_default()
                .lines()
                .rev()
                .take(20)
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
                .collect::<Vec<_>>()
                .join("\n")
        );
        std::process::exit(1);
    }

    let text = std::fs::read_to_string(&console).unwrap_or_default();
    println!("\nsave/restore with virtio-fs attached:");
    for l in text.lines().filter(|l| l.contains("save/restore")) {
        println!("  {l}");
    }
    println!("\n================== RESULT (guest dd) ==================");
    for l in text.lines().filter(|l| l.starts_with("BENCH ")) {
        println!("{l}");
    }
    for marker in ["NO_VIRTIOFS_IN_KERNEL", "BLK_MOUNT_FAIL", "VFS_MOUNT_FAIL"] {
        if text.contains(marker) {
            println!("!! {marker}");
        }
    }
    println!("========================================================");
    let _ = std::fs::remove_dir_all(&work);
}
