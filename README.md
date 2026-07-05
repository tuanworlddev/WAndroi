# WAndroid

**Run many real Android devices on your Mac. Nothing else to install.**

WAndroid is a self-contained desktop manager for **Lightweight Android
microVMs** on macOS (Apple Silicon): real Android 13 (Waydroid) running in a
macOS Virtualization.framework Linux VM. Download the DMG, drag to
Applications, launch — create devices, install APKs by drag & drop, move
files both ways, take screenshots, map keyboard keys to screen taps, and run
many instances at once. No Android Studio. No SDK. No Java. No emulator.

Built with Tauri 2 (Rust + React 19 + TypeScript + Tailwind 4).

## How it's self-contained

The .app ships only `adb` (platform-tools) plus the microVM assets — a
self-built binder-enabled ARM64 kernel + the boot scripts — in its
Resources (~120 MB total). On first launch WAndroid copies `adb` into
`~/Library/Application Support/WAndroid/` (instant, offline). The first
device you create provisions a shared base Android rootfs once (~20–40 min
in a builder VM); every device after is an instant APFS copy-on-write clone.
Everything lives in WAndroid's own data folder.

> **microVM-only.** WAndroid used to also ship the official QEMU Android
> Emulator (with Google Play); that engine was removed to keep the app small
> (~160 MB instead of ~9.5 GB). Devices are GApps-free — install apps by
> sideloading APKs.

## The engine

|                     | **Lightweight** (`microvm`)                   |
| ------------------- | --------------------------------------------- |
| Engine              | Waydroid Android 13 in a VZ Linux microVM     |
| Google Play         | ❌ no (GApps-free — sideload APKs)            |
| Host RAM / instance | **~1.1–1.6 GB** (1.5 GB default + zram)       |
| GPU                 | software (pixman)                             |
| Boot                | **~1 s resume** (snapshot) · ~35 s first boot |
| adb transport       | **VSOCK** (TCP fallback)                      |
| Display             | in-guest wayvnc → JPEG, streamed over vsock   |
| First use           | one-time base provisioning (~20–40 min)       |

The engine boots real Android 13 on a self-built, binder-enabled kernel
under macOS Virtualization.framework, and connects over adb — preferring a
**VSOCK** channel (no NAT/DHCP dependency, ~4× faster pushes) with TCP
fallback — so a device is an ordinary adb device and every feature below
works with it. It's a density path: many instances fit at once (10 verified
live on a 24 GB M5). Create one from **Instances → New device** (the first
provisions the shared base; each after is an instant copy-on-write clone).

Stopping a device suspends it to a **snapshot** (Settings → Fast snapshots,
default on): the next start restores the exact machine state — memory, apps,
screen — in about a second instead of a full boot. Measured on an M5:
restore 0.9–1.0 s to a working adb (**39× faster** than the 36 s cold boot);
`adb push` 427 MB/s over VSOCK vs 102 MB/s over NAT TCP; instance-disk fsync
15× via relaxed host sync (instances are disposable APFS clones — a host
crash costs nothing that a re-clone can't restore). How the whole engine
works: **`docs/microvm-engine.md`**; measured numbers + methodology:
`docs/research/breakthrough-performance.md`.

## Features

- **Devices** — create Lightweight devices, choose RAM (1–4 GB presets),
  start/stop with live status, multi-instance with host-RAM guardrails,
  instant copy-on-write clone, delete.
- **Instant start** — suspend/resume snapshots (~1 s), on by default.
- **Display** — the Android screen streams inside the app (in-guest wayvnc
  → JPEG over vsock), single view or a live grid of every running device.
- **Apps** — drag & drop APK install with readable failure reasons,
  launch, uninstall (sideload only — no Google Play).
- **Files** — browse device storage, upload/download, rename, delete.
- **Screen** — screenshots (preview + copy to clipboard), recordings.
- **Game UX** — per-app key mapping (tap / swipe / hold, WASD preset,
  pick coordinates on a screenshot). Touch is injected as real live
  MotionEvents, so drags scroll and taps register in games.
- **Multi-instance sync** — the **Sync** page: pick a _master_ and its
  _slaves_; the master's touches / keys / text are mirrored onto every
  slave, with an optional random per-slave delay (0–2 s) so they don't look
  robotic. A "SYNC: N machines" badge shows on the master's display.
- **Per-instance proxy** — set a different HTTP proxy per instance (each
  instance's _Advanced_ panel): applied live via adb and reapplied on
  start. Note: Android has no built-in proxy authentication.
- **Polish** — dark mode, toasts, searchable JSON logs with export,
  command history.

## Requirements

- macOS on Apple Silicon (M1 or newer) — Intel is not supported.
- ~20 GB free disk space (the shared 16 GB base rootfs + clones).
- That's it.

## Building from source

```sh
npm install
npm run tauri build
```

The app ships only `adb` + the microVM assets (~120 MB); there is nothing
to download. The DMG lands in `src-tauri/target/release/bundle/dmg/`
(~52 MB). The binder-enabled guest kernel is prebuilt in
`src-tauri/resources/vz/`; rebuild it with
`src-tauri/resources/vz/build-kernel-android.sh` if needed.

## Development

```sh
npm run tauri dev              # hot reload
cargo test --lib               # unit tests (in src-tauri/)
cargo run --example android_vm # boot real Android in a microVM via the engine
cargo run --example farm_test  # farm stress test (N instances)
cargo run --example detect     # print runtime status as JSON
npm run lint && npm run typecheck
```

## Data locations

| What                                 | Where                                             |
| ------------------------------------ | ------------------------------------------------- |
| adb (platform-tools)                 | `~/Library/Application Support/WAndroid/sdk/`     |
| Devices (microVM rootfs + snapshots) | `~/Library/Application Support/WAndroid/microvm/` |
| Database / config / logs             | `~/Library/Application Support/WAndroid/`         |
| Screenshots & recordings             | `~/Pictures/WAndroid/`                            |

Uninstall = delete the .app and the data folder. Nothing else is touched.

## Known limitations

Full list: **`docs/known-limitations.md`**. Highlights:

- **No Google Play / GApps** — sideload APKs. Apps that hard-require Play
  Services (Play Integrity, FCM, Maps SDK) may not work.
- **Software GPU** (pixman) — no host-GPU passthrough for VZ Linux guests;
  heavy 3D is slow.
- The first device provisions a shared base rootfs (~20–40 min); every
  device after is instant.
- Requires Hypervisor.framework (`sysctl kern.hv_support` = 1) and macOS 14+.
