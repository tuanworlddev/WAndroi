# WAndroid Release Notes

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
