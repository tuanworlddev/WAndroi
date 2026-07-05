//! D5 benchmark: APFS clonefile(2) vs full copy for the multi-GB Android
//! rootfs image, plus COW-independence proof.
//!
//! Run: cargo run --example apfs_clone

use std::path::{Path, PathBuf};
use std::time::Instant;

use wandroid_lib::core_api::{apfs_vm_clone, microvm, provisioning};

fn du_mb(p: &Path) -> f64 {
    // Actual allocated blocks (sparse/COW aware), not logical size.
    let out = std::process::Command::new("/usr/bin/du")
        .args(["-k", p.to_str().unwrap()])
        .output()
        .expect("du");
    String::from_utf8_lossy(&out.stdout)
        .split_whitespace()
        .next()
        .and_then(|s| s.parse::<f64>().ok())
        .map(|kb| kb / 1024.0)
        .unwrap_or(0.0)
}

fn main() {
    let base = provisioning::base_image().unwrap_or_else(|| {
        eprintln!("base Android rootfs is not provisioned — create a Lightweight device first");
        std::process::exit(1);
    });
    let logical_gb = std::fs::metadata(&base).unwrap().len() as f64 / 1e9;
    let allocated_mb = du_mb(&base);
    println!(
        "source: {} — logical {:.1} GB, allocated {:.0} MB",
        base.display(),
        logical_gb,
        allocated_mb
    );

    let lab = microvm::microvm_dir().join("apfs-clone-lab");
    let _ = std::fs::remove_dir_all(&lab);
    std::fs::create_dir_all(&lab).unwrap();
    println!(
        "clonefile support on target dir: {}",
        apfs_vm_clone::supports_clone(&lab)
    );

    // ---- 1. clonefile ---------------------------------------------------------
    let dst_clone = lab.join("clone.img");
    let t = Instant::now();
    let kind = apfs_vm_clone::clone_or_copy(&base, &dst_clone).expect("clone");
    let t_clone = t.elapsed();
    println!(
        "[1] {kind:?}: {:.1} ms — clone allocates {:.1} MB on disk",
        t_clone.as_secs_f64() * 1000.0,
        du_mb(&dst_clone).min(0.1_f64.max(du_mb(&dst_clone))) // du on a pure clone reports shared blocks; see note below
    );
    // NOTE: `du` counts shared blocks against the clone too — the honest
    // "extra space" metric is the APFS container free-space delta:
    let df = |p: &PathBuf| -> u64 {
        let out = std::process::Command::new("/bin/df")
            .args(["-k", p.to_str().unwrap()])
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout)
            .lines()
            .nth(1)
            .and_then(|l| l.split_whitespace().nth(3))
            .and_then(|s| s.parse().ok())
            .unwrap_or(0)
    };
    let free_before = df(&lab);
    let dst_clone2 = lab.join("clone2.img");
    let t = Instant::now();
    apfs_vm_clone::clone_or_copy(&base, &dst_clone2).expect("clone2");
    let t_clone2 = t.elapsed();
    let free_after = df(&lab);
    println!(
        "[1b] second clone: {:.1} ms — container free-space delta: {} KB (COW: ~0 expected)",
        t_clone2.as_secs_f64() * 1000.0,
        free_before as i64 - free_after as i64
    );

    // ---- 2. full copy (what qcow2-less naive provisioning would cost) ----------
    let dst_copy = lab.join("copy.img");
    let t = Instant::now();
    std::fs::copy(&base, &dst_copy).expect("full copy");
    let t_copy = t.elapsed();
    println!(
        "[2] std::fs::copy: {:.2} s",
        t_copy.as_secs_f64()
    );
    // std::fs::copy on macOS uses fcopyfile which may itself clone on APFS —
    // measure an honest byte copy through a pipe as the true worst case:
    let dst_copy2 = lab.join("copy-bytes.img");
    let t = Instant::now();
    let status = std::process::Command::new("/bin/sh")
        .arg("-c")
        .arg(format!(
            "dd if='{}' of='{}' bs=8m 2>/dev/null",
            base.display(),
            dst_copy2.display()
        ))
        .status()
        .expect("dd");
    let t_dd = t.elapsed();
    println!(
        "[3] dd byte copy: {:.2} s (ok={})",
        t_dd.as_secs_f64(),
        status.success()
    );

    // ---- 4. COW independence: write to the clone, verify source untouched ------
    use std::io::{Seek, SeekFrom, Write};
    let mut probe = vec![0u8; 4096];
    probe[..8].copy_from_slice(b"WANDROID");
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .open(&dst_clone)
        .unwrap();
    f.seek(SeekFrom::Start(1024 * 1024)).unwrap();
    f.write_all(&probe).unwrap();
    f.sync_all().unwrap();
    drop(f);
    let mut src_head = vec![0u8; 8];
    use std::io::Read;
    let mut sf = std::fs::File::open(&base).unwrap();
    sf.seek(SeekFrom::Start(1024 * 1024)).unwrap();
    sf.read_exact(&mut src_head).unwrap();
    println!(
        "[4] COW independence: source at same offset = {:02x?} (must NOT be 'WANDROID')",
        &src_head
    );
    assert_ne!(&src_head, b"WANDROID", "COW broken: write leaked to source!");

    // ---- summary -----------------------------------------------------------------
    println!("\n================ RESULT ================");
    println!(
        "clonefile        : {:>10.1} ms",
        t_clone.as_secs_f64() * 1000.0
    );
    println!(
        "std::fs::copy    : {:>10.1} ms",
        t_copy.as_secs_f64() * 1000.0
    );
    println!(
        "dd byte copy     : {:>10.1} ms",
        t_dd.as_secs_f64() * 1000.0
    );
    println!(
        "clone vs dd      : {:>10.0}x faster",
        t_dd.as_secs_f64() / t_clone.as_secs_f64().max(1e-9)
    );
    println!("========================================");

    let _ = std::fs::remove_dir_all(&lab);
}
