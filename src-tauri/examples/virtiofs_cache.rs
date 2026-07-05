//! Research: does macOS VZ share the host page cache (APFS unified buffer
//! cache) across VMs that mount the SAME read-only host directory via virtio-fs?
//! (docs/research/virtiofs-pagecache-sharing.md)
//!
//! The measurement hinges on macOS's split of `vm_stat` into **file-backed**
//! pages (the UBC — where the virtio-fs host server's file reads land; shared
//! across VMs iff the vnode is shared) and **anonymous** pages (each VM's guest
//! RAM allocation — never shared). So:
//!   - VM#1 reads 500 MB over virtio-fs → file-backed +~500 MB (host UBC),
//!     anonymous +~500 MB (guest cached its own copy).
//!   - VM#2 reads the SAME host files → if the UBC is shared, file-backed grows
//!     ~0; anonymous still +~500 MB (VM#2's own guest copy).
//! The file-backed delta on VM#2 is the yes/no answer. A control run points VM#2
//! at a DIFFERENT host dir with identical bytes (different vnodes) to prove the
//! metric detects non-sharing.
//!
//! Each reader VM mounts the share, reads every file to force it into cache,
//! prints READ_DONE, then idles so the host can measure it live.
//!
//! Run:
//!   cargo run --example virtiofs_cache -- share [size_mb] [ram_mb]
//!   cargo run --example virtiofs_cache -- blk   [size_mb] [ram_mb]   (needs --disk helper flag)

use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use wandroid_lib::core_api::{apfs_vm_clone, fast_boot, microvm};

const READER_INIT: &str = r#"#!/bin/sh
mount -t proc none /proc 2>/dev/null
mount -t sysfs none /sys 2>/dev/null
mount -t devtmpfs none /dev 2>/dev/null
grep -o virtiofs /proc/filesystems >/dev/null || echo NO_VIRTIOFS_IN_KERNEL
mkdir -p /vfs
if mount -t virtiofs share /vfs -o ro 2>/dev/null || mount -t virtiofs share /vfs 2>/dev/null; then
  echo "VFS_MOUNTED files=$(ls /vfs 2>/dev/null | wc -l)"
  T=$(cut -d. -f1 /proc/uptime)
  BYTES=0
  for f in /vfs/*; do
    [ -f "$f" ] && cat "$f" > /dev/null 2>&1
  done
  # second pass to be sure it's resident in the guest, and to size it
  BYTES=$(cat /vfs/* 2>/dev/null | wc -c)
  echo "READ_DONE bytes=$BYTES secs=$(( $(cut -d. -f1 /proc/uptime) - T ))"
else
  echo VFS_MOUNT_FAIL
fi
echo "=== READER_IDLE ==="
while true; do sleep 3600; done
"#;

const BLK_INIT: &str = r#"#!/bin/sh
mount -t proc none /proc 2>/dev/null
mount -t sysfs none /sys 2>/dev/null
mount -t devtmpfs none /dev 2>/dev/null
# The data disk is the SECOND virtio-blk device (rootfs is /dev/vda, data /dev/vdb).
DEV=/dev/vdb
[ -b "$DEV" ] || DEV=/dev/vda
T=$(cut -d. -f1 /proc/uptime)
SZ=$(blockdev --getsize64 "$DEV" 2>/dev/null || echo 0)
dd if="$DEV" of=/dev/null bs=1M 2>/dev/null
echo "READ_DONE bytes=$SZ secs=$(( $(cut -d. -f1 /proc/uptime) - T ))"
echo "=== READER_IDLE ==="
while true; do sleep 3600; done
"#;

fn sh(cmd: &str) -> bool {
    Command::new("/bin/sh")
        .arg("-c")
        .arg(cmd)
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

fn shq(p: &Path) -> String {
    format!("'{}'", p.display().to_string().replace('\'', r"'\''"))
}

/// (file_backed_mb, anonymous_mb, free_mb, compressor_mb, swap_used_mb)
#[derive(Clone, Copy, Default)]
struct MemSnap {
    file_mb: f64,
    anon_mb: f64,
    free_mb: f64,
    comp_mb: f64,
    swap_mb: f64,
}

fn vm_stat_snap() -> MemSnap {
    let out = Command::new("/usr/bin/vm_stat").output().expect("vm_stat");
    let t = String::from_utf8_lossy(&out.stdout);
    let page = |label: &str| -> f64 {
        t.lines()
            .find(|l| l.contains(label))
            .and_then(|l| l.rsplit(':').next())
            .and_then(|v| v.trim().trim_end_matches('.').parse::<f64>().ok())
            .map(|pages| pages * 16384.0 / 1e6)
            .unwrap_or(0.0)
    };
    let swap = Command::new("/usr/sbin/sysctl")
        .args(["-n", "vm.swapusage"])
        .output()
        .ok()
        .and_then(|o| {
            let s = String::from_utf8_lossy(&o.stdout).into_owned();
            let f = s
                .split("used =")
                .nth(1)?
                .split_whitespace()
                .next()?
                .to_string();
            let (n, u) = f.split_at(f.len() - 1);
            let n: f64 = n.parse().ok()?;
            Some(match u {
                "G" => n * 1024.0,
                "K" => n / 1024.0,
                _ => n,
            })
        })
        .unwrap_or(0.0);
    MemSnap {
        file_mb: page("File-backed pages"),
        anon_mb: page("Anonymous pages"),
        free_mb: page("Pages free"),
        comp_mb: page("Pages occupied by compressor"),
        swap_mb: swap,
    }
}

fn print_snap(label: &str, s: MemSnap) {
    println!(
        "[mem] {label:<26} file-backed {:>8.0} MB · anon {:>8.0} MB · free {:>7.0} MB · comp {:>6.0} MB · swap {:>6.0} MB",
        s.file_mb, s.anon_mb, s.free_mb, s.comp_mb, s.swap_mb
    );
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

fn footprint_mb(pid: u32) -> f64 {
    Command::new("/usr/bin/footprint")
        .arg(pid.to_string())
        .output()
        .ok()
        .and_then(|o| {
            let t = String::from_utf8_lossy(&o.stdout).into_owned();
            let mut it = t.split("Footprint:").nth(1)?.split_whitespace();
            let v: f64 = it.next()?.parse().ok()?;
            let unit = it.next().unwrap_or("MB");
            Some(match unit {
                "KB" => v / 1024.0,
                "GB" => v * 1024.0,
                _ => v,
            })
        })
        .unwrap_or(0.0)
}

/// ~size_mb of incompressible random files (10 MB each) so neither APFS nor the
/// macOS compressor can fold them — the cache cost is honest.
fn create_test_tree(dir: &Path, size_mb: u64) {
    let _ = std::fs::remove_dir_all(dir);
    std::fs::create_dir_all(dir).unwrap();
    let files = size_mb / 10;
    println!("[setup] {} × 10 MB random files → {}", files, dir.display());
    for i in 0..files {
        let f = dir.join(format!("f{i:03}.bin"));
        assert!(
            sh(&format!(
                "dd if=/dev/urandom of={} bs=1m count=10 2>/dev/null",
                shq(&f)
            )),
            "write test file"
        );
    }
    // Evict from the host cache so the first VM read is a true cold populate.
    let _ = sh("sync && purge 2>/dev/null || true");
}

struct ReaderVm {
    child: Child,
    xpc: Vec<u32>,
}

impl ReaderVm {
    fn footprint(&self) -> f64 {
        footprint_mb(self.child.id()) + self.xpc.iter().map(|&p| footprint_mb(p)).sum::<f64>()
    }
    fn kill(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Boot a reader VM: `--share share=<dir>` (virtio-fs) and/or a data disk. The
/// guest reads all the data then idles; returns once READ_DONE prints.
fn boot_reader(
    id: &str,
    ram_mb: u64,
    share_dir: Option<&Path>,
    data_disk: Option<&Path>,
    init: &str,
) -> ReaderVm {
    let (_, base_initrd) = microvm::bundled_guest().expect("guest assets");
    let kernel = microvm::vz_resource("guest-kernel-android").expect("android kernel");
    let lab = microvm::microvm_dir().join(id);
    let _ = std::fs::remove_dir_all(&lab);
    std::fs::create_dir_all(&lab).unwrap();

    // Repack the base busybox initramfs with our reader /init.
    let work = lab.join("initrd-build");
    std::fs::create_dir_all(&work).unwrap();
    assert!(
        sh(&format!(
            "gzip -dc {} | ( cd {} && cpio -id 2>/dev/null )",
            shq(&base_initrd),
            shq(&work)
        )),
        "unpack initramfs"
    );
    std::fs::write(work.join("init"), init).unwrap();
    sh(&format!("chmod +x {}/init", shq(&work)));
    let initrd = lab.join("reader-initrd.gz");
    assert!(
        sh(&format!(
            "( cd {} && find . | cpio -o -H newc 2>/dev/null | gzip -3 ) > {}",
            shq(&work),
            shq(&initrd)
        )),
        "repack initramfs"
    );

    let helper = microvm::vz_helper_path().expect("helper");
    let console = lab.join("console.log");
    let log = std::fs::File::create(&console).unwrap();
    let log2 = log.try_clone().unwrap();
    let mut cmd = Command::new(&helper);
    cmd.arg(&kernel)
        .arg(&initrd)
        .arg(ram_mb.to_string())
        .arg("2")
        .arg("console=hvc0");
    // A bootable rootfs is required as the positional disk even for the fs test;
    // reuse a tiny throwaway (the guest runs entirely from initramfs, ignoring it
    // — but the helper's arg layout puts --share after the optional disk). For the
    // blk test the DATA disk is a second --disk.
    if let Some(disk) = data_disk {
        // blk mode: rootfs positional is a 1-block dummy; data is --disk.
        let dummy = lab.join("dummy-root.img");
        let _ = sh(&format!(
            "dd if=/dev/zero of={} bs=1m count=1 2>/dev/null",
            shq(&dummy)
        ));
        cmd.arg(&dummy).arg("--disk").arg(disk);
    }
    if let Some(dir) = share_dir {
        cmd.arg("--share").arg(format!("share={}", dir.display()));
    }
    let xpc_before = vz_xpc_pids();
    let child = cmd
        .stdout(Stdio::from(log))
        .stderr(Stdio::from(log2))
        .stdin(Stdio::null())
        .spawn()
        .expect("spawn helper");

    let mut vm = ReaderVm {
        child,
        xpc: Vec::new(),
    };
    // Attribute the XPC process that appears for this VM.
    for _ in 0..40 {
        std::thread::sleep(Duration::from_millis(400));
        let new: Vec<u32> = vz_xpc_pids()
            .into_iter()
            .filter(|p| !xpc_before.contains(p))
            .collect();
        if !new.is_empty() {
            vm.xpc = new;
            break;
        }
    }
    match fast_boot::wait_console_marker(&console, "READ_DONE", Duration::from_secs(180)) {
        Ok(_) => {
            let text = std::fs::read_to_string(&console).unwrap_or_default();
            for l in text.lines().filter(|l| {
                l.contains("READ_DONE") || l.contains("VFS_MOUNT") || l.contains("NO_VIRTIOFS")
            }) {
                println!("[{id}] {}", l.trim());
            }
        }
        Err(e) => {
            eprintln!("[{id}] reader did not finish: {e}");
            let text = std::fs::read_to_string(&console).unwrap_or_default();
            for l in text
                .lines()
                .rev()
                .take(15)
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
            {
                eprintln!("  {l}");
            }
        }
    }
    // Let the guest settle into idle so measurements are steady.
    std::thread::sleep(Duration::from_secs(5));
    vm
}

fn cmd_share(size_mb: u64, ram_mb: u64) {
    println!("=== virtio-fs UBC sharing test: {size_mb} MB, guest RAM {ram_mb} MB ===\n");
    let root = microvm::microvm_dir().join("vfs-cache-test");
    let dir_a = root.join("shareA");
    let dir_b = root.join("shareB");
    create_test_tree(&dir_a, size_mb);
    // dir_b: byte-identical COPY (different vnodes) — the non-sharing control.
    let _ = std::fs::remove_dir_all(&dir_b);
    assert!(
        sh(&format!("cp -R {} {}", shq(&dir_a), shq(&dir_b))),
        "copy tree"
    );
    let _ = sh("sync && purge 2>/dev/null || true");
    std::thread::sleep(Duration::from_secs(2));

    let base = vm_stat_snap();
    print_snap("baseline", base);

    // --- VM#1: mount shareA, read all ---
    let mut vm1 = boot_reader("vfsc-1", ram_mb, Some(&dir_a), None, READER_INIT);
    let after1 = vm_stat_snap();
    print_snap("after VM#1 (shareA)", after1);
    println!(
        "  → VM#1 XPC footprint {:.0} MB · file-backed Δ {:+.0} MB · anon Δ {:+.0} MB\n",
        vm1.footprint(),
        after1.file_mb - base.file_mb,
        after1.anon_mb - base.anon_mb
    );

    // --- VM#2: mount the SAME shareA, read the SAME files ---
    let mut vm2 = boot_reader("vfsc-2", ram_mb, Some(&dir_a), None, READER_INIT);
    let after2 = vm_stat_snap();
    print_snap("after VM#2 (SAME shareA)", after2);
    let file_delta_shared = after2.file_mb - after1.file_mb;
    let anon_delta_shared = after2.anon_mb - after1.anon_mb;
    println!(
        "  → VM#2 XPC footprint {:.0} MB · file-backed Δ {:+.0} MB · anon Δ {:+.0} MB\n",
        vm2.footprint(),
        file_delta_shared,
        anon_delta_shared
    );

    // --- Control VM#3: mount shareB (identical bytes, DIFFERENT vnodes) ---
    let mut vm3 = boot_reader("vfsc-3", ram_mb, Some(&dir_b), None, READER_INIT);
    let after3 = vm_stat_snap();
    print_snap("after VM#3 (COPY shareB)", after3);
    let file_delta_control = after3.file_mb - after2.file_mb;
    println!(
        "  → VM#3 XPC footprint {:.0} MB · file-backed Δ {:+.0} MB (control: different vnodes)\n",
        vm3.footprint(),
        file_delta_control
    );

    println!("================== VERDICT ==================");
    println!("Data set per VM: ~{size_mb} MB");
    println!(
        "VM#2 file-backed Δ (same dir)  : {:+.0} MB  → {}",
        file_delta_shared,
        if file_delta_shared.abs() < (size_mb as f64) * 0.4 {
            "SHARED (host UBC reused across virtio-fs sessions)"
        } else {
            "NOT shared (second copy in host UBC)"
        }
    );
    println!(
        "VM#3 file-backed Δ (diff dir)  : {:+.0} MB  → expected ≈ {size_mb} MB if the metric detects non-sharing",
        file_delta_control
    );
    println!(
        "Guest RAM (anon) per VM        : ~{:+.0} MB  (never shared — each guest caches its own copy)",
        anon_delta_shared
    );

    println!("\n[teardown] stopping VMs…");
    vm1.kill();
    vm2.kill();
    vm3.kill();
    std::thread::sleep(Duration::from_secs(3));
    print_snap("after teardown", vm_stat_snap());
    for id in ["vfsc-1", "vfsc-2", "vfsc-3"] {
        let _ = std::fs::remove_dir_all(microvm::microvm_dir().join(id));
    }
    let _ = std::fs::remove_dir_all(&root);
}

fn cmd_blk(size_mb: u64, ram_mb: u64, clone: bool) {
    let kind = if clone { "APFS clone" } else { "separate dd" };
    println!("=== virtio-blk baseline ({kind}): {size_mb} MB, guest RAM {ram_mb} MB ===\n");
    let root = microvm::microvm_dir().join("vfs-cache-test");
    std::fs::create_dir_all(&root).unwrap();
    let img1 = root.join("data1.img");
    let img2 = root.join("data2.img");
    if clone {
        // Each VM gets its own APFS clone (different vnode, SAME physical blocks).
        let base_img = root.join("data-base.img");
        println!("[setup] {size_mb} MB random raw disk + 2 APFS clones");
        assert!(
            sh(&format!(
                "dd if=/dev/urandom of={} bs=1m count={size_mb} 2>/dev/null",
                shq(&base_img)
            )),
            "make base data disk"
        );
        apfs_vm_clone::clone_or_copy(&base_img, &img1).expect("clone1");
        apfs_vm_clone::clone_or_copy(&base_img, &img2).expect("clone2");
    } else {
        // Two INDEPENDENT random disks (different vnodes AND different physical
        // blocks) — the true "no shared backing" control.
        println!("[setup] 2 × {size_mb} MB independent random disks (different bytes)");
        for img in [&img1, &img2] {
            assert!(
                sh(&format!(
                    "dd if=/dev/urandom of={} bs=1m count={size_mb} 2>/dev/null",
                    shq(img)
                )),
                "make data disk"
            );
        }
    }
    let _ = sh("sync && purge 2>/dev/null || true");
    std::thread::sleep(Duration::from_secs(2));

    let base = vm_stat_snap();
    print_snap("baseline", base);

    let mut vm1 = boot_reader("vfsc-b1", ram_mb, None, Some(&img1), BLK_INIT);
    let after1 = vm_stat_snap();
    print_snap("after VM#1 (clone1)", after1);
    println!(
        "  → file-backed Δ {:+.0} MB · anon Δ {:+.0} MB\n",
        after1.file_mb - base.file_mb,
        after1.anon_mb - base.anon_mb
    );

    let mut vm2 = boot_reader("vfsc-b2", ram_mb, None, Some(&img2), BLK_INIT);
    let after2 = vm_stat_snap();
    print_snap("after VM#2 (clone2, same bytes)", after2);
    let file_delta = after2.file_mb - after1.file_mb;
    println!(
        "  → file-backed Δ {:+.0} MB (second clone = different vnode)\n",
        file_delta
    );

    println!("================== VERDICT (virtio-blk) ==================");
    println!(
        "VM#2 file-backed Δ : {:+.0} MB → {}",
        file_delta,
        if file_delta.abs() < (size_mb as f64) * 0.4 {
            "shared (unexpected for separate clone vnodes)"
        } else {
            "NOT shared — each clone image caches separately in host UBC"
        }
    );

    println!("\n[teardown] stopping VMs…");
    vm1.kill();
    vm2.kill();
    std::thread::sleep(Duration::from_secs(3));
    print_snap("after teardown", vm_stat_snap());
    for id in ["vfsc-b1", "vfsc-b2"] {
        let _ = std::fs::remove_dir_all(microvm::microvm_dir().join(id));
    }
    let _ = std::fs::remove_dir_all(&root);
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let mode = args.get(1).map(String::as_str).unwrap_or("share");
    let size_mb: u64 = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(500);
    let ram_mb: u64 = args.get(3).and_then(|s| s.parse().ok()).unwrap_or(2048);
    match mode {
        "share" => cmd_share(size_mb, ram_mb),
        "blk" => cmd_blk(size_mb, ram_mb, true),
        "blkcopy" => cmd_blk(size_mb, ram_mb, false),
        _ => {
            eprintln!("usage: virtiofs_cache share|blk|blkcopy [size_mb] [ram_mb]");
            std::process::exit(2);
        }
    }
}
