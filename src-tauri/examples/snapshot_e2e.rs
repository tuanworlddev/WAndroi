//! P2 verification: the PRODUCT snapshot lifecycle end-to-end.
//!   cold boot (container_android::start) → suspend (snapshot_manager::save)
//!   → stop → start_from_snapshot (must be ~sub-second + adb-verified)
//!   → staleness check → cleanup.
//!
//! Run: cargo run --example snapshot_e2e

use std::process::Command;
use std::time::Instant;

use wandroid_lib::core_api::{container_android, microvm, paths, snapshot_manager};

const ID: &str = "snap-e2e-lab";

fn adb_ok(ep: &str, args: &[&str]) -> bool {
    Command::new(paths::adb_bin())
        .args(["-s", ep])
        .args(args)
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

fn main() {
    let _ = container_android::clone_base_rootfs(ID).expect("clone rootfs");

    // ---- cold boot (product path) -------------------------------------------
    println!("[1] cold boot…");
    let t = Instant::now();
    let vm = container_android::start(ID, 2048).expect("cold start");
    let t_cold = t.elapsed();
    let ep = vm.adb_endpoint.clone().expect("endpoint");
    println!(
        "    cold boot {:.1}s · ready={} · {ep}",
        t_cold.as_secs_f32(),
        vm.android_ready
    );
    assert!(vm.android_ready, "cold boot must reach adb");

    // ---- suspend (what stop_instance does with fast_snapshot on) -------------
    println!("[2] suspend: save snapshot + stop…");
    let t = Instant::now();
    let st = snapshot_manager::save(ID, false).expect("save snapshot");
    container_android::stop(ID);
    println!(
        "    saved in {:.0} ms · state {:.0} MB · fresh={}",
        t.elapsed().as_secs_f64() * 1000.0,
        st.state_bytes as f64 / 1e6,
        st.fresh
    );
    assert!(st.exists && st.fresh);
    std::thread::sleep(std::time::Duration::from_millis(500));

    // ---- resume ---------------------------------------------------------------
    println!("[3] start_from_snapshot…");
    let t = Instant::now();
    let vm2 = container_android::start_from_snapshot(ID, 2048).expect("restore");
    let t_restore = t.elapsed();
    let ep2 = vm2.adb_endpoint.clone().expect("endpoint");
    println!(
        "    restored in {:.0} ms · {ep2} (cold ep was {ep})",
        t_restore.as_secs_f64() * 1000.0
    );
    // Endpoints may differ by design: vsock endpoints are 127.0.0.1:<port>
    // per-run; the VM's own IP is stable (same MAC → same DHCP lease).

    // ---- verify the resumed Android actually works -----------------------------
    let shot = adb_ok(&ep2, &["shell", "screencap", "-p", "/dev/null"]);
    let tap = adb_ok(&ep2, &["shell", "input", "tap", "100", "100"]);
    println!("[4] verify: screencap={shot} input={tap}");
    assert!(shot && tap);

    // ---- staleness: a changed boot stack must invalidate ------------------------
    let start_sh = microvm::vz_resource("android-start.sh").expect("start script");
    let _ = Command::new("/usr/bin/touch").arg(&start_sh).status();
    let stale = snapshot_manager::status(ID);
    println!(
        "[5] staleness after touching android-start.sh: fresh={} (must be false)",
        stale.fresh
    );
    assert!(stale.exists && !stale.fresh);

    // restore() must refuse + delete it
    container_android::stop(ID);
    std::thread::sleep(std::time::Duration::from_millis(300));
    let refused = snapshot_manager::restore(ID, 2048);
    println!(
        "    restore refused: {} · snapshot deleted: {}",
        refused.is_err(),
        !snapshot_manager::status(ID).exists
    );
    assert!(refused.is_err());
    assert!(!snapshot_manager::status(ID).exists);

    // ---- summary -----------------------------------------------------------------
    println!("\n================ RESULT ================");
    println!("cold boot        : {:.1} s", t_cold.as_secs_f32());
    println!(
        "snapshot restore : {:.0} ms ({:.0}x faster)",
        t_restore.as_secs_f64() * 1000.0,
        t_cold.as_secs_f64() / t_restore.as_secs_f64()
    );
    println!("========================================");

    let _ = std::fs::remove_dir_all(microvm::microvm_dir().join(ID));
    println!("cleaned up");
}
