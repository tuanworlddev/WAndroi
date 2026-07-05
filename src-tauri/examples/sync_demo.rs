//! Integration smoke for multi-instance sync: exercises the REAL routing path
//! (sync_manager::route_input → adb shell input) against running devices.
//!
//! Run with a master serial + one or more slave serials (from `adb devices`):
//!   cargo run --example sync_demo -- <master-serial> <slave-serial>...
//!
//! It creates an active sync group, taps the center of the master, and mirrors
//! that tap onto every slave. Verify on a slave with:
//!   adb -s <slave> shell getevent -lt        (watch for the injected tap)
//! or watch the slave's screen react. Uses a 0.1-0.4 s per-slave delay.

use std::time::Duration;
use wandroid_lib::core_api::sync_manager::{self, InputEvent};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.len() < 2 {
        eprintln!("usage: sync_demo <master-serial> <slave-serial>...");
        std::process::exit(2);
    }
    let master = args[0].clone();
    let slaves: Vec<String> = args[1..].to_vec();

    // Group keyed by serials; the resolver is identity (id == adb serial).
    let g = sync_manager::create_group(&master, slaves.clone());
    sync_manager::set_active(&g.id, true);
    sync_manager::set_delay(&g.id, 0.1, 0.4);
    let resolve = |id: &str| Some(id.to_string());

    println!(
        "sync group {} active: master {master} → {} slave(s)",
        &g.id[..8],
        slaves.len()
    );
    println!("tapping (540,1000) on the master; mirroring onto slaves…");
    // A down + up at the same point synthesizes an `input tap`.
    sync_manager::route_input(
        &master,
        &InputEvent::TouchDown {
            x: 540.0,
            y: 1000.0,
            pressure: 1.0,
        },
        resolve,
    );
    sync_manager::route_input(&master, &InputEvent::TouchUp { pointer_id: 0 }, resolve);

    // route_input dispatches on background threads (with the per-slave delay);
    // wait long enough for them to fire.
    std::thread::sleep(Duration::from_millis(1200));
    sync_manager::set_active(&g.id, false);
    sync_manager::remove_group(&g.id);
    println!("done — check each slave (getevent / screen) for the mirrored tap.");
}
