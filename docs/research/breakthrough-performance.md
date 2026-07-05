# Breakthrough performance — microVM engine research (D1–D5)

**Date:** 2026-07-05 · **Machine:** Apple M5, 10 cores, 24 GB, macOS 26.5.1 (Darwin 25.5.0), APFS
**Guest kernel:** custom 6.12.95 (`build-kernel-android.sh`) — binder + vkms + FUSE + **virtio-fs + vsock + zram** (this research added the last three)
**Method:** every number below was measured live on this machine against real VMs (no theory). Benchmarks are `cargo run --example …` and re-runnable.

Baseline before this work: cold boot ~44 s to Android-ready, ~2 GB alloc/instance,
virtio-blk with full sync, adb over NAT TCP, full-copy provisioning (qcow2-free already).

---

## Executive summary

| Direction             | Result (measured)                                                                                                                                          | Verdict                             |
| --------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------- | ----------------------------------- |
| **D1 VZ snapshot**    | cold boot 43.8 s → **restore 739 ms** to adb-ready (**59×**); state file 503 MB for a 2 GB VM                                                              | ✅ ship first                       |
| **D5 APFS clonefile** | 17 GB image clone **0.2 ms**, +0 KB disk (COW); byte copy 5.5 s (**~28 000×**)                                                                             | ✅ already load-bearing; formalized |
| **D2 I/O**            | fsync-heavy path (Android's real pattern): **15×** via `--disk-sync none` on existing virtio-blk; **23×** via virtio-fs; seq I/O is GB/s-class either way  | ✅ one-flag win                     |
| **D4 adb/VSOCK**      | push **4.2×** (102→427 MB/s), shell latency tie (adb client floor ~8.5 ms), **immune to DHCP IP churn**                                                    | ✅ reliability win                  |
| **D3 balloon+zram**   | balloon inflates guest-side but host footprint does NOT shrink (2 096 MB flat) — **dead end on macOS 26.5**; zram works → the lever is smaller allocations | 🔴 balloon no / 🟢 zram yes         |

The two compose: **snapshot restore (D1) + clonefile disk freeze (D5)** is the
"instant device" product story — pause→save on app quit, sub-second resume on
next launch, per instance.

---

## D1 — VZ machine-state snapshots (instant boot)

**API:** `saveMachineStateToURL` / `restoreMachineStateFromURL` (macOS 14+),
driven through the extended `wandroid-vz` helper (control UNIX socket:
`pause / resume / save <path> / balloon <mb> / vsock-listen / status / stop`).
There is no crate for this (`apple_virt` isn't on crates.io) — the bundled
ObjC helper is ours, so extending it was the whole integration surface.

**Measured (examples/fast_boot.rs, real Android 13 Waydroid lab VM, 2 GB/5 vCPU):**

| Step                              | Time          |
| --------------------------------- | ------------- |
| rootfs APFS clone                 | 0–1 ms        |
| cold boot → `START_DONE`          | 43 781 ms     |
| cold boot → adb ready             | **43 837 ms** |
| `pause`                           | 5 ms          |
| `save` (state file 503.3 MB)      | 775 ms        |
| disk freeze (clonefile)           | 0 ms          |
| restore → resumed (fresh process) | 616 ms        |
| restore → **adb ready total**     | **739 ms**    |
| **speedup**                       | **59.3×**     |

Restored guest verified functional: `sys.boot_completed=1`, `input tap` works,
`screencap` returns a PNG, wayvnc :5900 accepting. Repeat restore: 913 ms.
Tiny-guest control: 512 MB Linux VM → 23 MB state, restore 151–235 ms.

**Requirements discovered (all verified by forcing the failure):**

1. **Identical config or "invalid argument":** the VZ machine identifier
   (`VZGenericMachineIdentifier`) **and** the NIC MAC must match the saved VM
   exactly. The helper persists both under `--state-dir` (machine-id.bin,
   mac.txt). Changing either one fails the restore.
   → **Consequence: one golden snapshot cannot fork into N simultaneous
   instances.** The product model is **per-instance snapshots**: first start
   pays the cold boot once, every later start is sub-second.
2. **State file ↔ disk pairing:** the memory image assumes the disk exactly as
   it was at `pause`. Restoring against a dirtied disk is undefined — always
   re-clone the frozen disk over the live one before restore (clonefile makes
   this free).
3. **Guest clock freezes** for the suspend duration (measured 74 s skew after
   74 s suspended). Android in-LXC shares the VM-host kernel clock, so fixing
   the VM host clock post-restore fixes Android — a vsock control agent (D4
   infrastructure) is the designed mechanism; not yet implemented.
4. State file size ≈ resident pages, not allocation (503 MB for a 2 GB VM
   idling at ~1.7 GB guest-committed) — snapshots of bigger VMs stay
   proportional to what's actually used.
5. `validateSaveRestoreSupportWithError` (printed by the helper at boot)
   passes with our full device set: virtio-blk (incl. custom sync modes),
   NAT net, rng, balloon, vsock, console **and virtio-fs** — no device we use
   blocks snapshots.
6. adb reconnects over TCP to the same IP (same MAC → same NAT DHCP lease);
   frozen TCP connections die and a fresh `adb connect` succeeds (~120 ms).

## D5 — APFS clonefile for VM images

`core/apfs_vm_clone.rs`: `clonefile(2)` FFI + honest fallback (`clone_or_copy`)

- `supports_clone` probe (clones a 1-byte file and reads errno — beats parsing
  mount tables). `cp -c` was already used ad hoc for instance creation; this
  makes it a first-class, benchmarked primitive.

**Measured (examples/apfs_clone.rs, real base image — 17.2 GB logical / 4.18 GB allocated):**

| Op                                        | Time                                        |
| ----------------------------------------- | ------------------------------------------- |
| clonefile                                 | **0.2 ms**                                  |
| second clone (container free-space delta) | 0.1 ms, **+0 KB**                           |
| `std::fs::copy`                           | 0.1 ms (macOS fcopyfile clones on APFS too) |
| `dd` true byte copy                       | 5 535 ms                                    |
| **clonefile vs byte copy**                | **~28 000×**                                |

COW independence verified (write to clone; source unchanged). Limitations:
same-APFS-volume only (EXDEV across volumes, ENOTSUP on ExFAT/SMB) — the
fallback keeps external-drive installs correct, just slower.

## D2 — I/O: virtio-fs vs virtio-blk, and the sync-mode discovery

**Measured (examples/virtiofs_bench.rs — minimal guest, no Android noise; 1 GB
sequential + 300 × create-4k-write-fsync; virtio-blk target = APFS-cloned ext4
image, virtio-fs target = host APFS dir):**

| Workload             | virtio-blk (default) | virtio-fs         | virtio-blk `--disk-sync none` |
| -------------------- | -------------------- | ----------------- | ----------------------------- |
| seq write 1 GB       | 3.2 GB/s             | 2.5 GB/s          | **4.5 GB/s**                  |
| seq read 1 GB        | 3.4 GB/s             | 4.2 GB/s          | 2.1 GB/s¹                     |
| create+4k+fsync ×300 | **108 ops/s**        | 2 500–2 727 ops/s | **1 667 ops/s**               |

¹ single-run variance; reads sit in the multi-GB/s band on every config.

**The real finding:** sequential throughput was never the problem — everything
is NVMe-class. The killer is **fsync**, which Android does constantly (SQLite
journals for every app, settings, package manager). On default virtio-blk each
guest fsync forces a synchronizing flush of the 17 GB backing file on APFS
(~9 ms → 108 ops/s). Two measured escapes:

- **`--disk-sync none` (VZDiskImageSynchronizationMode) on the existing
  virtio-blk path: 15.4×** on the fsync metric, one flag in the helper, no
  storage rework. Durability tradeoff: a host crash can lose recent writes —
  acceptable for disposable instance disks; keep `full` for the base image
  during provisioning.
- **virtio-fs: 23–25×** on the same metric (guest fsync maps to a cheap host
  `fsync(2)`), plus architectural perks (host-visible data dirs, no sparse
  17 GB images). Costs: a FUSE hop on every op, and Waydroid/LXC would need
  its images dir re-plumbed — a much bigger change.

virtio-fs requires `CONFIG_VIRTIO_FS` (in the 6.12.95 kernel now) and mounts
with `mount -t virtiofs <tag> <dir>`. **Snapshots remain supported with
virtio-fs attached and with sync-mode overrides** (validate passes; boot log
proof in the bench).

The original "3–5× I/O" target is exceeded on the metric that actually gates
Android responsiveness (fsync path, 15–25×); it was already saturated on the
metric that doesn't (sequential, ~GB/s).

## D4 — adb over VSOCK

Guest kernel now has `CONFIG_VSOCKETS`/`CONFIG_VIRTIO_VSOCKETS`;
`android-start.sh` runs a guarded `socat VSOCK-LISTEN:5555,fork → adbd`
(no-op on old kernels — checks `/dev/vsock`). Host side: the helper's
`vsock-listen <tcp> <vsock>` command opens 127.0.0.1:<tcp> and bridges each
connection to the guest vsock port — the bridge must live in the helper
because VZ vsock connections only exist through the owning `VZVirtualMachine`
object (`VZVirtioSocketConnection` hands us an fd; two pump threads per
connection). `core/vsock_adb_proxy.rs` orchestrates and returns an endpoint
`adb connect` accepts.

**Measured (examples/vsock_adb.rs — same VM, both transports, 256 MB payload):**

| Metric                        | TCP (NAT) | VSOCK        | Δ        |
| ----------------------------- | --------- | ------------ | -------- |
| `adb shell echo` median (30×) | 8.6 ms    | 8.5 ms       | tie      |
| `adb push`                    | 102 MB/s  | **427 MB/s** | **4.2×** |
| `adb pull`                    | 732 MB/s  | 804 MB/s     | 1.1×     |

Honest read: the shell-latency floor is the adb client/server itself, not the
transport — "zero-latency adb" is not achievable by swapping transports. The
wins are **bulk transfer (APK installs, file pushes: 4.2×)** and
**architecture**: no NAT DHCP dependency, so endpoints survive guest IP churn
(observed in production earlier the same day: an instance silently moved
.135→.136 and orphaned every saved endpoint), and the socat-TCP wedge in the
guest stops being on the critical path. VSOCK is also the natural channel for
a post-restore control agent (clock fix, D1 §3).

## D3 — balloon + zram (host RAM per instance)

Setup: `VZVirtioTraditionalMemoryBalloonDevice` was already configured;
the helper's `balloon <mb>` command sets `targetVirtualMachineMemorySize`.
zram: kernel now has `CONFIG_ZRAM(+LZO/ZSTD backends)`; `android-start.sh`
activates a 1 GB lzo-rle zram swap when `/dev/zram0` exists.
Host RSS attribution: guest memory lives in per-VM
`com.apple.Virtualization.VirtualMachine` XPC processes (launchd children) —
each lab's XPC pid is attributed by pid set-difference around its boot.

**Measured:**

3 × 2 GB idle Android instances (examples/balloon_bench.rs, RSS of helper+XPC):

|                                   | per instance                                       |
| --------------------------------- | -------------------------------------------------- |
| baseline (idle, zram on)          | 3 165 MB RSS                                       |
| after `balloon 1024`, 60 s settle | 3 213 MB RSS (−2% — noise)                         |
| Android under deflation           | still responsive (Settings launches in 594–729 ms) |

Controlled A/B on a single VM (footprint = macOS phys_footprint, the metric
that actually drives memory pressure; RSS includes reclaimable pages):

|                       | RSS      | footprint    |
| --------------------- | -------- | ------------ |
| before balloon        | 3 121 MB | **2 096 MB** |
| balloon→1024 MB, 45 s | 3 210 MB | **2 096 MB** |
| 90 s                  | 3 211 MB | **2 096 MB** |

Guest-side proof that the balloon itself works (1 GB minimal guest, android
kernel): `virtio_balloon` bound; `balloon 384` → guest MemFree 897 → 259 MB.
(The base `guest-kernel` lacks CONFIG_VIRTIO_BALLOON — only the android kernel
has the driver.)

**Honest conclusion: the traditional VZ balloon is a dead end for host-RAM
reclaim on macOS 26.5.** The guest cooperates (inflates, hands pages back),
but the host's footprint does not shrink — VZ does not return the ballooned
pages to macOS in any accounting we could observe (footprint, RSS, 90 s).
The `<500 MB/instance` target is NOT achievable this way.

What actually moves RAM/instance on VZ (measured levers):

- **Footprint tracks touched pages, not allocation** — a 2 GB-alloc idle
  Android instance costs ~2.1 GB footprint (~3.1 GB RSS incl. reclaimable).
  The lever is allocating less.
- **zram now works** (kernel 6.12.95; `ZRAM_ON=[lzo-rle]` at boot, 1 GB swap):
  compressed swap gives a smaller-alloc guest the headroom it lacks. Follow-up
  (not yet measured): default Lightweight instances at 1 024–1 536 MB + zram
  instead of 2 048 MB, expected ~1.2–1.6 GB footprint/instance.
- **Snapshots make allocation changes cheap** (D1): resizing means one cold
  boot at the new size, then sub-second restores thereafter.

## Integration roadmap (ranked: improvement × stability ÷ effort)

1. **`--disk-sync none` for instance disks** (D2) — one helper flag + one
   argv in `microvm::start`. 15× on Android's dominant I/O pattern. Zero new
   architecture. _Do first._
2. **Snapshot suspend/resume** (D1+D5) — on instance stop: `pause → save →
freeze disk`; on start: restore if a snapshot exists, else cold boot + save
   after first ready. Product effect: every device start after the first is
   **<1 s** instead of ~44 s. Needs: per-instance state dir (already), stale-
   snapshot invalidation (kernel/initrd/rootfs hash), clock re-sync hook.
   _The headline feature._
3. **adb over VSOCK** (D4) — keep TCP as fallback, prefer vsock endpoint when
   the kernel supports it. Kills the IP-churn failure class; 4× faster APK
   installs. Also carries the post-restore control agent.
4. **Smaller default allocations + zram** (D3) — zram is live on the new
   kernel; measure 1 024–1 536 MB Lightweight instances (expected ~1.2–1.6 GB
   footprint vs ~2.1 GB today). Snapshots (D1) make trying sizes cheap.
5. **virtio-fs** (D2) — not for the rootfs yet; first use: replace `adb push`
   for large sideloads (share a downloads dir read-only). Full data-dir
   migration only if the FUSE-hop cost proves acceptable under real app load.

### Non-goals / dead ends mapped

- **Balloon-based host-RAM reclaim: dead end** — guest inflates, macOS
  footprint never drops (controlled A/B, 90 s, macOS 26.5).
- Golden-snapshot forking to N instances: **impossible** (machine-id+MAC
  identity is enforced by restore) — per-instance snapshots instead.
- "Zero-latency" adb shell: floor is the adb client (~8.5 ms), not transport.
- Sequential-I/O tuning: already NVMe-class; optimizing it buys nothing
  user-visible.

### Open issues for productization

- adb transport occasionally reports `device offline`/`not found` after
  repeated restores of one snapshot + an `adb kill-server` (guest NETWORK
  stays fine — ping 0.19 ms). Reproduce + fix before shipping D1; the vsock
  transport (D4) may make this moot.
- Guest clock skew after restore needs the vsock control agent (designed).
- `--disk-sync none` durability: keep `full` while provisioning the base
  image; instance disks only.
