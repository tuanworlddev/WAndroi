//! P1A verification: `container_android::start` now passes `--disk-sync none`
//! for instance disks — prove the flag reaches the helper and measure the
//! in-Android fsync rate (baseline with full sync was ~108 ops/s).
//!
//! Run: cargo run --example disk_sync_check

use std::process::Command;
use std::time::Instant;

use wandroid_lib::core_api::{container_android, microvm, paths};

const ID: &str = "disksync-lab";

fn main() {
    let _ = container_android::clone_base_rootfs(ID).expect("clone base rootfs");
    println!("booting instance via container_android::start (product path)…");
    let t = Instant::now();
    let vm = container_android::start(ID, 2048).expect("start");
    println!(
        "booted in {:.1}s, adb={:?}, ready={}",
        t.elapsed().as_secs_f32(),
        vm.adb_endpoint,
        vm.android_ready
    );

    // 1. The helper process must carry the flag.
    let ps = Command::new("/bin/ps")
        .args(["-axo", "command="])
        .output()
        .unwrap();
    let ps = String::from_utf8_lossy(&ps.stdout);
    let helper_line = ps
        .lines()
        .find(|l| l.contains("wandroid-vz") && l.contains(ID))
        .unwrap_or("");
    let has_flag = helper_line.contains("--disk-sync none");
    println!("helper carries --disk-sync none: {has_flag}");
    assert!(has_flag, "flag missing from helper argv: {helper_line}");

    // 2. fsync-heavy write rate inside Android (/data, the real app path).
    let ep = vm.adb_endpoint.clone().expect("adb endpoint");
    let script = "cd /data/local/tmp && i=0 && time_s=$(date +%s) && \
                  while [ $i -lt 300 ]; do dd if=/dev/zero of=f$i bs=4096 count=1 conv=fsync 2>/dev/null; i=$((i+1)); done && \
                  echo ELAPSED=$(( $(date +%s) - time_s )) && rm -f f*";
    let t = Instant::now();
    let out = Command::new(paths::adb_bin())
        .args(["-s", &ep, "shell", script])
        .output()
        .expect("adb bench");
    let wall = t.elapsed().as_secs_f64();
    let txt = String::from_utf8_lossy(&out.stdout);
    println!(
        "300 × create+4k+fsync in Android /data: {:.2}s wall → {:.0} ops/s (guest ELAPSED line: {})",
        wall,
        300.0 / wall,
        txt.lines().find(|l| l.contains("ELAPSED")).unwrap_or("?")
    );
    println!("(baseline with full sync at the raw-guest level: ~108 ops/s)");

    container_android::stop(ID);
    let _ = std::fs::remove_dir_all(microvm::microvm_dir().join(ID));
    println!("cleaned up");
}
