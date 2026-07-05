//! End-to-end test of the microVM embedded display through the SAME library
//! path the Tauri commands use:
//!   create_microvm_instance  -> container_android::clone_base_rootfs
//!   start_instance           -> container_android::start
//!   start_screen_stream      -> vnc_video::start_stream   (engine == microvm)
//!   send_touch_event         -> VncHandle::send_pointer
//! It boots a fresh clone, streams JPEG frames off the guest wayvnc, saves the
//! first frame, taps an app, and saves the frame after — proving live capture
//! AND input work. Run: cargo run --example microvm_display_e2e -- <outdir>

use std::sync::mpsc;
use std::time::Duration;
use wandroid_lib::core_api::vnc_video::VncEvent;
use wandroid_lib::core_api::{container_android, microvm, provisioning, vnc_video};

fn main() {
    let outdir = std::env::args().nth(1).unwrap_or_else(|| "/tmp".into());
    if !provisioning::base_provisioned() {
        eprintln!("base not provisioned");
        std::process::exit(1);
    }
    let id = "e2e-display";
    let _ = std::fs::remove_dir_all(microvm::microvm_dir().join(id));

    println!("[1/4] clone base (create_microvm_instance path)…");
    container_android::clone_base_rootfs(id).expect("clone");

    println!("[2/4] boot (start_instance path)…");
    let vm = container_android::start(id, 2048).expect("boot");
    assert!(vm.android_ready, "android not ready");
    let ip = vm
        .adb_endpoint
        .clone()
        .unwrap()
        .split(':')
        .next()
        .unwrap()
        .to_string();
    println!("      android_ready, vm_ip={ip}");
    // let the display stack settle (sway + wayvnc + full-ui window map)
    std::thread::sleep(Duration::from_secs(10));

    println!("[3/4] VNC stream (start_screen_stream microVM path)…");
    let (tx, rx) = mpsc::channel();
    let handle = vnc_video::start_stream(id, &[format!("{ip}:5900")], move |ev| {
        if let VncEvent::Frame { jpeg } = ev {
            let _ = tx.send(jpeg);
        }
    })
    .expect("stream");
    let f0 = rx
        .recv_timeout(Duration::from_secs(20))
        .expect("no first frame");
    std::fs::write(format!("{outdir}/e2e_frame0.jpg"), &f0).unwrap();
    println!(
        "      frame0: {} bytes -> {outdir}/e2e_frame0.jpg",
        f0.len()
    );

    println!("[4/4] tap (send_touch_event path) + capture change…");
    handle.send_pointer(644, 692, 1).unwrap(); // press an app icon
    std::thread::sleep(Duration::from_millis(90));
    handle.send_pointer(644, 692, 0).unwrap(); // release
    std::thread::sleep(Duration::from_secs(2));
    let f1 = rx
        .recv_timeout(Duration::from_secs(20))
        .expect("no frame after tap");
    std::fs::write(format!("{outdir}/e2e_frame1.jpg"), &f1).unwrap();
    let changed = f0 != f1;
    println!(
        "      frame1: {} bytes -> {outdir}/e2e_frame1.jpg | screen changed on tap: {changed}",
        f1.len()
    );

    handle.stop();
    container_android::stop(id);
    let _ = std::fs::remove_dir_all(microvm::microvm_dir().join(id));

    println!(
        "\nRESULT: {}",
        if changed {
            "PASS — live capture + input both work"
        } else {
            "PARTIAL — captured frames but tap produced no visible change"
        }
    );
    std::process::exit(if changed { 0 } else { 2 });
}
