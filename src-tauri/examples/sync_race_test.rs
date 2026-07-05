//! No-VM reproduction of the intermittent "gesture never reaches the slaves"
//! bug: the frontend fires down/move/up without awaiting, and each Tauri
//! command runs on a spawn_blocking pool thread, so events can reach
//! sync_manager OUT OF ORDER under load. An UP that arrives before its DOWN
//! finds no gesture state and emits nothing — the whole gesture is silently
//! dropped for every slave.
//!
//! Phase 3 verifies the FIX: the display now mirrors each finished gesture via
//! a single replay_gesture call (send_sync_gesture command), which has no
//! cross-event state and therefore cannot lose gestures however calls race.
//!
//! Counts dispatched commands via the `resolve` callback (called once per
//! slave per dispatched command — exact, no sampling).
//!
//! Run: cargo run --example sync_race_test

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use wandroid_lib::core_api::sync_manager::{self, InputEvent};

const GESTURES: usize = 200;

fn gesture_events(i: usize) -> Vec<InputEvent> {
    let x = 100.0 + (i % 50) as f64;
    vec![
        InputEvent::TouchDown {
            x,
            y: 900.0,
            pressure: 1.0,
        },
        InputEvent::TouchMove {
            x: x + 60.0,
            y: 900.0,
            pressure: 1.0,
        },
        InputEvent::TouchMove {
            x: x + 120.0,
            y: 900.0,
            pressure: 1.0,
        },
        InputEvent::TouchUp { pointer_id: 0 },
    ]
}

fn main() {
    // Fake slave serial: adb spawns fail instantly; we only count dispatches.
    let master = "race-master";
    let g = sync_manager::create_group(master, vec!["race-fake-slave".into()]);
    sync_manager::set_active(&g.id, true);

    let dispatched = Arc::new(AtomicUsize::new(0));

    // ---- Phase 1: strictly ordered (what the current code assumes) ----------
    dispatched.store(0, Ordering::SeqCst);
    for i in 0..GESTURES {
        for ev in gesture_events(i) {
            let d = dispatched.clone();
            sync_manager::route_input(master, &ev, |id| {
                d.fetch_add(1, Ordering::SeqCst);
                Some(id.to_string())
            });
        }
    }
    // Swipes: one command per gesture.
    let ordered = dispatched.load(Ordering::SeqCst);
    println!("ordered:  {GESTURES} gestures -> {ordered} commands dispatched");

    // ---- Phase 2: racing pool threads (what the app actually does) ----------
    // Each event is handed to its own thread with 0-15ms scheduling jitter,
    // mimicking tauri::async_runtime::spawn_blocking under host load.
    dispatched.store(0, Ordering::SeqCst);
    let mut handles = Vec::new();
    for i in 0..GESTURES {
        for (k, ev) in gesture_events(i).into_iter().enumerate() {
            let d = dispatched.clone();
            let jitter = ((i * 7 + k * 13) % 16) as u64; // deterministic pseudo-jitter
            handles.push(std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(jitter));
                sync_manager::route_input(master, &ev, |id| {
                    d.fetch_add(1, Ordering::SeqCst);
                    Some(id.to_string())
                });
            }));
        }
        // Events of one gesture are ~5ms apart; next gesture starts right after.
        std::thread::sleep(Duration::from_millis(5));
    }
    for h in handles {
        let _ = h.join();
    }
    let raced = dispatched.load(Ordering::SeqCst);
    println!("racing:   {GESTURES} gestures -> {raced} commands dispatched");

    // ---- Phase 3: the fix — one replay_gesture call per finished gesture ----
    // Same racing thread pool, but each gesture is a single self-contained
    // call: no shared down/move/up state to corrupt.
    dispatched.store(0, Ordering::SeqCst);
    let mut handles = Vec::new();
    for i in 0..GESTURES {
        let d = dispatched.clone();
        let jitter = ((i * 7) % 16) as u64;
        let x1 = 100 + (i % 50) as i32;
        handles.push(std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(jitter));
            sync_manager::replay_gesture("race-master", x1, 900, x1 + 120, 900, 250, |id| {
                d.fetch_add(1, Ordering::SeqCst);
                Some(id.to_string())
            });
        }));
        std::thread::sleep(Duration::from_millis(5));
    }
    for h in handles {
        let _ = h.join();
    }
    let fixed = dispatched.load(Ordering::SeqCst);
    println!("gesture:  {GESTURES} gestures -> {fixed} commands dispatched (fixed path)");

    sync_manager::remove_group(&g.id);

    let lost = GESTURES as i64 - raced as i64;
    println!(
        "\nRESULT: ordered {ordered}/{GESTURES}; racing per-event {raced}/{GESTURES} ({lost} lost — the old bug); racing replay_gesture {fixed}/{GESTURES}"
    );
    // Give the fake-serial workers a moment to drain their (failing) adb spawns.
    std::thread::sleep(Duration::from_secs(1));
    // PASS iff the fixed path is lossless (the per-event loss is the documented bug).
    std::process::exit(if fixed == GESTURES { 0 } else { 1 });
}
