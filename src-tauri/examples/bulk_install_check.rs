//! Verify the "install an APK on every running device at once" mechanic that
//! commands::adb::adb_install_apk_all implements: boot 2 microVMs, grab a real
//! APK from one, install it to BOTH in parallel, and confirm the package is
//! present on each.
//!
//! Run: cargo run --example bulk_install_check

use std::process::Command;
use std::time::Instant;

use wandroid_lib::core_api::{container_android, microvm, paths};

const IDS: [&str; 2] = ["bulk-lab-0", "bulk-lab-1"];
const PKG: &str = "com.android.calculator2"; // small system app, present on VANILLA

fn adb(serial: &str, args: &[&str]) -> (bool, String) {
    let out = Command::new(paths::adb_bin())
        .args(["-s", serial])
        .args(args)
        .output();
    match out {
        Ok(o) => (
            o.status.success(),
            String::from_utf8_lossy(&o.stdout).trim().to_string(),
        ),
        Err(e) => (false, e.to_string()),
    }
}

fn main() {
    // Boot both instances.
    let mut serials = Vec::new();
    for id in IDS {
        let _ = container_android::clone_base_rootfs(id).expect("clone");
        println!("booting {id}…");
        let vm = container_android::start(id, 1536).expect("start");
        let ep = vm.adb_endpoint.clone().expect("adb endpoint");
        assert!(vm.android_ready, "{id} not adb-ready");
        serials.push(ep);
    }
    println!("running serials: {serials:?}");

    // Grab a real APK from device 0 (guaranteed valid + installable).
    let path_line = adb(&serials[0], &["shell", "pm", "path", PKG]).1;
    let remote = path_line
        .lines()
        .find_map(|l| l.strip_prefix("package:"))
        .expect("pm path returned a package: line")
        .trim()
        .to_string();
    let host_apk = std::env::temp_dir().join("bulk-lab.apk");
    let (ok, _) = adb(&serials[0], &["pull", &remote, host_apk.to_str().unwrap()]);
    assert!(ok, "pulled the source APK");
    let apk = host_apk.to_string_lossy().into_owned();
    println!(
        "source APK: {remote} → {} ({} bytes)",
        host_apk.display(),
        std::fs::metadata(&host_apk).map(|m| m.len()).unwrap_or(0)
    );

    // First uninstall on both so the re-install is a real change we can observe.
    for s in &serials {
        let _ = adb(s, &["uninstall", PKG]);
    }

    // Install to BOTH in parallel — exactly what adb_install_apk_all does.
    let t = Instant::now();
    let handles: Vec<_> = serials
        .iter()
        .cloned()
        .map(|serial| {
            let adb_path = paths::adb_bin();
            let apk = apk.clone();
            std::thread::spawn(move || {
                let out = Command::new(adb_path)
                    .args(["-s", &serial, "install", "-r", &apk])
                    .output()
                    .unwrap();
                (serial, out.status.success())
            })
        })
        .collect();
    let installed: Vec<(String, bool)> = handles.into_iter().map(|h| h.join().unwrap()).collect();
    println!(
        "parallel install to {} devices in {:.1}s: {:?}",
        installed.len(),
        t.elapsed().as_secs_f32(),
        installed
    );

    // Verify the package is now present on EACH device.
    let mut failures = 0;
    for s in &serials {
        let present = adb(s, &["shell", "pm", "list", "packages", PKG])
            .1
            .contains(PKG);
        println!("  {s}: {PKG} present = {present}");
        if !present {
            failures += 1;
        }
    }

    // Teardown.
    for id in IDS {
        container_android::stop(id);
        let _ = std::fs::remove_dir_all(microvm::microvm_dir().join(id));
    }
    let _ = std::fs::remove_file(&host_apk);

    println!(
        "\n==== RESULT: {} ====",
        if failures == 0 && installed.iter().all(|(_, ok)| *ok) {
            "PASS — APK installed on all devices in one action"
        } else {
            "FAIL"
        }
    );
    std::process::exit(if failures == 0 { 0 } else { 1 });
}
