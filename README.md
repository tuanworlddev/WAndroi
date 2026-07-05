# WAndroid

**Run Android on your Mac. Nothing else to install.**

WAndroid is a self-contained desktop manager for the official Android
Emulator on macOS (Apple Silicon). Download the DMG, drag to Applications,
launch — create Android devices with the Google Play Store, install APKs by
drag & drop, move files both ways, take screenshots, and map keyboard keys
to screen taps. No Android Studio. No SDK. No Java.

Built with Tauri 2 (Rust + React 19 + TypeScript + Tailwind 4).

## How it's self-contained

The .app ships Google's official Android Emulator, adb, and an arm64
Google Play system image in its Resources. On first launch WAndroid copies
them into `~/Library/Application Support/WAndroid/` (seconds, offline) and
is ready. Builds without a bundled payload download the same components
from Google's official repository on first run instead (~2 GB, after you
accept the SDK license terms in the app).

There is no avdmanager/sdkmanager and no JVM inside: WAndroid creates and
manages AVDs in pure Rust, writing the same metadata the official tools
write (formats validated against real AVDs — see `docs/research/`).
Everything lives in WAndroid's own data folder; an existing Android Studio
installation is neither needed nor touched.

## Two engines

WAndroid runs Android two ways; pick per instance when you create one:

| | **Standard** (`qemu`) | **Lightweight** (`microvm`) |
|---|---|---|
| Engine | Android Emulator (QEMU) | Waydroid Android in a VZ Linux microVM |
| Google Play | ✅ yes | ❌ no (GApps-free) |
| Host RAM / instance | ~2–4 GB | **~1.1–1.6 GB** (1.5 GB default + zram) |
| GPU | host-accelerated | software |
| Boot | ~30 s | **~1 s resume** (snapshot) · ~35 s first boot |
| adb transport | emulator console | **VSOCK** (TCP fallback) |
| First use | ready | one-time base provisioning (~20–40 min) |

The lightweight engine boots real Android 13 (LineageOS) on a self-built,
binder-enabled kernel under macOS Virtualization.framework, and connects
over adb — preferring a **VSOCK** channel (no NAT/DHCP dependency, ~4×
faster pushes) with TCP fallback — so a microVM instance is an ordinary adb
device and **every feature below works with it unchanged**. It's the
density path: many lightweight instances fit where one standard emulator
would. Create one from **Instances → New lightweight** (the first one
provisions a shared base image; each instance after is an instant
copy-on-write clone).

Stopping a Lightweight device suspends it to a **snapshot** (Settings →
Fast snapshots, default on): the next start restores the exact machine
state — memory, apps, screen — in about a second instead of a full boot.
Measured on an M5: restore 0.9–1.0 s to a working adb (**39× faster** than
the 36 s cold boot); `adb push` 427 MB/s over VSOCK vs 102 MB/s over NAT
TCP; instance-disk fsync 15× via relaxed host sync (instances are
disposable APFS clones — a host crash costs nothing that a re-clone can't
restore). How the whole engine works: **`docs/microvm-engine.md`**; measured
numbers + methodology: `docs/research/breakthrough-performance.md`.

## Features

- **Devices** — create arm64 Google Play devices (Android 13+/API 33+) or
  lightweight microVM devices, choose RAM / CPU / resolution / DPI,
  start/stop with live status, multi-instance with host-RAM guardrails,
  clone, delete.
- **Google Play** — the Play Store ships in the system image; sign in
  manually inside the emulator window like on a real phone.
- **Apps** — drag & drop APK install with readable failure reasons,
  launch, uninstall.
- **Files** — browse device storage, upload/download, rename, delete.
- **Screen** — screenshots (preview + copy to clipboard), recordings
  (ADB limit: no audio, max 3 min).
- **Game UX** — per-app key mapping (tap / swipe / hold, WASD preset,
  pick coordinates on a screenshot). ADB-routed input has 100–300 ms
  latency: fine for casual games, not competitive play.
- **Multi-instance sync** — the **Sync** page: pick a *master* and its
  *slaves*; the master's touches / keys / text are mirrored onto every
  slave (across both engines), with an optional random per-slave delay
  (0–2 s) so they don't look robotic. A "SYNC: N machines" badge shows on
  the master's display when active.
- **Per-instance proxy** — set a different HTTP proxy per instance (each
  instance's *Advanced* panel): applied live via adb and reapplied on
  start. Note: Android has no built-in proxy authentication.
- **Polish** — dark mode, toasts, setup wizard, searchable JSON logs with
  export, command history.

## Requirements

- macOS on Apple Silicon (M1 or newer) — Intel is not supported.
- ~12 GB free disk space (runtime + one device).
- That's it.

## Building from source

```sh
npm install

# Option A: fully self-contained DMG (bundle the runtime into the app).
# Copies emulator + adb + newest arm64 Play image from a local SDK:
scripts/prepare-bundle-sdk.sh            # or pass a source SDK path
npm run tauri build

# Option B: slim DMG (~5 MB) — the app downloads the runtime on first
# run after license acceptance. Just skip the prepare script:
rm -rf src-tauri/resources/sdk
npm run tauri build
```

DMG lands in `src-tauri/target/release/bundle/dmg/`.

**Distribution note:** the slim build is the safe default for public
distribution — each user downloads Google's components from Google,
accepting Google's licenses themselves. Redistributing the emulator and
Google Play system images inside your own DMG is subject to the Android
SDK / Google Play licensing terms; review them before shipping a bundled
build outside your own machines.

## Development

```sh
npm run tauri dev           # hot reload (uses src-tauri/resources/sdk if present)
cargo test --lib            # unit tests (in src-tauri/)
cargo run --example smoke   # full first-run → AVD → boot → adb test
cargo run --example detect  # print internal runtime status as JSON
npm run lint && npm run typecheck
```

## Data locations

| What | Where |
|---|---|
| Runtime (emulator, adb, images) | `~/Library/Application Support/WAndroid/sdk/` |
| Devices (AVDs) | `~/Library/Application Support/WAndroid/avd/` |
| Database / config / logs | `~/Library/Application Support/WAndroid/` |
| Screenshots & recordings | `~/Pictures/WAndroid/` |

Uninstall = delete the .app and the data folder. Nothing else is touched.

## Known limitations

Full list (per engine): **`docs/known-limitations.md`**. Highlights:

- Lightweight (microVM) instances have **no Google Play** and software GPU;
  the first one provisions a shared base (~20–40 min).
- Key-mapping latency 100–300 ms (ADB input path).
- Recording: no audio, 3-minute cap.
- Apps enforcing Play Integrity may refuse any emulator; WAndroid does not
  bypass that.
- Requires Hypervisor.framework (`sysctl kern.hv_support` = 1).
