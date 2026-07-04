//! Part 4 integration proof: from the shared provisioned base, COW-clone N
//! lightweight instances, boot them all, verify every one is adb-reachable, and
//! measure host RAM — then stop them cleanly.
//!
//! Run: cargo run --example multi_android [N]   (default N=3)

use std::time::Instant;
use wandroid_lib::core_api::{container_android, paths, provisioning};

fn host_free_mb() -> u64 {
    let out = std::process::Command::new("vm_stat").output().unwrap();
    let s = String::from_utf8_lossy(&out.stdout);
    let pages = |k: &str| -> i64 {
        s.lines()
            .find(|l| l.contains(k))
            .and_then(|l| l.split_whitespace().last())
            .map(|v| v.trim_end_matches('.').parse().unwrap_or(0))
            .unwrap_or(0)
    };
    ((pages("Pages free") + pages("Pages inactive")) * 16384 / (1024 * 1024)) as u64
}

fn main() {
    let n: usize = std::env::args()
        .nth(1)
        .and_then(|a| a.parse().ok())
        .unwrap_or(3);
    if !provisioning::base_provisioned() {
        eprintln!("base rootfs not provisioned — run `cargo run --example provision` first");
        std::process::exit(1);
    }
    let adb = paths::adb_bin();
    let free_before = host_free_mb();
    println!("host free RAM before: {free_before} MB");

    let ids: Vec<String> = (0..n).map(|i| format!("multi-{i}")).collect();
    let mut ok = 0;
    for id in &ids {
        print!("clone+boot {id} … ");
        let t0 = Instant::now();
        container_android::clone_base_rootfs(id).expect("clone");
        match container_android::start(id) {
            Ok(vm) => {
                let ep = vm.adb_endpoint.clone().unwrap_or_default();
                let rel = String::from_utf8_lossy(
                    &std::process::Command::new(&adb)
                        .args(["-s", &ep, "shell", "getprop", "ro.build.version.release"])
                        .output()
                        .map(|o| o.stdout)
                        .unwrap_or_default(),
                )
                .trim()
                .to_string();
                println!(
                    "{:.0}s  ready={} adb={ep} android={rel}",
                    t0.elapsed().as_secs_f32(),
                    vm.android_ready
                );
                if vm.android_ready && rel == "13" {
                    ok += 1;
                }
            }
            Err(e) => println!("FAILED: {e}"),
        }
    }

    let free_after = host_free_mb();
    println!("\n{ok}/{n} instances booted + adb-verified (Android 13)");
    println!("host free RAM after:  {free_after} MB");
    let used = free_before.saturating_sub(free_after);
    if n > 0 {
        println!(
            "host RAM used by {n} instances: ~{used} MB  (~{} MB each)",
            used / n as u64
        );
    }

    print!("stopping … ");
    for id in &ids {
        container_android::stop(id);
        let _ = std::fs::remove_dir_all(
            wandroid_lib::core_api::microvm::microvm_dir().join(id),
        );
    }
    println!("done");
    std::process::exit(if ok == n { 0 } else { 1 });
}
