//! Drive the Rust provisioning pipeline for the shared base Android rootfs and
//! print progress. Verifies core/provisioning.rs end-to-end (~20-40 min).
//!
//! Run: cargo run --example provision

use std::time::Instant;
use wandroid_lib::core_api::provisioning;

fn main() {
    let dir = provisioning::base_dir();
    println!("provisioning base rootfs at {dir:?}");
    let t0 = Instant::now();
    match provisioning::provision_microvm_rootfs(&dir, |pct, msg| {
        println!("[{:>3}%] +{:>4}s  {msg}", pct, t0.elapsed().as_secs());
    }) {
        Ok(img) => println!(
            "OK provisioned in {:.0}s → {img:?}",
            t0.elapsed().as_secs_f32()
        ),
        Err(e) => {
            eprintln!("FAILED after {:.0}s: {e}", t0.elapsed().as_secs_f32());
            std::process::exit(1);
        }
    }
}
