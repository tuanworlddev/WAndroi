//! End-to-end smoke test of the self-contained WAndroid core.
//!
//! Simulates a fresh install: empty data dir, "bundled" SDK provided via
//! WANDROID_BUNDLE_SDK (defaults to the local Android SDK so the test runs
//! offline), then: internal setup → pure-Rust AVD → boot → adb ops → stop
//! → clone → cleanup.
//!
//! Run: cargo run --example smoke [-- --keep]

use wandroid_lib::core_api::adb::Adb;
use wandroid_lib::core_api::avd::{self, AvdSpec};
use wandroid_lib::core_api::emulator_manager as emu;
use wandroid_lib::core_api::{images, paths, sdk_internal};

const AVD: &str = "wandroid_smoke_test";

fn main() {
    // Isolated data dir + simulated bundle (before any paths:: call).
    let test_data = std::env::temp_dir().join("wandroid-smoke-data");
    let _ = std::fs::remove_dir_all(&test_data);
    std::env::set_var("WANDROID_DATA_DIR", &test_data);
    if std::env::var("WANDROID_BUNDLE_SDK").is_err() {
        let local_sdk = dirs::home_dir().unwrap().join("Library/Android/sdk");
        std::env::set_var("WANDROID_BUNDLE_SDK", &local_sdk);
    }

    let mut failures: Vec<String> = Vec::new();
    let mut check = |name: &str, ok: bool, detail: String| {
        println!("{} {name}{}", if ok { "PASS" } else { "FAIL" }, detail);
        if !ok {
            failures.push(name.to_string());
        }
    };

    // 1. Fresh status: nothing installed, bundle visible.
    let status = sdk_internal::status();
    check(
        "fresh-status",
        !status.ready && !status.tools_ready && status.bundle_available,
        format!(
            " — ready={} bundle={} bundle_image={}",
            status.ready, status.bundle_available, status.bundle_has_image
        ),
    );

    // 2. Internal setup (copies from the simulated bundle — no network).
    let setup_started = std::time::Instant::now();
    let mut last: Option<(String, String)> = None;
    let result = sdk_internal::run_setup(&mut |component, phase, pct| {
        let key = (component.to_string(), phase.to_string());
        if last.as_ref() != Some(&key) {
            println!("  setup: {component} {phase} {pct}%");
            last = Some(key);
        }
    });
    let status = match result {
        Ok(s) => s,
        Err(e) => {
            println!("FAIL internal-setup — {e}");
            std::process::exit(1);
        }
    };
    check(
        "internal-setup",
        status.ready && status.tools_ready && !status.installed_images.is_empty(),
        format!(
            " — {:.0?}, images={:?}",
            setup_started.elapsed(),
            status.installed_images
        ),
    );
    check(
        "isolated-layout",
        paths::emulator_bin().is_file()
            && paths::adb_bin().is_file()
            && paths::emulator_bin().starts_with(&test_data),
        format!(" — sdk at {}", paths::sdk_dir().display()),
    );

    // 3a. First-run sample device ("My Device") — created exactly once.
    let db = wandroid_lib::core_api::db::Db::open_default().expect("open db");
    let sample = wandroid_lib::commands::devices::ensure_sample_device(&db);
    let sample_ok = matches!(&sample, Ok(Some(inst)) if inst.name == "My Device 1"
        && inst.ram_mb == 4096 && inst.cpu_cores == 4 && inst.resolution_width == 1080);
    check("sample-device-created", sample_ok, format!(" — {sample:?}"));
    let again = wandroid_lib::commands::devices::ensure_sample_device(&db);
    check(
        "sample-device-once",
        matches!(again, Ok(None)),
        format!(" — second call: {again:?}"),
    );
    let sample_avd_exists = avd::list_avds()
        .unwrap_or_default()
        .iter()
        .any(|a| a.name == "wandroid_my_device");
    check("sample-avd-files", sample_avd_exists, String::new());

    // 3b. Create AVD (pure Rust — no avdmanager, no Java).
    let image = status.installed_images[0].clone();
    let created = avd::create_avd(
        AVD,
        &AvdSpec {
            system_image: image.clone(),
            display_name: "Smoke Test".into(),
            resolution_width: 1080,
            resolution_height: 1920,
            dpi: 420,
            ram_mb: 2048,
            cpu_cores: 4,
        },
    );
    check(
        "create-avd",
        created.is_ok(),
        format!(" — {created:?} ({image})"),
    );
    let listed = avd::list_avds().unwrap_or_default();
    check(
        "list-avds",
        listed.iter().any(|a| a.name == AVD && a.target.is_some()),
        format!(" — {listed:?}"),
    );
    let cfg = avd::get_avd_config(AVD).unwrap_or_default();
    check(
        "avd-config",
        cfg.get("PlayStore.enabled").map(String::as_str) == Some("yes")
            && cfg.get("hw.ramSize").map(String::as_str) == Some("2048")
            && cfg.get("hw.cpu.arch").map(String::as_str) == Some("arm64"),
        format!(
            " — play={:?} ram={:?}",
            cfg.get("PlayStore.enabled"),
            cfg.get("hw.ramSize")
        ),
    );

    // 4. Boot with the isolated environment.
    let adb = Adb::new(paths::adb_bin().to_string_lossy().into_owned());
    adb.start_server().expect("adb start-server");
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
        &paths::emulator_bin().to_string_lossy(),
        &emu::StartOptions {
            avd_name: AVD.into(),
            gpu_mode: "host".into(),
            port,
            show_window: false,
        },
    )
    .expect("spawn emulator");
    let booted = emu::wait_for_boot(&adb, &serial, pid, 240);
    check(
        "boot",
        booted.is_ok(),
        format!(
            " — {:.0?} serial={serial} pid={pid} ({booted:?})",
            boot_started.elapsed()
        ),
    );

    if booted.is_ok() {
        let abi = adb
            .get_prop(&serial, "ro.product.cpu.abi")
            .unwrap_or_default();
        check("abi-arm64", abi == "arm64-v8a", format!(" — {abi}"));

        let api = adb
            .get_prop(&serial, "ro.build.version.sdk")
            .unwrap_or_default();
        check(
            "api-33-plus",
            api.parse::<i64>().map(|v| v >= 33).unwrap_or(false),
            format!(" — API {api}"),
        );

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

        // screenshot
        let shot = std::env::temp_dir().join("wandroid_smoke.png");
        let _ = std::fs::remove_file(&shot);
        let sc = adb.screenshot(&serial, &shot.to_string_lossy());
        let png_ok = std::fs::read(&shot)
            .map(|b| b.len() > 10_000)
            .unwrap_or(false);
        check("screenshot", sc.is_ok() && png_ok, String::new());

        let apps = adb
            .list_installed_packages(&serial, true)
            .unwrap_or_default();
        check(
            "play-store-present",
            apps.iter().any(|a| a.package == "com.android.vending"),
            format!(" — {} packages", apps.len()),
        );

        // graceful stop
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

    // 5. Clone + catalog checks.
    let clone = avd::clone_avd(AVD, "wandroid_smoke_clone");
    check("clone-avd", clone.is_ok(), format!(" — {clone:?}"));

    let catalog = images::catalog(false);
    check(
        "catalog-static",
        catalog.iter().any(|i| i.installed) && catalog.iter().all(|i| i.api_level >= 33),
        format!(" — {} entries", catalog.len()),
    );

    let keep = std::env::args().any(|a| a == "--keep");
    if !keep {
        let d1 = avd::delete_avd("wandroid_smoke_clone");
        let d2 = avd::delete_avd(AVD);
        let cleanup_ok = d1.is_ok() && d2.is_ok();
        let _ = std::fs::remove_dir_all(&test_data);
        check("cleanup", cleanup_ok, String::new());
    }

    println!();
    if failures.is_empty() {
        println!("SMOKE TEST (self-contained): all checks passed");
    } else {
        println!("SMOKE TEST: {} FAILURES: {failures:?}", failures.len());
        std::process::exit(1);
    }
}
