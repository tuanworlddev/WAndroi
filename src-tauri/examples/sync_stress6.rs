//! Live 6-machine sync stress test — reproduces the "some machines stop
//! syncing during rapid control" report.
//!
//! Phases:
//!   A. boot 6 microVMs (1 master + 5 slaves), activate one sync group
//!   B. per-slave baseline: wall cost of one `input swipe … 300` / `input tap`
//!   C. joystick burst: 15 drag gestures (~300 ms hold, 300 ms gap) routed
//!      through the REAL sync path (sync_manager::route_input) while a host
//!      `ps` sampler tracks each slave's adb replay processes
//!   D. drain: how long after the master's last gesture each slave keeps
//!      replaying (per-slave backlog lag)
//!   E. delivery check: Settings on every slave → routed HOME → launcher?
//!   F. teardown + scoreboard
//!
//! Run: cargo run --example sync_stress6   (needs the provisioned base)

use std::collections::HashMap;
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use wandroid_lib::core_api::sync_manager::{self, InputEvent};
use wandroid_lib::core_api::{container_android, microvm, paths, provisioning};

/// serial -> (last_seen, max_concurrent, samples)
type Activity = Arc<Mutex<HashMap<String, (Instant, usize, usize)>>>;

const N: usize = 6;
const GESTURES: usize = 15;
const HOLD_MS: u64 = 300;
const GAP_MS: u64 = 300;

/// Minimal logger so sync_manager's `log::warn!` (queue full, adb replay
/// failed) reaches stdout instead of vanishing.
struct StdoutLog;
impl log::Log for StdoutLog {
    fn enabled(&self, m: &log::Metadata) -> bool {
        m.level() <= log::Level::Warn
    }
    fn log(&self, r: &log::Record) {
        if self.enabled(r.metadata()) {
            println!("[{}] {}", r.target(), r.args());
        }
    }
    fn flush(&self) {}
}
static LOGGER: StdoutLog = StdoutLog;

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

/// Host-side view of in-flight sync replays: adb processes matching
/// `adb -s <serial> shell input …`, counted per serial.
fn replay_procs() -> HashMap<String, usize> {
    let out = Command::new("/bin/ps")
        .args(["-axo", "command="])
        .output()
        .expect("ps");
    let mut per = HashMap::new();
    for line in String::from_utf8_lossy(&out.stdout).lines() {
        if !line.contains("adb") || !line.contains(" shell input ") {
            continue;
        }
        if let Some(serial) = line.split_whitespace().skip_while(|w| *w != "-s").nth(1) {
            *per.entry(serial.to_string()).or_insert(0) += 1;
        }
    }
    per
}

#[derive(Default, Clone)]
struct SlaveScore {
    swipe_baseline_ms: f64,
    tap_baseline_ms: f64,
    drain_lag_ms: f64,
    max_concurrent: usize,
    samples_seen: usize,
    home_delivered: bool,
}

fn main() {
    let _ = log::set_logger(&LOGGER);
    log::set_max_level(log::LevelFilter::Warn);

    if !provisioning::base_provisioned() {
        eprintln!("base not provisioned — run `cargo run --example provision` first");
        std::process::exit(1);
    }
    let ids: Vec<String> = (0..N).map(|i| format!("sync-stress-{i}")).collect();

    let _ = Command::new(paths::adb_bin()).arg("kill-server").output();
    let _ = Command::new(paths::adb_bin()).arg("start-server").output();

    // ---- A. boot all -------------------------------------------------------
    println!("=== A. boot {N} instances ===");
    let t0 = Instant::now();
    let endpoints: Arc<Mutex<Vec<Option<String>>>> = Arc::new(Mutex::new(vec![None; N]));
    let mut handles = Vec::new();
    for (i, id) in ids.iter().enumerate() {
        let id = id.clone();
        let endpoints = endpoints.clone();
        handles.push(std::thread::spawn(move || {
            if let Err(e) = container_android::clone_base_rootfs(&id) {
                eprintln!("{id}: clone failed: {e}");
                return;
            }
            match container_android::start(&id, 1536) {
                Ok(vm) if vm.android_ready => {
                    println!("{id}: ready {}", vm.adb_endpoint.as_deref().unwrap_or("?"));
                    *endpoints.lock().unwrap().get_mut(i).unwrap() = vm.adb_endpoint;
                }
                Ok(_) => eprintln!("{id}: booted but android not ready"),
                Err(e) => eprintln!("{id}: boot failed: {e}"),
            }
        }));
    }
    for h in handles {
        let _ = h.join();
    }
    let eps: Vec<Option<String>> = endpoints.lock().unwrap().clone();
    let ready: Vec<(usize, String)> = eps
        .iter()
        .enumerate()
        .filter_map(|(i, e)| e.clone().map(|e| (i, e)))
        .collect();
    println!(
        "boot wall time: {:.1}s — {}/{N} ready",
        t0.elapsed().as_secs_f64(),
        ready.len()
    );
    if ready.len() < 3 {
        eprintln!("not enough machines to test; aborting");
        cleanup(&ids);
        std::process::exit(1);
    }
    let master = ready[0].1.clone();
    let slaves: Vec<String> = ready[1..].iter().map(|(_, e)| e.clone()).collect();
    let mut scores: HashMap<String, SlaveScore> = slaves
        .iter()
        .map(|s| (s.clone(), SlaveScore::default()))
        .collect();

    // ---- B. per-slave baseline --------------------------------------------
    println!("\n=== B. baseline adb input cost per slave ===");
    for s in &slaves {
        let t = Instant::now();
        adb(
            s,
            &["shell", "input", "swipe", "200", "800", "600", "800", "300"],
        );
        let swipe_ms = t.elapsed().as_secs_f64() * 1000.0;
        let t = Instant::now();
        adb(s, &["shell", "input", "tap", "540", "1200"]);
        let tap_ms = t.elapsed().as_secs_f64() * 1000.0;
        println!("{s}: swipe(300ms)={swipe_ms:.0}ms tap={tap_ms:.0}ms");
        let sc = scores.get_mut(s).unwrap();
        sc.swipe_baseline_ms = swipe_ms;
        sc.tap_baseline_ms = tap_ms;
    }

    // ---- C. sync group + joystick burst -------------------------------------
    println!(
        "\n=== C. joystick burst: {GESTURES} gestures ({HOLD_MS}ms hold / {GAP_MS}ms gap) ==="
    );
    let g = sync_manager::create_group(&master, slaves.clone());
    sync_manager::set_active(&g.id, true);
    let resolve = |id: &str| Some(id.to_string());

    // Put every slave in Settings first so the final HOME check is observable.
    for s in &slaves {
        adb(
            s,
            &[
                "shell",
                "am",
                "start",
                "-n",
                "com.android.settings/.Settings",
            ],
        );
    }
    std::thread::sleep(Duration::from_secs(3));

    // Sampler: poll host ps every 100ms, track per-serial replay activity.
    let stop = Arc::new(AtomicBool::new(false));
    let activity: Activity = Arc::new(Mutex::new(HashMap::new()));
    let sampler = {
        let stop = stop.clone();
        let activity = activity.clone();
        std::thread::spawn(move || {
            while !stop.load(Ordering::Relaxed) {
                let now = Instant::now();
                for (serial, count) in replay_procs() {
                    let mut a = activity.lock().unwrap();
                    let e = a.entry(serial).or_insert((now, 0, 0));
                    e.0 = now;
                    e.1 = e.1.max(count);
                    e.2 += 1;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
        })
    };

    let t_burst = Instant::now();
    for n in 0..GESTURES {
        // Joystick nudge: down → 5 moves left→right → up (real elapsed time
        // feeds build_command's swipe-duration synthesis).
        sync_manager::route_input(
            &master,
            &InputEvent::TouchDown {
                x: 300.0,
                y: 900.0,
                pressure: 1.0,
            },
            resolve,
        );
        for step in 1..=5 {
            std::thread::sleep(Duration::from_millis(HOLD_MS / 5));
            sync_manager::route_input(
                &master,
                &InputEvent::TouchMove {
                    x: 300.0 + 40.0 * step as f64,
                    y: 900.0,
                    pressure: 1.0,
                },
                resolve,
            );
        }
        sync_manager::route_input(&master, &InputEvent::TouchUp { pointer_id: 0 }, resolve);
        println!(
            "gesture {}/{GESTURES} sent at t={:.1}s",
            n + 1,
            t_burst.elapsed().as_secs_f64()
        );
        std::thread::sleep(Duration::from_millis(GAP_MS));
    }
    let burst_end = Instant::now();
    println!("burst done in {:.1}s", t_burst.elapsed().as_secs_f64());

    // ---- D. drain ------------------------------------------------------------
    println!("\n=== D. waiting for slave queues to drain ===");
    let deadline = Instant::now() + Duration::from_secs(90);
    loop {
        std::thread::sleep(Duration::from_millis(300));
        let quiet = {
            let a = activity.lock().unwrap();
            a.values()
                .all(|(last, _, _)| last.elapsed() > Duration::from_secs(2))
        };
        if quiet || Instant::now() > deadline {
            break;
        }
    }
    stop.store(true, Ordering::Relaxed);
    let _ = sampler.join();
    for (serial, (last, maxc, samples)) in activity.lock().unwrap().iter() {
        if let Some(sc) = scores.get_mut(serial) {
            // last activity relative to the end of the master's burst.
            let lag = last.saturating_duration_since(burst_end).as_secs_f64() * 1000.0;
            sc.drain_lag_ms = lag;
            sc.max_concurrent = *maxc;
            sc.samples_seen = *samples;
        }
    }

    // ---- E. delivery check ----------------------------------------------------
    println!("\n=== E. delivery check: routed HOME on all slaves ===");
    let before: HashMap<String, String> = slaves
        .iter()
        .map(|s| (s.clone(), top_activity(s)))
        .collect();
    sync_manager::route_input(
        &master,
        &InputEvent::KeyEvent {
            keycode: 3,
            down: true,
        },
        resolve,
    );
    std::thread::sleep(Duration::from_secs(4));
    for s in &slaves {
        let after = top_activity(s);
        let delivered = after.to_lowercase().contains("launcher")
            || (after != before[s] && !after.to_lowercase().contains("settings"));
        scores.get_mut(s).unwrap().home_delivered = delivered;
        println!(
            "{s}: {}",
            if delivered {
                "HOME delivered"
            } else {
                "HOME MISSING"
            }
        );
    }

    // ---- F. teardown + scoreboard ---------------------------------------------
    sync_manager::remove_group(&g.id);
    cleanup(&ids);

    println!("\n============================= SCOREBOARD =============================");
    println!(
        "{:<22} {:>10} {:>8} {:>10} {:>6} {:>8} {:>6}",
        "slave", "swipe_ms", "tap_ms", "drain_lag", "maxcc", "samples", "HOME"
    );
    let mut fail = 0;
    for s in &slaves {
        let sc = &scores[s];
        // A slave is "out of sync" if its backlog outlived the burst by >2s or
        // the final HOME never arrived.
        let ok = sc.home_delivered && sc.drain_lag_ms < 2000.0;
        if !ok {
            fail += 1;
        }
        println!(
            "{:<22} {:>10.0} {:>8.0} {:>8.0}ms {:>6} {:>8} {:>6}",
            s,
            sc.swipe_baseline_ms,
            sc.tap_baseline_ms,
            sc.drain_lag_ms,
            sc.max_concurrent,
            sc.samples_seen,
            if sc.home_delivered { "ok" } else { "MISS" }
        );
    }
    println!("======================================================================");
    println!("out-of-sync slaves: {fail}/{}", slaves.len());
    std::process::exit(if fail == 0 { 0 } else { 1 });
}

fn cleanup(ids: &[String]) {
    for id in ids {
        container_android::stop(id);
        let _ = std::fs::remove_dir_all(microvm::microvm_dir().join(id));
    }
}
