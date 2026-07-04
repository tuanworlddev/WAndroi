//! End-to-end: boot REAL Android 13 in a microVM through the Rust engine
//! (container_android::start), then prove it over the bundled adb.
//!
//! Prereqs (verified live 2026-07-04): the binder kernel
//! (resources/vz/guest-kernel-android) is built, and a provisioned Android
//! rootfs exists at <data>/microvm/<id>/android-rootfs.img with a `.provisioned`
//! marker (Debian + Waydroid + the downloaded Android 13 image).
//!
//! Run: cargo run --example android_vm [-- --keep]

use std::time::Instant;
use wandroid_lib::core_api::{container_android, microvm, paths};

const ID: &str = "e2e";

fn main() {
    println!(
        "android_kernel_available = {}",
        microvm::android_kernel_available()
    );
    println!(
        "provisioned_rootfs       = {:?}",
        container_android::provisioned_rootfs(ID)
    );

    let t0 = Instant::now();
    println!("booting real Android in a microVM via container_android::start(\"{ID}\") …");
    let vm = match container_android::start(ID, 2048) {
        Ok(vm) => vm,
        Err(e) => {
            eprintln!("start failed: {e}");
            std::process::exit(1);
        }
    };
    println!(
        "booted in {:.1}s — ip={:?} adb_endpoint={:?} android_ready={}",
        t0.elapsed().as_secs_f32(),
        vm.vm.guest_ip,
        vm.adb_endpoint,
        vm.android_ready,
    );

    if let Some(ep) = &vm.adb_endpoint {
        let adb = paths::adb_bin();
        let prop = |k: &str| {
            String::from_utf8_lossy(
                &std::process::Command::new(&adb)
                    .args(["-s", ep, "shell", "getprop", k])
                    .output()
                    .map(|o| o.stdout)
                    .unwrap_or_default(),
            )
            .trim()
            .to_string()
        };
        println!("PROOF over adb ({ep}):");
        println!(
            "  ro.build.version.release = {}",
            prop("ro.build.version.release")
        );
        println!(
            "  ro.build.version.sdk     = {}",
            prop("ro.build.version.sdk")
        );
        println!(
            "  sys.boot_completed       = {}",
            prop("sys.boot_completed")
        );
        println!("  ro.build.flavor          = {}", prop("ro.build.flavor"));
        let uname = String::from_utf8_lossy(
            &std::process::Command::new(&adb)
                .args(["-s", ep, "shell", "uname", "-r"])
                .output()
                .map(|o| o.stdout)
                .unwrap_or_default(),
        )
        .trim()
        .to_string();
        println!("  kernel (uname -r)        = {uname}");
    }

    if std::env::args().any(|a| a == "--keep") {
        println!(
            "--keep: leaving the Android VM running ({:?})",
            vm.adb_endpoint
        );
    } else {
        container_android::stop(ID);
        println!("stopped VM {ID}");
    }
}
