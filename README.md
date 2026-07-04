# WAndroid

**A clean desktop manager for the official Android Emulator on macOS (Apple Silicon).**

WAndroid is the "control panel" you wish the Android Emulator shipped with:
create devices with the Google Play Store, start/stop them, install APKs by
drag & drop, move files both ways, take screenshots and recordings, and map
keyboard keys to screen taps — all from one dashboard. The Android screen
itself runs in the emulator's own window, like a real device sitting next to
your app.

Built with Tauri (Rust + React + TypeScript + Tailwind). No custom hypervisor,
no bundled Google apps — WAndroid drives the **official** Android SDK tooling
(`emulator`, `adb`, `avdmanager`, `sdkmanager`) that you install yourself.

## Features

- **Devices** — create arm64 Google Play AVDs from real image lists, with
  automatic system-image download and progress. RAM / CPU / resolution / DPI
  presets. Multi-instance with host-RAM guardrails, clone, delete.
- **Fixes an Apple Silicon boot bug for you** — patches the AVD metadata that
  the stock cmdline-tools write incorrectly for dot-versioned Android targets
  (`target=android-0`), which otherwise silently disables hardware
  virtualization and hangs boot forever (see docs/research/).
- **Apps** — open Play Store (sign in manually with your own account),
  drag-and-drop APK install with readable failure reasons, launch, uninstall.
- **Files** — browse device storage, upload/download, rename, delete,
  quick-access folders.
- **Screen** — screenshots to `~/Pictures/WAndroid` with preview + copy to
  clipboard; short screen recordings (ADB limit: no audio, max 3 min).
- **Game UX** — per-app key mapping profiles (tap / swipe / hold-repeat,
  WASD preset, pick coordinates on a live screenshot). Input goes through
  ADB and has 100–300 ms latency — fine for casual games, not for
  competitive play.
- **Logs** — structured JSON logs, searchable viewer, one-click zip export,
  and a live history of every adb/emulator command the app ran.

## Prerequisites

1. **macOS on Apple Silicon** (M1 or newer). Intel Macs are not supported in v1.
2. **Android SDK** — easiest via [Android Studio](https://developer.android.com/studio):
   - In Android Studio: Settings → SDK Manager → SDK Tools, install
     **Android Emulator** and **Android SDK Command-line Tools**.
   - Default location `~/Library/Android/sdk` is auto-detected; anything else
     can be selected in WAndroid Settings.
3. **Java JDK 17+** (needed by `avdmanager`/`sdkmanager`):
   `brew install openjdk` or Android Studio's bundled JBR.
4. ~10 GB free disk per device (system image + data).

## Install

- Download `WAndroid_x.y.z_aarch64.dmg`, open it, drag WAndroid to
  Applications. Unsigned builds need right-click → Open the first time.
- Or build from source:

  ```sh
  npm install
  npm run tauri build   # DMG in src-tauri/target/release/bundle/dmg/
  ```

## First run

The setup wizard walks you through it:

1. **Welcome** — what WAndroid does.
2. **Android SDK** — auto-detect, or pick the folder; missing pieces are
   listed with exact fix steps.
3. **First device** — pick an Android version (arm64 Google Play images
   only), name it, choose RAM/resolution, hit Create. If the system image
   isn't on disk yet WAndroid downloads it with a progress bar.

Then press **Start** — the emulator window opens, the dot turns green when
Android finishes booting, and the Apps/Files pages come alive.

To use the Play Store, open it from the Apps page and sign in with your
Google account **inside the emulator window** — exactly like a real phone.

## Known limitations

- The Android screen is **not embedded** in the WAndroid window (macOS offers
  no public API for that). A scrcpy-based embedded view is planned for v2 —
  see `docs/research/embedded-display-macos.md`.
- Key-mapping input latency is 100–300 ms (routed via `adb shell input`).
- Screen recording has no audio and stops at 3 minutes (ADB `screenrecord` limits).
- Apps enforcing Play Integrity may refuse to run on any emulator; WAndroid
  does not (and will not) bypass that.
- One running instance per AVD; clone the device to run several at once.
- Requires Hypervisor.framework (`sysctl kern.hv_support` = 1). Without it
  the emulator cannot run at all on macOS 26+.

Full list: `docs/research/known-limitations.md`.

## Data locations

| What | Where |
|---|---|
| Database | `~/.wandroid/wandroid.db` |
| Config | `~/.wandroid/config.toml` |
| Logs | `~/.wandroid/logs/` |
| Screenshots/recordings | `~/Pictures/WAndroid/` |
| AVDs (created via SDK) | `~/.android/avd/` |

## Legal

WAndroid bundles **no** Google software. Play Store availability comes from
Google's official `google_apis_playstore` system images, installed through
your own Android SDK under Google's licenses (accepted via sdkmanager).
WAndroid contains no Google-account automation and no integrity/SafetyNet
bypasses.

## Development

```sh
npm install
npm run tauri dev      # run with hot reload
cargo test --lib       # Rust unit tests (in src-tauri/)
cargo run --example smoke   # full end-to-end test against your real SDK
npm run lint && npm run typecheck
```

Docs: `docs/IMPLEMENTATION_PLAN.md`, `docs/research/`, `docs/QA_CHECKLIST.md`.
