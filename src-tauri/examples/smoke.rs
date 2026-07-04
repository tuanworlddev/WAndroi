//! End-to-end smoke test of the WAndroid core against the real Android SDK.
//! Creates a throwaway AVD, boots it headless-equivalent (own window is fine),
//! exercises adb operations, then tears everything down.
//!
//! Run: cargo run --example smoke [-- --keep]

use wandroid_lib::core_api::adb::Adb;
use wandroid_lib::core_api::android_sdk::{detect, DetectionEnv};
use wandroid_lib::core_api::avd_manager::{AvdConfig, AvdManager};
use wandroid_lib::core_api::emulator_manager as emu;

const AVD: &str = "wandroid_smoke_test";

fn main() {
    let mut failures: Vec<String> = Vec::new();
    let mut check = |name: &str, ok: bool, detail: String| {
        println!("{} {name}{}", if ok { "PASS" } else { "FAIL" }, detail);
        if !ok {
            failures.push(name.to_string());
        }
    };

    // 1. SDK detection
    let sdk = detect(&DetectionEnv::from_process(None));
    check(
        "sdk-detect",
        sdk.ready,
        format!(" — root={:?} missing={:?}", sdk.sdk_root, sdk.missing),
    );
    if !sdk.ready {
        std::process::exit(1);
    }

    let avd_mgr = AvdManager {
        avdmanager_path: sdk.avdmanager.path.clone().unwrap(),
        sdkmanager_path: sdk.sdkmanager.path.clone().unwrap(),
        emulator_path: sdk.emulator.path.clone().unwrap(),
    };
    let adb = Adb::new(sdk.adb.path.clone().unwrap());
    adb.start_server().expect("adb start-server");

    // 2. Pick an installed arm64 Play image (no network dependency).
    let images = avd_mgr.list_system_images().expect("list images");
    let installed: Vec<_> = images.iter().filter(|i| i.installed).collect();
    check(
        "installed-arm64-play-image",
        !installed.is_empty(),
        format!(" — {} installed, {} total", installed.len(), images.len()),
    );
    let image = match installed.first() {
        Some(i) => i.package.clone(),
        None => std::process::exit(1),
    };

    // 3. Create AVD (includes .ini patch + hw profile)
    let _ = avd_mgr.delete_avd(AVD); // clean slate
    let created = avd_mgr.create_avd(
        AVD,
        &AvdConfig {
            system_image: image.clone(),
            resolution_width: 1080,
            resolution_height: 1920,
            dpi: 420,
            ram_mb: 2048,
            cpu_cores: 4,
        },
    );
    check("create-avd", created.is_ok(), format!(" — {created:?}"));

    // Verify the critical .ini patch took effect.
    let ini = std::fs::read_to_string(
        dirs::home_dir()
            .unwrap()
            .join(format!(".android/avd/{AVD}.ini")),
    )
    .unwrap_or_default();
    let target_ok = !ini.contains("target=android-0") && ini.contains("target=android-");
    check(
        "ini-target-patched",
        target_ok,
        format!(" — {}", ini.trim().replace('\n', " | ")),
    );
    let cfg = avd_mgr.get_avd_config(AVD).unwrap_or_default();
    check(
        "config-hw-profile",
        cfg.get("hw.ramSize").map(String::as_str) == Some("2048")
            && cfg.get("PlayStore.enabled").map(String::as_str) == Some("yes")
            && cfg.get("hw.keyboard").map(String::as_str) == Some("yes"),
        format!(
            " — ram={:?} play={:?} kbd={:?}",
            cfg.get("hw.ramSize"),
            cfg.get("PlayStore.enabled"),
            cfg.get("hw.keyboard")
        ),
    );

    // 4. Boot
    let used: Vec<String> = adb
        .list_devices()
        .unwrap_or_default()
        .into_iter()
        .map(|d| d.serial)
        .collect();
    let port = emu::pick_free_port(&used).expect("free port");
    let serial = format!("emulator-{port}");
    let boot_started = std::time::Instant::now();
    let pid = emu::spawn_emulator(
        &avd_mgr.emulator_path,
        &emu::StartOptions {
            avd_name: AVD.into(),
            gpu_mode: "host".into(),
            port,
        },
    )
    .expect("spawn emulator");
    let booted = emu::wait_for_boot(&adb, &serial, pid, 180);
    check(
        "boot",
        booted.is_ok(),
        format!(
            " — {:.0?} serial={serial} pid={pid} ({booted:?})",
            boot_started.elapsed()
        ),
    );

    if booted.is_ok() {
        // 5. Health + adb ops
        let health = emu::health_check(&adb, Some(&serial), Some(pid));
        check(
            "health-running",
            health == emu::Health::Running,
            format!(" — {health:?}"),
        );

        let abi = adb
            .get_prop(&serial, "ro.product.cpu.abi")
            .unwrap_or_default();
        check("abi-arm64", abi == "arm64-v8a", format!(" — {abi}"));

        let play = adb.open_play_store(&serial);
        check("open-play-store", play.is_ok(), format!(" — {play:?}"));

        // push/pull roundtrip
        let tmp = std::env::temp_dir().join("wandroid_smoke.txt");
        std::fs::write(&tmp, "wandroid smoke test").unwrap();
        let push = adb.push_file(
            &serial,
            &tmp.to_string_lossy(),
            "/sdcard/Download/wandroid_smoke.txt",
        );
        let pulled = std::env::temp_dir().join("wandroid_smoke_pulled.txt");
        let _ = std::fs::remove_file(&pulled);
        let pull = adb.pull_file(
            &serial,
            "/sdcard/Download/wandroid_smoke.txt",
            &pulled.to_string_lossy(),
        );
        let roundtrip =
            std::fs::read_to_string(&pulled).unwrap_or_default() == "wandroid smoke test";
        check(
            "push-pull-roundtrip",
            push.is_ok() && pull.is_ok() && roundtrip,
            String::new(),
        );

        // dir listing sees the pushed file
        let listing = adb
            .list_dir(&serial, "/sdcard/Download")
            .unwrap_or_default();
        check(
            "list-dir",
            listing.iter().any(|f| f.name == "wandroid_smoke.txt"),
            format!(" — {} entries", listing.len()),
        );
        let _ = adb.rm(&serial, "/sdcard/Download/wandroid_smoke.txt", false);

        // screenshot
        let shot = std::env::temp_dir().join("wandroid_smoke.png");
        let _ = std::fs::remove_file(&shot);
        let sc = adb.screenshot(&serial, &shot.to_string_lossy());
        let png_ok = std::fs::read(&shot)
            .map(|b| b.len() > 10_000)
            .unwrap_or(false);
        check("screenshot", sc.is_ok() && png_ok, format!(" — {shot:?}"));

        // package list
        let apps = adb
            .list_installed_packages(&serial, true)
            .unwrap_or_default();
        check(
            "package-list",
            apps.iter().any(|a| a.package == "com.android.vending"),
            format!(" — {} packages, Play Store present", apps.len()),
        );

        // input
        check(
            "input-tap",
            adb.input_tap(&serial, 540, 960).is_ok(),
            String::new(),
        );

        // 6. Graceful stop
        let stop = adb.emu_kill(&serial);
        let mut gone = false;
        for _ in 0..60 {
            if !emu::process_alive(pid) {
                gone = true;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(500));
        }
        check(
            "graceful-stop",
            stop.is_ok() && gone,
            format!(" — pid {pid} exited={gone}"),
        );
    }

    // 7. Clone (on the stopped AVD), then cleanup
    let clone = avd_mgr.clone_avd(AVD, "wandroid_smoke_clone");
    check("clone-avd", clone.is_ok(), format!(" — {clone:?}"));
    let clone_cfg = avd_mgr
        .get_avd_config("wandroid_smoke_clone")
        .unwrap_or_default();
    check(
        "clone-has-config",
        clone_cfg.get("hw.ramSize").map(String::as_str) == Some("2048"),
        String::new(),
    );

    let keep = std::env::args().any(|a| a == "--keep");
    if !keep {
        let d1 = avd_mgr.delete_avd("wandroid_smoke_clone");
        let d2 = avd_mgr.delete_avd(AVD);
        check(
            "cleanup",
            d1.is_ok() && d2.is_ok(),
            format!(" — {d1:?} {d2:?}"),
        );
    }

    println!();
    if failures.is_empty() {
        println!("SMOKE TEST: all checks passed");
    } else {
        println!("SMOKE TEST: {} FAILURES: {failures:?}", failures.len());
        std::process::exit(1);
    }
}
