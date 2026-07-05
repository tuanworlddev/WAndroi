//! D3 benchmark: host RAM cost of N idle Android instances, before/after
//! VZ balloon deflation (+ zram swap inside the guest, when the kernel has it).
//!
//! Measures what actually matters on a 24 GB host: the RESIDENT set the macOS
//! side pays per instance (helper + com.apple.Virtualization XPC child), not
//! the guest's own accounting. Protocol:
//!   1. boot N lab instances (staggered), wait Android-ready, idle
//!   2. measure per-instance host RSS                     → baseline
//!   3. `balloon <target>` on each (deflate), settle      → measure again
//!   4. poke Android (launch Settings via adb) to prove it still works
//!
//! Run: cargo run --example balloon_bench [-- N target_mb]   (default 3 1024)

use std::path::PathBuf;
use std::process::Command;
use std::time::{Duration, Instant};

use wandroid_lib::core_api::{
    apfs_vm_clone, container_android, fast_boot, microvm, paths, provisioning,
};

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

/// RSS (MB) of a pid, from `ps -o rss=`.
fn rss_mb(pid: u32) -> f64 {
    let out = Command::new("/bin/ps")
        .args(["-o", "rss=", "-p", &pid.to_string()])
        .output()
        .ok();
    out.and_then(|o| {
        String::from_utf8_lossy(&o.stdout)
            .trim()
            .parse::<f64>()
            .ok()
    })
    .map(|kb| kb / 1024.0)
    .unwrap_or(0.0)
}

/// All live `com.apple.Virtualization.VirtualMachine` XPC pids. Guest memory
/// lives in these (launchd children, NOT children of the helper), so each lab's
/// XPC pid is attributed by pid set-difference around its boot.
fn vz_xpc_pids() -> Vec<u32> {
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

struct Lab {
    id: String,
    vm: fast_boot::HelperVm,
    ctl: PathBuf,
    ep: String,
    /// XPC process(es) that appeared when this lab booted.
    xpc: Vec<u32>,
}

fn instance_rss(l: &Lab) -> f64 {
    rss_mb(l.vm.child.id()) + l.xpc.iter().map(|&p| rss_mb(p)).sum::<f64>()
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let n: usize = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(3);
    let target_mb: u64 = args.get(3).and_then(|s| s.parse().ok()).unwrap_or(1024);

    let base = provisioning::base_image().unwrap_or_else(|| {
        eprintln!("base rootfs not provisioned");
        std::process::exit(1);
    });

    // ---- boot N labs ---------------------------------------------------------
    let mut labs: Vec<Lab> = Vec::new();
    for i in 0..n {
        let id = format!("balloon-lab-{i}");
        let lab_dir = microvm::microvm_dir().join(&id);
        let _ = std::fs::remove_dir_all(&lab_dir);
        std::fs::create_dir_all(&lab_dir).unwrap();
        let disk = lab_dir.join("android-rootfs.img");
        apfs_vm_clone::clone_or_copy(&base, &disk).expect("clone");
        let initrd = container_android::build_android_initrd(&lab_dir).expect("initrd");
        let mut cfg = microvm::VmConfig::android(&id, 2048).expect("cfg");
        cfg.initrd = initrd;
        cfg.rootfs = Some(disk);
        cfg.cmdline = "console=hvc0".into();
        let ctl = std::env::temp_dir().join(format!("wvz-bal-{i}.sock"));
        let console = lab_dir.join("console.log");
        println!("[{id}] booting…");
        let xpc_before = vz_xpc_pids();
        let vm =
            fast_boot::spawn_cold(&cfg, &ctl, &lab_dir.join("vzstate"), &console).expect("spawn");
        // Stagger boots so the host isn't slammed by N simultaneous first-boots,
        // and attribute the newly appeared XPC process to this lab.
        std::thread::sleep(Duration::from_secs(8));
        let xpc: Vec<u32> = vz_xpc_pids()
            .into_iter()
            .filter(|p| !xpc_before.contains(p))
            .collect();
        println!("[{id}] xpc pids: {xpc:?}");
        labs.push(Lab {
            id: id.clone(),
            vm,
            ctl,
            ep: String::new(),
            xpc,
        });
    }
    for l in labs.iter_mut() {
        let console = microvm::microvm_dir().join(&l.id).join("console.log");
        fast_boot::wait_console_marker(&console, "=== START_DONE ===", Duration::from_secs(300))
            .unwrap_or_else(|e| panic!("{} boot: {e}", l.id));
        let text = std::fs::read_to_string(&console).unwrap_or_default();
        let ip = text
            .lines()
            .rev()
            .find_map(microvm::parse_marker_ip)
            .expect("ip");
        l.ep = format!("{ip}:5555");
        let zram = text.contains("ZRAM_ON");
        println!("[{}] ready at {} (zram={})", l.id, l.ep, zram);
        let _ = adb(&["connect", &l.ep]);
    }

    // ---- baseline ---------------------------------------------------------------
    println!("\nidling 45 s for steady state…");
    std::thread::sleep(Duration::from_secs(45));
    println!("\n== BASELINE (no balloon) ==");
    let mut base_total = 0.0;
    for l in &labs {
        let r = instance_rss(l);
        base_total += r;
        println!("  {}: {:.0} MB host RSS", l.id, r);
    }
    println!(
        "  TOTAL {:.0} MB · {:.0} MB/instance",
        base_total,
        base_total / n as f64
    );

    // ---- deflate ------------------------------------------------------------------
    println!("\n== BALLOON → target {} MB/guest ==", target_mb);
    for l in &labs {
        match fast_boot::ctl(&l.ctl, &format!("balloon {target_mb}")) {
            Ok(_) => println!("  {}: balloon set", l.id),
            Err(e) => println!("  {}: balloon FAILED: {e}", l.id),
        }
    }
    println!("settling 60 s (guest reclaims + host repossesses pages)…");
    std::thread::sleep(Duration::from_secs(60));
    let mut defl_total = 0.0;
    for l in &labs {
        let r = instance_rss(l);
        defl_total += r;
        println!("  {}: {:.0} MB host RSS", l.id, r);
    }
    println!(
        "  TOTAL {:.0} MB · {:.0} MB/instance (was {:.0})",
        defl_total,
        defl_total / n as f64,
        base_total / n as f64
    );

    // ---- prove Android still works under deflation ---------------------------------
    println!("\n== responsiveness after deflate ==");
    for l in &labs {
        let t = Instant::now();
        let (ok, _) = adb(&[
            "-s",
            &l.ep,
            "shell",
            "am",
            "start",
            "-W",
            "-a",
            "android.settings.SETTINGS",
        ]);
        println!(
            "  {}: launch Settings ok={} in {:.0} ms",
            l.id,
            ok,
            t.elapsed().as_secs_f64() * 1000.0
        );
    }

    println!("\n================== RESULT ==================");
    println!("instances                : {n}");
    println!("baseline   MB/instance   : {:.0}", base_total / n as f64);
    println!("ballooned  MB/instance   : {:.0}", defl_total / n as f64);
    println!(
        "saved                    : {:.0} MB/instance ({:.0}%)",
        (base_total - defl_total) / n as f64,
        (1.0 - defl_total / base_total) * 100.0
    );
    println!("============================================");

    for l in labs.iter_mut() {
        let _ = adb(&["disconnect", &l.ep]);
        l.vm.kill();
        let _ = std::fs::remove_dir_all(microvm::microvm_dir().join(&l.id));
    }
    println!("labs stopped + cleaned");
}
