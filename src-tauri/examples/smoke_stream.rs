//! Live end-to-end test of the scrcpy integration (V1.1) against a real
//! emulator booted from the internal SDK.
//!
//! Verifies: session meta, SPS/PPS config, sustained frame flow, control
//! socket input (HOME navigation observable via window focus), clipboard
//! set (observable via dumpsys), and clean teardown.
//!
//! Run: cargo run --example smoke_stream

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use wandroid_lib::core_api::adb::Adb;
use wandroid_lib::core_api::avd::{self, AvdSpec};
use wandroid_lib::core_api::emulator_manager as emu;
use wandroid_lib::core_api::scrcpy_control::{
    ControlMessage, ACTION_DOWN, ACTION_UP, POINTER_ID_FINGER,
};
use wandroid_lib::core_api::scrcpy_video::{self, StreamEvent, StreamOptions};
use wandroid_lib::core_api::{paths, sdk_internal};

const AVD: &str = "wandroid_scrcpy_test";

fn main() {
    let mut failures: Vec<String> = Vec::new();
    let mut check = |name: &str, ok: bool, detail: String| {
        println!("{} {name}{}", if ok { "PASS" } else { "FAIL" }, detail);
        if !ok {
            failures.push(name.to_string());
        }
    };

    // Preconditions: internal runtime + scrcpy server bundled.
    let status = sdk_internal::status();
    check(
        "runtime-ready",
        status.ready,
        format!(" — {:?}", status.installed_images),
    );
    check(
        "scrcpy-server-bundled",
        paths::scrcpy_server_path().is_some(),
        format!(" — {:?}", paths::scrcpy_server_path()),
    );
    if !status.ready {
        std::process::exit(1);
    }

    // Boot a dedicated test AVD (deleted afterwards).
    let image = status.installed_images[0].clone();
    let _ = avd::delete_avd(AVD);
    avd::create_avd(
        AVD,
        &AvdSpec {
            system_image: image,
            display_name: "Scrcpy Test".into(),
            resolution_width: 1080,
            resolution_height: 1920,
            dpi: 420,
            ram_mb: 2048,
            cpu_cores: 4,
        },
    )
    .expect("create avd");

    let adb = Adb::new(paths::adb_bin().to_string_lossy().into_owned());
    adb.start_server().expect("adb server");
    let used: Vec<String> = adb
        .list_devices()
        .unwrap_or_default()
        .into_iter()
        .map(|d| d.serial)
        .collect();
    let port = emu::pick_free_port(&used).expect("port");
    let serial = format!("emulator-{port}");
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
    emu::wait_for_boot(&adb, &serial, pid, 240).expect("boot");
    println!("  (emulator booted: {serial})");

    // ---- Start the scrcpy stream ----
    let sessions = Arc::new(AtomicU64::new(0));
    let configs = Arc::new(AtomicU64::new(0));
    let frames = Arc::new(AtomicU64::new(0));
    let keyframes = Arc::new(AtomicU64::new(0));
    let bytes = Arc::new(AtomicU64::new(0));
    let size = Arc::new(Mutex::new((0u32, 0u32)));
    let first_config = Arc::new(Mutex::new(Vec::<u8>::new()));
    let device_clips = Arc::new(Mutex::new(Vec::<String>::new()));

    let handle = {
        let (sessions, configs, frames, keyframes, bytes) = (
            sessions.clone(),
            configs.clone(),
            frames.clone(),
            keyframes.clone(),
            bytes.clone(),
        );
        let (size, first_config, device_clips) =
            (size.clone(), first_config.clone(), device_clips.clone());
        scrcpy_video::start_stream("smoke", &serial, &StreamOptions::default(), move |event| {
            match event {
                StreamEvent::Session { width, height } => {
                    sessions.fetch_add(1, Ordering::Relaxed);
                    *size.lock().unwrap() = (width, height);
                }
                StreamEvent::Config { data } => {
                    configs.fetch_add(1, Ordering::Relaxed);
                    let mut fc = first_config.lock().unwrap();
                    if fc.is_empty() {
                        *fc = data;
                    }
                }
                StreamEvent::Frame { keyframe, data, .. } => {
                    frames.fetch_add(1, Ordering::Relaxed);
                    bytes.fetch_add(data.len() as u64, Ordering::Relaxed);
                    if keyframe {
                        keyframes.fetch_add(1, Ordering::Relaxed);
                    }
                }
                StreamEvent::DeviceClipboard { text } => {
                    device_clips.lock().unwrap().push(text);
                }
                StreamEvent::Closed { reason } => println!("  (stream closed: {reason})"),
            }
        })
        .expect("start_stream")
    };

    // Collect ~4 seconds of video.
    let collect_started = Instant::now();
    std::thread::sleep(Duration::from_secs(4));
    let n_frames = frames.load(Ordering::Relaxed);
    let elapsed = collect_started.elapsed().as_secs_f64();
    let fps = n_frames as f64 / elapsed;
    let mbps = bytes.load(Ordering::Relaxed) as f64 * 8.0 / elapsed / 1e6;

    check(
        "session-meta",
        sessions.load(Ordering::Relaxed) >= 1 && size.lock().unwrap().0 > 0,
        format!(" — size={:?}", *size.lock().unwrap()),
    );
    let config = first_config.lock().unwrap().clone();
    check(
        "sps-pps-config",
        configs.load(Ordering::Relaxed) >= 1
            && config.starts_with(&[0, 0, 0, 1])
            && config.get(4).map(|b| b & 0x1F) == Some(7), // SPS NAL
        format!(
            " — {} bytes, head={:02x?}",
            config.len(),
            &config[..config.len().min(8)]
        ),
    );
    check(
        "video-frames-flowing",
        n_frames >= 30 && keyframes.load(Ordering::Relaxed) >= 1,
        format!(" — {n_frames} frames in {elapsed:.1}s ({fps:.0} fps, {mbps:.1} Mb/s)"),
    );

    // ---- Control: verifiable input ----
    // Open Settings via adb, then press HOME through the scrcpy control
    // socket and verify the focused window returns to the launcher.
    let _ = adb.shell(&serial, "am start -a android.settings.SETTINGS");
    std::thread::sleep(Duration::from_secs(2));
    let focus_query =
        "dumpsys activity activities | grep -E 'mResumedActivity|topResumedActivity' | head -1";
    let focus_before = adb.shell(&serial, focus_query).unwrap_or_default();

    let (w, h) = handle.video_size();
    let touch_ok = handle
        .send_control(&ControlMessage::InjectTouch {
            action: ACTION_DOWN,
            pointer_id: POINTER_ID_FINGER,
            x: (w / 2) as i32,
            y: (h / 2) as i32,
            screen_width: w,
            screen_height: h,
            pressure: 1.0,
        })
        .and_then(|_| {
            handle.send_control(&ControlMessage::InjectTouch {
                action: ACTION_UP,
                pointer_id: POINTER_ID_FINGER,
                x: (w / 2) as i32,
                y: (h / 2) as i32,
                screen_width: w,
                screen_height: h,
                pressure: 0.0,
            })
        });
    check(
        "control-touch-sent",
        touch_ok.is_ok(),
        format!(" — {touch_ok:?} at {w}x{h}"),
    );

    // HOME via control keycode.
    let home = handle
        .send_control(&ControlMessage::InjectKeycode {
            action: 0,
            keycode: 3,
            repeat: 0,
            metastate: 0,
        })
        .and_then(|_| {
            handle.send_control(&ControlMessage::InjectKeycode {
                action: 1,
                keycode: 3,
                repeat: 0,
                metastate: 0,
            })
        });
    std::thread::sleep(Duration::from_secs(2));
    let focus_after = adb.shell(&serial, focus_query).unwrap_or_default();
    check(
        "control-home-navigates",
        home.is_ok()
            && focus_before.contains("settings")
            && (focus_after.to_lowercase().contains("launcher")),
        format!(
            " — before: {} | after: {}",
            focus_before.trim(),
            focus_after.trim()
        ),
    );

    // ---- Clipboard roundtrip via the control socket ----
    // SetClipboard changes the device clipboard; the server then reports the
    // change back as a device message (`dumpsys clipboard` redacts content on
    // API 33+, so the echo IS the on-device verification — the server only
    // broadcasts after the clipboard actually changed).
    let clip_send = handle.set_device_clipboard("wandroid_clipboard_roundtrip", false);
    std::thread::sleep(Duration::from_millis(800));
    let echoed = device_clips.lock().unwrap().clone();
    check(
        "clipboard-roundtrip",
        clip_send.is_ok()
            && echoed
                .iter()
                .any(|t| t.contains("wandroid_clipboard_roundtrip")),
        format!(
            " — device echoed {:?}",
            echoed
                .iter()
                .map(|s| s.chars().take(30).collect::<String>())
                .collect::<Vec<_>>()
        ),
    );

    // ---- Teardown ----
    let stats = handle.stats();
    println!(
        "  (stats: {} frames, {:.0} fps avg, {} keyframes, {:.1} MB)",
        stats.frames,
        stats.fps,
        stats.keyframes,
        stats.bytes as f64 / 1e6
    );
    scrcpy_video::stop_stream("smoke");
    std::thread::sleep(Duration::from_millis(500));
    check(
        "stream-stopped",
        scrcpy_video::get_stream("smoke").is_none(),
        String::new(),
    );

    let _ = adb.emu_kill(&serial);
    for _ in 0..60 {
        if !emu::process_alive(pid) {
            break;
        }
        std::thread::sleep(Duration::from_millis(500));
    }
    check("emulator-stopped", !emu::process_alive(pid), String::new());
    let _ = avd::delete_avd(AVD);

    println!();
    if failures.is_empty() {
        println!("SMOKE STREAM: all checks passed");
    } else {
        println!("SMOKE STREAM: {} FAILURES: {failures:?}", failures.len());
        std::process::exit(1);
    }
}
