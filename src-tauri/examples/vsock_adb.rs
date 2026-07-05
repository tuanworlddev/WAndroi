//! D4 benchmark: adb over VSOCK vs adb over NAT TCP, on the same live VM.
//!
//! Boots a throwaway Android lab VM (new initrd carries the guest-side
//! `socat VSOCK-LISTEN:5555 → adbd` bridge), asks the helper to forward
//! 127.0.0.1:<port> → guest vsock:5555, connects adb over BOTH transports and
//! measures:
//!   - `adb shell echo` round-trip latency (30 reps, median/min)
//!   - `adb push` / `adb pull` throughput (256 MB random payload)
//!
//! Run: cargo run --example vsock_adb

use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

use wandroid_lib::core_api::{
    apfs_vm_clone, container_android, fast_boot, microvm, paths, provisioning, vsock_adb_proxy,
};

const ID: &str = "vsock-lab";

fn adb(args: &[&str]) -> (bool, String) {
    let out = Command::new(paths::adb_bin()).args(args).output();
    match out {
        Ok(o) => (
            o.status.success(),
            format!(
                "{}{}",
                String::from_utf8_lossy(&o.stdout),
                String::from_utf8_lossy(&o.stderr)
            )
            .trim()
            .to_string(),
        ),
        Err(e) => (false, e.to_string()),
    }
}

fn wait_adb_ready(ep: &str, timeout: Duration) -> Result<(), String> {
    let t0 = Instant::now();
    let _ = adb(&["disconnect", ep]);
    while t0.elapsed() < timeout {
        let _ = adb(&["connect", ep]);
        let (ok, out) = adb(&["-s", ep, "shell", "getprop", "sys.boot_completed"]);
        if ok && out.trim() == "1" {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    Err(format!("adb not ready on {ep}"))
}

/// Median + min of `adb -s ep shell echo x` over `n` reps, in milliseconds.
fn latency(ep: &str, n: usize) -> (f64, f64) {
    let mut samples = Vec::with_capacity(n);
    for _ in 0..n {
        let t = Instant::now();
        let (ok, _) = adb(&["-s", ep, "shell", "echo", "x"]);
        if ok {
            samples.push(t.elapsed().as_secs_f64() * 1000.0);
        }
    }
    samples.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let med = samples.get(samples.len() / 2).copied().unwrap_or(f64::NAN);
    let min = samples.first().copied().unwrap_or(f64::NAN);
    (med, min)
}

/// Push/pull `payload` and return (push_mbps, pull_mbps).
fn throughput(ep: &str, payload: &Path, bytes: u64) -> (f64, f64) {
    let remote = "/data/local/tmp/wandroid-bench.bin";
    let t = Instant::now();
    let (ok_push, out) = adb(&["-s", ep, "push", payload.to_str().unwrap(), remote]);
    let push_s = t.elapsed().as_secs_f64();
    if !ok_push {
        eprintln!("push failed on {ep}: {out}");
    }
    let back = payload.with_extension("pull");
    let _ = std::fs::remove_file(&back);
    let t = Instant::now();
    let (ok_pull, out) = adb(&["-s", ep, "pull", remote, back.to_str().unwrap()]);
    let pull_s = t.elapsed().as_secs_f64();
    if !ok_pull {
        eprintln!("pull failed on {ep}: {out}");
    }
    let _ = std::fs::remove_file(&back);
    let _ = adb(&["-s", ep, "shell", "rm", "-f", remote]);
    let mb = bytes as f64 / 1e6;
    (
        if ok_push { mb / push_s } else { f64::NAN },
        if ok_pull { mb / pull_s } else { f64::NAN },
    )
}

fn main() {
    let base = provisioning::base_image().unwrap_or_else(|| {
        eprintln!("base rootfs not provisioned");
        std::process::exit(1);
    });
    let lab = microvm::microvm_dir().join(ID);
    let _ = std::fs::remove_dir_all(&lab);
    std::fs::create_dir_all(&lab).unwrap();
    let ctl_sock = std::env::temp_dir().join("wvz-vsock-lab.sock");

    // Boot the lab VM (fresh initrd → guest runs the vsock bridge).
    let disk = lab.join("android-rootfs.img");
    apfs_vm_clone::clone_or_copy(&base, &disk).expect("clone rootfs");
    let initrd = container_android::build_android_initrd(&lab).expect("initrd");
    let mut cfg = microvm::VmConfig::android(ID, 2048).expect("config");
    cfg.initrd = initrd;
    cfg.rootfs = Some(disk);
    cfg.cmdline = "console=hvc0".into();
    let console = lab.join("console.log");
    let state_dir = lab.join("vzstate");
    println!("booting lab VM (cold, ~45 s)…");
    let mut vm = fast_boot::spawn_cold(&cfg, &ctl_sock, &state_dir, &console).expect("spawn");
    fast_boot::wait_console_marker(&console, "=== START_DONE ===", Duration::from_secs(240))
        .expect("boot");
    let text = std::fs::read_to_string(&console).unwrap_or_default();
    let ip = text
        .lines()
        .rev()
        .find_map(microvm::parse_marker_ip)
        .expect("guest ip");
    let vsock_guest_up = text.contains("VSOCK_ADB_UP");
    println!("guest ip: {ip} · guest vsock bridge: {vsock_guest_up}");
    if !vsock_guest_up {
        eprintln!("guest did not start the vsock bridge (old socat/kernel?) — aborting");
        vm.kill();
        std::process::exit(1);
    }

    // TCP endpoint (production path today).
    let tcp_ep = format!("{ip}:5555");
    wait_adb_ready(&tcp_ep, Duration::from_secs(60)).expect("tcp adb");

    // VSOCK endpoint through the helper forward.
    let port = vsock_adb_proxy::pick_free_port().expect("port");
    let vsock_ep = vsock_adb_proxy::start_forward(&ctl_sock, port, 5555).expect("forward");
    wait_adb_ready(&vsock_ep, Duration::from_secs(30)).expect("vsock adb");
    println!("endpoints: tcp={tcp_ep} vsock={vsock_ep}");

    // 256 MB random payload.
    let payload = lab.join("payload.bin");
    let bytes: u64 = 256 * 1024 * 1024;
    let status = Command::new("/bin/sh")
        .arg("-c")
        .arg(format!(
            "dd if=/dev/urandom of='{}' bs=8m count=32 2>/dev/null",
            payload.display()
        ))
        .status()
        .expect("payload");
    assert!(status.success());

    // ---- measure (tcp first, then vsock; guest idle both times) -------------
    println!("\nmeasuring latency (30 × adb shell echo)…");
    let (tcp_med, tcp_min) = latency(&tcp_ep, 30);
    let (vs_med, vs_min) = latency(&vsock_ep, 30);
    println!("measuring throughput (256 MB push+pull)…");
    let (tcp_push, tcp_pull) = throughput(&tcp_ep, &payload, bytes);
    let (vs_push, vs_pull) = throughput(&vsock_ep, &payload, bytes);

    println!("\n================== RESULT ==================");
    println!(
        "latency  (median/min ms)   TCP {tcp_med:.1}/{tcp_min:.1}   VSOCK {vs_med:.1}/{vs_min:.1}"
    );
    println!("push     (MB/s)            TCP {tcp_push:.0}          VSOCK {vs_push:.0}");
    println!("pull     (MB/s)            TCP {tcp_pull:.0}          VSOCK {vs_pull:.0}");
    println!("============================================");

    let _ = adb(&["disconnect", &tcp_ep]);
    let _ = adb(&["disconnect", &vsock_ep]);
    vm.kill();
    let _ = std::fs::remove_file(&payload);
    println!("lab VM stopped");
}
