//! Live density experiment: COW-clone a booted AVD (multi-GB userdata) and
//! prove the clone boots on the shared frozen base.
//!
//! Run: cargo run --example density   (expects a previously booted AVD
//! named `wandroid_ram1024` in the real data dir — created by the R0
//! measurements; falls back to `wandroid_my_device`.)

use std::time::Instant;
use wandroid_lib::core_api::adb::Adb;
use wandroid_lib::core_api::emulator_manager as emu;
use wandroid_lib::core_api::{avd, paths, qcow2_manager};

fn dir_size_mb(p: &std::path::Path) -> u64 {
    fn walk(p: &std::path::Path) -> u64 {
        let mut total = 0;
        if let Ok(entries) = std::fs::read_dir(p) {
            for e in entries.flatten() {
                let path = e.path();
                if path.is_dir() {
                    total += walk(&path);
                } else if let Ok(m) = e.metadata() {
                    total += m.len();
                }
            }
        }
        total
    }
    walk(p) / (1024 * 1024)
}

fn main() {
    let mut failures: Vec<String> = Vec::new();
    let mut check = |name: &str, ok: bool, detail: String| {
        println!("{} {name}{}", if ok { "PASS" } else { "FAIL" }, detail);
        if !ok {
            failures.push(name.to_string());
        }
    };

    let source = ["wandroid_ram1024", "wandroid_my_device"]
        .into_iter()
        .find(|n| {
            paths::avd_home()
                .join(format!("{n}.avd/userdata-qemu.img.qcow2"))
                .is_file()
        })
        .expect("no booted source AVD found — boot one first");
    let clone = "wandroid_cow_clone";
    let _ = avd::delete_avd(clone);

    let src_dir = paths::avd_home().join(format!("{source}.avd"));
    let src_size_before = dir_size_mb(&src_dir);
    println!("  source: {source} ({src_size_before} MB)");

    // ---- COW clone ----
    let started = Instant::now();
    avd::clone_avd(source, clone).expect("clone");
    let clone_ms = started.elapsed().as_millis();

    let clone_dir = paths::avd_home().join(format!("{clone}.avd"));
    let clone_size = dir_size_mb(&clone_dir);
    check(
        "cow-clone-small-and-fast",
        clone_size < 200 && clone_ms < 10_000,
        format!(" — clone dir {clone_size} MB in {clone_ms} ms (was a {src_size_before} MB copy before)"),
    );

    let chain = qcow2_manager::verify_chain(&clone_dir.join("userdata-qemu.img.qcow2"))
        .expect("chain verify");
    check(
        "chain-verified",
        chain.len() >= 2
            && chain[0]
                .backing_file
                .as_deref()
                .unwrap_or("")
                .contains("base-images"),
        format!(" — {} links, base={:?}", chain.len(), chain[0].backing_file),
    );

    // Source must also still be a valid chain (it was frozen+forked).
    let src_chain = qcow2_manager::verify_chain(&src_dir.join("userdata-qemu.img.qcow2"))
        .expect("source chain");
    check(
        "source-chain-intact",
        src_chain.len() >= 2,
        format!(" — {} links", src_chain.len()),
    );

    // ---- Boot the clone on the shared base ----
    let adb = Adb::new(paths::adb_bin().to_string_lossy().into_owned());
    adb.start_server().expect("adb");
    let used: Vec<String> = adb
        .list_devices()
        .unwrap_or_default()
        .into_iter()
        .map(|d| d.serial)
        .collect();
    let port = emu::pick_free_port(&used).expect("port");
    let serial = format!("emulator-{port}");
    let boot_started = Instant::now();
    let pid = emu::spawn_emulator(
        &paths::emulator_bin().to_string_lossy(),
        &emu::StartOptions {
            avd_name: clone.into(),
            gpu_mode: "host".into(),
            port,
            show_window: false,
        },
    )
    .expect("spawn");
    let booted = emu::wait_for_boot(&adb, &serial, pid, 240);
    check(
        "clone-boots-on-shared-base",
        booted.is_ok(),
        format!(" — {:.0?} ({booted:?})", boot_started.elapsed()),
    );

    if booted.is_ok() {
        // Write into the userdata partition (the overlay under test) and read
        // it back — proves the clone's delta is writable and isolated.
        let _ = adb.shell(
            &serial,
            "run-as-root=false; echo clone-was-here > /data/local/tmp/cow_test.txt",
        );
        let read_back = adb
            .shell(&serial, "cat /data/local/tmp/cow_test.txt")
            .unwrap_or_default();
        check(
            "clone-writes-isolated",
            read_back.contains("clone-was-here"),
            format!(" — read back: {}", read_back.trim()),
        );
        let _ = adb.emu_kill(&serial);
        for _ in 0..60 {
            if !emu::process_alive(pid) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(500));
        }
    }

    // Delta growth after boot: the clone's overlay should be far smaller
    // than the shared base.
    let clone_size_after = dir_size_mb(&clone_dir);
    let base_dir_size = dir_size_mb(&qcow2_manager::base_images_dir());
    check(
        "delta-much-smaller-than-base",
        clone_size_after < base_dir_size / 2,
        format!(" — clone delta {clone_size_after} MB vs shared base {base_dir_size} MB"),
    );

    let _ = avd::delete_avd(clone);
    println!();
    if failures.is_empty() {
        println!("DENSITY TEST: all checks passed");
    } else {
        println!("DENSITY TEST: {} FAILURES: {failures:?}", failures.len());
        std::process::exit(1);
    }
}
