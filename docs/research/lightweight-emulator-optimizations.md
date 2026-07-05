# Lightweight Emulator Optimizations — Measured Report (Goal 1)

Machine: Apple M5, 24 GB RAM, macOS 26.5.1. All numbers measured live with
the bundled emulator (37.1.6) + qemu-img 2.12, headless (`-no-window`),
`-gpu host`, settled 15–20 s after `sys.boot_completed`. Footprint =
`vmmap --summary` "Physical footprint"; RSS = `ps rss`.

## TL;DR

- **The "each AVD copies system.img (2 GB)" premise is already false.**
  The emulator mmaps a single read-only `system.img` shared across all
  instances; per-AVD writable state is a qcow2 chain. The real per-clone
  waste was the **userdata overlay** (~1.7–2.5 GB after first boot), which
  the old `clone_avd` copied wholesale.
- **Shipped fix: COW clones.** `qcow2_manager.rs` + rewired `clone_avd`
  freeze the source's userdata overlay into a shared base and give every
  instance a thin delta. Measured: a clone that was a **1711 MB copy is now
  a 95 MB overlay created in 32–58 ms**, and it **boots (11 s) and writes
  in isolation** on the shared base (density example, 6/6 checks).
- **RAM is the real density wall, and it does NOT shrink with these disk
  wins.** A booted instance costs ~4.2–4.5 GB physical footprint regardless
  of the guest `hw.ramSize` (see below). virtio-balloon does not help on
  this QEMU build. **20–40 instances on 16 GB is not reachable with the
  QEMU/AOSP full image** — that is the motivation for Goal 2.

## Disk: what actually happens today

`qemu-img info` on a booted AVD's `userdata-qemu.img.qcow2`:

```
virtual size: 8.0G ; disk size: 2.5G
backing file: userdata-qemu.img (qcow2, ~8 MB)   ← per-AVD init
```

- `system.img` (3.1 GB for API 33, 8 GB for API 37 ps16k) is referenced
  read-only from the shared `system-images/…` dir — never copied per AVD.
- `vendor.img`, `kernel-ranchu`, `ramdisk.img` likewise shared read-only.
- Writable per-AVD: `userdata-qemu.img.qcow2` (the growth), plus small
  `cache.img.qcow2`, `encryptionkey.img.qcow2`.

### COW clone design (implemented — `qcow2_manager.rs`)

A frozen base with children must never be written again. `clone_avd` now:

1. Freezes the source's live `userdata-qemu.img.qcow2` into
   `~/Library/Application Support/WAndroid/base-images/<src>-userdata.qcow2`
   (rename, then `qemu-img rebase -u` so its backing ref points at a copied
   ~8 MB init file, not the deletable AVD dir).
2. Gives the source a fresh empty overlay at its original filename (COW).
3. Creates the clone's own empty overlay on the same base.

Result (density example, live):

| Metric                      | Old (full copy)     | New (COW overlay)      |
| --------------------------- | ------------------- | ---------------------- |
| Clone dir size              | 1711 MB             | **95 MB**              |
| Clone time                  | seconds (I/O bound) | **32–58 ms**           |
| Clone boots on shared base  | —                   | **yes, 11 s**          |
| Writes isolated from source | —                   | **yes**                |
| Post-boot delta vs base     | —                   | 131 MB vs 1624 MB base |

Chain integrity is verified with `verify_chain` (magic + backing existence);
`flatten` (`qemu-img convert`) detaches a clone when the base must be
deleted. Rollback on every failure path leaves the source AVD bootable
(validated by injecting a mid-freeze failure during development).

## RAM: measured, and why it's the ceiling

| Config                     | Guest `hw.ramSize` | Host footprint                           |
| -------------------------- | ------------------ | ---------------------------------------- |
| Default                    | 2048 MB            | **4428 MB RSS**                          |
| Reduced                    | 1024 MB            | 4446 MB RSS                              |
| + `-device virtio-balloon` | 1024 MB            | 4366 MB RSS (no meaningful change)       |
| swiftshader (SW GPU)       | 1024 MB            | 4.5 G footprint                          |
| Marginal 2nd instance      | 1024 MB            | **~2.6 GB additional** free RAM consumed |

Findings:

1. **Lowering `hw.ramSize` from 2048→1024 barely moved host memory**
   (4428→4446 MB). The footprint is dominated by the gfxstream/QEMU
   process, JIT/TCG translation caches, graphics buffers and mmapped image
   pages — not by the guest RAM ceiling.
2. **virtio-balloon: no win here.** Adding `-device virtio-balloon` changed
   the footprint by <2 %. This emulator's QEMU fork does not auto-inflate
   the balloon, and there is no guest balloon daemon returning pages; it
   would need explicit `balloon <n>` monitor commands + a cooperating guest,
   which the Android images don't run. Not worth shipping.
3. **Software rendering (swiftshader) did not reduce memory** (it was
   marginally higher) and is much slower — not a density lever.
4. **Marginal cost of a 2nd instance ≈ 2.6 GB** of real system memory
   (first instance dropped free+inactive by 2.86 GB, second by 2.65 GB).
   Extrapolated: ~5 instances saturate 16 GB before swap. **20–40 is not
   reachable** with full AOSP + Play images this way.

### Android Go / low_ram image

Not available through the official arm64 Google Play channel: `sdkmanager`
lists no `…google_apis_playstore…` Go/low_ram arm64 system image (Go images
are OEM/AOSP artifacts, and bundling a self-built AOSP low_ram image is a
large, separately-licensed effort). A `ro.config.low_ram=true` build would
trim guest-side zygote/cache pressure, but per the measurements above the
host footprint is process/graphics-bound, so the expected host-RAM win is
modest (single-digit hundreds of MB, not a 2× density change). Documented
as not worthwhile for v1.5; revisit only if we ship our own AOSP image.

## Recommendation for Goal 1

Ship the **COW clone** work in v1.5 — it is a real, verified win (disk +
clone-latency, enables snapshot-style templates) with zero new
dependencies. Do **not** rely on balloon/low_ram/RAM-size to hit high
instance counts; the QEMU/full-image path plateaus at ~4–5 concurrent
instances on 16 GB. High density (20–40) requires a fundamentally lighter
runtime — Goal 2.
