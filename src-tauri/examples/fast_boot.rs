//! D1 benchmark: cold Android boot vs VZ snapshot restore, measured live.
//!
//! Protocol (throwaway lab instance, never touches user devices):
//!   1. APFS-clone the provisioned base rootfs → lab disk        (timed)
//!   2. Cold boot Android (helper --ctl --state-dir)             (timed to
//!      START_DONE and to adb `sys.boot_completed=1`)
//!   3. pause → save state → freeze disk → kill VM               (timed)
//!   4. restore (fresh process, re-frozen disk)                  (timed to
//!      `restored+resumed` and to adb responsive again)
//!   5. verify: boot_completed, wayvnc port, input tap, screencap
//!
//! Run: cargo run --example fast_boot
//! Keep the lab VM running afterwards: cargo run --example fast_boot -- --keep

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use wandroid_lib::core_api::{
    apfs_vm_clone, container_android, fast_boot, microvm, paths, provisioning,
};

const ID: &str = "fastboot-lab";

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

/// Poll until `getprop sys.boot_completed` == 1 over a fresh adb connection.
fn wait_adb_ready(ep: &str, timeout: Duration) -> Result<Duration, String> {
    let t0 = Instant::now();
    let _ = adb(&["disconnect", ep]);
    while t0.elapsed() < timeout {
        let _ = adb(&["connect", ep]);
        let (ok, out) = adb(&["-s", ep, "shell", "getprop", "sys.boot_completed"]);
        if ok && out.trim() == "1" {
            return Ok(t0.elapsed());
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    Err(format!("adb not ready after {timeout:?}"))
}

fn ms(d: Duration) -> String {
    format!("{:.0} ms", d.as_secs_f64() * 1000.0)
}

fn main() {
    let keep = std::env::args().any(|a| a == "--keep");
    let lab_dir = microvm::microvm_dir().join(ID);
    let snap_dir = lab_dir.join("snapshot");
    let ctl_sock = std::env::temp_dir().join("wvz-fastboot.sock");

    // ---- preconditions -----------------------------------------------------
    let base = provisioning::base_image().unwrap_or_else(|| {
        eprintln!("base Android rootfs is not provisioned — create a Lightweight device first");
        std::process::exit(1);
    });
    if !microvm::android_kernel_available() {
        eprintln!("android kernel missing — run build-kernel-android.sh");
        std::process::exit(1);
    }
    println!("base image: {}", base.display());

    // Clean lab from previous runs.
    let _ = std::fs::remove_dir_all(&lab_dir);
    std::fs::create_dir_all(&lab_dir).unwrap();

    // ---- 1. clone base rootfs (D5 in service of D1) -------------------------
    let disk = lab_dir.join("android-rootfs.img");
    let t = Instant::now();
    let kind = apfs_vm_clone::clone_or_copy(&base, &disk).expect("clone rootfs");
    let t_clone = t.elapsed();
    println!("[1] rootfs clone ({kind:?}): {}", ms(t_clone));

    // ---- 2. cold boot --------------------------------------------------------
    let initrd = container_android::build_android_initrd(&lab_dir).expect("initrd");
    let mut cfg = microvm::VmConfig::android(ID, 2048).expect("config");
    cfg.initrd = initrd;
    cfg.rootfs = Some(disk.clone());
    cfg.cmdline = "console=hvc0".into();

    let console1 = lab_dir.join("console-cold.log");
    let state_dir = lab_dir.join("vzstate");
    let t = Instant::now();
    let mut vm = fast_boot::spawn_cold(&cfg, &ctl_sock, &state_dir, &console1).expect("spawn");
    let t_start_done =
        fast_boot::wait_console_marker(&console1, "=== START_DONE ===", Duration::from_secs(240))
            .expect("cold boot START_DONE");

    // Guest IP from the console markers.
    let console_text = std::fs::read_to_string(&console1).unwrap_or_default();
    let ip = console_text
        .lines()
        .rev()
        .find_map(microvm::parse_marker_ip)
        .expect("guest IP in console");
    let ep = format!("{ip}:5555");
    let t_adb_cold = wait_adb_ready(&ep, Duration::from_secs(60)).expect("adb after cold boot");
    let t_cold_total = t.elapsed();
    println!(
        "[2] cold boot: START_DONE {} · adb ready +{} · TOTAL {}",
        ms(t_start_done),
        ms(t_adb_cold),
        ms(t_cold_total)
    );

    // Let Waydroid settle so the snapshot captures a quiet steady state.
    std::thread::sleep(Duration::from_secs(5));

    // ---- 3. save snapshot ----------------------------------------------------
    let snap = fast_boot::Snapshot::new(&snap_dir);
    let meta = fast_boot::SnapshotMeta {
        vm_id: ID.into(),
        guest_ip: Some(ip.clone()),
        ram_mb: cfg.memory_mb,
        cpu_count: cfg.cpu_count,
        cmdline: cfg.cmdline.clone(),
        kernel: cfg.kernel_image.clone(),
        initrd: cfg.initrd.clone(),
        state_dir: state_dir.clone(),
        signature: String::new(),
        created_at: String::new(),
    };
    let stats = fast_boot::save_snapshot(&ctl_sock, &disk, &snap, &meta).expect("save snapshot");
    println!(
        "[3] snapshot: pause {} ms · save {} ms ({:.1} MB) · disk freeze {} ms",
        stats.pause_ms,
        stats.save_ms,
        stats.state_bytes as f64 / 1e6,
        stats.disk_clone_ms
    );
    vm.kill();
    std::thread::sleep(Duration::from_millis(500));

    // ---- 4. restore -----------------------------------------------------------
    let console2 = lab_dir.join("console-restore.log");
    let t_restore_wall = Instant::now();
    let (mut vm2, restore_ms) =
        fast_boot::restore_snapshot(&snap, &disk, &ctl_sock, &console2, Duration::from_secs(60))
            .expect("restore");
    let t_adb_restore = wait_adb_ready(&ep, Duration::from_secs(60)).expect("adb after restore");
    let t_restore_total = t_restore_wall.elapsed();
    println!(
        "[4] restore: resumed {} ms · adb ready +{} · TOTAL {}",
        restore_ms,
        ms(t_adb_restore),
        ms(t_restore_total)
    );

    // ---- 5. verify the restored Android actually works ------------------------
    let (ok_boot, boot) = adb(&["-s", &ep, "shell", "getprop", "sys.boot_completed"]);
    let (ok_tap, _) = adb(&["-s", &ep, "shell", "input", "tap", "100", "100"]);
    let (ok_cap, cap) = adb(&["-s", &ep, "shell", "screencap -p | head -c 8 | xxd -p"]);
    let vnc_open = std::net::TcpStream::connect_timeout(
        &format!("{ip}:5900").parse().unwrap(),
        Duration::from_secs(3),
    )
    .is_ok();
    println!(
        "[5] verify: boot_completed={} ({boot}) · input tap ok={} · screencap PNG={} · wayvnc:5900 open={}",
        ok_boot,
        ok_tap,
        ok_cap && cap.starts_with("89504e47"), // PNG magic
        vnc_open
    );

    // ---- summary ---------------------------------------------------------------
    println!("\n================ RESULT ================");
    println!("cold boot total      : {}", ms(t_cold_total));
    println!("restore total (adb)  : {}", ms(t_restore_total));
    println!(
        "speedup              : {:.1}x",
        t_cold_total.as_secs_f64() / t_restore_total.as_secs_f64()
    );
    println!(
        "state file           : {:.1} MB (ram {} MB)",
        stats.state_bytes as f64 / 1e6,
        cfg.memory_mb
    );
    println!("========================================");

    if keep {
        println!(
            "--keep: lab VM left running at {ep} (pid {})",
            vm2.child.id()
        );
    } else {
        vm2.kill();
        let _ = adb(&["disconnect", &ep]);
        println!("lab VM stopped (snapshot kept at {})", snap_dir.display());
    }
}

// Path is used in the signature of helpers above; silence unused-import lints
// if the compiler changes its mind about what the example touches.
#[allow(unused)]
fn _t(_: &Path, _: &PathBuf) {}
