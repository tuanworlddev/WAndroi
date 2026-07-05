//! Farm stress test: N Lightweight instances at once, through the REAL
//! product engine paths (container_android + snapshot_manager). Phases:
//!   A. cold boot N (BootPermit gates 2 concurrent) + verify each
//!      (adb boot_completed + input tap + RFB banner over vsock)
//!   B. measure host cost (footprint of every VZ process, swap, pressure)
//!   C. suspend all (snapshot save + stop) — host must return to ~0 VZ RAM
//!   D. restore all N IN PARALLEL (the "open my farm" burst) + verify each
//!   E. soak: poke every instance twice (tap + screencap) over ~60 s
//!   F. teardown + scoreboard; exit 1 if anything failed
//!
//! Run: cargo run --example farm_test [-- N]   (default 10)

use std::io::Read;
use std::net::TcpStream;
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use wandroid_lib::core_api::{
    container_android, microvm, paths, snapshot_manager, vsock_adb_proxy,
};

#[derive(Default, Clone)]
struct Score {
    boot_s: f64,
    restore_ms: f64,
    adb_cold: bool,
    rfb_cold: bool,
    adb_restored: bool,
    poke_ok: u32, // out of 2
    error: Option<String>,
}

fn adb_ok(ep: &str, args: &[&str]) -> bool {
    Command::new(paths::adb_bin())
        .args(["-s", ep])
        .args(args)
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

/// RFB banner through a fresh vsock forward — proves the display path.
fn rfb_via_vsock(vm_id: &str) -> bool {
    let Ok(port) = vsock_adb_proxy::pick_free_port() else {
        return false;
    };
    let ctl = microvm::ctl_sock_path(vm_id);
    let Ok(ep) = vsock_adb_proxy::start_forward(&ctl, port, 5900) else {
        return false;
    };
    let Ok(mut sock) = TcpStream::connect(&ep) else {
        return false;
    };
    sock.set_read_timeout(Some(Duration::from_secs(8))).ok();
    let mut banner = [0u8; 12];
    sock.read_exact(&mut banner).is_ok() && banner.starts_with(b"RFB 003.")
}

fn vz_pids() -> Vec<u32> {
    let out = Command::new("/bin/ps")
        .args(["-axo", "pid=,comm="])
        .output()
        .expect("ps");
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|l| {
            let mut it = l.split_whitespace();
            let pid: u32 = it.next()?.parse().ok()?;
            let comm = it.collect::<Vec<_>>().join(" ");
            comm.contains("com.apple.Virtualization.VirtualMachine")
                .then_some(pid)
        })
        .collect()
}

fn footprint_mb(pid: u32) -> f64 {
    let out = Command::new("/usr/bin/footprint")
        .arg(pid.to_string())
        .output()
        .ok();
    out.and_then(|o| {
        let t = String::from_utf8_lossy(&o.stdout).into_owned();
        let mut it = t.split("Footprint:").nth(1)?.split_whitespace();
        let v: f64 = it.next()?.parse().ok()?;
        // footprint(1) scales its unit per process: "8017 KB" / "1138 MB"
        let unit = it.next().unwrap_or("MB");
        Some(match unit {
            "KB" => v / 1024.0,
            "GB" => v * 1024.0,
            _ => v,
        })
    })
    .unwrap_or(0.0)
}

fn host_snapshot(label: &str) {
    let pids = vz_pids();
    let total: f64 = pids.iter().map(|&p| footprint_mb(p)).sum();
    let swap = Command::new("/usr/sbin/sysctl")
        .args(["-n", "vm.swapusage"])
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_default();
    let free = Command::new("/usr/bin/memory_pressure")
        .arg("-Q")
        .output()
        .map(|o| {
            String::from_utf8_lossy(&o.stdout)
                .lines()
                .find(|l| l.contains("percentage"))
                .unwrap_or("")
                .trim()
                .to_string()
        })
        .unwrap_or_default();
    println!(
        "[host] {label}: {} VZ procs · footprint {:.1} GB · {free} · swap {swap}",
        pids.len(),
        total / 1024.0
    );
}

fn main() {
    let n: usize = std::env::args()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(10);
    let ids: Vec<String> = (0..n).map(|i| format!("farm-lab-{i}")).collect();
    let scores: Arc<Mutex<Vec<Score>>> = Arc::new(Mutex::new(vec![Score::default(); n]));

    // Fresh adb server so a stale one can't poison the run.
    let _ = Command::new(paths::adb_bin()).arg("kill-server").output();
    let _ = Command::new(paths::adb_bin()).arg("start-server").output();

    host_snapshot("before");

    // ---- A. cold boot all (threads; BootPermit inside start() gates 2) -----
    println!("\n=== A. cold boot {n} instances ===");
    let t_a = Instant::now();
    let mut handles = Vec::new();
    let endpoints: Arc<Mutex<Vec<Option<String>>>> = Arc::new(Mutex::new(vec![None; n]));
    for (i, id) in ids.iter().enumerate() {
        let id = id.clone();
        let scores = scores.clone();
        let endpoints = endpoints.clone();
        handles.push(std::thread::spawn(move || {
            let t = Instant::now();
            if let Err(e) = container_android::clone_base_rootfs(&id) {
                scores.lock().unwrap()[i].error = Some(format!("clone: {e}"));
                return;
            }
            match container_android::start(&id, 1536) {
                Ok(vm) => {
                    let mut s = scores.lock().unwrap();
                    s[i].boot_s = t.elapsed().as_secs_f64();
                    s[i].adb_cold = vm.android_ready;
                    drop(s);
                    *endpoints.lock().unwrap().get_mut(i).unwrap() = vm.adb_endpoint;
                }
                Err(e) => {
                    scores.lock().unwrap()[i].error = Some(format!("boot: {e}"));
                }
            }
        }));
    }
    for h in handles {
        let _ = h.join();
    }
    println!("cold-boot wall time: {:.1}s", t_a.elapsed().as_secs_f64());

    // RFB check per instance (display path).
    for (i, id) in ids.iter().enumerate() {
        let ok = rfb_via_vsock(id);
        scores.lock().unwrap()[i].rfb_cold = ok;
    }
    host_snapshot("all running (cold)");

    // ---- C. suspend all ------------------------------------------------------
    println!("\n=== C. suspend all (save snapshot + stop) ===");
    let t_c = Instant::now();
    for (i, id) in ids.iter().enumerate() {
        if scores.lock().unwrap()[i].error.is_some() {
            continue;
        }
        if let Err(e) = snapshot_manager::save(id, false) {
            let mut s = scores.lock().unwrap();
            s[i].error = Some(format!("save: {e}"));
        }
        container_android::stop(id);
    }
    println!("suspend wall time: {:.1}s", t_c.elapsed().as_secs_f64());
    std::thread::sleep(Duration::from_secs(3));
    host_snapshot("all suspended");

    // ---- D. restore all IN PARALLEL -----------------------------------------
    println!("\n=== D. restore all {n} in parallel ===");
    let t_d = Instant::now();
    let mut handles = Vec::new();
    for (i, id) in ids.iter().enumerate() {
        if scores.lock().unwrap()[i].error.is_some() {
            continue;
        }
        let id = id.clone();
        let scores = scores.clone();
        let endpoints = endpoints.clone();
        handles.push(std::thread::spawn(move || {
            let t = Instant::now();
            match container_android::start_from_snapshot(&id, 1536) {
                Ok(vm) => {
                    let mut s = scores.lock().unwrap();
                    s[i].restore_ms = t.elapsed().as_secs_f64() * 1000.0;
                    s[i].adb_restored = vm.android_ready;
                    drop(s);
                    *endpoints.lock().unwrap().get_mut(i).unwrap() = vm.adb_endpoint;
                }
                Err(e) => {
                    scores.lock().unwrap()[i].error = Some(format!("restore: {e}"));
                }
            }
        }));
    }
    for h in handles {
        let _ = h.join();
    }
    println!("restore-all wall time: {:.1}s", t_d.elapsed().as_secs_f64());
    host_snapshot("all running (restored)");

    // ---- E. soak: poke everything twice over ~60 s ---------------------------
    println!("\n=== E. soak (2 rounds of tap+screencap per instance) ===");
    for round in 0..2 {
        for (i, _id) in ids.iter().enumerate() {
            let ep = endpoints.lock().unwrap()[i].clone();
            let Some(ep) = ep else { continue };
            let tap = adb_ok(&ep, &["shell", "input", "tap", "200", "300"]);
            let cap = adb_ok(&ep, &["shell", "screencap", "-p", "/dev/null"]);
            if tap && cap {
                scores.lock().unwrap()[i].poke_ok += 1;
            }
        }
        if round == 0 {
            std::thread::sleep(Duration::from_secs(30));
        }
    }
    host_snapshot("after soak");

    // ---- F. teardown + scoreboard --------------------------------------------
    println!("\n=== F. teardown ===");
    for id in &ids {
        container_android::stop(id);
        let _ = std::fs::remove_dir_all(microvm::microvm_dir().join(id));
    }
    std::thread::sleep(Duration::from_secs(2));
    host_snapshot("after teardown");

    println!("\n==================== SCOREBOARD ====================");
    println!(
        "{:<12} {:>8} {:>10} {:>5} {:>5} {:>5} {:>6}  err",
        "instance", "boot_s", "restore_ms", "adbC", "rfb", "adbR", "poke"
    );
    let mut failures = 0;
    for (i, id) in ids.iter().enumerate() {
        let s = scores.lock().unwrap()[i].clone();
        let ok = s.error.is_none() && s.adb_cold && s.rfb_cold && s.adb_restored && s.poke_ok == 2;
        if !ok {
            failures += 1;
        }
        println!(
            "{:<12} {:>8.1} {:>10.0} {:>5} {:>5} {:>5} {:>5}/2  {}",
            id,
            s.boot_s,
            s.restore_ms,
            s.adb_cold,
            s.rfb_cold,
            s.adb_restored,
            s.poke_ok,
            s.error.as_deref().unwrap_or("-")
        );
    }
    println!("====================================================");
    println!("failures: {failures}/{n}");
    std::process::exit(if failures == 0 { 0 } else { 1 });
}
