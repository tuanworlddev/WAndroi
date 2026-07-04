# WAndroid Release Notes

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
- Builds *without* a bundled payload offer a license-gated download from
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
