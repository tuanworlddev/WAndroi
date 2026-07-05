# WAndroid Release Notes

## 0.4.0 — microVM-only + Instant Lightweight devices

### The app is now Lightweight-only (~130 MB, was ~9.5 GB)

- **The Standard engine (QEMU Android Emulator) has been removed.** WAndroid
  now runs a single engine: real Android 13 in a macOS Virtualization.framework
  Linux microVM. The emulator binary and the ~9.4 GB of Google Play system
  images no longer ship — the app bundle is ~130 MB (DMG ~52 MB) and carries
  only `adb` plus the microVM assets.
- **Consequence: no Google Play / GApps.** Install apps by sideloading APKs
  (drag & drop or the in-device browser). Apps that hard-require Play Services
  won't work. This was a deliberate trade for size + focus.
- Removed with it: ~2,900 lines of QEMU code (emulator/AVD/qcow2/scrcpy/SDK
  download) and the matching UI (Create-device wizard, SDK setup, GPU/clipboard/
  notification/GPS/camera settings). Nothing to download on first run — setup
  just copies the bundled adb.

All numbers measured live on an Apple M5 / macOS 26.5; methodology in
`docs/research/breakthrough-performance.md`.

### ~1-second device starts (suspend/resume snapshots)

- **Stopping a Lightweight device now suspends it to a snapshot; the next
  start resumes the exact machine state — memory, apps, screen — in about a
  second** (measured 0.9–1.0 s to a working adb; 39× faster than the 36 s
  cold boot). Toggle: Settings → "Fast snapshots (Lightweight)", default on.
- First-ever start still cold-boots, then saves a snapshot in the
  background automatically; a changed kernel/boot stack or RAM setting
  invalidates old snapshots safely (restore refuses + falls back to a clean
  boot). Instance cards show "⚡ Snapshot ready" while stopped.
- The guest clock resyncs itself after a resume (HTTP-date based).

### adb over VSOCK

- Lightweight adb now rides a direct host↔guest VSOCK channel (TCP fallback
  for old kernels): immune to NAT DHCP IP churn — endpoints no longer break
  when the VM's IP changes — and `adb push` runs ~4× faster (427 vs
  102 MB/s measured). The transport in use is logged per instance.
- The app also self-heals the adb server: macOS can deny a long-lived adb
  server's local-network sockets ("No route to host" while the guest pings
  fine); attach now restarts the server once when that happens.

### Faster disk I/O + leaner instances

- Instance disks run with relaxed host sync (`--disk-sync none`):
  fsync-heavy Android I/O (SQLite everywhere) is ~15× faster. Instances are
  disposable APFS clones, so a host crash costs nothing a re-clone can't
  restore; the shared base image keeps full-sync provisioning.
- New RAM presets for Lightweight devices — 1 GB · saver / **1.5 GB ·
  default** / 2 GB / 4 GB — backed by in-guest zram compressed swap (new
  kernel). Measured host footprint ≈ allocation + ~50 MB, so the new
  default saves ~0.5 GB per instance vs the old 2 GB.
- Guest kernel 6.12.95: + virtio-fs, vsock, zram (lzo-rle/zstd).

### Notes

- Memory ballooning was researched and is a dead end on macOS 26.5 (the
  guest cooperates; VZ never returns the pages) — documented in
  known-limitations; lower allocations + zram are the supported density path.

## 0.3.0 — Embedded display & device experience (V1.1 + V1.3)

### Embedded display (V1.1)

- **The Android screen now streams directly inside WAndroid** — new
  "Display" page + a 📺 button on every running instance. Powered by the
  scrcpy v4.0 protocol (server pushed over ADB, H.264 over an ADB tunnel),
  decoded hardware-accelerated via WebCodecs/VideoToolbox in the webview.
- **Near-native input**: clicks, drags and typing on the embedded display go
  through the scrcpy control socket (~5–15 ms) instead of `adb shell input`
  (100–300 ms). Verified live: HOME sent over the control socket navigates
  the device (observed via window focus).
- Key-mapping profiles automatically use the low-latency path while a
  stream is active, with adb fallback otherwise.
- Device toolbar (Back / Home / Recents / Notifications), fullscreen mode,
  live resolution + fps overlay.

### Device experience (V1.3)

- **Clipboard sync** (bidirectional, on by default): Mac ⇄ Android while a
  stream runs. Verified live: SetClipboard roundtrip echoed by the device.
- **Notification mirroring** (opt-in): Android notifications forwarded to
  the macOS Notification Center via dumpsys polling (2–60 s interval).
- **GPS spoofing**: set latitude/longitude per instance (adb emu geo fix).
- **Camera MVP**: one-click opens the emulator's virtual-scene camera; Mac
  webcam passthrough is designed for V1.4
  (docs/research/virtual-camera-macos.md).

### Under the hood

- scrcpy-server v4.0 bundled (Apache-2.0); protocol implemented from the
  pinned v4.0 sources with 6 binary-layout unit tests + a 10-check live
  smoke harness (`cargo run --example smoke_stream`).
- All existing features regression-tested (20-check self-contained smoke).

## 0.2.0 — Self-contained edition

**WAndroid no longer needs anything installed on the Mac.** No Android
Studio, no SDK, no Java. Download the DMG, drag to Applications, launch —
Android runs.

### How it works

- The .app ships the official Android Emulator, adb, and an arm64
  Google Play system image inside its Resources (when built with
  `scripts/prepare-bundle-sdk.sh`).
- On first launch WAndroid silently installs them into
  `~/Library/Application Support/WAndroid/` (a few seconds, no network).
- Builds _without_ a bundled payload offer a license-gated download from
  Google's official repository instead (~2 GB) — the compliant path for
  public distribution.
- avdmanager and sdkmanager are gone: WAndroid creates AVDs in pure Rust
  (writing the same metadata files, validated against real AVDs), which
  also removes the Java requirement entirely and makes the
  `target=android-0` HVF boot bug impossible by construction.
- Everything is isolated: own SDK, own AVD home (`ANDROID_AVD_HOME`), own
  logs/db/config — an Android Studio installation on the same machine is
  neither used nor touched.

### Other changes

- App data moved from `~/.wandroid` to
  `~/Library/Application Support/WAndroid/` (db + config migrate
  automatically).
- System images restricted to API 33+ (Android 13 and newer), arm64
  Google Play only; live catalog from Google's repository XML with an
  offline fallback.
- Downloads verified against Google's published checksums; archives
  extracted with quarantine stripped so Gatekeeper doesn't block the
  emulator.
- Setup card + wizard reworked: component checklist, one-click (or
  automatic) setup, real download sizes, license acceptance flow.

## 0.1.0

Initial release (external-SDK based). See git history.
