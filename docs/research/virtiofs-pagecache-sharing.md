# virtio-fs host page-cache sharing on macOS VZ — research report

**Date:** 2026-07-06 · **Machine:** Apple M5, 10 core, 24 GB, macOS 26.5.1, APFS
**Branch:** `research/breakthrough-perf` · **Harness:** `src-tauri/examples/virtiofs_cache.rs`
**Kernel:** guest 6.12.95 (`CONFIG_VIRTIO_FS=y`) · **Helper:** `wandroid-vz` (added `--disk`)
**Method:** every number measured LIVE on this machine; re-runnable with the harness.

---

## TL;DR (answers to the research question)

1. **Does macOS VZ share the host page cache across VMs mounting the same
   read-only directory via virtio-fs? → YES.** Two VMs reading the *same* host
   dir added **+34 MB** host file-backed pages for the second VM; a third VM
   reading a byte-identical *copy* (different vnode/extents) added **+452 MB**.
   macOS's unified buffer cache (UBC) is keyed by the file's physical backing,
   so same-directory virtio-fs sessions reuse one host copy.

2. **Does this reduce RAM for the 50-VM density goal? → NO.** The hard per-VM
   cost is **guest RAM (anonymous pages)**, which grew ~**700–750 MB per VM**
   for 500 MB of actively-read data *regardless of virtio-fs vs virtio-blk* —
   each guest caches its own copy in its own allocation. Worse: **virtio-blk
   bypasses the host UBC entirely** (direct I/O — measured +34 MB whether the
   backing was an APFS clone *or* independent bytes), so the current disk-image
   approach already avoids the very host-cache cost that virtio-fs would *add*.

**Bottom line:** virtio-fs page-cache sharing is real but it optimizes a cost
that virtio-blk doesn't pay. It is **not** a RAM-density lever; keep virtio-blk
COW clones. Details, raw data, and the product recommendation below.

---

## 1. Why the measurement splits in two

virtio-fs has **two** caches, and macOS `vm_stat` separates them exactly:

| Cache | `vm_stat` line | Who pays | Shared across VMs? |
|---|---|---|---|
| Host UBC — the virtio-fs server reading the host file to serve the guest | **File-backed pages** | host (reclaimable) | iff same physical backing (vnode/extents) |
| Guest page cache — the bytes delivered into the guest, cached in guest RAM | **Anonymous pages** (inside the VM's XPC process) | host (hard, per-VM) | never |

So the yes/no on "host cache sharing" is the **file-backed delta** when a second
VM reads the same files; the yes/no on "does it save hard RAM" is the
**anonymous delta** per VM. Page size 16384 B; all values below in MB.

---

## 2. Raw data

### 2a. virtio-fs — same dir (share) vs identical copy (control)
`cargo run --example virtiofs_cache -- share 500 2048` (500 MB data, 2 GB guests)

| Step | file-backed Δ | anon Δ | XPC footprint |
|---|---|---|---|
| VM#1 mounts shareA, reads 500 MB | +83 | +751 | 675 MB |
| VM#2 mounts **same shareA**, reads same | **+34** | +701 | 676 MB |
| VM#3 mounts **shareB** (`cp -R` copy, diff vnode), reads | **+452** | +759 | 682 MB |

→ Same-vnode second read costs **~0** host cache (shared); a separate physical
copy costs **~full 500 MB** (not shared). Guest RAM grows **~700 MB every time**.

Natural corroboration: shareB's pages had been written at setup but *evicted*
under the pressure of VM#1+VM#2's ~1.4 GB of guest RAM (file cache is reclaimed
first), so VM#3's read was a true cold populate — exactly the +452 MB expected.

### 2b. virtio-blk — APFS clones vs independent disks
`cargo run --example virtiofs_cache -- blk 500 2048` (2 APFS clones of one base)
`cargo run --example virtiofs_cache -- blkcopy 500 2048` (2 independent random disks)

| Config | VM#1 file-backed Δ | VM#2 file-backed Δ | anon Δ / VM |
|---|---|---|---|
| APFS clones (same blocks) | +35 | +35 | +817 |
| Independent disks (diff blocks) | +34 | +34 | +731 |

→ **Host file-backed barely moves either way** → VZ's virtio-blk attachment does
**not** populate the host UBC (direct/uncached I/O). The disk data lands only in
guest RAM (anon). Clone-vs-copy makes no difference because the host cache isn't
used at all. (The extra ~50–100 MB anon vs virtio-fs is `dd`/block overhead.)

---

## 3. The complete picture

Per 500 MB of actively-read read-only data, two VMs:

| Transport | Host UBC (file-backed, reclaimable) | Guest RAM (anon, hard) | Total host memory touched |
|---|---|---|---|
| virtio-fs, **same** host dir | **1 × 500 MB** (shared) | 2 × ~500 MB | ~1.5 GB |
| virtio-fs, separate copies | 2 × 500 MB | 2 × ~500 MB | ~2.0 GB |
| **virtio-blk** (clone/copy) | **~0** (bypasses UBC) | 2 × ~500 MB | **~1.0 GB** |

Two conclusions fall out:

- **The binding cost is guest RAM (anon), which no transport shares.** This is
  the same lever the RAM-density-50 research found: host RAM ≈ what each guest
  touches, and it's per-VM. virtio-fs does not change it.
- **virtio-blk is the most host-RAM-efficient transport**, because it never
  populates a host-side cache copy. virtio-fs's shareable UBC copy is a cost
  virtio-blk simply doesn't incur — so "sharing" it buys nothing versus today's
  disk-image approach; it only *reduces the penalty of a cost virtio-fs adds*.

---

## 4. Projected impact at scale (10 instances, shared read-only /system)

Suppose a 2 GB Android `/system`, of which each VM actively reads ~800 MB.

| Approach | Host UBC | Guest RAM (the hard cost) | Verdict |
|---|---|---|---|
| virtio-blk COW clones (today) | ~0 | 10 × ~800 MB = ~8 GB | baseline |
| virtio-fs shared /system dir | 1 × 800 MB (shared) + would grow to the full read set | 10 × ~800 MB = ~8 GB | **+~0.8 GB host UBC, same guest RAM** |

virtio-fs would **add** ~0.8 GB of (reclaimable) host UBC and leave the ~8 GB of
hard guest RAM unchanged. Net: **no density win, small host-memory regression.**
The only real virtio-fs upside — no per-instance disk image — is already
delivered ~for free by APFS `clonefile` (D5: 17 GB image clones in 0.2 ms, +0 KB).

---

## 5. Phase 4 (real Android /system via virtio-fs) — analysis & decision

Attempting a real Waydroid VM with `/system` served over read-only virtio-fs was
**de-prioritized after Phases 1–3 answered the question**, for two concrete
reasons:

1. **Predicted-negative outcome.** The synthetic result is transport-general:
   Android's guest would still cache its `/system` working set in guest RAM
   (anon, per-VM, unchanged), while virtio-fs would *add* a host UBC copy that
   virtio-blk avoids. There is no mechanism by which it reduces the hard cost.
2. **Architectural blocker + effort.** Waydroid mounts `/system` *inside* the
   LXC container from `system.img` (a loop/overlay in `container_android`'s boot
   path), not from a guest block device we can swap for a virtio-fs tag. Re-
   plumbing that to mount a host virtio-fs share as the Android system partition
   is a deep change to the Waydroid image pipeline, and `/system` is already
   read-only in Android (so read-only mount yields no behavioral benefit). The
   known write-path caveat (Android needs writable `/data`, `/cache`, overlays)
   would still require virtio-blk for those, i.e. a hybrid with strictly more
   moving parts and, per Phases 1–3, strictly more host memory.

The harness supports a real-Android extension (`--share`/`--disk` are wired in
the helper) if a future need arises; the measurement result would not change the
recommendation.

---

## 6. Recommendation for WAndroid

- **Keep virtio-blk with APFS COW clones** for instance disks. It is the most
  host-RAM-efficient transport (bypasses host UBC), and clonefile already makes
  per-instance ROM ~free. Do **not** migrate `/system` (or the rootfs) to
  virtio-fs for a RAM reason — it would add reclaimable host cache without
  touching the binding guest-RAM cost.
- **The density lever remains guest allocation** (RAM-density-50): 768 MB floor +
  Go-mode + macOS compressor overcommit + the park/wake scheduler. virtio-fs is
  orthogonal to it.
- **Where virtio-fs still earns its place** (unchanged from D2): host-visible
  *shared* data dirs — e.g. a read-only downloads/sideload share mounted into
  many instances — where the goal is *convenience/no-copy file access*, not RAM.
  There the per-vnode UBC sharing is a genuine (if reclaimable) efficiency, and
  the host doesn't pay a disk image at all.

---

## 7. Reproduce

```
cargo run --example virtiofs_cache -- share   500 2048   # host-UBC sharing (same dir vs copy)
cargo run --example virtiofs_cache -- blk      500 2048   # virtio-blk, APFS clones
cargo run --example virtiofs_cache -- blkcopy  500 2048   # virtio-blk, independent disks
```
Metrics come from `vm_stat` (File-backed / Anonymous pages × 16384) + `footprint`
per `com.apple.Virtualization.VirtualMachine` XPC process, before/after each VM.
Helper `--disk <path>` (added this study) attaches an extra virtio-blk device
(`/dev/vdb`); additive, existing callers unaffected.
