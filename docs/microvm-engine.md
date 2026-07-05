# The Lightweight (microVM) engine — system architecture

**Status:** production, WAndroid v0.4.0 · **Platform:** macOS Apple Silicon,
macOS 14+ (developed/verified on macOS 26.5.1, Apple M5, 24 GB).

This is the authoritative reference for how WAndroid runs real Android inside a
macOS Virtualization.framework (VZ) Linux microVM. **As of v0.4.0 this is the
only engine** — the former Standard engine (QEMU Android Emulator, with Google
Play) was removed to cut the app from ~9.5 GB to ~130 MB; §2 records why scrcpy
/ the emulator path did not fit. Every number and behaviour below was measured
live; the reproducible benchmarks live in
`docs/research/breakthrough-performance.md` and `src-tauri/examples/`.

---

## 1. What it is, in one picture

```
 macOS host                                    │ VZ Linux guest (custom 6.12.95 kernel)
 ───────────────────────────────────────────── │ ──────────────────────────────────────
 WAndroid.app (Tauri: Rust + React)            │  PID 1 = android-start.sh
   core/microvm.rs      ── spawns ──────────────┼─▶ wandroid-vz (VZ helper, this process
   core/container_android.rs                    │      IS the VM)  ── boots ──▶ kernel
   core/snapshot_manager.rs                     │  sway (wlroots, pixman, GPU-less)
   core/vnc_video.rs (RFB→JPEG)                 │    └ wayvnc :5900  ◀── Waydroid draws
   core/vsock_adb_proxy.rs                      │  Waydroid LXC = Android 13 (VANILLA)
   commands/*.rs  ◀── IPC ──  React UI          │    └ adbd :5555
                                                │  socat: vsock 5555→adbd, 5900→wayvnc
        host ⇄ guest channels:                  │
        • VSOCK  (adb + display)  ── no IP ──────┼─▶ /dev/vsock  (primary)
        • NAT TCP (fallback)      192.168.64.x ──┼─▶ eth0        (fallback)
        • serial console (boot log + IP)  ───────┼─▶ hvc0
        • control UNIX socket (pause/save/…) ────┼─▶ (helper only)
```

One VZ helper process **is** one Android device. The helper (`wandroid-vz`, a
small Objective-C binary, ad-hoc signed with only
`com.apple.security.virtualization`) owns the `VZVirtualMachine`; everything
else host-side — kernel prep, disk cloning, lifecycle, console watching, IP
discovery, snapshots — is pure Rust.

## 2. Why not scrcpy / the Standard emulator path

Verified dead-ends (see `microvm-display-no-encoder` research):

- **Waydroid has no working H.264 encoder.** VANILLA ships no OMX HAL, its
  vintf still declares `IOmxStore` (so `MediaCodecList` blocks 10 s ×∞), and
  the software C2 AVC encoder won't instantiate. scrcpy/screenrecord hang
  before frame 1. `screencap` works but is minutes/frame. → **scrcpy over
  Waydroid is the wrong architecture.** We capture at the compositor instead.
- **No GPU 3D.** VZ Linux guests get no host-GPU passthrough (only QEMU's
  virtio-gpu does). Rendering is software (pixman via wlroots). CPU-bound; fine
  for apps/automation, slow for heavy 3D.

## 3. Boot pipeline (`container_android::start`)

1. **Rootfs**: each instance is an APFS `clonefile` of the shared provisioned
   base (`clone_base_rootfs`) — instant, copy-on-write, ~0 disk until written
   (17 GB image clones in 0.2 ms; see D5). Base = Debian + Waydroid + the
   Android 13 image, provisioned once (~20-40 min in a builder VM).
2. **initrd**: `build_android_initrd` packs the base busybox initramfs +
   `SWITCH_ROOT_INIT` + `android-start.sh` + the host adb public key.
3. **Kernel**: custom ARM64 6.12.95 (`build-kernel-android.sh`) with binder +
   binderfs + ext4/overlay + **DRM_VKMS** (virtual GPU for wlroots) + **FUSE**
   (external storage) + **virtio-fs + VSOCK + ZRAM** (the v0.4.0 additions).
4. **Spawn** the helper with the disk + control socket + state dir +
   `--disk-sync none` (§7). The helper streams the guest console to a log file.
5. `android-start.sh` runs as **PID 1** after switch_root (NOT a chroot — LXC's
   pivot_root needs the real root, or zygote's FD allowlist rejects
   system_server). It mounts /dev/shm, /dev/fuse, cgroup2, binderfs; brings up
   sway → Waydroid container → `show-full-ui` → wayvnc; re-asserts the default
   route (Android's ConnectivityService often fails to program it); prints
   `GUEST_IP`, `ANDROID_ADB`, `VSOCK_ADB_UP`, `VSOCK_VNC_UP`, `START_DONE`.
6. **Console watcher** (`microvm::watch_console`) parses the IP and flips
   `booted` on `START_DONE` (or `restored+resumed` for a snapshot restore).
7. **adb attach** (`attach_adb`): prefer VSOCK, fall back to TCP (§6).

Cold boot: ~35-45 s to adb-ready. A **supervisor loop** in android-start.sh
keeps socat/adbd/wayvnc alive and resyncs the clock after a snapshot restore
(§5 clock guard) — but never re-runs `show-full-ui` (doing so churned SystemUI
and auto-slid the notification shade).

## 4. Display — compositor capture over VSOCK

Android's hwcomposer draws into **sway** (wlroots, `WLR_RENDERER=pixman`, runs
as unprivileged user `wl`; needs the vkms `/dev/dri/card0` and `/dev/shm`).
`waydroid show-full-ui` maps the whole screen as one sway window. **wayvnc**
serves it as RFB on `:5900`.

Host side (`core/vnc_video.rs`): a hand-written **RFB 3.8 client** (security
None, RAW + DesktopSize encodings) keeps a full RGBA framebuffer and
**JPEG-encodes each changed frame** (packet kind 4) onto a Tauri channel; the
React `EmbeddedDisplay` renders it via `createImageBitmap`→canvas (no
WebCodecs). Measured ~40 fps at 768×1024 during continuous scroll; idle
instances send no frames, so the grid view is cheap.

**Transport (v0.4.0):** `start_screen_stream` builds a candidate list —
**`127.0.0.1:<port>` forwarded to guest vsock:5900 first**, `<vm_ip>:5900` TCP
second — and `vnc_video::start_stream` tries them in order. This is because a
reinstalled app bundle (new ad-hoc CDHash) silently loses its macOS
**Local-Network** TCC grant, so connecting to the guest IP fails with
`EHOSTUNREACH` ("No route to host") while the guest is perfectly healthy.
localhost/vsock never touches the IP stack, so the display works regardless.
Guest side: `socat VSOCK-LISTEN:5900 → wayvnc` (supervisor-revived).

Portrait: vkms advertises only landscape modes, so android-start.sh sets
`output Virtual-1 transform 90` **before** Waydroid boots → Android reads the
rotated geometry as 768×1024 portrait.

## 5. Input — live real-touch injection

The wayvnc pointer is a **mouse**, and Waydroid does not scroll on a mouse
drag (it selects text / pulls the shade). So microVM touch is injected as a
**real touchscreen** via adb `input motionevent DOWN|MOVE|UP`, streamed **live
per pointer event** (not buffered until release). Verified: successive
invocations chain into one continuous gesture that scrolls and keeps fling
momentum; a DOWN+UP is a clean tap.

`commands/stream.rs::send_touch_event` serialises events per instance
(`touch_lock`) since the frontend fires them without awaiting, and self-heals
ordering (an orphan MOVE synthesises a DOWN; a stale DOWN is closed first).
This replaced an earlier buffer-until-release design that caused deferred
scrolling and made game inventory taps register as swipes.

## 6. adb transport — VSOCK first, TCP fallback

`attach_adb` (in `container_android`) prefers a **VSOCK** channel: the helper's
`vsock-listen <tcp> <vsock>` control command opens `127.0.0.1:<port>` and
bridges each connection to guest **vsock:5555** (→ `socat` → adbd). The bridge
MUST live in the helper — `VZVirtioSocketConnection`s only exist inside the
VM-owning process. Falls back to `<vm_ip>:5555` TCP for kernels without vsock.

Why VSOCK is the default (measured, D4):

- **No NAT/DHCP dependency** — endpoints survive guest IP churn (observed live:
  a VM silently moved .135→.136 and orphaned every saved TCP endpoint).
- `adb push` **4.2× faster** (427 vs 102 MB/s). Pull 1.1×. Shell-command
  latency is a tie (~8.5 ms — the floor is the adb client, not the transport).

**adb-server self-heal:** macOS can deny a _long-lived_ adb server's
local-network sockets ("No route to host") while a fresh server connects fine;
`wait_adb_boot_completed` restarts the server once at half-timeout to recover.

## 7. Storage & I/O

- **External storage** needs FUSE: `CONFIG_FUSE_FS=y` in the kernel **and** the
  `/dev/fuse` node (mknod 10:229) created on the VM host and bind-mounted into
  the Waydroid LXC. Without the node, vold logs "Failed to open /dev/fuse",
  `/sdcard` is unmountable, and APK downloads / the Files page fail.
- **Instance disks run `--disk-sync none`** (`VZDiskImageSynchronizationMode`):
  guest fsync no longer forces an APFS flush of the backing image →
  fsync-heavy Android I/O (SQLite everywhere) is **~15× faster**. Instances are
  disposable APFS clones, so a _host_ crash can lose recent writes — acceptable;
  the base image is always provisioned with full sync.
- Sequential I/O is NVMe-class (~3-4 GB/s) on virtio-blk regardless; it was
  never the bottleneck. virtio-fs (23× on fsync) is available in the kernel but
  not yet used for the rootfs — earmarked for host-visible share dirs.

## 8. Snapshots — sub-second suspend/resume (the headline feature)

`core/snapshot_manager.rs`, on top of VZ `saveMachineStateToURL` /
`restoreMachineStateFromURL` (macOS 14+):

- **Save** = `pause` → `save <state>` → APFS-freeze the disk (clonefile) → write
  `meta.json`. Never leaves a paused VM or a half-snapshot (cleans up on error).
- **Restore** = re-freeze the live disk from the snapshot's copy → relaunch the
  helper with `--restore` → wait for `restored+resumed` → reattach adb.
- A snapshot is the **pair** {`vm.vzstate`, `disk.img`} + meta, under
  `<microvm>/<vm_id>/snapshot/`.

**Hard requirements (each verified by forcing the failure):**

- Restore needs the **identical** `VZGenericMachineIdentifier` **and** MAC —
  both persisted under `<vm_id>/vzstate/` by the helper's `--state-dir`; either
  mismatch fails restore with "invalid argument". **Consequence: one golden
  snapshot cannot fork into N instances** → snapshots are per-instance (first
  start pays the cold boot once, every later start is sub-second).
- The memory image pairs with the disk **exactly** as frozen — always re-clone
  before restore (clonefile makes this free).
- The **guest clock freezes** for the suspend duration; the supervisor's clock
  guard resyncs it from an HTTP `Date` header on resume.
- **Staleness:** `meta.signature` = kernel + android-start.sh (size, mtime) +
  RAM identity. Any change (an app update, a RAM preset change) → restore
  refuses, deletes the stale snapshot, and the caller cold-boots.

**Product wiring** (`commands/devices.rs`, Settings toggle `fast_snapshot`,
default on): **stop** → suspend (save + power off); **start** → restore if a
fresh snapshot exists, else cold boot + a background post-boot save. Instance
cards show "⚡ Snapshot ready".

Measured: cold boot 36-44 s → **restore 0.9-1.0 s to a working adb (37-59×)**;
state file ≈ resident pages (~0.5 GB for a 1.5 GB VM).

## 9. RAM model

- Host cost ≈ **guest allocation + ~50 MB** VZ overhead (footprint), because VZ
  commits lazily and Android grows into its allocation. Measured: 1536 MB VM →
  1585 MB footprint; 2048 → 2096.
- Default **1.5 GB** with in-guest **zram** (lzo-rle compressed swap, enabled by
  android-start.sh on the new kernel) keeps low-RAM instances stable. Presets:
  1 / 1.5 / 2 / 4 GB.
- **Ballooning is a dead end on macOS 26.5**: the guest inflates and hands pages
  back, but VZ never returns them to macOS (footprint flat across a 90 s A/B).
  Lower allocations + zram is the supported density lever, not the balloon.
- The dashboard's reserved-RAM estimate uses **+256 MB** for microVM (vs
  +1024 MB for QEMU's gfxstream overhead).

## 10. The `wandroid-vz` helper control protocol

A line-based UNIX socket (`--ctl <path>`; path kept short — AF_UNIX `sun_path`
is 104 bytes). Commands reply `ok[ info]` / `err <msg>`:

| Command                      | Effect                                                    |
| ---------------------------- | --------------------------------------------------------- |
| `status`                     | `ok state=<n>` (VZVirtualMachineState)                    |
| `pause` / `resume`           | idempotent VM pause/resume (macOS 14+ for pause)          |
| `save <path>`                | write machine state (rest-of-line = path, spaces ok)      |
| `balloon <mb>`               | set `targetVirtualMachineMemorySize` (researched; unused) |
| `vsock-listen <tcp> <vsock>` | bridge `127.0.0.1:<tcp>` → guest vsock port               |
| `stop`                       | clean power-off                                           |

Launch flags (backward-compatible with the original 5/6 positional args):
`--ctl`, `--state-dir`, `--restore <state>`, `--share tag=dir` (virtio-fs),
`--disk-sync full|fsync|none`.

## 11. Verification status (live, v0.4.0)

- **Farm stress** (`examples/farm_test.rs`, N=10 alongside 3 user VMs = 13 VMs):
  cold boot 10/10 (adb + RFB-over-vsock each), 1.54 GB/instance, suspend-all
  9.3 s (RAM returned to baseline), **parallel restore-all 5.0 s**, 10/10 soak
  pokes pass, clean teardown. **0/10 failures.**
- **GUI** (real app, this session): 3 Lightweight devices booted from the
  Instances page, all three **live-streaming in the Display grid at 16-18 fps**
  (browsers rendering Ngọc Rồng Online + Google) with **Sync across 3 machines**
  active — the vsock display path working end-to-end with no "No route to host".
- Engine unit tests: 77 pass; clippy 0 warnings; tsc/eslint/prettier clean.

## 12. Key source map

| Concern                         | File                                                                                                         |
| ------------------------------- | ------------------------------------------------------------------------------------------------------------ |
| VM lifecycle, registry, restore | `src-tauri/src/core/microvm.rs`                                                                              |
| Android boot, adb attach, perf  | `src-tauri/src/core/container_android.rs`                                                                    |
| Snapshots                       | `src-tauri/src/core/snapshot_manager.rs`, `core/fast_boot.rs`                                                |
| APFS COW clone                  | `src-tauri/src/core/apfs_vm_clone.rs`                                                                        |
| Display (RFB→JPEG)              | `src-tauri/src/core/vnc_video.rs`                                                                            |
| adb over vsock                  | `src-tauri/src/core/vsock_adb_proxy.rs`                                                                      |
| Stream + live input             | `src-tauri/src/commands/stream.rs`                                                                           |
| Snapshot / device commands      | `src-tauri/src/commands/{snapshot,devices}.rs`                                                               |
| VZ helper (ObjC)                | `src-tauri/resources/vz/wandroid-vz.m`                                                                       |
| Guest boot script               | `src-tauri/resources/vz/android-start.sh`                                                                    |
| Kernel build                    | `src-tauri/resources/vz/build-kernel-android.sh`                                                             |
| Benchmarks                      | `src-tauri/examples/{fast_boot,apfs_clone,vsock_adb,virtiofs_bench,balloon_bench,farm_test,snapshot_e2e}.rs` |
| Research + numbers              | `docs/research/breakthrough-performance.md`                                                                  |
| Limitations                     | `docs/known-limitations.md`                                                                                  |
