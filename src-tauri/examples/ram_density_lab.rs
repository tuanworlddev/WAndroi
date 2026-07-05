//! RAM-density research lab (docs/research/ram-density-50-plan.md).
//!
//! Two experiments toward "50 Android VMs on a 24 GB host":
//!
//!   floor <mb> [--trim]
//!     E1+E2: boot ONE instance at an arbitrary allocation (bypasses the
//!     product's 1024 MB clamp), verify Android works, then measure the
//!     snapshot-cycle-compaction hypothesis: footprint while running vs
//!     state-file size vs footprint right after restore (+ idle creep at
//!     +10/+60/+180 s, + re-inflation after a poke, + a second cycle).
//!     --trim runs guest-side reclaim (kill-all cached apps, drop_caches
//!     via adb root when available) right before the first save.
//!
//!   ladder <N> <mb> [--batch B] [--trim] [--soak SECS]
//!     E4: prepare N instances in RAM-bounded batches (boot → verify →
//!     [trim] → save → kill), then restore ALL of them in waves of 10 with
//!     a safety governor (free % / swap ceiling) between steps, soak, poke
//!     samples, then teardown. Reports footprint + system pressure per rung.
//!
//! Lab instances are named rdl-* and live in the product microvm dir; they
//! never touch user instances (android-*). Run:
//!   cargo run --example ram_density_lab -- floor 1024 --trim
//!   cargo run --example ram_density_lab -- ladder 50 768 --trim

use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use wandroid_lib::core_api::{
    apfs_vm_clone, container_android, fast_boot, microvm, paths, vsock_adb_proxy,
};

// ---------------------------------------------------------------- utilities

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

/// phys_footprint (MB) — the metric that actually drives macOS memory pressure.
fn footprint_mb(pid: u32) -> f64 {
    let out = Command::new("/usr/bin/footprint")
        .arg(pid.to_string())
        .output()
        .ok();
    out.and_then(|o| {
        let t = String::from_utf8_lossy(&o.stdout).into_owned();
        let mut it = t.split("Footprint:").nth(1)?.split_whitespace();
        let v: f64 = it.next()?.parse().ok()?;
        // the tool scales its unit per process: "8017 KB" / "1138 MB" / "1.2 GB"
        let unit = it.next().unwrap_or("MB");
        Some(match unit {
            "KB" => v / 1024.0,
            "GB" => v * 1024.0,
            _ => v,
        })
    })
    .unwrap_or(0.0)
}

#[derive(Debug, Clone, Default)]
struct SysStats {
    free_pct: i64,
    swap_used_mb: f64,
    compressor_mb: f64,
}

fn sys_stats() -> SysStats {
    let free_pct = Command::new("/usr/bin/memory_pressure")
        .arg("-Q")
        .output()
        .ok()
        .and_then(|o| {
            String::from_utf8_lossy(&o.stdout)
                .lines()
                .find(|l| l.contains("percentage"))
                .and_then(|l| l.split(':').nth(1))
                .and_then(|v| v.trim().trim_end_matches('%').parse::<i64>().ok())
        })
        .unwrap_or(-1);
    let swap_used_mb = Command::new("/usr/sbin/sysctl")
        .args(["-n", "vm.swapusage"])
        .output()
        .ok()
        .and_then(|o| {
            let t = String::from_utf8_lossy(&o.stdout).into_owned();
            // "total = 0.00M  used = 0.00M  free = 0.00M"
            t.split("used =")
                .nth(1)?
                .split_whitespace()
                .next()
                .map(|v| {
                    let v = v.trim();
                    let (num, unit) = v.split_at(v.len() - 1);
                    let n: f64 = num.parse().unwrap_or(0.0);
                    match unit {
                        "G" => n * 1024.0,
                        "K" => n / 1024.0,
                        _ => n,
                    }
                })
        })
        .unwrap_or(0.0);
    let compressor_mb = Command::new("/usr/bin/vm_stat")
        .output()
        .ok()
        .and_then(|o| {
            let t = String::from_utf8_lossy(&o.stdout).into_owned();
            t.lines()
                .find(|l| l.contains("occupied by compressor"))
                .and_then(|l| l.split(':').nth(1))
                .and_then(|v| v.trim().trim_end_matches('.').parse::<f64>().ok())
        })
        .map(|pages| pages * 16384.0 / 1e6)
        .unwrap_or(0.0);
    SysStats {
        free_pct,
        swap_used_mb,
        compressor_mb,
    }
}

fn read_lossy(path: &Path) -> String {
    let mut buf = Vec::new();
    if let Ok(mut f) = std::fs::File::open(path) {
        let _ = f.read_to_end(&mut buf);
    }
    String::from_utf8_lossy(&buf).into_owned()
}

#[repr(C)]
struct Rlimit {
    rlim_cur: u64,
    rlim_max: u64,
}
extern "C" {
    fn getrlimit(resource: i32, rlp: *mut Rlimit) -> i32;
    fn setrlimit(resource: i32, rlp: *const Rlimit) -> i32;
}
const RLIMIT_NOFILE: i32 = 8; // macOS

/// 50 VMs × (console pipes + ctl + vsock forwards) blows the default 256-fd cap.
fn raise_fd_limit() {
    unsafe {
        let mut lim = Rlimit {
            rlim_cur: 0,
            rlim_max: 0,
        };
        if getrlimit(RLIMIT_NOFILE, &mut lim) == 0 {
            lim.rlim_cur = lim.rlim_max.min(8192);
            let _ = setrlimit(RLIMIT_NOFILE, &lim);
        }
    }
}

// ---------------------------------------------------------------- lab VM

struct LabVm {
    id: String,
    dir: PathBuf,
    ctl: PathBuf,
    console: PathBuf,
    cfg: microvm::VmConfig,
    child: Option<Child>,
    xpc: Vec<u32>,
    endpoint: Option<String>,
}

impl LabVm {
    fn live_disk(&self) -> PathBuf {
        self.dir.join("android-rootfs.img")
    }
    fn snap(&self) -> fast_boot::Snapshot {
        fast_boot::Snapshot::new(self.dir.join("labsnap"))
    }
    /// helper + XPC footprint for THIS lab.
    fn footprint(&self) -> f64 {
        let mut total = 0.0;
        if let Some(c) = &self.child {
            total += footprint_mb(c.id());
        }
        total + self.xpc.iter().map(|&p| footprint_mb(p)).sum::<f64>()
    }
    fn kill(&mut self) {
        if let Some(mut c) = self.child.take() {
            let _ = c.kill();
            let _ = c.wait();
        }
        self.xpc.clear();
        self.endpoint = None;
    }
    fn teardown(mut self) {
        if let Some(ep) = self.endpoint.clone() {
            let _ = adb(&["disconnect", &ep]);
        }
        self.kill();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// Spawn the helper (cold or restore) with the flags the PRODUCT uses
/// (--ctl/--state-dir/--disk-sync none), at any RAM size.
fn spawn_helper(
    cfg: &microvm::VmConfig,
    ctl: &Path,
    state_dir: &Path,
    console: &Path,
    restore_state: Option<&Path>,
) -> std::io::Result<Child> {
    let helper = microvm::vz_helper_path().expect("no VZ helper built");
    let log = std::fs::File::create(console)?;
    let log_err = log.try_clone()?;
    let mut cmd = Command::new(helper);
    cmd.arg(&cfg.kernel_image)
        .arg(&cfg.initrd)
        .arg(cfg.memory_mb.to_string())
        .arg(cfg.cpu_count.to_string())
        .arg(&cfg.cmdline);
    if let Some(disk) = &cfg.rootfs {
        cmd.arg(disk);
    }
    cmd.arg("--ctl")
        .arg(ctl)
        .arg("--state-dir")
        .arg(state_dir)
        .arg("--disk-sync")
        .arg("none");
    if let Some(state) = restore_state {
        cmd.arg("--restore").arg(state);
    }
    cmd.stdout(Stdio::from(log))
        .stderr(Stdio::from(log_err))
        .stdin(Stdio::null())
        .spawn()
}

/// Attach adb: vsock first (TCC-immune, product default), TCP fallback.
fn attach_adb(lab: &LabVm, guest_ip: &str, timeout: Duration) -> Option<String> {
    if let Ok(port) = vsock_adb_proxy::pick_free_port() {
        if let Ok(ep) = vsock_adb_proxy::start_forward(&lab.ctl, port, 5555) {
            if wait_boot_completed(&ep, timeout) {
                return Some(ep);
            }
        }
    }
    let ep = format!("{guest_ip}:5555");
    wait_boot_completed(&ep, timeout).then_some(ep)
}

fn wait_boot_completed(ep: &str, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    let mut tries = 0u32;
    while Instant::now() < deadline {
        if tries.is_multiple_of(4) {
            let _ = adb(&["connect", ep]);
        }
        let (ok, out) = adb(&["-s", ep, "shell", "getprop", "sys.boot_completed"]);
        if ok && out.contains('1') {
            return true;
        }
        tries += 1;
        std::thread::sleep(Duration::from_millis(1500));
    }
    false
}

/// Cold-boot a lab instance at `mb` MB. Returns a running, adb-attached lab.
fn boot_lab(id: &str, mb: u64) -> Result<LabVm, String> {
    boot_lab_with(id, mb, "")
}

fn boot_lab_with(id: &str, mb: u64, cmdline_extra: &str) -> Result<LabVm, String> {
    let dir = microvm::microvm_dir().join(id);
    let _ = std::fs::remove_dir_all(&dir);
    container_android::clone_base_rootfs(id).map_err(|e| format!("clone: {e}"))?;
    let initrd =
        container_android::build_android_initrd(&dir).map_err(|e| format!("initrd: {e}"))?;
    let mut cfg = microvm::VmConfig::android(id, mb).map_err(|e| format!("cfg: {e}"))?;
    cfg.initrd = initrd;
    cfg.rootfs = Some(dir.join("android-rootfs.img"));
    cfg.cmdline = if cmdline_extra.is_empty() {
        "console=hvc0".into()
    } else {
        format!("console=hvc0 {cmdline_extra}")
    };

    let ctl = microvm::ctl_sock_path(id);
    let _ = std::fs::remove_file(&ctl);
    let console = dir.join("console.log");
    let xpc_before = vz_xpc_pids();
    let child = spawn_helper(&cfg, &ctl, &dir.join("vzstate"), &console, None)
        .map_err(|e| format!("spawn: {e}"))?;

    let mut lab = LabVm {
        id: id.into(),
        dir: dir.clone(),
        ctl,
        console: console.clone(),
        cfg,
        child: Some(child),
        xpc: Vec::new(),
        endpoint: None,
    };
    // Attribute the XPC process that appears for this VM (guest RAM lives there).
    for _ in 0..40 {
        std::thread::sleep(Duration::from_millis(500));
        let new: Vec<u32> = vz_xpc_pids()
            .into_iter()
            .filter(|p| !xpc_before.contains(p))
            .collect();
        if !new.is_empty() {
            lab.xpc = new;
            break;
        }
    }
    // 540 s: first boots under N-way contention run well past the solo 45 s.
    fast_boot::wait_console_marker(&console, "=== START_DONE ===", Duration::from_secs(540))
        .map_err(|e| {
            lab.kill();
            format!("boot: {e}")
        })?;
    let text = read_lossy(&console);
    let ip = text
        .lines()
        .rev()
        .find_map(microvm::parse_marker_ip)
        .ok_or("no GUEST_IP in console")?;
    lab.endpoint = attach_adb(&lab, &ip, Duration::from_secs(90));
    if lab.endpoint.is_none() {
        lab.kill();
        return Err("adb did not attach".into());
    }
    Ok(lab)
}

/// Guest-side reclaim before a save. Reports what worked.
fn trim_guest(ep: &str) -> String {
    let mut steps = Vec::new();
    // Kill cached app processes (works as shell).
    let (ok, _) = adb(&["-s", ep, "shell", "cmd", "activity", "kill-all"]);
    steps.push(format!("kill-all={ok}"));
    // adb root gives us the shared kernel's /proc/sys (Waydroid = userdebug).
    let (_, rootout) = adb(&["-s", ep, "root"]);
    steps.push(format!("adbroot={}", !rootout.contains("cannot run")));
    std::thread::sleep(Duration::from_secs(2));
    let _ = adb(&["connect", ep]);
    let mut deadline = Instant::now() + Duration::from_secs(20);
    while Instant::now() < deadline {
        let (ok, out) = adb(&["-s", ep, "shell", "id"]);
        if ok {
            steps.push(format!("root={}", out.contains("uid=0")));
            break;
        }
        std::thread::sleep(Duration::from_millis(1500));
    }
    let (ok, out) = adb(&[
        "-s",
        ep,
        "shell",
        "sync; echo 3 > /proc/sys/vm/drop_caches && echo DROPPED",
    ]);
    steps.push(format!("drop_caches={}", ok && out.contains("DROPPED")));
    let (ok, _) = adb(&[
        "-s",
        ep,
        "shell",
        "echo 1 > /proc/sys/vm/compact_memory 2>/dev/null; true",
    ]);
    steps.push(format!("compact={ok}"));
    // Back to non-root adbd so later pokes match production behavior.
    let _ = adb(&["-s", ep, "unroot"]);
    std::thread::sleep(Duration::from_secs(2));
    let _ = adb(&["connect", ep]);
    deadline = Instant::now() + Duration::from_secs(15);
    while Instant::now() < deadline {
        let (ok, _) = adb(&["-s", ep, "shell", "true"]);
        if ok {
            break;
        }
        std::thread::sleep(Duration::from_millis(1500));
    }
    steps.join(" ")
}

fn lab_meta(lab: &LabVm, guest_ip: &str) -> fast_boot::SnapshotMeta {
    fast_boot::SnapshotMeta {
        vm_id: lab.id.clone(),
        guest_ip: Some(guest_ip.into()),
        ram_mb: lab.cfg.memory_mb,
        cpu_count: lab.cfg.cpu_count,
        cmdline: lab.cfg.cmdline.clone(),
        kernel: lab.cfg.kernel_image.clone(),
        initrd: lab.cfg.initrd.clone(),
        state_dir: lab.dir.join("vzstate"),
        signature: String::new(),
        created_at: String::new(),
    }
}

/// save + kill: the compaction "exhale". Returns state-file MB.
fn save_and_kill(lab: &mut LabVm, guest_ip: &str) -> Result<(f64, u128), String> {
    let snap = lab.snap();
    let meta = lab_meta(lab, guest_ip);
    let stats = fast_boot::save_snapshot(&lab.ctl, &lab.live_disk(), &snap, &meta)
        .map_err(|e| format!("save: {e}"))?;
    lab.kill();
    std::thread::sleep(Duration::from_millis(1500));
    Ok((stats.state_bytes as f64 / 1e6, stats.save_ms))
}

/// restore: the compaction "inhale". Re-attaches adb.
fn restore_lab(lab: &mut LabVm, guest_ip: &str) -> Result<u128, String> {
    let snap = lab.snap();
    apfs_vm_clone::clone_or_copy(&snap.disk_file(), &lab.live_disk())
        .map_err(|e| format!("re-freeze disk: {e}"))?;
    let _ = std::fs::remove_file(&lab.ctl);
    let xpc_before = vz_xpc_pids();
    let t0 = Instant::now();
    let child = spawn_helper(
        &lab.cfg,
        &lab.ctl,
        &lab.dir.join("vzstate"),
        &lab.console,
        Some(&snap.state_file()),
    )
    .map_err(|e| format!("spawn restore: {e}"))?;
    lab.child = Some(child);
    let deadline = Instant::now() + Duration::from_secs(120);
    loop {
        let text = read_lossy(&lab.console);
        if text.contains("restored+resumed") {
            break;
        }
        if text.contains("restore failed") || Instant::now() > deadline {
            lab.kill();
            return Err(format!(
                "restore failed: {}",
                text.lines().last().unwrap_or("?")
            ));
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let restore_ms = t0.elapsed().as_millis();
    for _ in 0..20 {
        let new: Vec<u32> = vz_xpc_pids()
            .into_iter()
            .filter(|p| !xpc_before.contains(p))
            .collect();
        if !new.is_empty() {
            lab.xpc = new;
            break;
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    lab.endpoint = attach_adb(lab, guest_ip, Duration::from_secs(30));
    if lab.endpoint.is_none() {
        return Err("adb did not reattach after restore".into());
    }
    Ok(restore_ms)
}

fn settings_launch_ms(ep: &str) -> f64 {
    let t = Instant::now();
    let _ = adb(&[
        "-s",
        ep,
        "shell",
        "am",
        "start",
        "-W",
        "-a",
        "android.settings.SETTINGS",
    ]);
    t.elapsed().as_secs_f64() * 1000.0
}

fn guest_meminfo(ep: &str) -> String {
    let (_, out) = adb(&[
        "-s",
        ep,
        "shell",
        "grep -E 'MemTotal|MemFree|MemAvailable|SwapTotal|SwapFree' /proc/meminfo",
    ]);
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

// ---------------------------------------------------------------- floor

fn cmd_floor(mb: u64, trim: bool, balloon_mb: u64) {
    let id = format!(
        "rdl-floor-{mb}{}{}",
        if trim { "-trim" } else { "" },
        if balloon_mb > 0 { "-bal" } else { "" }
    );
    println!("=== FLOOR {mb} MB (trim={trim}, balloon_presave={balloon_mb}) — instance {id} ===");
    let s0 = sys_stats();
    println!(
        "[sys] before: free {}% swap {:.0}MB",
        s0.free_pct, s0.swap_used_mb
    );

    let t0 = Instant::now();
    let mut lab = match boot_lab(&id, mb) {
        Ok(l) => l,
        Err(e) => {
            println!("RESULT floor mb={mb} trim={trim} FAIL boot: {e}");
            return;
        }
    };
    let boot_s = t0.elapsed().as_secs_f64();
    let ep = lab.endpoint.clone().unwrap();
    let console_text = read_lossy(&lab.console);
    let guest_ip = console_text
        .lines()
        .rev()
        .find_map(microvm::parse_marker_ip)
        .unwrap();
    let zram = console_text.contains("ZRAM_ON");
    println!(
        "[{id}] booted in {boot_s:.1}s ep={ep} zram={zram} xpc={:?}",
        lab.xpc
    );

    println!("[{id}] settling 60 s…");
    std::thread::sleep(Duration::from_secs(60));
    let fp_run = lab.footprint();
    let mem_run = guest_meminfo(&ep);
    let settings_cold = settings_launch_ms(&ep);
    println!("[{id}] RUNNING: footprint {fp_run:.0} MB · settings {settings_cold:.0} ms");
    println!("[{id}] guest: {mem_run}");

    let trim_report = if trim {
        let r = trim_guest(&ep);
        println!("[{id}] trim: {r}");
        std::thread::sleep(Duration::from_secs(5));
        r
    } else {
        String::new()
    };

    // Balloon-launder hypothesis: inflating the balloon before the save turns
    // guest page-cache into guest-free pages, which VZ omits from the state
    // file — and (to verify) may not re-materialize on restore.
    if balloon_mb > 0 {
        match fast_boot::ctl(&lab.ctl, &format!("balloon {balloon_mb}")) {
            Ok(_) => {
                println!("[{id}] balloon → {balloon_mb} MB, settling 25 s…");
                std::thread::sleep(Duration::from_secs(25));
                let fp = lab.footprint();
                let mem = guest_meminfo(&ep);
                println!("[{id}] ballooned: footprint {fp:.0} MB · guest {mem}");
            }
            Err(e) => println!("[{id}] balloon FAILED: {e}"),
        }
    }

    // ---- cycle 1: save → kill → restore, watch footprint re-inflate --------
    let (state1_mb, save1_ms) = match save_and_kill(&mut lab, &guest_ip) {
        Ok(v) => v,
        Err(e) => {
            println!("RESULT floor mb={mb} trim={trim} FAIL save1: {e}");
            lab.teardown();
            return;
        }
    };
    println!("[{id}] SAVED: state {state1_mb:.0} MB in {save1_ms} ms (VM killed)");

    let restore1_ms = match restore_lab(&mut lab, &guest_ip) {
        Ok(v) => v,
        Err(e) => {
            println!("RESULT floor mb={mb} trim={trim} FAIL restore1: {e}");
            lab.teardown();
            return;
        }
    };
    let ep = lab.endpoint.clone().unwrap();
    std::thread::sleep(Duration::from_secs(10));
    let fp_p10 = lab.footprint();
    std::thread::sleep(Duration::from_secs(50));
    let fp_p60 = lab.footprint();
    std::thread::sleep(Duration::from_secs(120));
    let fp_p180 = lab.footprint();
    let settings_restored = settings_launch_ms(&ep);
    std::thread::sleep(Duration::from_secs(5));
    let fp_poke = lab.footprint();
    println!(
        "[{id}] RESTORED in {restore1_ms} ms: fp +10s {fp_p10:.0} · +60s {fp_p60:.0} · +180s {fp_p180:.0} · after-poke {fp_poke:.0} MB · settings {settings_restored:.0} ms"
    );

    // Deflate after the laundered restore: give the guest its RAM back and see
    // whether footprint stays low (grows only with actual use) or snaps to alloc.
    if balloon_mb > 0 {
        let _ = fast_boot::ctl(&lab.ctl, &format!("balloon {mb}"));
        std::thread::sleep(Duration::from_secs(15));
        let fp = lab.footprint();
        println!("[{id}] deflated back to {mb}: footprint {fp:.0} MB");
    }

    // ---- cycle 2: no trim — does compaction stay effective? -----------------
    let (state2_mb, _) = match save_and_kill(&mut lab, &guest_ip) {
        Ok(v) => v,
        Err(e) => {
            println!("RESULT floor mb={mb} trim={trim} FAIL save2: {e}");
            lab.teardown();
            return;
        }
    };
    let restore2_ms = match restore_lab(&mut lab, &guest_ip) {
        Ok(v) => v,
        Err(e) => {
            println!("RESULT floor mb={mb} trim={trim} FAIL restore2: {e}");
            lab.teardown();
            return;
        }
    };
    std::thread::sleep(Duration::from_secs(10));
    let fp2_p10 = lab.footprint();
    let ep = lab.endpoint.clone().unwrap();
    let (alive, _) = adb(&["-s", &ep, "shell", "getprop", "sys.boot_completed"]);
    println!(
        "[{id}] CYCLE2: state {state2_mb:.0} MB · restore {restore2_ms} ms · fp+10s {fp2_p10:.0} MB · alive={alive}"
    );

    println!(
        "RESULT floor mb={mb} trim={trim} boot_s={boot_s:.1} zram={zram} fp_run={fp_run:.0} \
         state1={state1_mb:.0} restore1_ms={restore1_ms} fp_p10={fp_p10:.0} fp_p60={fp_p60:.0} \
         fp_p180={fp_p180:.0} fp_poke={fp_poke:.0} settings_cold={settings_cold:.0} \
         settings_restored={settings_restored:.0} state2={state2_mb:.0} fp2_p10={fp2_p10:.0} \
         trim_steps=\"{trim_report}\""
    );
    lab.teardown();
    println!("[{id}] torn down");
}

// ---------------------------------------------------------------- probe

/// Boot one instance and keep it alive for manual experiments (balloon,
/// ballast pressure, vmmap). Prints PROBE_READY with the pids to inspect;
/// exits (with teardown) when /tmp/rdl-probe-stop appears.
fn cmd_probe(mb: u64, cmdline_extra: &str) {
    let id = format!("rdl-probe-{mb}");
    let stop_file = PathBuf::from("/tmp/rdl-probe-stop");
    let _ = std::fs::remove_file(&stop_file);
    println!("=== PROBE {mb} MB (cmdline+ \"{cmdline_extra}\") ===");
    let lab = match boot_lab_with(&id, mb, cmdline_extra) {
        Ok(l) => l,
        Err(e) => {
            println!("PROBE FAIL boot: {e}");
            return;
        }
    };
    let helper_pid = lab.child.as_ref().map(|c| c.id()).unwrap_or(0);
    println!(
        "PROBE_READY id={id} ep={} ctl={} helper_pid={helper_pid} xpc={:?} fp={:.0}MB",
        lab.endpoint.as_deref().unwrap_or("?"),
        lab.ctl.display(),
        lab.xpc,
        lab.footprint()
    );
    println!("(touch /tmp/rdl-probe-stop to tear down)");
    loop {
        if stop_file.exists() {
            break;
        }
        std::thread::sleep(Duration::from_secs(2));
    }
    lab.teardown();
    let _ = std::fs::remove_file(&stop_file);
    println!("PROBE torn down");
}

// ---------------------------------------------------------------- ladder

struct Prepped {
    id: String,
    guest_ip: String,
    state_mb: f64,
    boot_s: f64,
}

/// Σfootprint of EVERY VZ process (XPC guests + wandroid-vz helpers). The
/// per-lab set-difference attribution races under parallel restores (each lab
/// claims all concurrently-appearing XPCs) — the global sweep is the correct
/// total; per-VM = total / live.
fn global_vz_footprint() -> (usize, f64) {
    let out = Command::new("/bin/ps")
        .args(["-axo", "pid=,comm="])
        .output()
        .expect("ps");
    let pids: Vec<u32> = String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|l| {
            let mut it = l.split_whitespace();
            let pid: u32 = it.next()?.parse().ok()?;
            let comm = it.collect::<Vec<_>>().join(" ");
            (comm.contains("com.apple.Virtualization.VirtualMachine")
                || comm.ends_with("wandroid-vz"))
            .then_some(pid)
        })
        .collect();
    let total = pids.iter().map(|&p| footprint_mb(p)).sum();
    (pids.len(), total)
}

/// Probe-calibrated: free% 36 = heavily loaded but healthy (17 GB ballast);
/// the fatal spike killed a VM only when allocation outran the compressor.
/// Stop scaling well before that: free% < 30 or swap > 10 GB.
fn governor() -> (bool, String) {
    let s = sys_stats();
    let ok = s.free_pct >= 30 && s.swap_used_mb < 10_240.0;
    (
        ok,
        format!(
            "free {}% · swap {:.0} MB · compressor {:.0} MB",
            s.free_pct, s.swap_used_mb, s.compressor_mb
        ),
    )
}

fn cmd_ladder(n: usize, mb: u64, batch: usize, trim: bool, soak_secs: u64) {
    println!("=== LADDER {n} instances @ {mb} MB (batch {batch}, trim {trim}) ===");
    let df0 = disk_free_gb();
    let (_, g) = governor();
    println!("[sys] start: {g} · disk free {df0:.0} GB");

    // ---- phase 1: prep N snapshots in batches (bounded RAM) ---------------
    let prepped: Arc<Mutex<Vec<Prepped>>> = Arc::new(Mutex::new(Vec::new()));
    let failures: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let t_prep = Instant::now();
    for chunk_start in (0..n).step_by(batch) {
        let ids: Vec<usize> = (chunk_start..(chunk_start + batch).min(n)).collect();
        let (ok, g) = governor();
        println!("[prep] batch {ids:?} — {g}");
        if !ok {
            println!("[prep] GOVERNOR STOP before batch {ids:?}");
            break;
        }
        let mut handles = Vec::new();
        for i in ids {
            let prepped = prepped.clone();
            let failures = failures.clone();
            handles.push(std::thread::spawn(move || {
                let id = format!("rdl-l{i}");
                let t = Instant::now();
                match boot_lab(&id, mb) {
                    Ok(mut lab) => {
                        let boot_s = t.elapsed().as_secs_f64();
                        let ep = lab.endpoint.clone().unwrap();
                        let console = read_lossy(&lab.console);
                        let guest_ip = console
                            .lines()
                            .rev()
                            .find_map(microvm::parse_marker_ip)
                            .unwrap_or_default();
                        std::thread::sleep(Duration::from_secs(20)); // settle
                        if trim {
                            let _ = trim_guest(&ep);
                            std::thread::sleep(Duration::from_secs(3));
                        }
                        match save_and_kill(&mut lab, &guest_ip) {
                            Ok((state_mb, _)) => {
                                println!("[prep] {id}: boot {boot_s:.0}s state {state_mb:.0} MB");
                                prepped.lock().unwrap().push(Prepped {
                                    id,
                                    guest_ip,
                                    state_mb,
                                    boot_s,
                                });
                            }
                            Err(e) => {
                                println!("[prep] {id}: SAVE FAIL {e}");
                                failures.lock().unwrap().push(format!("{id}: {e}"));
                                lab.teardown();
                            }
                        }
                    }
                    Err(e) => {
                        println!("[prep] {id}: BOOT FAIL {e}");
                        failures.lock().unwrap().push(format!("{id}: {e}"));
                        let _ = std::fs::remove_dir_all(microvm::microvm_dir().join(&id));
                    }
                }
            }));
        }
        for h in handles {
            let _ = h.join();
        }
    }
    // Serial retry pass: contention-induced boot failures almost always succeed
    // on a quiet second attempt (same pattern as the product's 3-attempt loop).
    let retry_ids: Vec<String> = {
        let mut f = failures.lock().unwrap();
        let ids = f
            .iter()
            .filter_map(|s| s.split(':').next().map(str::to_string))
            .collect();
        f.clear();
        ids
    };
    for id in retry_ids {
        let (ok, g) = governor();
        if !ok {
            println!("[prep-retry] GOVERNOR STOP — {g}");
            break;
        }
        println!("[prep-retry] {id}…");
        let _ = std::fs::remove_dir_all(microvm::microvm_dir().join(&id));
        let t = Instant::now();
        match boot_lab(&id, mb) {
            Ok(mut lab) => {
                let boot_s = t.elapsed().as_secs_f64();
                let console = read_lossy(&lab.console);
                let guest_ip = console
                    .lines()
                    .rev()
                    .find_map(microvm::parse_marker_ip)
                    .unwrap_or_default();
                std::thread::sleep(Duration::from_secs(20));
                if trim {
                    let ep = lab.endpoint.clone().unwrap();
                    let _ = trim_guest(&ep);
                }
                match save_and_kill(&mut lab, &guest_ip) {
                    Ok((state_mb, _)) => {
                        println!("[prep-retry] {id}: boot {boot_s:.0}s state {state_mb:.0} MB");
                        prepped.lock().unwrap().push(Prepped {
                            id,
                            guest_ip,
                            state_mb,
                            boot_s,
                        });
                    }
                    Err(e) => {
                        failures
                            .lock()
                            .unwrap()
                            .push(format!("{id}: retry save {e}"));
                        lab.teardown();
                    }
                }
            }
            Err(e) => {
                failures.lock().unwrap().push(format!("{id}: retry {e}"));
                let _ = std::fs::remove_dir_all(microvm::microvm_dir().join(&id));
            }
        }
    }

    let (n_prepped, avg_boot, avg_state) = {
        let p = prepped.lock().unwrap();
        let n = p.len();
        (
            n,
            p.iter().map(|x| x.boot_s).sum::<f64>() / n.max(1) as f64,
            p.iter().map(|x| x.state_mb).sum::<f64>() / n.max(1) as f64,
        )
    };
    println!(
        "[prep] done: {n_prepped}/{n} prepped in {:.0}s · avg boot {avg_boot:.0}s · avg state {avg_state:.0} MB · disk free {:.0} GB (Δ {:.1} GB)",
        t_prep.elapsed().as_secs_f64(),
        disk_free_gb(),
        df0 - disk_free_gb()
    );

    // ---- phase 2: restore in waves of 10, governor-gated --------------------
    let labs: Arc<Mutex<Vec<LabVm>>> = Arc::new(Mutex::new(Vec::new()));
    let t_rest = Instant::now();
    let list = {
        let mut l = prepped.lock().unwrap();
        std::mem::take(&mut *l)
    };
    let mut restored = 0usize;
    for wave in list.chunks(10) {
        let (ok, g) = governor();
        println!("[restore] wave of {} — {g}", wave.len());
        if !ok {
            println!("[restore] GOVERNOR STOP at {restored} live");
            break;
        }
        let mut handles = Vec::new();
        for p in wave {
            let labs = labs.clone();
            let failures = failures.clone();
            let id = p.id.clone();
            let guest_ip = p.guest_ip.clone();
            handles.push(std::thread::spawn(move || {
                let dir = microvm::microvm_dir().join(&id);
                let cfg = match microvm::VmConfig::android(&id, mb) {
                    Ok(mut c) => {
                        c.initrd = dir.join("android-initrd.gz");
                        c.rootfs = Some(dir.join("android-rootfs.img"));
                        c.cmdline = "console=hvc0".into();
                        c
                    }
                    Err(e) => {
                        failures.lock().unwrap().push(format!("{id}: cfg {e}"));
                        return;
                    }
                };
                let mut lab = LabVm {
                    id: id.clone(),
                    dir: dir.clone(),
                    ctl: microvm::ctl_sock_path(&id),
                    console: dir.join("console.log"),
                    cfg,
                    child: None,
                    xpc: Vec::new(),
                    endpoint: None,
                };
                let t = Instant::now();
                match restore_lab(&mut lab, &guest_ip) {
                    Ok(_) => {
                        println!(
                            "[restore] {id}: live in {:.1}s (ep {})",
                            t.elapsed().as_secs_f64(),
                            lab.endpoint.as_deref().unwrap_or("?")
                        );
                        labs.lock().unwrap().push(lab);
                    }
                    Err(e) => {
                        println!("[restore] {id}: FAIL {e}");
                        failures.lock().unwrap().push(format!("{id}: restore {e}"));
                        lab.teardown();
                    }
                }
            }));
        }
        for h in handles {
            let _ = h.join();
        }
        restored = labs.lock().unwrap().len();
        let (nproc, fp) = global_vz_footprint();
        let (_, g) = governor();
        println!(
            "[rung] {restored} live ({nproc} VZ procs) · Σfootprint {:.1} GB ({:.0} MB/vm) · {g}",
            fp / 1024.0,
            fp / restored.max(1) as f64
        );
        // Let the compressor absorb the wave's eager-materialized pages before
        // the next one — the restore burst is the jetsam risk, not steady state
        // (measured: a wave of 10 spikes compressor ~9 GB, recovers in ~60 s).
        // Wait for free% to climb back over 45 (cap 40 s) instead of a fixed nap.
        let settle_deadline = Instant::now() + Duration::from_secs(40);
        loop {
            std::thread::sleep(Duration::from_secs(5));
            if sys_stats().free_pct >= 45 || Instant::now() > settle_deadline {
                break;
            }
        }
    }
    println!(
        "[restore] {} live in {:.0}s total",
        restored,
        t_rest.elapsed().as_secs_f64()
    );

    // ---- phase 3: soak + sample pokes ---------------------------------------
    let n_live = labs.lock().unwrap().len();
    if n_live > 0 {
        println!("[soak] {soak_secs}s at {n_live} live…");
        let t_soak = Instant::now();
        let mut minute = 0u64;
        while t_soak.elapsed().as_secs() < soak_secs {
            std::thread::sleep(Duration::from_secs(60.min(soak_secs)));
            minute += 1;
            let l = labs.lock().unwrap();
            let (_, fp) = global_vz_footprint();
            let (_, g) = governor();
            println!(
                "[soak+{minute}m] Σfootprint {:.1} GB ({:.0} MB/vm) · {g}",
                fp / 1024.0,
                fp / l.len().max(1) as f64
            );
            // poke a rotating sample of 5
            let sample: Vec<String> = l
                .iter()
                .skip(((minute as usize) * 5) % l.len().max(1))
                .take(5)
                .filter_map(|x| x.endpoint.clone())
                .collect();
            drop(l);
            for ep in sample {
                let t = Instant::now();
                let (ok, _) = adb(&["-s", &ep, "shell", "echo", "ok"]);
                println!(
                    "  [poke] {ep}: ok={ok} {:.0} ms",
                    t.elapsed().as_secs_f64() * 1000.0
                );
            }
        }
        // burst: 3 VMs launch Settings simultaneously
        let eps: Vec<String> = labs
            .lock()
            .unwrap()
            .iter()
            .rev()
            .take(3)
            .filter_map(|x| x.endpoint.clone())
            .collect();
        let mut handles = Vec::new();
        for ep in eps {
            handles.push(std::thread::spawn(move || {
                let ms = settings_launch_ms(&ep);
                println!("  [burst] {ep}: settings {ms:.0} ms");
            }));
        }
        for h in handles {
            let _ = h.join();
        }
        let l = labs.lock().unwrap();
        let (_, fp) = global_vz_footprint();
        let (_, g) = governor();
        println!(
            "RESULT ladder n={n} mb={mb} trim={trim} prepped={n_prepped} live={} sum_fp_gb={:.1} fp_per_vm={:.0} {g}",
            l.len(),
            fp / 1024.0,
            fp / l.len().max(1) as f64
        );
    } else {
        println!("RESULT ladder n={n} mb={mb} trim={trim} prepped={n_prepped} live=0");
    }

    // ---- teardown ------------------------------------------------------------
    println!("[teardown] stopping {} labs…", labs.lock().unwrap().len());
    let list = {
        let mut l = labs.lock().unwrap();
        std::mem::take(&mut *l)
    };
    let mut handles = Vec::new();
    for lab in list {
        handles.push(std::thread::spawn(move || lab.teardown()));
    }
    for h in handles {
        let _ = h.join();
    }
    // remove any leftover prepped-but-not-restored dirs
    if let Ok(rd) = std::fs::read_dir(microvm::microvm_dir()) {
        for e in rd.flatten() {
            if e.file_name().to_string_lossy().starts_with("rdl-") {
                let _ = std::fs::remove_dir_all(e.path());
            }
        }
    }
    let fails = failures.lock().unwrap();
    if !fails.is_empty() {
        println!("[failures] {}:", fails.len());
        for f in fails.iter() {
            println!("  {f}");
        }
    }
    std::thread::sleep(Duration::from_secs(2));
    let (_, g) = governor();
    println!(
        "[sys] after teardown: {g} · disk free {:.0} GB",
        disk_free_gb()
    );
}

fn disk_free_gb() -> f64 {
    Command::new("/bin/df")
        .args(["-g", "/System/Volumes/Data"])
        .output()
        .ok()
        .and_then(|o| {
            String::from_utf8_lossy(&o.stdout)
                .lines()
                .nth(1)?
                .split_whitespace()
                .nth(3)?
                .parse::<f64>()
                .ok()
        })
        .unwrap_or(0.0)
}

// ---------------------------------------------------------------- main

fn main() {
    raise_fd_limit();
    let args: Vec<String> = std::env::args().collect();
    let cmd = args.get(1).map(String::as_str).unwrap_or("help");
    let flag = |name: &str| args.iter().any(|a| a == name);
    let opt = |name: &str, default: u64| {
        args.iter()
            .position(|a| a == name)
            .and_then(|i| args.get(i + 1))
            .and_then(|v| v.parse().ok())
            .unwrap_or(default)
    };
    match cmd {
        "floor" => {
            let mb: u64 = args
                .get(2)
                .and_then(|s| s.parse().ok())
                .expect("floor <mb> [--trim] [--balloon <mb>]");
            cmd_floor(mb, flag("--trim"), opt("--balloon", 0));
        }
        "probe" => {
            let mb: u64 = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(1024);
            let extra = args
                .iter()
                .position(|a| a == "--cmdline")
                .and_then(|i| args.get(i + 1))
                .cloned()
                .unwrap_or_default();
            cmd_probe(mb, &extra);
        }
        "ladder" => {
            let n: usize = args
                .get(2)
                .and_then(|s| s.parse().ok())
                .expect("ladder <n> <mb> [--batch B] [--trim] [--soak SECS]");
            let mb: u64 = args
                .get(3)
                .and_then(|s| s.parse().ok())
                .expect("ladder <n> <mb>");
            cmd_ladder(
                n,
                mb,
                opt("--batch", 6) as usize,
                flag("--trim"),
                opt("--soak", 300),
            );
        }
        _ => {
            eprintln!("usage: ram_density_lab floor <mb> [--trim]");
            eprintln!("       ram_density_lab ladder <n> <mb> [--batch B] [--trim] [--soak SECS]");
            std::process::exit(2);
        }
    }
}
