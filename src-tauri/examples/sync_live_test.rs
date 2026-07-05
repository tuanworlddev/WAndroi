//! Live integration test for multi-instance sync using two real microVM
//! Android instances cloned from the provisioned base.
//!
//! Proves the mirrored input actually lands: it opens Settings on the SLAVE,
//! then routes a HOME keyevent from the MASTER through sync_manager, and checks
//! the slave returned to the launcher (so the mirrored key arrived). `input`
//! injects via InputManager (not /dev/input), so we verify by observable state
//! change, not getevent.
//!
//! Run: cargo run --example sync_live_test   (needs the provisioned base)

use std::process::Command;
use std::time::Duration;
use wandroid_lib::core_api::sync_manager::{self, InputEvent};
use wandroid_lib::core_api::{container_android, microvm, paths, provisioning};

fn adb(serial: &str, args: &[&str]) -> String {
    let out = Command::new(paths::adb_bin())
        .arg("-s")
        .arg(serial)
        .args(args)
        .output()
        .map(|o| o.stdout)
        .unwrap_or_default();
    String::from_utf8_lossy(&out).trim().to_string()
}

fn top_activity(serial: &str) -> String {
    adb(serial, &["shell", "dumpsys", "activity", "activities"])
        .lines()
        .find(|l| l.contains("topResumedActivity") || l.contains("ResumedActivity"))
        .unwrap_or("")
        .to_string()
}

fn main() {
    if !provisioning::base_provisioned() {
        eprintln!("base not provisioned — run `cargo run --example provision` first");
        std::process::exit(1);
    }
    let ids = ["sync-master", "sync-slave"];
    let mut serials = Vec::new();
    for id in ids {
        container_android::clone_base_rootfs(id).expect("clone");
        print!("booting {id} … ");
        match container_android::start(id, 2048) {
            Ok(vm) if vm.android_ready => {
                let ep = vm.adb_endpoint.clone().unwrap();
                println!("ready {ep}");
                serials.push(ep);
            }
            Ok(_) | Err(_) => {
                eprintln!("failed to boot {id}");
                cleanup(&ids);
                std::process::exit(1);
            }
        }
    }
    let (master, slave) = (serials[0].clone(), serials[1].clone());

    // Put the SLAVE into Settings so HOME has a visible effect.
    adb(
        &slave,
        &[
            "shell",
            "am",
            "start",
            "-n",
            "com.android.settings/.Settings",
        ],
    );
    std::thread::sleep(Duration::from_secs(3));
    let before = top_activity(&slave);
    println!("slave top before HOME: {}", short(&before));

    // Active sync group master → slave (serials are the ids; identity resolver).
    let g = sync_manager::create_group(&master, vec![slave.clone()]);
    sync_manager::set_active(&g.id, true);
    let resolve = |id: &str| Some(id.to_string());

    // Route HOME (keycode 3) from the master; sync mirrors it to the slave.
    println!("routing HOME keyevent from master via sync…");
    sync_manager::route_input(
        &master,
        &InputEvent::KeyEvent {
            keycode: 3,
            down: true,
        },
        resolve,
    );
    std::thread::sleep(Duration::from_secs(3));
    let after = top_activity(&slave);
    println!("slave top after  HOME: {}", short(&after));

    let launcher = after.to_lowercase().contains("launcher");
    let changed = after != before;
    let pass = launcher || (changed && !after.to_lowercase().contains("settings"));
    println!(
        "\nRESULT: {} — slave {} the mirrored HOME key",
        if pass { "PASS" } else { "FAIL" },
        if pass { "received" } else { "did NOT receive" }
    );

    sync_manager::remove_group(&g.id);
    cleanup(&ids);
    std::process::exit(if pass { 0 } else { 1 });
}

fn short(s: &str) -> String {
    s.split_whitespace()
        .find(|w| w.contains('/'))
        .unwrap_or(s.trim())
        .to_string()
}

fn cleanup(ids: &[&str]) {
    for id in ids {
        container_android::stop(id);
        let _ = std::fs::remove_dir_all(microvm::microvm_dir().join(id));
    }
}
